//! Two plugins may share a bare category id. The engine scores each plugin's category on
//! its own weight and budget, and the report names it `<plugin>:<category>`.
use crate::common;

use std::error::Error;
use std::path::PathBuf;

use common::{engine, settings, tokens};
use serde_json::json;
use slopvac_engine::{Engine, Input};
use slopvac_model::{Document, PluginId};
use slopvac_rules::{CompileOptions, RuleSet};

/// A rule set of plugin `plugin` with one category `style`: weight, a budget for `normal`, and
/// one tokens rule `hit` for `token` at `severity`.
fn plugin_set(
    plugin: &str,
    weight: f64,
    budget: f64,
    token: &str,
    severity: &str,
) -> Result<RuleSet, Box<dyn Error>> {
    let category = json!({
        "schema_version": 3, "id": "style", "title": "t", "description": "d",
        "weight": weight,
        "max_per_100_words": {"normal": budget},
        "rules": [tokens("hit", token, &json!({"severity": severity}))],
    });
    Ok(RuleSet::from_sources(
        &PluginId::new(plugin)?,
        vec![(PathBuf::from("style.json"), category.to_string())],
        &CompileOptions::default(),
    )?)
}

/// A document of exactly 100 words that hits each plugin's rule once.
fn lint_both() -> Result<Document, Box<dyn Error>> {
    // alpha: weight 1, budget 2.0, one warning.
    // beta: weight 3, budget 0.5, one error.
    let sets = vec![
        plugin_set("alpha", 1.0, 2.0, "leverage", "warning")?,
        plugin_set("beta", 3.0, 0.5, "synergy", "error")?,
    ];
    let engine = Engine::new(sets, settings())?;
    let text = format!("leverage synergy {}\n", "word ".repeat(98));
    Ok(engine.lint(&Input::markdown("doc.md", &text))?)
}

#[test]
fn two_plugins_with_one_bare_category_id_score_as_two_categories() -> Result<(), Box<dyn Error>> {
    let doc = lint_both()?;
    let names: Vec<&str> = doc.categories.iter().map(|c| c.category.as_str()).collect();
    assert_eq!(names, ["alpha:style", "beta:style"]);

    // alpha: one warning weighs 0.5 in 100 words, so 0.5 per 100 against a budget of 2.0:
    // 100 - 30 * (0.5 / 2.0) = 92.5, inside the budget.
    let alpha = &doc.categories[0];
    assert_eq!(alpha.findings, 1);
    assert_eq!(alpha.budget.map(slopvac_model::Density::get), Some(2.0));
    assert_eq!(alpha.score.get(), 92.5);
    assert!(!alpha.over_budget);

    // beta: one error weighs 1.0 per 100 against a budget of 0.5: over budget, and
    // 70 * (1 - (1.0 - 0.5) / (0.5 * 3)) = 46.67, shown as 46.7.
    let beta = &doc.categories[1];
    assert_eq!(beta.findings, 1);
    assert_eq!(beta.budget.map(slopvac_model::Density::get), Some(0.5));
    assert_eq!(beta.score.get(), 46.7);
    assert!(beta.over_budget);
    assert_eq!(
        doc.gate.reasons(),
        ["beta:style at 1.00 severity-weighted findings per 100 words, budget 0.5"]
    );
    Ok(())
}

#[test]
fn a_finding_names_its_category_by_plugin_unless_the_plugin_is_core() -> Result<(), Box<dyn Error>>
{
    let doc = lint_both()?;
    let by_rule: Vec<(&str, &str)> = doc
        .findings
        .iter()
        .map(|f| (f.rule_id().as_str(), f.category().as_str()))
        .collect();
    assert_eq!(
        by_rule,
        [
            ("alpha:style.hit", "alpha:style"),
            ("beta:style.hit", "beta:style")
        ]
    );

    // The same rule in the `core` plugin keeps the bare category id.
    let core = engine(&[tokens("hit", "leverage", &json!({}))]);
    let text = format!("leverage {}\n", "word ".repeat(99));
    let doc = core.lint(&Input::markdown("doc.md", &text))?;
    assert_eq!(doc.findings[0].category().as_str(), "cat");
    assert_eq!(doc.categories[0].category.as_str(), "cat");
    Ok(())
}

/// A checker with one active rule, `core:diagram.quiet`, that reports nothing.
struct OneDiagramRule;

impl slopvac_engine::DiagramChecker for OneDiagramRule {
    fn rules(&self) -> Vec<slopvac_engine::DiagramRule> {
        slopvac_model::RuleId::new("core:diagram.quiet")
            .ok()
            .map(|id| slopvac_engine::DiagramRule {
                id,
                severity: slopvac_model::Severity::Warning,
            })
            .into_iter()
            .collect()
    }

    fn check(&self, _input: &slopvac_engine::DiagramInput<'_>) -> Vec<slopvac_engine::DiagramHit> {
        Vec::new()
    }
}

/// A category with no active rule weighs 0, so the weight of 1000 in the rule data of the
/// empty `diagram` category leaves the score to `style`, which scores 0 over its budget. A
/// diagram checker whose rule is active makes `diagram` active again: its clean score of 100
/// then outweighs `style`, and the whole-document score of 95 decides
/// (docs/contract/config.md, section 1.2).
#[test]
fn a_diagram_checker_with_an_active_rule_gives_its_inactive_category_back_its_weight()
-> Result<(), Box<dyn Error>> {
    let core = |weight: f64| -> Result<RuleSet, Box<dyn Error>> {
        let style = json!({
            "schema_version": 3, "id": "style", "title": "t", "description": "d",
            "max_per_100_words": {"normal": 0.01},
            "rules": [tokens("hit", "leverage", &json!({"severity": "warning"}))],
        });
        let diagram = json!({
            "schema_version": 3, "id": "diagram", "title": "t", "description": "d",
            "weight": weight, "rules": [],
        });
        Ok(RuleSet::from_sources(
            &PluginId::new("core")?,
            vec![
                (PathBuf::from("style.json"), style.to_string()),
                (PathBuf::from("diagram.json"), diagram.to_string()),
            ],
            &CompileOptions::default(),
        )?)
    };
    let text = format!("leverage {}\n", "word ".repeat(99));
    let input = Input::markdown("doc.md", &text);
    let inactive = Engine::new(vec![core(1000.0)?], settings())?.lint(&input)?;
    let active = Engine::new(vec![core(1000.0)?], settings())?
        .with_diagram_checker(Box::new(OneDiagramRule))
        .lint(&input)?;
    assert_eq!(inactive.score.get(), 0.0);
    assert_eq!(active.score.get(), 95.0);
    Ok(())
}
