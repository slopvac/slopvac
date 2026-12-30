//! The id of a rule that 3.0 merged into another one still works where a rule id is read.
//!
//! `core:ste-verbs.nominalized-action` is read as `core:prose-inflation.nominalized-verb` here,
//! as every id in `RENAMED_RULES` is read as its survivor. A config key, a front-matter
//! `rules` entry, an `slopvac-allow` directive, `--disable`, `--category` and `explain`
//! take the old id, qualified or bare, as the new one. The config key, the front matter and the
//! allow directive report the info notice `config-renamed-rule`; `explain` writes it to stderr.
//! Reports show the new id (`docs/contract/config.md`, section 1.3.1).
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::Path;

use rstest::rstest;
use serde_json::{Value, json};
use snapbox::cmd::{Command, cargo_bin};

const OLD: &str = "core:ste-verbs.nominalized-action";
const OLD_BARE: &str = "ste-verbs.nominalized-action";
const NEW: &str = "core:prose-inflation.nominalized-verb";

/// The default profile flags one nominalized verb on line 3 and another on line 5.
const BODY: &str = "# Notes\n\nThe gate performs validation of each field.\n\nThe job performs validation of each file.\n";

/// A config that turns off the other rule that flags [`BODY`].
const ONLY_NEW: &str =
    "schema_version = 3\n\n[rules]\n\"core:prose-discipline.frozen-verb\" = \"off\"\n";

fn slopvac(dir: &Path) -> Command {
    let mut cmd = Command::new(cargo_bin!("slopvac"));
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd = cmd.env_remove(var);
    }
    cmd.env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
}

fn project(config: &str, doc: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), config).expect("write config");
    fs::write(dir.path().join("a.md"), doc).expect("write document");
    dir
}

fn lint(dir: &Path, extra: &[&str]) -> Value {
    let out = slopvac(dir)
        .args(["lint", "--format", "json"])
        .args(extra)
        .arg("a.md")
        .output()
        .expect("run");
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("a JSON report ({e}): {out:?}"))
}

/// The rule ids of the findings of the one document.
fn rule_ids(report: &Value) -> Vec<&str> {
    report["documents"][0]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter_map(|f| f["rule_id"].as_str())
        .collect()
}

/// Every notice of `code`, on the run or on the document.
fn notices<'a>(report: &'a Value, code: &str) -> Vec<&'a Value> {
    let run = report["notices"].as_array().into_iter().flatten();
    let document = report["documents"][0]["unchecked"]
        .as_array()
        .into_iter()
        .flatten();
    run.chain(document).filter(|n| n["code"] == code).collect()
}

fn config_with_rule(key: &str, level: &str) -> String {
    format!("{ONLY_NEW}\"{key}\" = \"{level}\"\n")
}

#[rstest]
#[case::qualified(OLD)]
#[case::bare(OLD_BARE)]
fn heavy_a_config_key_with_the_old_id_turns_the_rule_off_and_reports_the_rename(#[case] key: &str) {
    let on = project(ONLY_NEW, BODY);
    assert_eq!(rule_ids(&lint(on.path(), &[])), [NEW, NEW]);
    let dir = project(&config_with_rule(key, "off"), BODY);
    let report = lint(dir.path(), &[]);
    assert!(rule_ids(&report).is_empty(), "{report}");
    assert!(
        notices(&report, "config-unknown-rule").is_empty(),
        "{report}"
    );
    let found = notices(&report, "config-renamed-rule");
    assert_eq!(found.len(), 1, "{report}");
    assert_eq!(found[0]["level"], "info");
    assert_eq!(found[0]["path"], "slopvac.toml");
    assert_eq!(
        found[0]["data"],
        json!({"rule": key, "renamed_to": NEW, "line": 5, "column": 1})
    );
}

#[test]
fn a_finding_carries_the_new_id_when_the_config_names_the_old_one() {
    let dir = project(&config_with_rule(OLD, "warning"), BODY);
    let report = lint(dir.path(), &[]);
    assert_eq!(rule_ids(&report), [NEW, NEW], "{report}");
    assert_eq!(report["documents"][0]["findings"][0]["severity"], "warning");
    for finding in report["documents"][0]["findings"]
        .as_array()
        .expect("findings")
    {
        assert_eq!(finding["rule_id"], NEW);
    }
}

