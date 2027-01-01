//! Hook wiring S4, the fixer: which findings reach which fixer. Written from
//! `hook-wiring-design-r3.md` section 4 ("Selection") alone. Each test reads the plugin's own
//! request log.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::hooks_s4;

use hooks_s4::{
    FIRST_PERSON, INFLATION, MARKETING, Plugin, STE_ON, SUBSTITUTION, World, acme, fixer_entry,
    replace_effortless,
};

const DOC: &str = "# T\n\nIt is effortless.\n\nWe read it.\n";

fn two_fixers(first: &[&str], second: &[&str]) -> World {
    let config = format!(
        "{}{}",
        fixer_entry("acme:one", first),
        fixer_entry("acme:two", second)
    );
    let world = World::new(&[Plugin::fixers("acme", &["one", "two"])], &config);
    world.trust();
    world
}

/// > A finding goes to the first fixer, in config order, when all of these hold: ... it matches
/// > the fixer's `rules` ... no earlier fixer received it.
#[test]
fn nightly_a_finding_goes_to_the_first_fixer_in_config_order_only() {
    let world = two_fixers(&[MARKETING], &[MARKETING, INFLATION]);
    world.write("a.md", DOC);
    world.fix("a.md", &[]);
    let sent: Vec<(String, Vec<String>)> = world
        .fix_requests("acme")
        .iter()
        .map(|r| {
            let rules = r["documents"][0]["findings"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f["rule"].as_str().unwrap().to_owned())
                .collect();
            (r["fixer"].as_str().unwrap().to_owned(), rules)
        })
        .collect();
    let one: Vec<&str> = sent
        .iter()
        .filter(|(h, _)| h == "one")
        .flat_map(|(_, r)| r.iter().map(String::as_str))
        .collect();
    let two: Vec<&str> = sent
        .iter()
        .filter(|(h, _)| h == "two")
        .flat_map(|(_, r)| r.iter().map(String::as_str))
        .collect();
    assert_eq!(one, vec![MARKETING]);
    assert_eq!(two, vec![INFLATION]);
}

/// > it matches the fixer's `rules`.
///
/// Findings of rules the list does not name never reach the plugin.
#[test]
fn heavy_only_findings_of_the_listed_rules_are_sent() {
    let world = acme(&[FIRST_PERSON], "");
    world.write("a.md", DOC);
    world.fix("a.md", &[]);
    let sent = world.sent_findings("acme");
    assert_ne!(sent, Vec::<(String, String)>::new());
    assert!(
        sent.iter().all(|(rule, _)| rule == FIRST_PERSON),
        "{sent:?}"
    );
}

/// > `rules`, a list of rule ids or `<plugin>:*` patterns.
#[test]
fn heavy_a_plugin_star_pattern_matches_every_rule_of_that_plugin() {
    let world = acme(&["core:*"], "");
    world.write("a.md", DOC);
    world.fix("a.md", &[]);
    let rules: Vec<String> = world
        .sent_findings("acme")
        .into_iter()
        .map(|(r, _)| r)
        .collect();
    for want in [MARKETING, INFLATION, FIRST_PERSON] {
        assert!(rules.iter().any(|r| r == want), "{want} in {rules:?}");
    }
    assert!(rules.iter().all(|r| r.starts_with("core:")), "{rules:?}");
}

/// > it has no built-in fix.
///
/// The finding with a built-in fix stays with the built-in fixer, which writes `use`.
#[test]
fn a_finding_with_a_built_in_fix_is_not_sent() {
    let world = acme(&[SUBSTITUTION], STE_ON);
    world.write("a.md", "# T\n\nWe leverage it.\n");
    world.script("acme", &replace_effortless());
    world.fix("a.md", &[]);
    assert!(
        !world
            .sent_findings("acme")
            .iter()
            .any(|(r, _)| r == SUBSTITUTION),
        "{:?}",
        world.sent_findings("acme")
    );
    assert_eq!(world.text("a.md"), "# T\n\nWe use it.\n");
}

