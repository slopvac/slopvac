//! `slopvac rules` and `slopvac explain` show the level that `slopvac lint` applies, and they
//! accept the same `styles` names as lint.
//!
//! The expected levels come from `docs/contract/config.md`, section 1.2: `severity_shift`
//! moves the levels that come from rule definitions, styles and the genre chain.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::Path;

use assert_cmd::Command;
use rstest::rstest;
use serde_json::Value;

const RULE: &str = "core:ste-practices.latin-abbreviation";
const DOC: &str = "# Setup\n\nPick a short name, e.g. the file stem. We read one config file. \
    Merge together the two lists.\n";

fn slopvac(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
    cmd.env("SLOPVAC_NO_UPDATE_CHECK", "1");
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd.env_remove(var);
    }
    cmd.env("NO_COLOR", "1");
    let home = dir.join(".home");
    cmd.env("HOME", &home)
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_STATE_HOME", home.join("state"));
    cmd.current_dir(dir);
    cmd
}

/// A project with `config` as its `slopvac.toml` and the document `doc.md`.
fn project(config: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), config).expect("config");
    fs::write(dir.path().join("doc.md"), DOC).expect("doc");
    dir
}

fn json_stdout(dir: &Path, args: &[&str]) -> Value {
    let out = slopvac(dir).args(args).output().expect("run");
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{args:?}: not JSON ({e}); stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

/// The levels of the findings of `rule` in `doc.md`.
fn lint_levels(dir: &Path, rule: &str) -> Vec<String> {
    let report = json_stdout(dir, &["lint", "--format", "json", "doc.md"]);
    report["documents"][0]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|f| f["rule_id"] == rule)
        .map(|f| f["severity"].as_str().expect("severity").to_owned())
        .collect()
}

/// The fixture rule of the `Definition` rows at `suggestion`: a rule of plugin `acme`, defined
/// at `suggestion`, that no layer names.
const SUGGESTION_RULE: &str = "acme:c.hit";

/// Install data plugin `acme`, whose category `c` defines [`SUGGESTION_RULE`] at `suggestion`,
/// in the project `dir`.
fn install_suggestion_plugin(dir: &Path) {
    install_data_plugin(
        dir,
        "acme",
        "c",
        r#"{"id":"hit","name":"N","message":"Found {match}.","severity":"suggestion","match":{"kind":"tokens","tokens":["Merge"]},"citation":{"source":"s"}}"#,
    );
}

/// Install data plugin `id`, whose category `category` defines the one rule `rule`, in the
/// project `dir`: list it in the config, lock it by its tree hash and sync it into the
/// project's own data directory.
fn install_data_plugin(dir: &Path, id: &str, category: &str, rule: &str) {
    let plugin = dir.join("plugins").join(id);
    fs::create_dir_all(plugin.join("categories")).expect("plugin dir");
    fs::write(
        plugin.join("slopvac-plugin.toml"),
        format!(
            "schema_version = 3\nid = \"{id}\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"data\"\n\n\
             [provides]\ncategories = [\"categories/{category}.json\"]\n"
        ),
    )
    .expect("manifest");
    fs::write(
        plugin.join(format!("categories/{category}.json")),
        format!(
            r#"{{"schema_version":3,"id":"{category}","title":"T","description":"D","rules":[{rule}]}}"#
        ),
    )
    .expect("category");
    let digest = slopvac_plugins::extract::tree_hash_as(
        &plugin,
        slopvac_plugins::extract::ExecSource::Modes,
    )
    .expect("tree hash");
    let config = dir.join("slopvac.toml");
    let text = format!(
        "{}\n[[plugins]]\nid = \"{id}\"\nsource = \"plugins/{id}\"\n",
        fs::read_to_string(&config).expect("config")
    );
    fs::write(&config, text).expect("config");
    fs::create_dir_all(dir.join(".slopvac")).expect("lock dir");
    fs::write(
        dir.join(".slopvac/plugins.lock"),
        format!(
            "schema_version = 3\n\n[[plugins]]\nid = \"{id}\"\nkind = \"data\"\n\
             version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/{id}\"\n\
             digest = \"{digest}\"\n"
        ),
    )
    .expect("lock");
    slopvac(dir)
        .args(["--offline", "plugins", "sync"])
        .assert()
        .success();
    // A data plugin's content changes lint results, so the user trusts it, as for code.
    slopvac(dir)
        .args(["--offline", "plugins", "trust", id])
        .assert()
        .success();
}

/// The category of a qualified rule id: `core:<category>.<rule>`.
fn category_of(rule: &str) -> &str {
    let local = rule.split_once(':').expect("a qualified id").1;
    local.split_once('.').expect("a category").0
}

fn rules_level(dir: &Path, rule: &str) -> String {
    let v = json_stdout(
        dir,
        &["rules", "--category", category_of(rule), "--format", "json"],
    );
    let entry = v["rules"]
        .as_array()
        .expect("rules")
        .iter()
        .find(|r| r["id"] == rule)
        .unwrap_or_else(|| panic!("rules lacks {rule}: {v}"));
    entry["effective_severity"]
        .as_str()
        .expect("effective_severity")
        .to_owned()
}

fn explain_level(dir: &Path, rule: &str) -> String {
    let v = json_stdout(dir, &["explain", rule, "--format", "json"]);
    v["effective_severity"]
        .as_str()
        .expect("effective_severity")
        .to_owned()
}

/// A project that lists `style` under `shift`.
fn shifted(style: &str, shift: i64) -> tempfile::TempDir {
    project(&format!(
        "schema_version = 3\nstyles = [\"{style}\"]\n\n[profile]\nname = \"normal\"\nseverity_shift = {shift}\n"
    ))
}

/// The google style sets `RULE` to `warning`, and `core:legacy-normal` sets
/// `prose-craft.first-person-plural` to `suggestion` (its `[rules]` table).
const LEGACY_RULE: &str = "core:prose-craft.first-person-plural";

// config.md 1.2: the shift moves a level that a style sets.
#[rstest]
#[case::up("google", RULE, 1, "error")]
#[case::down("google", RULE, -1, "suggestion")]
#[case::legacy_up("core:legacy-normal", LEGACY_RULE, 1, "warning")]
fn lint_applies_the_shifted_style_level(
    #[case] style: &str,
    #[case] rule: &str,
    #[case] shift: i64,
    #[case] expected: &str,
) {
    let dir = shifted(style, shift);
    assert_eq!(lint_levels(dir.path(), rule), [expected], "lint");
}

#[rstest]
#[case::up("google", RULE, 1, "error")]
#[case::down("google", RULE, -1, "suggestion")]
#[case::legacy_up("core:legacy-normal", LEGACY_RULE, 1, "warning")]
fn rules_shows_the_shifted_style_level(
    #[case] style: &str,
    #[case] rule: &str,
    #[case] shift: i64,
    #[case] expected: &str,
) {
    let dir = shifted(style, shift);
    assert_eq!(
        rules_level(dir.path(), rule),
        expected,
        "rules --format json"
    );
}

#[rstest]
#[case::up("google", RULE, 1, "error")]
#[case::down("google", RULE, -1, "suggestion")]
#[case::legacy_up("core:legacy-normal", LEGACY_RULE, 1, "warning")]
fn explain_shows_the_shifted_style_level(
    #[case] style: &str,
    #[case] rule: &str,
    #[case] shift: i64,
    #[case] expected: &str,
) {
    let dir = shifted(style, shift);
    assert_eq!(
        explain_level(dir.path(), rule),
        expected,
        "explain --format json"
    );
}

/// The exit code and the `error[<code>]` code of a run, if it printed one.
fn outcome(dir: &Path, args: &[&str]) -> (Option<i32>, Option<String>) {
    let out = slopvac(dir).args(args).output().expect("run");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let code = stderr
        .lines()
        .find_map(|l| l.strip_prefix("error["))
        .and_then(|rest| rest.split_once(']'))
        .map(|(code, _)| code.to_owned());
    // A clean lint run exits 0 or 1; only a refusal counts as a different outcome.
    let exit = out.status.code().map(|c| if c == 1 { 0 } else { c });
    (exit, code)
}

