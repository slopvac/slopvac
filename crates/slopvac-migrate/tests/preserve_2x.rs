//! Contract test M1 for `--preserve-behavior`: the migrated config, loaded and
//! resolved by `slopvac-config`, gives every rule the level the 2.x engine gave it.
//!
//! The 2.x levels are measured. `tests/fixtures/generate.py` runs the 2.x engine on
//! each scenario's config and files and writes the result to `measured_2x` in
//! `tests/fixtures/preserve/vectors.json`; `tests/contract/test_migrate_fixtures.py`
//! fails when that file is stale. The scenarios that `tests/fixtures/preserve/leveled.json`
//! lists set a category above a profile switch, and are checked like the others.
//!
//! The model resolves each file under every genre of the core pack, with the core pack's real
//! genre chains, because the engine gives every document a genre. 2.x had no genres, so no
//! genre may change a 2.x level. Contract test M6, the review checklist of each genre, runs
//! the built binary, so it is in `crates/slopvac/tests/migrate_review_checklist.rs`.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use slopvac_config::{ConfigLayer, Inputs, PackFile, Presets, Resolved, Setting};
use slopvac_migrate::{Options, RenameTable, migrate_config};
use slopvac_plugin_loader::Packs;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// A failure inside one scenario: the scenario name, with the typed cause kept as the source.
#[derive(Debug, thiserror::Error)]
#[error("scenario {name}: {source}")]
struct ScenarioError {
    name: String,
    source: Box<dyn std::error::Error>,
}

fn in_scenario(name: &str, source: impl std::error::Error + 'static) -> ScenarioError {
    ScenarioError {
        name: name.to_owned(),
        source: Box::new(source),
    }
}

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read_toml(rel: &str) -> Result<toml::Table> {
    Ok(fs::read_to_string(crate_dir().join(rel))?.parse()?)
}

fn to_json(v: &toml::Value) -> Result<Value> {
    Ok(serde_json::to_value(v)?)
}

/// The table at `key` of `t`, or an error that names `what`.
fn table<'a>(t: &'a toml::Table, key: &str, what: &str) -> Result<&'a toml::Table> {
    t.get(key)
        .and_then(toml::Value::as_table)
        .ok_or_else(|| format!("{what} has no `{key}` table").into())
}

/// The `core:legacy-<profile>` styles, as the core pack ships them: the bundled
/// legacy data with each 2.x name qualified through the rename table, the styles whose data
/// turns the genre layer off (`genre_settings = false`), and the core pack's genre chains.
struct LegacyStyles {
    styles: HashMap<String, Vec<Setting>>,
    genre_layer_off: HashSet<String>,
    packs: Packs,
}

impl LegacyStyles {
    fn bundled(renames: &RenameTable) -> Result<Self> {
        let mut styles = HashMap::new();
        let mut genre_layer_off = HashSet::new();
        for profile in ["strict", "normal", "relaxed"] {
            let file = format!("data/legacy/legacy-{profile}.toml");
            let style = read_toml(&file)?;
            if style.get("genre_settings").and_then(toml::Value::as_bool) == Some(false) {
                genre_layer_off.insert(format!("core:legacy-{profile}"));
            }
            let mut settings = Vec::new();
            for (name, dials) in table(&style, "categories", &file)? {
                let dials = dials
                    .as_table()
                    .ok_or_else(|| format!("{file}: category {name} is not a table"))?;
                // A category that 3.0 added has no 2.x name, and the core pack qualifies its bare
                // key: `terms`, which the style sets off, and `spelling`, which 3.0 split from
                // `ste-words`.
                let added = name == "spelling"
                    || (dials.len() == 1
                        && dials.get("severity").and_then(toml::Value::as_str) == Some("off"));
                let cat = match renames.category(name) {
                    Some(cat) => cat,
                    None if added => format!("core:{name}"),
                    None => return Err(format!("{file}: no rename for category {name}").into()),
                };
                for (dial, v) in dials {
                    settings.push(Setting::bare(
                        ConfigLayer::Style,
                        &["categories", &cat, dial],
                        to_json(v)?,
                    ));
                }
            }
            for (qid, level) in table(&style, "rules", &file)? {
                // The style names the spelling rule by its 3.0 id, which is no 2.x name.
                let qid = if qid == "spelling.locale-variant" {
                    "ste-words.spelling"
                } else {
                    qid
                };
                if let Some(id) = renames.rule(qid) {
                    settings.push(Setting::bare(
                        ConfigLayer::Style,
                        &["rules", &id],
                        to_json(level)?,
                    ));
                }
            }
            styles.insert(format!("core:legacy-{profile}"), settings);
        }
        Ok(Self {
            styles,
            genre_layer_off,
            packs: Packs::core()?,
        })
    }

    /// The id of every genre of the core pack.
    fn genres(&self) -> Vec<String> {
        self.packs.genres().map(|g| g.id.clone()).collect()
    }
}

impl Presets for LegacyStyles {
    fn style(&self, name: &str) -> Option<Vec<Setting>> {
        self.styles.get(name).cloned()
    }

    fn genre_settings(&self, listed: &[String]) -> bool {
        !listed
            .iter()
            .any(|name| self.genre_layer_off.contains(name))
    }

    fn genre_chain(&self, name: &str) -> Vec<Vec<Setting>> {
        self.packs.genre_chain(name)
    }

    fn pack_config(&self, _name: &str) -> Option<PackFile> {
        None
    }
}

/// A measured map for one file: the base of its profile with the file's differences.
fn overlay(base: &Value, diff: &Value) -> Result<BTreeMap<String, Value>> {
    let object = |v: &Value| {
        v.as_object()
            .cloned()
            .ok_or_else(|| format!("measured map is not an object: {v}"))
    };
    let mut out: BTreeMap<String, Value> = object(base)?.into_iter().collect();
    out.extend(object(diff)?);
    Ok(out)
}