#[rstest]
#[case::new_qualified(NEW)]
#[case::new_bare("prose-inflation.nominalized-verb")]
fn when_both_ids_are_set_the_new_one_wins_and_the_notice_says_so(#[case] new: &str) {
    let config = format!("{ONLY_NEW}\"{OLD}\" = \"off\"\n\"{new}\" = \"warning\"\n");
    let dir = project(&config, BODY);
    let report = lint(dir.path(), &[]);
    assert_eq!(rule_ids(&report), [NEW, NEW], "{report}");
    assert_eq!(report["documents"][0]["findings"][0]["severity"], "warning");
    let found = notices(&report, "config-renamed-rule");
    assert_eq!(found.len(), 1, "{report}");
    let message = found[0]["message"].as_str().expect("message");
    assert!(
        message.ends_with(&format!(
            "the entry was not applied because \"{new}\" is also set"
        )),
        "{message}"
    );
    assert_eq!(found[0]["data"]["rule"], OLD);
}

/// The qualified old id beats the bare one when the new id is absent, and the loser says so.
#[test]
fn the_qualified_old_id_beats_the_bare_one_and_the_loser_is_not_applied() {
    let config = format!("{ONLY_NEW}\"{OLD_BARE}\" = \"off\"\n\"{OLD}\" = \"warning\"\n");
    let dir = project(&config, BODY);
    let report = lint(dir.path(), &[]);
    assert_eq!(rule_ids(&report), [NEW, NEW], "{report}");
    assert_eq!(report["documents"][0]["findings"][0]["severity"], "warning");
    let found = notices(&report, "config-renamed-rule");
    assert_eq!(found.len(), 2, "{report}");
    let loser = found
        .iter()
        .find(|n| n["data"]["rule"] == OLD_BARE)
        .expect("loser");
    assert!(
        loser["message"]
            .as_str()
            .expect("message")
            .ends_with(&format!(
                "the entry was not applied because \"{OLD}\" is also set"
            )),
        "{loser}"
    );
}

/// The effective rows of `--explain-config` hold the winner once and never the loser.
#[rstest]
#[case::old_spellings_only(
    format!("\"{OLD_BARE}\" = \"off\"\n\"{OLD}\" = \"error\"\n"),
    "error"
)]
#[case::old_spellings_and_new_id(
    format!("\"{OLD}\" = \"off\"\n\"{OLD_BARE}\" = \"off\"\n\"{NEW}\" = \"warning\"\n"),
    "warning"
)]
fn explain_config_shows_only_the_winning_rule_entry(#[case] rules: String, #[case] level: &str) {
    let dir = project(&format!("schema_version = 3\n\n[rules]\n{rules}"), BODY);
    let out = slopvac(dir.path())
        .args(["lint", "--explain-config", "--format", "json", "a.md"])
        .output()
        .expect("run");
    let text = String::from_utf8_lossy(&out.stdout);
    let explained: Value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text}"));
    let rows: Vec<&Value> = explained["inputs"][0]["settings"]
        .as_array()
        .expect("settings")
        .iter()
        .filter(|row| {
            row["key"]
                .as_str()
                .is_some_and(|p| p.contains("nominalized"))
        })
        .collect();
    assert_eq!(rows.len(), 1, "{explained}");
    assert!(
        rows[0]["key"]
            .as_str()
            .expect("key")
            .contains("prose-inflation.nominalized-verb")
    );
    assert_eq!(rows[0]["value"], level);
    assert!(!text.contains("ste-verbs.nominalized-action"), "{text}");
}