/// The arguments of a command that reads the `styles` list, run in the project.
fn command(name: &str) -> Vec<&'static str> {
    match name {
        "lint" => vec!["lint", "--format", "json", "doc.md"],
        "rules" => vec!["rules", "--format", "json"],
        "explain" => vec!["explain", RULE, "--format", "json"],
        other => panic!("no command {other}"),
    }
}

const ACCEPTED: (Option<i32>, Option<&str>) = (Some(0), None);
const UNKNOWN: (Option<i32>, Option<&str>) = (Some(2), Some("unknown-style"));

// A style name is qualified by its plugin id (plugins.md, section 1), and the 2.x levels
// ship as `core:legacy-<profile>` (hooks.md).
#[rstest]
#[case::bare_google("google", ACCEPTED)]
#[case::qualified_google("core:google", ACCEPTED)]
#[case::qualified_ste("core:ste", ACCEPTED)]
#[case::legacy_normal("core:legacy-normal", ACCEPTED)]
#[case::unknown("no-such-style", UNKNOWN)]
fn every_command_accepts_and_refuses_the_same_style_names(
    #[case] name: &str,
    #[case] expected: (Option<i32>, Option<&str>),
    #[values("lint", "rules", "explain")] cmd: &str,
) {
    let dir = project(&format!("schema_version = 3\nstyles = [\"{name}\"]\n"));
    let (exit, code) = outcome(dir.path(), &command(cmd));
    assert_eq!(
        (exit, code.as_deref()),
        expected,
        "{cmd} with styles = [{name:?}]"
    );
}

/// The `unknown-style` refusal of every command names the `core:legacy-<profile>` styles among
/// the styles that ship (docs/hooks.md lists `core:legacy-strict`).
#[rstest]
fn every_refusal_lists_the_legacy_styles(#[values("lint", "rules", "explain")] cmd: &str) {
    let dir = project("schema_version = 3\nstyles = [\"no-such-style\"]\n");
    let out = slopvac(dir.path())
        .args(command(cmd))
        .output()
        .expect("run");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let shipped = stderr
        .split_once("the styles that ship are: ")
        .and_then(|(_, rest)| rest.lines().next())
        .unwrap_or_else(|| panic!("{cmd}: no list of shipped styles: {stderr}"))
        .trim_end()
        .trim_end_matches('.');
    let names: Vec<&str> = shipped.split(", ").collect();
    for legacy in [
        "core:legacy-strict",
        "core:legacy-normal",
        "core:legacy-relaxed",
    ] {
        assert!(
            names.contains(&legacy),
            "{cmd} lists {names:?}, without {legacy}"
        );
    }
}

/// A rule that `core:legacy-normal` reaches only through its category: `prose-craft` is a
/// `warning` category there, and the rule has no entry of its own.
const CATEGORY_RULE: &str = "core:prose-craft.redundancy";

/// A project that lists `core:legacy-normal` under `shift`, with `extra` after the profile.
fn legacy_with(shift: i64, extra: &str) -> tempfile::TempDir {
    project(&format!(
        "schema_version = 3\nstyles = [\"core:legacy-normal\"]\n\n[profile]\nname = \"normal\"\nseverity_shift = {shift}\n{extra}"
    ))
}

const WARNING_FLOOR: &str = "\n[categories.prose-craft]\nminimum_severity = \"warning\"\n";
const SUGGESTION_ENTRY: &str = "\n[categories.prose-craft]\nseverity = \"suggestion\"\n";
const RULE_ENTRY: &str = "\n[rules]\n\"core:prose-craft.redundancy\" = \"suggestion\"\n";

// config.md 1.2: the shift moves the inherited category level, the category floor holds
// after the shift, and a level that a `categories` entry sets is final.
#[rstest]
#[case::up_over_the_floor(1, WARNING_FLOOR, "error")]
#[case::down_to_the_floor(-1, WARNING_FLOOR, "warning")]
#[case::a_category_entry_is_final(1, SUGGESTION_ENTRY, "suggestion")]
fn every_command_shows_the_shifted_category_level_under_its_floor(
    #[case] shift: i64,
    #[case] extra: &str,
    #[case] expected: &str,
    #[values("lint", "rules", "explain")] cmd: &str,
) {
    let dir = legacy_with(shift, extra);
    let level = match cmd {
        "lint" => {
            let levels = lint_levels(dir.path(), CATEGORY_RULE);
            assert_eq!(levels.len(), 1, "lint finds the rule once: {levels:?}");
            levels[0].clone()
        }
        "rules" => rules_level(dir.path(), CATEGORY_RULE),
        _ => explain_level(dir.path(), CATEGORY_RULE),
    };
    assert_eq!(level, expected, "{cmd}");
}

/// The `severity_from` of `CATEGORY_RULE` that `cmd` prints in JSON.
fn severity_from(dir: &Path, cmd: &str) -> Option<String> {
    let entry = if cmd == "rules" {
        let args = ["rules", "--category", "prose-craft", "--format", "json"];
        let v = json_stdout(dir, &args);
        v["rules"]
            .as_array()
            .expect("rules")
            .iter()
            .find(|r| r["id"] == CATEGORY_RULE)
            .cloned()
            .unwrap_or_else(|| panic!("rules lacks {CATEGORY_RULE}: {v}"))
    } else {
        json_stdout(dir, &["explain", CATEGORY_RULE, "--format", "json"])
    };
    entry["severity_from"].as_str().map(str::to_owned)
}

/// The `:<line>:<column>` that names the line of `slopvac.toml` that starts with `key`.
fn place_of(extra: &str, key: &str) -> String {
    let config = format!(
        "schema_version = 3\nstyles = [\"core:legacy-normal\"]\n\n[profile]\nname = \"normal\"\nseverity_shift = 0\n{extra}"
    );
    let line = config
        .lines()
        .position(|l| l.starts_with(key))
        .unwrap_or_else(|| panic!("no line starts with {key}"));
    format!(":{}:1", line + 1)
}

// The shift is named as the source only when it decided the level.
#[rstest]
fn the_shift_is_named_when_it_decides_the_level(#[values("rules", "explain")] cmd: &str) {
    let dir = legacy_with(1, "");
    let from = severity_from(dir.path(), cmd).expect("a severity_from");
    assert!(
        from.starts_with("profile severity_shift from "),
        "{cmd}: {from}"
    );
}

const ERROR_FLOOR: &str = "\n[categories.prose-craft]\nminimum_severity = \"error\"\n";

// The floor is named when it decides the level: it undoes the shift, or it gives the level
// that the shift would have given.
#[rstest]
#[case::it_undoes_the_shift(-1, WARNING_FLOOR)]
#[case::the_shift_lands_on_it(1, ERROR_FLOOR)]
fn the_floor_is_named_when_it_decides_the_level(
    #[case] shift: i64,
    #[case] floor: &str,
    #[values("rules", "explain")] cmd: &str,
) {
    let dir = legacy_with(shift, floor);
    let from = severity_from(dir.path(), cmd).expect("a severity_from");
    assert!(!from.contains("severity_shift"), "{cmd}: {from}");
    assert!(
        from.ends_with(&place_of(floor, "minimum_severity")),
        "{cmd}: {from}"
    );
}

#[rstest]
fn a_rules_entry_is_named_as_the_source(#[values("rules", "explain")] cmd: &str) {
    let dir = legacy_with(1, RULE_ENTRY);
    let from = severity_from(dir.path(), cmd).expect("a severity_from");
    assert!(!from.contains("severity_shift"), "{cmd}: {from}");
    assert!(
        from.ends_with(&place_of(RULE_ENTRY, "\"core:prose-craft.redundancy\"")),
        "{cmd}: {from}"
    );
}

/// Where the level that a table row starts from comes from.
#[derive(Debug, Clone, Copy)]
enum Source {
    /// A `[rules]` entry of a shipped style.
    StyleRule,
    /// A `[categories]` entry of a shipped style; the rule has no entry of its own.
    StyleCategory,
    /// The rule definition: no layer names the rule or its category level.
    Definition,
    /// A `[rules]` entry in the project config.
    ConfigRule,
    /// A `[categories]` entry in the project config.
    ConfigCategory,
}

