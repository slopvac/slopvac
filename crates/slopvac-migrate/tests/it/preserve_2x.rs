//! Contract test M1 for `--preserve-behavior`: the migrated config, loaded and
//! resolved by `slopvac-config`, gives every rule the level the 2.x engine gave it.
//!
//! The 2.x levels are measured. `tests/fixtures/generate.py` runs the 2.x engine on
//! each scenario's config and files and writes the result to `measured_2x` in
//! `tests/fixtures/preserve/vectors.json`; `tests/contract/test_migrate_fixtures.py`
//! fails when that file is stale. A scenario that `tests/fixtures/preserve/refused.json`
//! lists must stop with `migrate-output-invalid` instead.
//!
//! The model resolves each file under every genre of the core plugin, with the core plugin's real
//! genre chains, because the engine gives every document a genre. 2.x had no genres, so no
//! genre may change a 2.x level. Contract test M6, the review checklist of each genre, runs
//! the built binary, so it is in `crates/slopvac/tests/it/migrate_review_checklist.rs`.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use slopvac_config::{ConfigLayer, Inputs, PluginFile, Presets, Resolved, Setting};
use slopvac_migrate::{Options, RenameTable, migrate_config};
use slopvac_plugin_loader::Plugins;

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

/// The `core:legacy-<profile>` styles, as the core plugin ships them: the bundled
/// legacy data with each 2.x name qualified through the rename table, the styles whose data
/// turns the genre layer off (`genre_settings = false`), and the core plugin's genre chains.
struct LegacyStyles {
    styles: HashMap<String, Vec<Setting>>,
    genre_layer_off: HashSet<String>,
    plugins: Plugins,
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
                // A category that 3.0 added has no 2.x name, and the core plugin qualifies its bare
                // key: `terms`, which the style sets off.
                let added = dials.len() == 1
                    && dials.get("severity").and_then(toml::Value::as_str) == Some("off");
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
            plugins: Plugins::core()?,
        })
    }

    /// The id of every genre of the core plugin.
    fn genres(&self) -> Vec<String> {
        self.plugins.genres().map(|g| g.id.clone()).collect()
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
        self.plugins.genre_chain(name)
    }

    fn plugin_config(&self, _name: &str) -> Option<PluginFile> {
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

/// The scenarios that `--preserve-behavior` refuses, from `tests/fixtures/preserve/refused.json`.
fn refused() -> Result<Vec<String>> {
    let text = fs::read_to_string(crate_dir().join("tests/fixtures/preserve/refused.json"))?;
    let data: Value = serde_json::from_str(&text)?;
    data["refused"]
        .as_array()
        .ok_or("refused.json has no `refused` list")?
        .iter()
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("refused.json lists a non-string: {v}").into())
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

/// Rules whose legacy-style level 3.x changed on purpose, as `(2.x id, 2.x level, 3.x level)`
/// (docs/contract/profiles.md, section 1).
const LEVEL_CHANGED_IN_3: [(&str, &str, &str); 1] = [(
    "ai-tells-content-shape.superficial-ing-analysis",
    "error",
    "warning",
)];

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
        let want = LEVEL_CHANGED_IN_3
            .iter()
            .find(|(rule, was, _)| *rule == qid && level.as_str() == Some(was))
            .map(|(_, _, now)| *now)
            .or_else(|| level.as_str());
        if got != want {
            wrong.push(format!("{label} {qid}: {got:?}, 2.x {level}"));
        }
    }
    for (cat, dials) in overlay(&base["dials"], &want["dials"])? {
        if dials == json!("off") {
            continue;
        }
        // A category that 3.0 removed has nothing to resolve.
        let Some(id) = renames.category(&cat) else {
            continue;
        };
        let budget = resolved.budget(&id);
        // With no weight set, 3.0 scores at the category's own weight.
        let weight = resolved
            .get(&["categories", &id, "weight"])
            .and_then(Value::as_f64)
            .or_else(|| catalogue["weights"][&cat].as_float());
        if budget != dials["budget"].as_f64() || weight != dials["weight"].as_f64() {
            wrong.push(format!(
                "{label} {cat}: budget {budget:?} weight {weight:?}, 2.x {dials}"
            ));
        }
    }
    Ok(wrong)
}

/// The complaint about a scenario that migrate has to refuse, or nothing when it did.
fn not_refused(
    name: &str,
    migrated: std::result::Result<(), slopvac_migrate::Error>,
) -> Option<String> {
    match migrated {
        Err(e) if e.code() == "migrate-output-invalid" => None,
        Err(e) => Some(format!("{name}: refused with {}", e.code())),
        Ok(()) => Some(format!("{name}: not refused")),
    }
}

#[test]
fn nightly_every_migrated_config_resolves_to_the_measured_2x_levels() -> Result<()> {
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

    let refused = refused()?;
    let scenarios = measured["files"]
        .as_object()
        .ok_or("vectors.json has no `measured_2x.files` map")?;
    for name in &refused {
        assert!(scenarios.contains_key(name), "refused.json names {name}");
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
        if refused.contains(name) {
            wrong.extend(not_refused(name, migrated.map(drop)));
            continue;
        }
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