#[test]
fn a_front_matter_rules_entry_with_the_old_id_applies_and_reports_the_rename() {
    let config = format!("{ONLY_NEW}\n[frontmatter]\nallow = [\"rules\"]\n");
    let doc = format!("---\nslopvac:\n  v: 3\n  rules:\n    {OLD}: off\n---\n{BODY}");
    let dir = project(&config, &doc);
    let report = lint(dir.path(), &[]);
    assert!(rule_ids(&report).is_empty(), "{report}");
    let found = notices(&report, "config-renamed-rule");
    assert_eq!(found.len(), 1, "{report}");
    assert_eq!(found[0]["data"]["rule"], OLD);
    assert_eq!(found[0]["data"]["renamed_to"], NEW);
}

/// A `[[hooks.fixers]]` list that a later layer replaces routes nothing, so its old id reports
/// no rename: the notice comes from the list that won.
#[test]
fn a_replaced_fixers_list_with_the_old_id_reports_no_rename() {
    let dir = project(
        "schema_version = 3\nextends = [\"fixers.toml\"]\n\n[hooks]\nfixers = []\n",
        BODY,
    );
    fs::write(
        dir.path().join("fixers.toml"),
        format!(
            "schema_version = 3\n\n[[hooks.fixers]]\nhook = \"acme:fix\"\nrules = [\"{OLD}\"]\n"
        ),
    )
    .expect("write fragment");
    let report = lint(dir.path(), &["--fix"]);
    assert_eq!(
        notices(&report, "config-renamed-rule"),
        Vec::<&Value>::new(),
        "{report}"
    );
}

#[test]
fn an_allow_directive_with_the_old_id_suppresses_the_finding_and_reports_the_rename() {
    let doc = format!(
        "# Notes\n\n<!-- slopvac-allow: rule={OLD} reason=quotation -->\nThe gate performs validation of each field.\n\nThe job performs validation of each file.\n"
    );
    let dir = project(ONLY_NEW, &doc);
    let report = lint(dir.path(), &[]);
    let findings = report["documents"][0]["findings"]
        .as_array()
        .expect("findings");
    assert_eq!(
        findings.len(),
        1,
        "only the second paragraph is left: {report}"
    );
    assert_eq!(findings[0]["rule_id"], NEW);
    assert_eq!(findings[0]["line"], 6);
    let found = notices(&report, "config-renamed-rule");
    assert_eq!(found.len(), 1, "{report}");
    assert_eq!(
        found[0]["data"],
        json!({"rule": OLD, "renamed_to": NEW, "line": 3, "column": 26})
    );
}

const INVALID: &str = "core:meta.invalid-suppression";

/// A rule merged into `survivor`, with a sentence that `survivor` flags.
struct Merged {
    old: &'static str,
    survivor: &'static str,
    survivor_reasons: &'static [&'static str],
    sentence: &'static str,
}

const EVALUATIVE: Merged = Merged {
    old: "core:orwell.unsupported-evaluative",
    survivor: "core:prose-inflation.slop-lexicon",
    survivor_reasons: &["quotation", "proper-noun"],
    sentence: "The robust queue handles 64 jobs.",
};

const NOMINALIZED: Merged = Merged {
    old: "core:ste-verbs.nominalized-action",
    survivor: "core:prose-inflation.nominalized-verb",
    survivor_reasons: &["quotation"],
    sentence: "The gate performs validation of each field.",
};

/// A reason that the merged rule accepted stays valid on its old id, and only there.
#[rstest]
#[case::quantified(EVALUATIVE, "quantified")]
#[case::defined_term_of_art(EVALUATIVE, "defined-term-of-art")]
#[case::identifier(EVALUATIVE, "identifier")]
#[case::quotation(EVALUATIVE, "quotation")]
#[case::proper_noun(EVALUATIVE, "proper-noun")]
#[case::api_name(NOMINALIZED, "api-name")]
#[case::code_span(NOMINALIZED, "code-span")]
fn heavy_an_allow_directive_with_a_merged_id_keeps_the_reasons_of_the_old_rule(
    #[case] merged: Merged,
    #[case] reason: &str,
) {
    let run = |id: &str| {
        let doc = format!(
            "# Notes\n\n<!-- slopvac-allow: rule={id} reason={reason} -->\n{}\n",
            merged.sentence
        );
        let dir = project("schema_version = 3\n", &doc);
        lint(dir.path(), &[])
    };
    let report = run(merged.old);
    let ids = rule_ids(&report);
    assert!(!ids.contains(&INVALID), "{report}");
    assert!(!ids.contains(&merged.survivor), "{report}");
    assert_eq!(notices(&report, "config-renamed-rule").len(), 1, "{report}");

    // The reasons of the old rule do not widen the new id.
    let report = run(merged.survivor);
    let survivor_lists_it = merged.survivor_reasons.contains(&reason);
    assert_eq!(
        rule_ids(&report).contains(&INVALID),
        !survivor_lists_it,
        "{report}"
    );
}