/// The layer that `severity_from` credits.
#[derive(Debug, Clone, Copy)]
enum Credit {
    /// The profile's `severity_shift`.
    Shift,
    /// The category's `minimum_severity`.
    Floor,
    /// The style entry the level came from.
    Inherited,
    /// The project config entry.
    Entry,
    /// No layer: `severity_from` is absent.
    Nothing,
}

/// The style and the rule of a row. Each rule's level under that style is the row's
/// inherited level, read from the style file (docs/contract/compat/profiles).
fn subject(source: Source, level: &str) -> (Option<&'static str>, &'static str) {
    match (source, level) {
        (Source::StyleRule, "off") => (Some("legacy-normal"), "core:prose-craft.command-prompt"),
        (Source::StyleRule, "suggestion") => (
            Some("legacy-normal"),
            "core:ai-tells-structure.contrastive-appositive",
        ),
        (Source::StyleRule, "warning") => {
            (Some("legacy-normal"), "core:orwell.compound-preposition")
        }
        (Source::StyleRule, "error") => (
            Some("legacy-normal"),
            "core:ai-tells-structure.heading-echo",
        ),
        (Source::StyleCategory, "off") => {
            (Some("legacy-relaxed"), "core:prose-craft.acronym-periods")
        }
        (Source::StyleCategory, "suggestion") => {
            (Some("legacy-normal"), "core:ste-punctuation.semicolon-used")
        }
        // A project config entry starts from the same rule, under the same style.
        (Source::StyleCategory, "warning") | (Source::ConfigRule | Source::ConfigCategory, _) => {
            (Some("legacy-normal"), "core:prose-craft.acronym-periods")
        }
        (Source::StyleCategory, "error") => (Some("legacy-normal"), "core:orwell.not-un"),
        // No core rule outside the STE categories, which ship off, is defined at `suggestion`,
        // so the row uses a fixture plugin rule ([`install_suggestion_plugin`]).
        (Source::Definition, "suggestion") => (None, SUGGESTION_RULE),
        (Source::Definition, "warning") => (None, "core:prose-craft.acronym-periods"),
        (Source::Definition, "error") => (None, "core:prose-craft.conflict-markers"),
        other => panic!("no subject for {other:?}"),
    }
}

/// The project config of a row, and the line of its config entry and of its floor.
fn row_config(
    source: Source,
    level: &str,
    shift: i64,
    floor: Option<&str>,
) -> (String, &'static str, Option<usize>, Option<usize>) {
    let (style, rule) = subject(source, level);
    let category = category_of(rule);
    let mut lines = vec!["schema_version = 3".to_owned()];
    if let Some(style) = style {
        lines.push(format!("styles = [\"core:{style}\"]"));
    }
    lines.extend(["[profile]".to_owned(), format!("severity_shift = {shift}")]);
    let mut entry = None;
    if matches!(source, Source::ConfigRule) {
        lines.push("[rules]".to_owned());
        lines.push(format!("\"{rule}\" = \"{level}\""));
        entry = Some(lines.len());
    }
    let mut at_floor = None;
    if matches!(source, Source::ConfigCategory) || floor.is_some() {
        lines.push(format!("[categories.{category}]"));
        if matches!(source, Source::ConfigCategory) {
            lines.push(format!("severity = \"{level}\""));
            entry = Some(lines.len());
        }
        if let Some(floor) = floor {
            lines.push(format!("minimum_severity = \"{floor}\""));
            at_floor = Some(lines.len());
        }
    }
    (lines.join("\n") + "\n", rule, entry, at_floor)
}

/// The level and the `severity_from` of `rule` in the JSON of `rules` or `explain`.
fn level_and_source(dir: &Path, cmd: &str, rule: &str) -> (String, Option<String>) {
    let entry = if cmd == "rules" {
        let args = ["rules", "--category", category_of(rule), "--format", "json"];
        let v = json_stdout(dir, &args);
        v["rules"]
            .as_array()
            .expect("rules")
            .iter()
            .find(|r| r["id"] == rule)
            .cloned()
            .unwrap_or_else(|| panic!("rules lacks {rule}: {v}"))
    } else {
        json_stdout(dir, &["explain", rule, "--format", "json"])
    };
    let level = entry["effective_severity"]
        .as_str()
        .expect("effective_severity")
        .to_owned();
    (level, entry["severity_from"].as_str().map(str::to_owned))
}