/// The scenarios that set a category above a profile switch, from
/// `tests/fixtures/preserve/leveled.json`.
fn leveled() -> Result<Vec<String>> {
    let text = fs::read_to_string(crate_dir().join("tests/fixtures/preserve/leveled.json"))?;
    let data: Value = serde_json::from_str(&text)?;
    data["leveled"]
        .as_array()
        .ok_or("leveled.json has no `leveled` list")?
        .iter()
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("leveled.json lists a non-string: {v}").into())
        })
        .collect()
}

/// The 3.0 category of the 2.x rule `qid`, or `None` for a `judgement` rule, which resolves
/// without one.
fn rule_category(renames: &RenameTable, qid: &str, judgement: bool) -> Result<Option<String>> {
    let (category, _) = qid
        .split_once('.')
        .ok_or_else(|| format!("{qid} is not a qualified rule id"))?;
    if judgement {
        return Ok(None);
    }
    let category = renames
        .category(category)
        .ok_or_else(|| format!("{qid}: no rename for its category"))?;
    Ok(Some(category))
}

/// Where `resolved` differs from the measured 2.x state of one file: the rule levels and the
/// category budgets and weights of `base` with the file's own differences in `want`. Each line
/// starts with `label`.
fn differences(
    resolved: &Resolved,
    renames: &RenameTable,
    catalogue: &toml::Table,
    base: &Value,
    want: &Value,
    label: &str,
) -> Result<Vec<String>> {
    let judgement = |qid: &str| catalogue["rules"][qid]["kind"].as_str() == Some("judgement");
    let mut wrong = Vec::new();
    for (qid, level) in overlay(&base["levels"], &want["levels"])? {
        let Some(id) = renames.rule(&qid) else {
            continue;
        };
        let category = rule_category(renames, &qid, judgement(&qid))?;
        let got = resolved
            .level(&id, category.as_deref())
            .map(|l| l.level.as_str());
        if got != level.as_str() {
            wrong.push(format!("{label} {qid}: {got:?}, 2.x {level}"));
        }
    }
    for (cat, dials) in overlay(&base["dials"], &want["dials"])? {
        // A category that 3.0 removed has nothing to resolve.
        let Some(id) = renames.category(&cat) else {
            continue;
        };
        // A category that the layers turn off weighs 0 and gates nothing, whatever weight a
        // layer gives it (`category_weight` in `crates/slopvac/src/lint_settings.rs`).
        let off = resolved
            .get(&["categories", &id, "severity"])
            .and_then(Value::as_str)
            == Some("off");
        // 2.x neither scored nor gated a category that was off, so 3.0 must turn it off too.
        if dials == json!("off") {
            if !off {
                wrong.push(format!("{label} {cat}: scored, 2.x off"));
            }
            continue;
        }
        let budget = resolved.budget(&id);
        // With no weight set, 3.0 scores at the category's own weight.
        let weight = if off {
            Some(0.0)
        } else {
            resolved
                .get(&["categories", &id, "weight"])
                .and_then(Value::as_f64)
                .or_else(|| catalogue["weights"][&cat].as_float())
        };
        if budget != dials["budget"].as_f64() || weight != dials["weight"].as_f64() {
            wrong.push(format!(
                "{label} {cat}: budget {budget:?} weight {weight:?}, 2.x {dials}"
            ));
        }
    }
    Ok(wrong)
}

#[test]
fn every_migrated_config_resolves_to_the_measured_2x_levels() -> Result<()> {
    let vectors: Value = serde_json::from_str(&fs::read_to_string(
        crate_dir().join("tests/fixtures/preserve/vectors.json"),
    )?)?;
    let measured = &vectors["measured_2x"];
    let renames = RenameTable::bundled();
    let presets = LegacyStyles::bundled(&renames)?;
    let genres = presets.genres();
    let catalogue = read_toml("data/legacy/catalogue.toml")?;
    let inputs = Inputs {
        presets: &presets,
        front_matter: &[],
        directives: &[],
        cli: &[],
        env: &[],
    };

    let leveled = leveled()?;
    let scenarios = measured["files"]
        .as_object()
        .ok_or("vectors.json has no `measured_2x.files` map")?;
    for name in &leveled {
        assert!(scenarios.contains_key(name), "leveled.json names {name}");
    }
    assert!(scenarios.len() >= 29, "{}", scenarios.len());
    let mut wrong: Vec<String> = Vec::new();
    for (name, files) in scenarios {
        let input = vectors["expansions"][name]["input"]
            .as_str()
            .ok_or_else(|| format!("{name}: vectors.json has no input"))?;
        let migrated = migrate_config(
            input,
            "slopvac.toml",
            &renames,
            Options {
                preserve_behavior: true,
            },
        );
        let text = migrated.map_err(|e| in_scenario(name, e))?.text;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("slopvac.toml");
        fs::write(&path, &text)?;
        let config = slopvac_config::load(&path, &presets).map_err(|e| in_scenario(name, e))?;

        let files = files
            .as_object()
            .ok_or_else(|| format!("{name}: the measured files are not a map"))?;
        for (file, want) in files {
            let profile = want["profile"]
                .as_str()
                .ok_or_else(|| format!("{name} {file}: no measured profile"))?;
            let base = &measured["base"][profile];
            for genre in &genres {
                let resolved =
                    config.resolve_detecting(Path::new(file), &inputs, Some(genre.as_str()));
                let label = format!("{name} {file} ({genre})");
                let found = differences(&resolved, &renames, &catalogue, base, want, &label)?;
                wrong.extend(found);
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} differences:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    Ok(())
}