/// > it is in the snapshot report, after categories, disables, directives and the diff scope.
///
/// A rule turned off in `[rules]` is not in the report, so it is not sent.
#[test]
fn heavy_a_rule_turned_off_is_not_sent() {
    let world = acme(
        &[MARKETING, INFLATION],
        "[rules]\n\"prose-discipline.marketing-lexicon\" = \"off\"\n",
    );
    world.write("a.md", DOC);
    world.fix("a.md", &[]);
    let rules: Vec<String> = world
        .sent_findings("acme")
        .into_iter()
        .map(|(r, _)| r)
        .collect();
    assert!(rules.iter().any(|r| r == INFLATION), "{rules:?}");
    assert!(!rules.iter().any(|r| r == MARKETING), "{rules:?}");
}

/// > it is in the snapshot report, after categories ...
#[test]
fn nightly_a_category_turned_off_is_not_sent() {
    let world = acme(
        &[MARKETING, INFLATION],
        "[categories]\n\"prose-inflation\" = \"off\"\n",
    );
    world.write("a.md", DOC);
    world.fix("a.md", &[]);
    let rules: Vec<String> = world
        .sent_findings("acme")
        .into_iter()
        .map(|(r, _)| r)
        .collect();
    assert!(rules.iter().any(|r| r == MARKETING), "{rules:?}");
    assert!(!rules.iter().any(|r| r == INFLATION), "{rules:?}");
}

/// > it is in the snapshot report, after ... directives ...
#[test]
fn nightly_a_finding_under_an_inline_directive_is_not_sent() {
    let world = acme(&[MARKETING], "");
    world.write(
        "unused.md",
        "# T\n\n<!-- slopvac-disable -->\nIt is effortless.\n<!-- slopvac-enable -->\n",
    );
    // The second `effortless` is the only one with a finding: an edit outside every finding would
    // reject the whole result.
    world.script(
        "acme",
        &serde_json::json!({ "fix": { "edits": [{ "find": "effortless", "with": "acmefixed", "occurrence": 1 }] } }),
    );
    world.write(
        "b.md",
        "# T\n\n<!-- slopvac-disable -->\nIt is effortless.\n<!-- slopvac-enable -->\n\nThis is effortless.\n",
    );
    world.fix("b.md", &[]);
    // Only the word outside the directive reaches the plugin.
    assert_eq!(
        world.sent_findings("acme").len(),
        1,
        "{:?}",
        world.sent_findings("acme")
    );
    assert_eq!(
        world.text("b.md"),
        "# T\n\n<!-- slopvac-disable -->\nIt is effortless.\n<!-- slopvac-enable -->\n\nThis is acmefixed.\n"
    );
}

/// > it is in the snapshot report, after ... the diff scope.
#[test]
fn nightly_a_finding_outside_the_changed_lines_is_not_sent() {
    let world = acme(&[MARKETING], "");
    world.write("a.md", "# T\n\nIt is effortless.\n\nThis is effortless.\n");
    world.commit_all();
    world.write("a.md", "# T\n\nIt is effortless.\n\nThat is effortless.\n");
    world.fix("a.md", &["--diff-working-tree"]);
    // Line 3 did not change, so only the word on line 5 is sent.
    let sent = world.fix_requests("acme");
    assert_eq!(world.sent_findings("acme").len(), 1, "{sent:?}");
    assert_eq!(sent[0]["documents"][0]["findings"][0]["span"]["start"], 32);
}