// Each row: the source and level that a rule starts from, the profile's `severity_shift`, the
// category's `minimum_severity`, then the level and the credited layer that `rules` and
// `explain` show. The expected values come from docs/contract/config.md, section 1.2 (the
// shift moves only inherited levels, an entry in the project config is final, `off` stays
// `off`, and the result clamps at `suggestion` and `error`), docs/contract/profiles.md,
// section 3, item 4 (a floor applies only to a winning category level, `off` sets no floor,
// and a floor never raises `off`), and the attribution rule: the shift is credited when the
// final level differs without it, else the floor when it raised the inherited or the shifted
// level, else the entry that the level came from.
#[rstest]
#[case::stylerule_off_down_floor_none(Source::StyleRule, "off", -1, None, "off", Credit::Inherited)]
#[case::stylerule_off_down_floor_off(Source::StyleRule, "off", -1, Some("off"), "off", Credit::Inherited)]
#[case::stylerule_off_down_floor_suggestion(Source::StyleRule, "off", -1, Some("suggestion"), "off", Credit::Inherited)]
#[case::stylerule_off_down_floor_warning(Source::StyleRule, "off", -1, Some("warning"), "off", Credit::Inherited)]
#[case::stylerule_off_down_floor_error(Source::StyleRule, "off", -1, Some("error"), "off", Credit::Inherited)]
#[case::stylerule_off_level_floor_none(Source::StyleRule, "off", 0, None, "off", Credit::Inherited)]
#[case::stylerule_off_level_floor_off(
    Source::StyleRule,
    "off",
    0,
    Some("off"),
    "off",
    Credit::Inherited
)]
#[case::stylerule_off_level_floor_suggestion(
    Source::StyleRule,
    "off",
    0,
    Some("suggestion"),
    "off",
    Credit::Inherited
)]
#[case::stylerule_off_level_floor_warning(
    Source::StyleRule,
    "off",
    0,
    Some("warning"),
    "off",
    Credit::Inherited
)]
#[case::stylerule_off_level_floor_error(
    Source::StyleRule,
    "off",
    0,
    Some("error"),
    "off",
    Credit::Inherited
)]
#[case::stylerule_off_up_floor_none(Source::StyleRule, "off", 1, None, "off", Credit::Inherited)]
#[case::stylerule_off_up_floor_off(
    Source::StyleRule,
    "off",
    1,
    Some("off"),
    "off",
    Credit::Inherited
)]
#[case::stylerule_off_up_floor_suggestion(
    Source::StyleRule,
    "off",
    1,
    Some("suggestion"),
    "off",
    Credit::Inherited
)]
#[case::stylerule_off_up_floor_warning(
    Source::StyleRule,
    "off",
    1,
    Some("warning"),
    "off",
    Credit::Inherited
)]
#[case::stylerule_suggestion_down_floor_none(Source::StyleRule, "suggestion", -1, None, "suggestion", Credit::Inherited)]
#[case::stylerule_suggestion_down_floor_off(Source::StyleRule, "suggestion", -1, Some("off"), "suggestion", Credit::Inherited)]
#[case::stylerule_suggestion_down_floor_suggestion(Source::StyleRule, "suggestion", -1, Some("suggestion"), "suggestion", Credit::Inherited)]
#[case::stylerule_suggestion_down_floor_warning(Source::StyleRule, "suggestion", -1, Some("warning"), "suggestion", Credit::Inherited)]
#[case::stylerule_suggestion_down_floor_error(Source::StyleRule, "suggestion", -1, Some("error"), "suggestion", Credit::Inherited)]
#[case::stylerule_suggestion_level_floor_none(
    Source::StyleRule,
    "suggestion",
    0,
    None,
    "suggestion",
    Credit::Inherited
)]
#[case::stylerule_suggestion_level_floor_off(
    Source::StyleRule,
    "suggestion",
    0,
    Some("off"),
    "suggestion",
    Credit::Inherited
)]
#[case::stylerule_suggestion_level_floor_suggestion(
    Source::StyleRule,
    "suggestion",
    0,
    Some("suggestion"),
    "suggestion",
    Credit::Inherited
)]
#[case::stylerule_suggestion_level_floor_warning(
    Source::StyleRule,
    "suggestion",
    0,
    Some("warning"),
    "suggestion",
    Credit::Inherited
)]
#[case::stylerule_suggestion_level_floor_error(
    Source::StyleRule,
    "suggestion",
    0,
    Some("error"),
    "suggestion",
    Credit::Inherited
)]
#[case::stylerule_suggestion_up_floor_none(
    Source::StyleRule,
    "suggestion",
    1,
    None,
    "warning",
    Credit::Shift
)]
#[case::stylerule_suggestion_up_floor_off(
    Source::StyleRule,
    "suggestion",
    1,
    Some("off"),
    "warning",
    Credit::Shift
)]
#[case::stylerule_suggestion_up_floor_suggestion(
    Source::StyleRule,
    "suggestion",
    1,
    Some("suggestion"),
    "warning",
    Credit::Shift
)]
#[case::stylerule_suggestion_up_floor_warning(
    Source::StyleRule,
    "suggestion",
    1,
    Some("warning"),
    "warning",
    Credit::Shift
)]
#[case::stylerule_suggestion_up_floor_error(
    Source::StyleRule,
    "suggestion",
    1,
    Some("error"),
    "warning",
    Credit::Shift
)]
#[case::stylerule_warning_down_floor_none(Source::StyleRule, "warning", -1, None, "suggestion", Credit::Shift)]
#[case::stylerule_warning_down_floor_off(Source::StyleRule, "warning", -1, Some("off"), "suggestion", Credit::Shift)]
#[case::stylerule_warning_down_floor_suggestion(Source::StyleRule, "warning", -1, Some("suggestion"), "suggestion", Credit::Shift)]
#[case::stylerule_warning_down_floor_warning(Source::StyleRule, "warning", -1, Some("warning"), "suggestion", Credit::Shift)]
#[case::stylerule_warning_level_floor_none(
    Source::StyleRule,
    "warning",
    0,
    None,
    "warning",
    Credit::Inherited
)]
#[case::stylerule_warning_level_floor_off(
    Source::StyleRule,
    "warning",
    0,
    Some("off"),
    "warning",
    Credit::Inherited
)]
#[case::stylerule_warning_level_floor_suggestion(
    Source::StyleRule,
    "warning",
    0,
    Some("suggestion"),
    "warning",
    Credit::Inherited
)]
#[case::stylerule_warning_level_floor_warning(
    Source::StyleRule,
    "warning",
    0,
    Some("warning"),
    "warning",
    Credit::Inherited
)]
#[case::stylerule_warning_level_floor_error(
    Source::StyleRule,
    "warning",
    0,
    Some("error"),
    "warning",
    Credit::Inherited
)]
#[case::stylerule_warning_up_floor_off(
    Source::StyleRule,
    "warning",
    1,
    Some("off"),
    "error",
    Credit::Shift
)]
#[case::stylerule_warning_up_floor_suggestion(
    Source::StyleRule,
    "warning",
    1,
    Some("suggestion"),
    "error",
    Credit::Shift
)]
#[case::stylerule_warning_up_floor_warning(
    Source::StyleRule,
    "warning",
    1,
    Some("warning"),
    "error",
    Credit::Shift
)]
#[case::stylerule_warning_up_floor_error(
    Source::StyleRule,
    "warning",
    1,
    Some("error"),
    "error",
    Credit::Shift
)]
#[case::stylerule_error_down_floor_none(Source::StyleRule, "error", -1, None, "warning", Credit::Shift)]
#[case::stylerule_error_down_floor_off(Source::StyleRule, "error", -1, Some("off"), "warning", Credit::Shift)]
#[case::stylerule_error_down_floor_suggestion(Source::StyleRule, "error", -1, Some("suggestion"), "warning", Credit::Shift)]
#[case::stylerule_error_down_floor_warning(Source::StyleRule, "error", -1, Some("warning"), "warning", Credit::Shift)]
#[case::stylerule_error_down_floor_error(Source::StyleRule, "error", -1, Some("error"), "warning", Credit::Shift)]
#[case::stylerule_error_level_floor_none(
    Source::StyleRule,
    "error",
    0,
    None,
    "error",
    Credit::Inherited
)]
#[case::stylerule_error_level_floor_off(
    Source::StyleRule,
    "error",
    0,
    Some("off"),
    "error",
    Credit::Inherited
)]
#[case::stylerule_error_level_floor_suggestion(
    Source::StyleRule,
    "error",
    0,
    Some("suggestion"),
    "error",
    Credit::Inherited
)]
#[case::stylerule_error_level_floor_warning(
    Source::StyleRule,
    "error",
    0,
    Some("warning"),
    "error",
    Credit::Inherited
)]
#[case::stylerule_error_level_floor_error(
    Source::StyleRule,
    "error",
    0,
    Some("error"),
    "error",
    Credit::Inherited
)]
#[case::stylerule_error_up_floor_none(
    Source::StyleRule,
    "error",
    1,
    None,
    "error",
    Credit::Inherited
)]
#[case::stylerule_error_up_floor_off(
    Source::StyleRule,
    "error",
    1,
    Some("off"),
    "error",
    Credit::Inherited
)]
#[case::stylerule_error_up_floor_suggestion(
    Source::StyleRule,
    "error",
    1,
    Some("suggestion"),
    "error",
    Credit::Inherited
)]
#[case::stylerule_error_up_floor_warning(
    Source::StyleRule,
    "error",
    1,
    Some("warning"),
    "error",
    Credit::Inherited
)]
#[case::stylerule_error_up_floor_error(
    Source::StyleRule,
    "error",
    1,
    Some("error"),
    "error",
    Credit::Inherited
)]
#[case::stylecategory_off_down_floor_none(Source::StyleCategory, "off", -1, None, "off", Credit::Inherited)]
#[case::stylecategory_off_down_floor_off(Source::StyleCategory, "off", -1, Some("off"), "off", Credit::Inherited)]
#[case::stylecategory_off_down_floor_suggestion(Source::StyleCategory, "off", -1, Some("suggestion"), "off", Credit::Inherited)]
#[case::stylecategory_off_down_floor_warning(Source::StyleCategory, "off", -1, Some("warning"), "off", Credit::Inherited)]
#[case::stylecategory_off_down_floor_error(Source::StyleCategory, "off", -1, Some("error"), "off", Credit::Inherited)]
#[case::stylecategory_off_level_floor_none(
    Source::StyleCategory,
    "off",
    0,
    None,
    "off",
    Credit::Inherited
)]
#[case::stylecategory_off_level_floor_off(
    Source::StyleCategory,
    "off",
    0,
    Some("off"),
    "off",
    Credit::Inherited
)]
#[case::stylecategory_off_level_floor_suggestion(
    Source::StyleCategory,
    "off",
    0,
    Some("suggestion"),
    "off",
    Credit::Inherited
)]
#[case::stylecategory_off_level_floor_warning(
    Source::StyleCategory,
    "off",
    0,
    Some("warning"),
    "off",
    Credit::Inherited
)]
#[case::stylecategory_off_level_floor_error(
    Source::StyleCategory,
    "off",
    0,
    Some("error"),
    "off",
    Credit::Inherited
)]
#[case::stylecategory_off_up_floor_none(
    Source::StyleCategory,
    "off",
    1,
    None,
    "off",
    Credit::Inherited
)]
#[case::stylecategory_off_up_floor_off(
    Source::StyleCategory,
    "off",
    1,
    Some("off"),
    "off",
    Credit::Inherited
)]
#[case::stylecategory_off_up_floor_suggestion(
    Source::StyleCategory,
    "off",
    1,
    Some("suggestion"),
    "off",
    Credit::Inherited
)]
#[case::stylecategory_off_up_floor_warning(
    Source::StyleCategory,
    "off",
    1,
    Some("warning"),
    "off",
    Credit::Inherited
)]
#[case::stylecategory_suggestion_down_floor_off(Source::StyleCategory, "suggestion", -1, Some("off"), "suggestion", Credit::Inherited)]
#[case::stylecategory_suggestion_down_floor_suggestion(Source::StyleCategory, "suggestion", -1, Some("suggestion"), "suggestion", Credit::Inherited)]
#[case::stylecategory_suggestion_down_floor_warning(Source::StyleCategory, "suggestion", -1, Some("warning"), "warning", Credit::Floor)]
#[case::stylecategory_suggestion_down_floor_error(Source::StyleCategory, "suggestion", -1, Some("error"), "error", Credit::Floor)]
#[case::stylecategory_suggestion_level_floor_none(
    Source::StyleCategory,
    "suggestion",
    0,
    None,
    "suggestion",
    Credit::Inherited
)]
#[case::stylecategory_suggestion_level_floor_off(
    Source::StyleCategory,
    "suggestion",
    0,
    Some("off"),
    "suggestion",
    Credit::Inherited
)]
#[case::stylecategory_suggestion_level_floor_suggestion(
    Source::StyleCategory,
    "suggestion",
    0,
    Some("suggestion"),
    "suggestion",
    Credit::Inherited
)]
#[case::stylecategory_suggestion_level_floor_warning(
    Source::StyleCategory,
    "suggestion",
    0,
    Some("warning"),
    "warning",
    Credit::Floor
)]
#[case::stylecategory_suggestion_level_floor_error(
    Source::StyleCategory,
    "suggestion",
    0,
    Some("error"),
    "error",
    Credit::Floor
)]
#[case::stylecategory_suggestion_up_floor_none(
    Source::StyleCategory,
    "suggestion",
    1,
    None,
    "warning",
    Credit::Shift
)]
#[case::stylecategory_suggestion_up_floor_off(
    Source::StyleCategory,
    "suggestion",
    1,
    Some("off"),
    "warning",
    Credit::Shift
)]
#[case::stylecategory_suggestion_up_floor_suggestion(
    Source::StyleCategory,
    "suggestion",
    1,
    Some("suggestion"),
    "warning",
    Credit::Shift
)]
#[case::stylecategory_suggestion_up_floor_warning(
    Source::StyleCategory,
    "suggestion",
    1,
    Some("warning"),
    "warning",
    Credit::Floor
)]
#[case::stylecategory_suggestion_up_floor_error(
    Source::StyleCategory,
    "suggestion",
    1,
    Some("error"),
    "error",
    Credit::Floor
)]
#[case::stylecategory_warning_down_floor_none(Source::StyleCategory, "warning", -1, None, "suggestion", Credit::Shift)]
#[case::stylecategory_warning_down_floor_off(Source::StyleCategory, "warning", -1, Some("off"), "suggestion", Credit::Shift)]
#[case::stylecategory_warning_down_floor_suggestion(Source::StyleCategory, "warning", -1, Some("suggestion"), "suggestion", Credit::Shift)]
#[case::stylecategory_warning_down_floor_error(Source::StyleCategory, "warning", -1, Some("error"), "error", Credit::Floor)]
#[case::stylecategory_warning_level_floor_none(
    Source::StyleCategory,
    "warning",
    0,
    None,
    "warning",
    Credit::Inherited
)]
#[case::stylecategory_warning_level_floor_off(
    Source::StyleCategory,
    "warning",
    0,
    Some("off"),
    "warning",
    Credit::Inherited
)]
#[case::stylecategory_warning_level_floor_suggestion(
    Source::StyleCategory,
    "warning",
    0,
    Some("suggestion"),
    "warning",
    Credit::Inherited
)]
#[case::stylecategory_warning_level_floor_warning(
    Source::StyleCategory,
    "warning",
    0,
    Some("warning"),
    "warning",
    Credit::Inherited
)]
#[case::stylecategory_warning_level_floor_error(
    Source::StyleCategory,
    "warning",
    0,
    Some("error"),
    "error",
    Credit::Floor
)]
#[case::stylecategory_warning_up_floor_none(
    Source::StyleCategory,
    "warning",
    1,
    None,
    "error",
    Credit::Shift
)]
#[case::stylecategory_warning_up_floor_off(
    Source::StyleCategory,
    "warning",
    1,
    Some("off"),
    "error",
    Credit::Shift
)]
#[case::stylecategory_warning_up_floor_suggestion(
    Source::StyleCategory,
    "warning",
    1,
    Some("suggestion"),
    "error",
    Credit::Shift
)]
#[case::stylecategory_error_down_floor_none(Source::StyleCategory, "error", -1, None, "warning", Credit::Shift)]
#[case::stylecategory_error_down_floor_suggestion(Source::StyleCategory, "error", -1, Some("suggestion"), "warning", Credit::Shift)]
#[case::stylecategory_error_down_floor_warning(Source::StyleCategory, "error", -1, Some("warning"), "warning", Credit::Shift)]
#[case::stylecategory_error_down_floor_error(Source::StyleCategory, "error", -1, Some("error"), "error", Credit::Floor)]
#[case::stylecategory_error_level_floor_none(
    Source::StyleCategory,
    "error",
    0,
    None,
    "error",
    Credit::Inherited
)]
#[case::stylecategory_error_level_floor_off(
    Source::StyleCategory,
    "error",
    0,
    Some("off"),
    "error",
    Credit::Inherited
)]
#[case::stylecategory_error_level_floor_suggestion(
    Source::StyleCategory,
    "error",
    0,
    Some("suggestion"),
    "error",
    Credit::Inherited
)]
#[case::stylecategory_error_level_floor_warning(
    Source::StyleCategory,
    "error",
    0,
    Some("warning"),
    "error",
    Credit::Inherited
)]
#[case::stylecategory_error_level_floor_error(
    Source::StyleCategory,
    "error",
    0,
    Some("error"),
    "error",
    Credit::Inherited
)]
#[case::stylecategory_error_up_floor_off(
    Source::StyleCategory,
    "error",
    1,
    Some("off"),
    "error",
    Credit::Inherited
)]
#[case::stylecategory_error_up_floor_suggestion(
    Source::StyleCategory,
    "error",
    1,
    Some("suggestion"),
    "error",
    Credit::Inherited
)]
#[case::stylecategory_error_up_floor_warning(
    Source::StyleCategory,
    "error",
    1,
    Some("warning"),
    "error",
    Credit::Inherited
)]
#[case::stylecategory_error_up_floor_error(
    Source::StyleCategory,
    "error",
    1,
    Some("error"),
    "error",
    Credit::Inherited
)]
#[case::definition_suggestion_down_floor_none(Source::Definition, "suggestion", -1, None, "suggestion", Credit::Nothing)]
#[case::definition_suggestion_down_floor_off(Source::Definition, "suggestion", -1, Some("off"), "suggestion", Credit::Nothing)]
#[case::definition_suggestion_down_floor_suggestion(Source::Definition, "suggestion", -1, Some("suggestion"), "suggestion", Credit::Nothing)]
#[case::definition_suggestion_down_floor_warning(Source::Definition, "suggestion", -1, Some("warning"), "suggestion", Credit::Nothing)]
#[case::definition_suggestion_level_floor_none(
    Source::Definition,
    "suggestion",
    0,
    None,
    "suggestion",
    Credit::Nothing
)]
#[case::definition_suggestion_level_floor_off(
    Source::Definition,
    "suggestion",
    0,
    Some("off"),
    "suggestion",
    Credit::Nothing
)]
#[case::definition_suggestion_level_floor_suggestion(
    Source::Definition,
    "suggestion",
    0,
    Some("suggestion"),
    "suggestion",
    Credit::Nothing
)]
#[case::definition_suggestion_level_floor_warning(
    Source::Definition,
    "suggestion",
    0,
    Some("warning"),
    "suggestion",
    Credit::Nothing
)]
#[case::definition_suggestion_level_floor_error(
    Source::Definition,
    "suggestion",
    0,
    Some("error"),
    "suggestion",
    Credit::Nothing
)]
#[case::definition_suggestion_up_floor_none(
    Source::Definition,
    "suggestion",
    1,
    None,
    "warning",
    Credit::Shift
)]
#[case::definition_suggestion_up_floor_off(
    Source::Definition,
    "suggestion",
    1,
    Some("off"),
    "warning",
    Credit::Shift
)]
#[case::definition_suggestion_up_floor_suggestion(
    Source::Definition,
    "suggestion",
    1,
    Some("suggestion"),
    "warning",
    Credit::Shift
)]
#[case::definition_suggestion_up_floor_warning(
    Source::Definition,
    "suggestion",
    1,
    Some("warning"),
    "warning",
    Credit::Shift
)]
#[case::definition_warning_down_floor_none(Source::Definition, "warning", -1, None, "suggestion", Credit::Shift)]
#[case::definition_warning_down_floor_off(Source::Definition, "warning", -1, Some("off"), "suggestion", Credit::Shift)]
#[case::definition_warning_down_floor_suggestion(Source::Definition, "warning", -1, Some("suggestion"), "suggestion", Credit::Shift)]
#[case::definition_warning_down_floor_warning(Source::Definition, "warning", -1, Some("warning"), "suggestion", Credit::Shift)]
#[case::definition_warning_level_floor_none(
    Source::Definition,
    "warning",
    0,
    None,
    "warning",
    Credit::Nothing
)]
#[case::definition_warning_level_floor_off(
    Source::Definition,
    "warning",
    0,
    Some("off"),
    "warning",
    Credit::Nothing
)]
#[case::definition_warning_level_floor_suggestion(
    Source::Definition,
    "warning",
    0,
    Some("suggestion"),
    "warning",
    Credit::Nothing
)]
#[case::definition_warning_level_floor_warning(
    Source::Definition,
    "warning",
    0,
    Some("warning"),
    "warning",
    Credit::Nothing
)]
#[case::definition_warning_level_floor_error(
    Source::Definition,
    "warning",
    0,
    Some("error"),
    "warning",
    Credit::Nothing
)]
#[case::definition_warning_up_floor_none(
    Source::Definition,
    "warning",
    1,
    None,
    "error",
    Credit::Shift
)]
#[case::definition_warning_up_floor_off(
    Source::Definition,
    "warning",
    1,
    Some("off"),
    "error",
    Credit::Shift
)]
#[case::definition_warning_up_floor_suggestion(
    Source::Definition,
    "warning",
    1,
    Some("suggestion"),
    "error",
    Credit::Shift
)]
#[case::definition_warning_up_floor_warning(
    Source::Definition,
    "warning",
    1,
    Some("warning"),
    "error",
    Credit::Shift
)]
#[case::definition_warning_up_floor_error(
    Source::Definition,
    "warning",
    1,
    Some("error"),
    "error",
    Credit::Shift
)]
#[case::definition_error_down_floor_none(Source::Definition, "error", -1, None, "warning", Credit::Shift)]
#[case::definition_error_down_floor_off(Source::Definition, "error", -1, Some("off"), "warning", Credit::Shift)]
#[case::definition_error_down_floor_suggestion(Source::Definition, "error", -1, Some("suggestion"), "warning", Credit::Shift)]
#[case::definition_error_down_floor_warning(Source::Definition, "error", -1, Some("warning"), "warning", Credit::Shift)]
#[case::definition_error_down_floor_error(Source::Definition, "error", -1, Some("error"), "warning", Credit::Shift)]
#[case::definition_error_level_floor_none(
    Source::Definition,
    "error",
    0,
    None,
    "error",
    Credit::Nothing
)]
#[case::definition_error_level_floor_off(
    Source::Definition,
    "error",
    0,
    Some("off"),
    "error",
    Credit::Nothing
)]
#[case::definition_error_level_floor_suggestion(
    Source::Definition,
    "error",
    0,
    Some("suggestion"),
    "error",
    Credit::Nothing
)]
#[case::definition_error_level_floor_warning(
    Source::Definition,
    "error",
    0,
    Some("warning"),
    "error",
    Credit::Nothing
)]
#[case::definition_error_level_floor_error(
    Source::Definition,
    "error",
    0,
    Some("error"),
    "error",
    Credit::Nothing
)]
#[case::definition_error_up_floor_off(
    Source::Definition,
    "error",
    1,
    Some("off"),
    "error",
    Credit::Nothing
)]
#[case::definition_error_up_floor_suggestion(
    Source::Definition,
    "error",
    1,
    Some("suggestion"),
    "error",
    Credit::Nothing
)]
#[case::definition_error_up_floor_warning(
    Source::Definition,
    "error",
    1,
    Some("warning"),
    "error",
    Credit::Nothing
)]
#[case::definition_error_up_floor_error(
    Source::Definition,
    "error",
    1,
    Some("error"),
    "error",
    Credit::Nothing
)]
fn nightly_every_level_and_its_source_follow_the_shift_the_floor_and_the_entry(
    #[case] source: Source,
    #[case] level: &str,
    #[case] shift: i64,
    #[case] floor: Option<&str>,
    #[case] expected: &str,
    #[case] credit: Credit,
    #[values("rules", "explain")] cmd: &str,
) {
    let (config, rule, entry, at_floor) = row_config(source, level, shift, floor);
    let dir = project(&config);
    if rule == SUGGESTION_RULE {
        install_suggestion_plugin(dir.path());
    }
    let (shown, from) = level_and_source(dir.path(), cmd, rule);
    assert_eq!(shown, expected, "{cmd} level of {rule} under:\n{config}");
    let at = |line: Option<usize>| format!(":{}:1", line.expect("the row has that line"));
    let style = subject(source, level).0;
    let credited = match (credit, from.as_deref()) {
        (Credit::Nothing, None) => true,
        (Credit::Shift, Some(f)) => f.starts_with("profile severity_shift from "),
        (Credit::Floor, Some(f)) => !f.contains("severity_shift") && f.ends_with(&at(at_floor)),
        (Credit::Entry, Some(f)) => {
            f.starts_with("project ") && !f.contains("severity_shift") && f.ends_with(&at(entry))
        }
        (Credit::Inherited, Some(f)) => f.starts_with(&format!(
            "style plugin:core/styles/{}.toml:",
            style.expect("a style row")
        )),
        _ => false,
    };
    assert!(
        credited,
        "{cmd} credits {from:?} for {rule}, expected {credit:?}, under:\n{config}"
    );
}