/// The diagnostic for a directive lists every reason that the id it wrote accepts.
#[rstest]
#[case::old_id(NOMINALIZED.old, true)]
#[case::survivor(NOMINALIZED.survivor, false)]
fn an_invalid_reason_diagnostic_lists_the_old_reasons_only_for_the_old_id(
    #[case] id: &str,
    #[case] lists_old_reason: bool,
) {
    let doc = format!(
        "# Notes\n\n<!-- slopvac-allow: rule={id} reason=bogus -->\n{}\n",
        NOMINALIZED.sentence
    );
    let dir = project("schema_version = 3\n", &doc);
    let report = lint(dir.path(), &[]);
    let message = report["documents"][0]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .find(|f| f["rule_id"] == INVALID)
        .and_then(|f| f["message"].as_str())
        .unwrap_or_else(|| panic!("an invalid-suppression finding: {report}"));
    assert!(message.contains("quotation"), "{message}");
    assert_eq!(message.contains("api-name"), lists_old_reason, "{message}");
}

/// One `config-renamed-rule` notice for the one use of the flag, and no data position.
fn assert_one_flag_notice(report: &Value, old: &str) {
    let found = notices(report, "config-renamed-rule");
    assert_eq!(found.len(), 1, "{report}");
    assert_eq!(found[0]["level"], "info");
    assert_eq!(
        found[0]["data"],
        json!({"rule": old, "renamed_to": NEW}),
        "{report}"
    );
}

#[rstest]
#[case::qualified(OLD)]
#[case::bare(OLD_BARE)]
fn heavy_the_disable_option_takes_the_old_id_and_reports_the_rename(#[case] old: &str) {
    let dir = project(ONLY_NEW, BODY);
    assert_eq!(rule_ids(&lint(dir.path(), &[])), [NEW, NEW]);
    let report = lint(dir.path(), &["--disable", old]);
    assert!(rule_ids(&report).is_empty(), "{report}");
    assert_one_flag_notice(&report, old);
}

#[rstest]
#[case::qualified(OLD)]
#[case::bare(OLD_BARE)]
fn the_category_option_takes_the_old_id_and_reports_the_rename(#[case] old: &str) {
    let dir = project(&config_with_rule(NEW, "warning"), BODY);
    let report = lint(dir.path(), &["--category", old]);
    assert_eq!(rule_ids(&report), [NEW, NEW], "{report}");
    assert_one_flag_notice(&report, old);
}

#[rstest]
#[case::qualified(OLD)]
#[case::bare(OLD_BARE)]
fn explain_resolves_the_old_id_to_the_new_rule_and_reports_the_rename_on_stderr(
    #[case] asked: &str,
) {
    let dir = project("schema_version = 3\n", BODY);
    let out = slopvac(dir.path())
        .args(["explain", asked, "--format", "json"])
        .output()
        .expect("run");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let explained: Value = serde_json::from_slice(&out.stdout).expect("JSON");
    assert_eq!(explained["id"], NEW, "{explained}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("notice[config-renamed-rule]") && stderr.contains(NEW),
        "{stderr}"
    );
}

/// The top-level `config-renamed-rule` notices of `slopvac lint <targets>` in `root`, for
/// projects whose documents each hold [`BODY`].
fn run_renamed_notices(root: &Path, targets: &[&str]) -> Vec<Value> {
    let out = slopvac(root)
        .args(["lint", "--format", "json"])
        .args(targets)
        .output()
        .expect("run");
    let report: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("a JSON report ({e}): {out:?}"));
    assert_eq!(
        report["documents"].as_array().map(Vec::len),
        Some(targets.len()),
        "{report}"
    );
    report["notices"]
        .as_array()
        .expect("notices")
        .iter()
        .filter(|n| n["code"] == "config-renamed-rule")
        .cloned()
        .collect()
}