/// > it has a span ...
///
/// A metric finding reports where the sentence it measured sits, but that span marks no text to
/// replace: a fixer that lists the metric rule receives no request, and the file stays as it was.
#[test]
fn heavy_a_metric_finding_with_a_span_is_not_sent() {
    const SENTENCE_LENGTH: &str = "core:prose-craft.sentence-length";
    let world = acme(&[SENTENCE_LENGTH], "");
    let long = format!(
        "# T\n\nWe {} now.\n",
        ["read the long text"; 12].join(" and ")
    );
    world.write("a.md", &long);
    world.script(
        "acme",
        &serde_json::json!({ "fix": { "edits": [{ "find": "long", "with": "short", "occurrence": "all" }] } }),
    );
    let run = world.fix("a.md", &[]);
    let metric: Vec<&serde_json::Value> = run.report()["documents"][0]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["rule_id"] == SENTENCE_LENGTH)
        .collect();
    assert_eq!(metric.len(), 1, "{}", run.report());
    assert_eq!(metric[0]["span"]["start"], 5, "{}", metric[0]);
    assert_eq!(world.fix_requests("acme"), Vec::<serde_json::Value>::new());
    assert_eq!(world.text("a.md"), long);
}

/// A `rules` entry with an id that 3.0 renamed routes the findings of the new id, as a `[rules]`
/// key does, and the run reports the info notice `config-renamed-rule` for it
/// (`docs/contract/config.md`, section 1.3.1).
#[rstest::rstest]
#[case::qualified("core:orwell.unsupported-evaluative")]
#[case::bare("orwell.unsupported-evaluative")]
fn nightly_a_renamed_rule_id_routes_the_new_rule_and_reports_the_rename(#[case] old: &str) {
    let world = acme(&[old], "");
    world.write("a.md", DOC);
    let run = world.fix("a.md", &[]);
    let rules: Vec<String> = world
        .sent_findings("acme")
        .into_iter()
        .map(|(r, _)| r)
        .collect();
    assert!(rules.iter().any(|r| r == INFLATION), "{rules:?}");
    assert!(rules.iter().all(|r| r == INFLATION), "{rules:?}");
    let found = run.notices("config-renamed-rule");
    assert_eq!(found.len(), 1, "{}", run.report());
    assert_eq!(found[0]["level"], "info", "{:?}", found[0]);
    assert_eq!(found[0]["path"], "slopvac.toml", "{:?}", found[0]);
    assert_eq!(found[0]["data"]["rule"], old, "{:?}", found[0]);
    assert_eq!(found[0]["data"]["renamed_to"], INFLATION, "{:?}", found[0]);
}

/// With `document-path` granted, a `fixer/fix` document carries the path of the file relative
/// to the project root (plugin-protocol.md, sections 4.2 and 8.1); without the grant it carries
/// no `path` key. A file named by its absolute path still shows relative to the root. A label
/// that cannot be a protocol path, such as a file name with a backslash, goes without one.
/// PR-justified: a plugin trust, a fix run, a second trust and two fix runs. The grant is
/// negotiated at the plugin's start, so only a started code plugin can show what the host sends.
#[test]
fn a_fixer_gets_the_document_path_only_when_granted() {
    let world = acme(&[MARKETING], "");
    world.script("acme", &replace_effortless());
    world.write("docs/a.md", "It is effortless.\n");
    world.write("a\\b.md", "It is effortless.\n");
    let absolute = world.project().join("docs/a.md");
    let absolute = absolute.to_str().unwrap();
    let paths = || -> Vec<Option<serde_json::Value>> {
        world
            .fix_requests("acme")
            .iter()
            .flat_map(|r| r["documents"].as_array().unwrap().clone())
            .map(|d| d.as_object().unwrap().get("path").cloned())
            .collect()
    };

    let ungranted = world.fix(absolute, &[]);
    let before = paths();
    world.offer_document_path("acme");
    world.trust();
    world.write("docs/a.md", "It is effortless.\n");
    let granted = world.fix(absolute, &[]);
    let unrepresentable = world.fix("a\\b.md", &[]);

    for run in [&ungranted, &granted, &unrepresentable] {
        assert_ne!(run.code(), Some(2), "{}", run.stderr());
    }
    assert_eq!(before, [None]);
    assert_eq!(paths(), [None, Some(serde_json::json!("docs/a.md")), None]);
}