// The cases of `nightly_every_level_and_its_source_follow_the_shift_the_floor_and_the_entry` that run in the pull request lane.
#[rstest]
#[case::stylerule_off_up_floor_error(
    Source::StyleRule,
    "off",
    1,
    Some("error"),
    "off",
    Credit::Inherited
)]
#[case::stylerule_warning_down_floor_error(Source::StyleRule, "warning", -1, Some("error"), "suggestion", Credit::Shift)]
#[case::stylerule_warning_up_floor_none(
    Source::StyleRule,
    "warning",
    1,
    None,
    "error",
    Credit::Shift
)]
#[case::stylecategory_off_up_floor_error(
    Source::StyleCategory,
    "off",
    1,
    Some("error"),
    "off",
    Credit::Inherited
)]
#[case::stylecategory_suggestion_down_floor_none(Source::StyleCategory, "suggestion", -1, None, "suggestion", Credit::Inherited)]
#[case::stylecategory_warning_down_floor_warning(Source::StyleCategory, "warning", -1, Some("warning"), "warning", Credit::Floor)]
#[case::stylecategory_warning_up_floor_warning(
    Source::StyleCategory,
    "warning",
    1,
    Some("warning"),
    "error",
    Credit::Shift
)]
#[case::stylecategory_warning_up_floor_error(
    Source::StyleCategory,
    "warning",
    1,
    Some("error"),
    "error",
    Credit::Floor
)]
#[case::stylecategory_error_down_floor_off(Source::StyleCategory, "error", -1, Some("off"), "warning", Credit::Shift)]
#[case::stylecategory_error_up_floor_none(
    Source::StyleCategory,
    "error",
    1,
    None,
    "error",
    Credit::Inherited
)]
#[case::definition_suggestion_down_floor_error(Source::Definition, "suggestion", -1, Some("error"), "suggestion", Credit::Nothing)]
#[case::definition_suggestion_up_floor_error(
    Source::Definition,
    "suggestion",
    1,
    Some("error"),
    "warning",
    Credit::Shift
)]
#[case::definition_warning_down_floor_error(Source::Definition, "warning", -1, Some("error"), "suggestion", Credit::Shift)]
#[case::definition_error_up_floor_none(
    Source::Definition,
    "error",
    1,
    None,
    "error",
    Credit::Nothing
)]
#[case::config_rule_up_floor_error(
    Source::ConfigRule,
    "suggestion",
    1,
    Some("error"),
    "suggestion",
    Credit::Entry
)]
#[case::config_rule_off_up_floor_error(
    Source::ConfigRule,
    "off",
    1,
    Some("error"),
    "off",
    Credit::Entry
)]
#[case::config_category_up(
    Source::ConfigCategory,
    "suggestion",
    1,
    None,
    "suggestion",
    Credit::Entry
)]
#[case::config_category_down(Source::ConfigCategory, "error", -1, None, "error", Credit::Entry)]
#[case::config_category_up_floor_warning(
    Source::ConfigCategory,
    "suggestion",
    1,
    Some("warning"),
    "warning",
    Credit::Floor
)]
fn every_level_and_its_source_follow_the_shift_the_floor_and_the_entry(
    #[case] source: Source,
    #[case] level: &str,
    #[case] shift: i64,
    #[case] floor: Option<&str>,
    #[case] expected: &str,
    #[case] credit: Credit,
    #[values("rules", "explain")] cmd: &str,
) {
    nightly_every_level_and_its_source_follow_the_shift_the_floor_and_the_entry(
        source, level, shift, floor, expected, credit, cmd,
    );
}