/// A project config at `dir` that extends `fragment`, beside a document.
fn extending_project(dir: &Path, fragment: &str) {
    fs::create_dir_all(dir).expect("mkdir");
    fs::write(
        dir.join("slopvac.toml"),
        format!("schema_version = 3\nextends = [{fragment:?}]\n"),
    )
    .expect("write config");
    fs::write(dir.join("doc.md"), BODY).expect("write document");
}

/// Two project configs that extend one fragment read its renamed key once each, and the run
/// reports the key once: the two notices would name the same file, line and old id.
#[test]
fn a_renamed_key_in_a_fragment_two_configs_extend_is_reported_once() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::write(root.join("shared.toml"), config_with_rule(OLD, "off")).expect("write fragment");
    for project in ["a", "b"] {
        extending_project(&root.join(project), "../shared.toml");
    }
    let found = run_renamed_notices(root, &["a", "b"]);
    assert_eq!(found.len(), 1, "{found:?}");
    // The fragment sits outside each project's root, so the report shows it as external.
    assert_eq!(found[0]["path"], "<external>/shared.toml");
    assert_eq!(
        found[0]["data"],
        json!({"rule": OLD, "renamed_to": NEW, "line": 5, "column": 1})
    );
}

/// Two fragments that the report shows with one label, `<external>/shared.toml`, are two
/// files, so the same renamed key in each is reported twice.
#[test]
fn a_renamed_key_in_two_fragments_of_one_name_is_reported_for_each() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    for (project, fragment) in [("a", "x"), ("b", "y")] {
        let shared = root.join("fragments").join(fragment);
        fs::create_dir_all(&shared).expect("mkdir");
        fs::write(shared.join("shared.toml"), config_with_rule(OLD, "off"))
            .expect("write fragment");
        extending_project(
            &root.join(project),
            &format!("../fragments/{fragment}/shared.toml"),
        );
    }
    let found = run_renamed_notices(root, &["a", "b"]);
    let paths: Vec<&Value> = found.iter().map(|n| &n["path"]).collect();
    assert_eq!(
        paths,
        ["<external>/shared.toml", "<external>/shared.toml"],
        "{found:?}"
    );
}

/// Two fragments whose names differ in a byte that is not UTF-8 read alike as text and are two
/// files, so the same renamed key in each is reported twice. Linux only: APFS refuses to create
/// such a name.
#[cfg(target_os = "linux")]
#[test]
fn a_renamed_key_in_two_fragments_whose_names_differ_in_a_non_utf8_byte_is_reported_for_each() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    for (project, name) in [("a", b"shared\x80.toml"), ("b", b"shared\x81.toml")] {
        let fragment = root.join(OsStr::from_bytes(name));
        fs::write(&fragment, config_with_rule(OLD, "off")).expect("write fragment");
        let link = format!("{project}.toml");
        std::os::unix::fs::symlink(&fragment, root.join(&link)).expect("symlink");
        extending_project(&root.join(project), &format!("../{link}"));
    }
    let found = run_renamed_notices(root, &["a", "b"]);
    assert_eq!(found.len(), 2, "{found:?}");
}

/// A parent and a child config that extend one fragment show it with two labels, a path
/// under the parent and `<external>/shared.toml` from the child, and the run reports its
/// renamed key once.
#[test]
fn a_renamed_key_in_a_fragment_a_parent_and_child_extend_is_reported_once() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir(root.join("fragments")).expect("mkdir");
    fs::write(
        root.join("fragments/shared.toml"),
        config_with_rule(OLD, "off"),
    )
    .expect("write fragment");
    extending_project(root, "fragments/shared.toml");
    extending_project(&root.join("child"), "../fragments/shared.toml");
    let found = run_renamed_notices(root, &["doc.md", "child"]);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["path"], "fragments/shared.toml", "{found:?}");
}