// profiles.md, section 3, item 4, and config.md, section 1.2: a floor never raises an `off`
// category level. `core:legacy-relaxed` sets `prose-craft` to `off`, and the project config, a
// higher layer, sets its `minimum_severity` to `error`: no rule of the category reports.
#[test]
fn lint_keeps_an_off_category_off_under_a_higher_floor() {
    let dir = project(
        "schema_version = 3\nstyles = [\"core:legacy-relaxed\"]\n\n[categories.prose-craft]\nminimum_severity = \"error\"\n",
    );
    let report = json_stdout(dir.path(), &["lint", "--format", "json", "doc.md"]);
    let reported: Vec<&str> = report["documents"][0]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter_map(|f| f["rule_id"].as_str())
        .filter(|id| id.starts_with("core:prose-craft."))
        .collect();
    assert_eq!(reported, Vec::<&str>::new(), "lint");
}

/// The exit code and error code of `args` in `dir`, as `outcome` reads them but without
/// folding exit 1 into 0, and the whole stderr.
fn refusal(dir: &Path, args: &[&str]) -> (Option<i32>, Option<String>, String) {
    let out = slopvac(dir).args(args).output().expect("run");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let code = stderr
        .lines()
        .find_map(|l| l.strip_prefix("error["))
        .and_then(|rest| rest.split_once(']'))
        .map(|(code, _)| code.to_owned());
    (out.status.code(), code, stderr)
}

// config.md, section 4: an unknown category key is refused with exit 2, by every command.
#[rstest]
fn every_command_refuses_an_unknown_category_key(#[values("lint", "rules", "explain")] cmd: &str) {
    let dir = project("schema_version = 3\n\n[categories.no-such-category]\nseverity = \"off\"\n");
    let (exit, code, stderr) = refusal(dir.path(), &command(cmd));
    assert_eq!(
        (exit, code.as_deref()),
        (Some(2), Some("config-unknown-category")),
        "{cmd}: {stderr}"
    );
}

/// Data plugin `acme`, synced into `dir`'s own cache, that ships a category and a rule
/// whose ids the core also ships, so the bare names `diagram` and `ste-practices.latin-abbreviation`
/// name two entries.
fn with_clashing_plugin(config: &str) -> (tempfile::TempDir, Vec<(String, String)>) {
    let dir = project(config);
    let root = dir.path();
    let home = root.join("home");
    let env: Vec<(String, String)> = [
        ("HOME", home.clone()),
        ("SLOPVAC_CACHE_DIR", home.join("cache")),
        ("XDG_CACHE_HOME", home.join("cache")),
        ("XDG_CONFIG_HOME", home.join("config")),
        ("XDG_DATA_HOME", home.join("data")),
        ("XDG_STATE_HOME", home.join("state")),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_string_lossy().into_owned()))
    .collect();
    let plugin = root.join("plugins/acme");
    fs::create_dir_all(plugin.join("categories")).expect("plugin dir");
    fs::write(
        plugin.join("slopvac-plugin.toml"),
        "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"data\"\n\n\
         [provides]\ncategories = [\"categories/diagram.json\"]\n",
    )
    .expect("manifest");
    fs::write(
        plugin.join("categories/diagram.json"),
        r#"{"schema_version":3,"id":"diagram","title":"T","description":"D","rules":[{"id":"hit","name":"N","message":"Found {match}.","severity":"warning","match":{"kind":"tokens","tokens":["zorbleflux"]},"citation":{"source":"s"}}]}"#,
    )
    .expect("category");
    let digest = slopvac_plugins::extract::tree_hash_as(
        &plugin,
        slopvac_plugins::extract::ExecSource::Modes,
    )
    .expect("hash");
    let mut text = fs::read_to_string(root.join("slopvac.toml")).expect("config");
    text.push_str("\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n");
    fs::write(root.join("slopvac.toml"), text).expect("config");
    fs::create_dir_all(root.join(".slopvac")).expect("lock dir");
    fs::write(
        root.join(".slopvac/plugins.lock"),
        format!(
            "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"data\"\nversion = \"1.0.0\"\n\
             slopvac_api = 1\nsource = \"plugins/acme\"\ndigest = \"{digest}\"\n"
        ),
    )
    .expect("lock");
    let sync = slopvac(root)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .args(["--offline", "plugins", "sync"])
        .output()
        .expect("sync");
    assert!(sync.status.success(), "sync: {sync:?}");
    let trust = slopvac(root)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .args(["--offline", "plugins", "trust", "acme"])
        .output()
        .expect("trust");
    assert!(trust.status.success(), "trust: {trust:?}");
    (dir, env)
}

// config.md, section 4: a bare key that two plugins share is ambiguous, for every command.
#[rstest]
fn every_command_refuses_an_ambiguous_bare_category_key(
    #[values("lint", "rules", "explain")] cmd: &str,
) {
    let (dir, env) =
        with_clashing_plugin("schema_version = 3\n\n[categories.diagram]\nseverity = \"off\"\n");
    let out = slopvac(dir.path())
        .envs(env.iter().map(|(k, v)| (k, v)))
        .args(command(cmd))
        .output()
        .expect("run");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{cmd}: {stderr}");
    assert!(
        stderr.contains("error[ambiguous-category]"),
        "{cmd}: {stderr}"
    );
}

// A config that lists one level in the root and another in a nested directory: `lint` for a
// file in the subdirectory, and `rules` and `explain` run from it, give the same level.
#[test]
fn a_nested_config_with_a_profile_shift_gives_every_command_one_level() {
    let dir = tempfile::tempdir().expect("tempdir");
    let sub = dir.path().join("sub");
    fs::create_dir(&sub).expect("sub");
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").expect("root config");
    fs::write(
        sub.join("slopvac.toml"),
        "schema_version = 3\nstyles = [\"google\"]\n\n[profile]\nname = \"normal\"\nseverity_shift = 1\n",
    )
    .expect("nested config");
    fs::write(sub.join("doc.md"), DOC).expect("doc");
    let report = json_stdout(dir.path(), &["lint", "--format", "json", "sub/doc.md"]);
    let linted: Vec<&str> = report["documents"][0]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|f| f["rule_id"] == RULE)
        .map(|f| f["severity"].as_str().expect("severity"))
        .collect();
    assert_eq!(linted, ["error"], "lint");
    assert_eq!(rules_level(&sub, RULE), "error", "rules");
    assert_eq!(explain_level(&sub, RULE), "error", "explain");
}

/// The rule of plugin `alpha` whose local id is the one the removed core rule 134 had.
const REMOVED_ID_RULE: &str = "alpha:spelling.locale-variant";

// config.md, section 4: a bare key that names the removed core rule 134 names no plugin rule,
// so `lint` warns about the unknown key and runs the plugin rule at its shipped level, and
// `rules` and `explain` show that level. The qualified key sets the level for all three.
#[rstest]
#[case::bare("spelling.locale-variant", "warning", &["spelling.locale-variant"])]
#[case::qualified(REMOVED_ID_RULE, "error", &[])]
fn heavy_every_command_gives_a_plugin_rule_of_a_removed_core_id_one_level(
    #[case] key: &str,
    #[case] level: &str,
    #[case] unknown: &[&str],
) {
    let dir = project(&format!(
        "schema_version = 3\n\n[rules]\n\"{key}\" = \"error\"\n"
    ));
    install_data_plugin(
        dir.path(),
        "alpha",
        "spelling",
        r#"{"id":"locale-variant","name":"N","message":"Found {match}.","severity":"warning","match":{"kind":"tokens","tokens":["Merge"]},"citation":{"source":"s"}}"#,
    );
    let report = json_stdout(dir.path(), &["lint", "--format", "json", "doc.md"]);
    let reported: Vec<&str> = report["notices"]
        .as_array()
        .expect("notices")
        .iter()
        .filter(|n| n["code"] == "config-unknown-rule")
        .map(|n| n["data"]["rule"].as_str().expect("rule"))
        .collect();
    assert_eq!(reported, unknown, "lint notices");
    assert_eq!(lint_levels(dir.path(), REMOVED_ID_RULE), [level], "lint");
    assert_eq!(rules_level(dir.path(), REMOVED_ID_RULE), level, "rules");
    assert_eq!(explain_level(dir.path(), REMOVED_ID_RULE), level, "explain");
}

/// Core rules that the core defaults turn off (config.md, section 1.2): a rule of an STE
/// category and a rule that ships off.
const CORE_OFF_RULES: [&str; 2] = [RULE, "core:prose-craft.latinisms"];

/// A document that triggers both [`CORE_OFF_RULES`] once a config turns them on, and core rules
/// that ship on.
const CORE_OFF_DOC: &str = "# Setup\n\nPick a short name, e.g. the file stem. We read one config \
    file. Merge together the two lists. Facilitate the work.\n";

/// A config that turns both [`CORE_OFF_RULES`] on at `warning`.
const CORE_OFF_ON: &str = "schema_version = 3\n\n[rules]\n\"core:prose-craft.latinisms\" = \
    \"warning\"\n\n[categories.ste-practices]\nseverity = \"warning\"\n";

// Without a `slopvac.toml`, and with one that sets nothing, the core defaults apply to `rules`
// as they do to `lint`: every finding has the level `rules` shows, a rule that `rules` shows
// `off` has no finding, and the core-off rules show `off`. `explain` renders its level on its own,
// so it has a case below.
#[rstest]
#[case::no_config(None, "off")]
#[case::empty_config(Some("schema_version = 3\n"), "off")]
#[case::turned_on(Some(CORE_OFF_ON), "warning")]
fn rules_shows_the_core_default_levels_that_lint_applies(
    #[case] config: Option<&str>,
    #[case] core_off: &str,
) {
    let dir = tempfile::tempdir().expect("tempdir");
    if let Some(config) = config {
        fs::write(dir.path().join("slopvac.toml"), config).expect("config");
    }
    fs::write(dir.path().join("doc.md"), CORE_OFF_DOC).expect("doc");
    let report = json_stdout(dir.path(), &["lint", "--format", "json", "doc.md"]);
    let findings: std::collections::BTreeMap<&str, &str> = report["documents"][0]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| {
            (
                f["rule_id"].as_str().expect("rule_id"),
                f["severity"].as_str().expect("severity"),
            )
        })
        .collect();
    let listed = json_stdout(dir.path(), &["rules", "--format", "json"]);
    let levels: std::collections::BTreeMap<&str, &str> = listed["rules"]
        .as_array()
        .expect("rules")
        .iter()
        .map(|r| {
            (
                r["id"].as_str().expect("id"),
                r["effective_severity"]
                    .as_str()
                    .expect("effective_severity"),
            )
        })
        .collect();
    // A rule that stays on, so that a `lint` run with no findings at all cannot pass.
    assert_eq!(
        findings.get(CATEGORY_RULE),
        Some(&"warning"),
        "lint level of {CATEGORY_RULE}"
    );
    for (rule, severity) in &findings {
        assert_eq!(levels.get(rule), Some(severity), "rules level of {rule}");
    }
    for (rule, level) in &levels {
        if *level == "off" {
            assert!(!findings.contains_key(rule), "lint reports off rule {rule}");
        }
    }
    for rule in CORE_OFF_RULES {
        assert_eq!(levels[rule], core_off, "rules level of {rule}");
        let linted = findings.get(rule).copied();
        assert_eq!(
            linted,
            (core_off != "off").then_some(core_off),
            "lint level of {rule}"
        );
    }
}

#[test]
fn explain_shows_a_core_default_off_rule_as_off_without_a_config() {
    let dir = tempfile::tempdir().expect("tempdir");
    assert_eq!(explain_level(dir.path(), RULE), "off", "explain");
}

/// A judgement rule that the `explanation` genre turns off, in a category that the genre
/// inherits the recommendation of from `consumer`.
const GENRE_OFF_RULE: &str = "core:ai-tells-structure.contrastive-inversion-remainder";

// profiles.md, "Judgement rules": the checklist for a genre lists the judgement rules whose
// level is not `off`. `rules --genre` shows each rule at the level that `lint` resolves for a
// document of that genre, so a rule the genre turns off shows as `off` and leaves the checklist.
#[test]
fn rules_for_a_genre_shows_the_levels_lint_resolves_for_that_genre() {
    let dir = project("schema_version = 3\n");
    fs::write(
        dir.path().join("doc.md"),
        "---\nslopvac:\n  v: 3\n  genre: explanation\n---\n\nHi.\n",
    )
    .expect("doc");
    let listed = json_stdout(
        dir.path(),
        &["rules", "--genre", "explanation", "--format", "json"],
    );
    let levels: std::collections::BTreeMap<&str, &str> = listed["rules"]
        .as_array()
        .expect("rules")
        .iter()
        .map(|r| {
            let level = r["effective_severity"]
                .as_str()
                .expect("effective_severity");
            (r["id"].as_str().expect("id"), level)
        })
        .collect();
    assert_eq!(levels.get(GENRE_OFF_RULE), Some(&"off"), "rules level");
    let explained = json_stdout(
        dir.path(),
        &["lint", "--explain-config", "--format", "json", "doc.md"],
    );
    let settings = explained["inputs"][0]["settings"]
        .as_array()
        .expect("settings");
    let mut compared = 0;
    for setting in settings {
        let key = setting["key"].as_str().expect("key");
        let Some(rule) = key
            .strip_prefix("rules.\"")
            .and_then(|k| k.strip_suffix('"'))
        else {
            continue;
        };
        if let (Some(level), Some(value)) = (levels.get(rule), setting["value"].as_str()) {
            assert_eq!(*level, value, "rules level of {rule}");
            compared += 1;
        }
    }
    assert!(compared > 0, "no rule level to compare: {explained}");
}
