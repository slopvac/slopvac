//! Installed-binary tests for `slopvac rules` and `slopvac explain` (compat rows
//! `cmd:rules`, `cmd:explain`, `opt:rules:*`, `opt:explain:*`,
//! `behavior:inspection-filters`, `behavior:inspection-formats`).
//!
//! Expected counts come from the converted 2.x core files under
//! `crates/slopvac-plugin-loader/core/categories` and the term-casing plugin data, not from
//! the code under test. The core plugin embeds those files.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::Value;

fn slopvac() -> Command {
    let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
    // Tests stay off the network: the update notice may refresh its cache after lint, doctor and prime.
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
    // The repository root holds a 2.x `slopvac.toml`, which a run from inside it would find.
    // From `/` no config is found, so these tests see the rules as shipped.
    cmd.current_dir("/");
    cmd
}

fn stdout(args: &[&str]) -> String {
    let out = slopvac()
        .args(args)
        .assert()
        .code(0)
        .get_output()
        .stdout
        .clone();
    String::from_utf8(out).expect("utf-8")
}

/// The stdout of `slopvac <args>` run with snapbox, which must exit 0.
fn snap_stdout(args: &[&str]) -> String {
    let out = snapbox::cmd::Command::new(snapbox::cmd::cargo_bin!("slopvac"))
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1")
        .current_dir("/")
        .args(args)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    String::from_utf8(out).expect("utf-8")
}

fn json(args: &[&str]) -> Value {
    serde_json::from_str(&stdout(args)).expect("json output")
}

/// The category files `slopvac rules` lists: the converted core files, the term-casing plugin,
/// which the binary loads from the engine crate's data file, and the experimental diagram
/// plugin, which ships off.
fn category_files() -> Vec<std::path::PathBuf> {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = vec![
        manifest.join("../slopvac-engine/data/terms-plugin.json"),
        manifest.join("../slopvac-diagrams/plugin/diagram.json"),
    ];
    for entry in std::fs::read_dir(manifest.join("../slopvac-plugin-loader/core/categories"))
        .expect("fixture dir")
    {
        let path = entry.expect("entry").path();
        if path.extension().is_some_and(|e| e == "json") {
            files.push(path);
        }
    }
    files
}

/// The number of categories `slopvac rules` lists.
fn fixture_categories() -> usize {
    category_files().len()
}

/// Every listed rule as `(recommended_for, match kind)`.
fn fixture_rules() -> Vec<(Vec<String>, String)> {
    let mut out = Vec::new();
    for path in category_files() {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("read"))
            .expect("fixture json");
        let genres: Vec<String> = v["recommended_for"]
            .as_array()
            .expect("recommended_for")
            .iter()
            .map(|g| g.as_str().expect("genre").to_owned())
            .collect();
        for rule in v["rules"].as_array().expect("rules") {
            let kind = rule["match"]["kind"].as_str().expect("kind").to_owned();
            out.push((genres.clone(), kind));
        }
    }
    out
}

const CHAT_LEAKAGE: &str = "core:ai-residue.chat-leakage";

/// The page URL of the chat-leakage rule: `site_url` of `docs/site.toml`, which the binary
/// compiles in, plus the rule route.
fn chat_leakage_page() -> String {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/site.toml");
    let site: toml::Table = std::fs::read_to_string(path).unwrap().parse().unwrap();
    let site_url = site["site_url"].as_str().unwrap();
    format!("{site_url}v3/rules/ai-residue/chat-leakage/")
}

#[test]
fn rules_lists_every_core_rule_with_a_count_line() {
    let text = stdout(&["rules"]);
    let n = fixture_rules().len();
    assert_eq!(text.lines().count(), n + 1, "{n} rules and the count line");
    let categories = fixture_categories();
    assert!(
        text.ends_with(&format!("{n} rule(s) in {categories} category(ies)\n")),
        "{text}"
    );
}

#[test]
fn category_may_repeat() {
    // The data has 1 ai-residue rule and 4 orwell rules.
    let both = json(&[
        "rules",
        "--category",
        "ai-residue",
        "--category",
        "orwell",
        "--format",
        "json",
    ]);
    assert_eq!(both["rules"].as_array().unwrap().len(), 5);
}

#[test]
fn kind_filter_counts_match_the_data() {
    let v = json(&["rules", "--kind", "judgement", "--format", "json"]);
    let expected = fixture_rules()
        .iter()
        .filter(|(_, kind)| kind == "judgement")
        .count();
    assert_eq!(v["rules"].as_array().unwrap().len(), expected);
    assert!(
        v["rules"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == "core:prose-scope.mixed-content-types"),
        "the mixed content types rule is a judgement rule"
    );
}

#[test]
fn genre_keeps_only_rules_in_categories_recommended_for_it() {
    let v = json(&["rules", "--genre", "consumer", "--format", "json"]);
    let expected = fixture_rules()
        .iter()
        .filter(|(genres, _)| genres.iter().any(|g| g == "consumer"))
        .count();
    assert_eq!(v["rules"].as_array().unwrap().len(), expected);
}

/// `docs/contract/rules.md`: a category's `recommended_for` filters `rules --genre`, so the
/// diagram category, which lists `consumer`, is listed for `consumer`.
#[test]
fn genre_lists_the_diagram_rules() {
    let assert = snapbox::cmd::Command::new(snapbox::cmd::cargo_bin!("slopvac"))
        .args(["rules", "--genre", "consumer", "--format", "json"])
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1")
        .env_remove("SLOPVAC_OFFLINE")
        .env_remove("SLOPVAC_LOG")
        .current_dir("/")
        .assert()
        .code(0)
        .stderr_eq("");
    let stdout = String::from_utf8(assert.get_output().stdout.clone()).expect("utf-8");
    let v: Value = serde_json::from_str(&stdout).expect("json output");
    let ids: Vec<&str> = v["rules"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["category"] == "diagram")
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "core:diagram.label-run-on",
            "core:diagram.label-title-plus-gloss",
            "core:diagram.note-long",
            "core:diagram.meta-reference",
            "core:diagram.prose-restates-labels",
            "core:diagram.over-explained",
            "core:diagram.prose-restates",
            "core:diagram.note-needed",
        ]
    );
}

/// `docs/contract/rules.md`: a genre inherits the recommendations of the genres it extends,
/// so each shipped genre that extends `consumer` or `reference` lists that genre's rules.
#[rstest::rstest]
#[case::how_to("how-to", "consumer")]
#[case::tutorial("tutorial", "consumer")]
#[case::explanation("explanation", "consumer")]
#[case::reference_page("reference-page", "consumer")]
#[case::agent_instructions("agent-instructions", "reference")]
#[case::security("security", "reference")]
fn a_genre_lists_the_rules_recommended_for_the_genres_it_extends(
    #[case] genre: &str,
    #[case] parent: &str,
) {
    let ids = |g: &str| -> Vec<String> {
        let out = snap_stdout(&["rules", "--genre", g, "--format", "json"]);
        let doc: Value = serde_json::from_str(&out).expect("json output");
        doc["rules"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let listed = ids(genre);
    assert!(!listed.is_empty(), "{genre} lists no rule");
    assert_eq!(listed, ids(parent));
}

/// `ui-copy` extends no genre and no shipped category names it, so it lists no rule.
#[test]
fn a_shipped_genre_that_extends_nothing_and_has_no_category_lists_nothing() {
    let text = snap_stdout(&["rules", "--genre", "ui-copy"]);
    assert_eq!(text, "0 rule(s) in 0 category(ies)\n");
}

#[test]
fn a_genre_no_category_recommends_lists_nothing() {
    let text = stdout(&["rules", "--genre", "no-such-genre"]);
    assert_eq!(text, "0 rule(s) in 0 category(ies)\n");
}

#[test]
fn rules_json_has_plugin_categories_and_linked_rules() {
    let v = json(&["rules", "--format", "json"]);
    assert_eq!(v["plugin"], "core");
    assert_eq!(
        v["categories"].as_array().unwrap().len(),
        fixture_categories()
    );
    let rule = &v["rules"][0];
    assert_eq!(rule["id"], CHAT_LEAKAGE);
    assert_eq!(rule["category"], "ai-residue");
    assert_eq!(rule["kind"], "pattern");
    assert_eq!(rule["severity"], "error");
    assert_eq!(rule["url"], chat_leakage_page());
}

#[test]
fn rules_markdown_groups_rules_under_category_headings() {
    let md = stdout(&["rules", "--category", "ai-residue", "--format", "md"]);
    assert!(
        md.starts_with("# Slopvac rules\n\nThis list has 1 rule,"),
        "{md}"
    );
    assert!(
        md.contains(
            "## AI residue (`ai-residue`), recommended for: consumer, internal, change-comms"
        ),
        "{md}"
    );
    assert!(
        md.contains("### `core:ai-residue.chat-leakage`: Delete chat-session leakage"),
        "{md}"
    );
    assert!(md.contains("- Severity: `error`"), "{md}");
}

#[test]
fn explain_json_carries_the_rule_and_its_suppression_comment() {
    let v = json(&["explain", CHAT_LEAKAGE, "--format", "json"]);
    assert_eq!(v["id"], CHAT_LEAKAGE);
    assert_eq!(v["match"]["kind"], "pattern");
    assert_eq!(
        v["suppression"],
        "<!-- slopvac-allow: rule=core:ai-residue.chat-leakage reason=quotation -->"
    );
}

#[test]
fn explain_markdown_is_the_block_rules_markdown_prints() {
    let block = stdout(&["explain", CHAT_LEAKAGE, "--format", "md"]);
    let listing = stdout(&["rules", "--category", "ai-residue", "--format", "md"]);
    let inner = block
        .strip_prefix("<!-- slopvac-disable -->\n")
        .and_then(|b| b.strip_suffix("<!-- slopvac-enable -->\n"))
        .unwrap_or_else(|| panic!("explain markdown lacks the lint wrapper: {block}"));
    assert!(
        inner.starts_with("### `core:ai-residue.chat-leakage`"),
        "{inner}"
    );
    assert!(
        listing.contains(inner.trim_end()),
        "listing lacks the block"
    );
}

#[test]
fn rules_markdown_body_sits_inside_one_lint_wrapper() {
    let md = stdout(&["rules", "--category", "ai-residue", "--format", "md"]);
    assert_eq!(md.matches("<!-- slopvac-disable -->").count(), 1, "{md}");
    assert!(md.ends_with("<!-- slopvac-enable -->\n"), "{md}");
    assert!(md.find("<!-- slopvac-disable -->") > md.find("# Slopvac rules"));
}

// The question text is from `orwell.json` (rule `concrete-floor`).
const QUESTION: &str = "Does this paragraph name at least one number, identifier, path, command, or dated event? If the writer possesses a more specific term than the one used, did they use it?";
const JUDGEMENT: &str = "core:orwell.concrete-floor";

#[test]
fn explain_text_shows_a_judgement_rules_question_and_who_applies_it() {
    let text = stdout(&["explain", JUDGEMENT]);
    assert!(
        text.contains(&format!("Decide by asking: {QUESTION}\n")),
        "{text}"
    );
    assert!(
        text.contains("Lint never reports this rule; `slopvac prime review` applies it."),
        "{text}"
    );
}

#[test]
fn explain_markdown_shows_a_judgement_rules_question_not_a_message() {
    let md = stdout(&["explain", JUDGEMENT, "--format", "md"]);
    assert!(md.contains(&format!("- Question: {QUESTION}\n")), "{md}");
    assert!(!md.contains("- Message:"), "{md}");
}

#[test]
fn rules_markdown_shows_a_judgement_rules_question() {
    let md = stdout(&[
        "rules",
        "--category",
        "orwell",
        "--kind",
        "judgement",
        "--format",
        "md",
    ]);
    assert!(md.contains(&format!("- Question: {QUESTION}\n")), "{md}");
}

#[test]
fn rules_markdown_checklist_leaves_out_a_judgement_rule_set_to_off() {
    let (_dir, file) = config(&format!(
        "schema_version = 3\n\n[rules]\n\"{JUDGEMENT}\" = \"off\"\n"
    ));
    let args = ["rules", "--category", "orwell", "--kind", "judgement"];
    let md = |extra: &[&str]| {
        let mut all = args.to_vec();
        all.extend_from_slice(extra);
        all.extend(["--config", file.to_str().unwrap()]);
        stdout(&all)
    };
    let checklist = md(&["--format", "md"]);
    assert!(!checklist.contains(JUDGEMENT), "{checklist}");
    let listing = md(&[]);
    let total = listing.lines().filter(|l| l.starts_with("core:")).count();
    assert_eq!(total, 1, "{listing}");
    assert!(
        checklist.contains(&format!("This list has {} rules,", total - 1)),
        "{checklist}"
    );
    // The plain listing still shows the rule, with its level.
    assert!(
        listing
            .lines()
            .any(|l| l.starts_with(JUDGEMENT) && l.contains(" off ")),
        "{listing}"
    );
}

#[test]
fn unknown_rule_is_an_incomplete_run() {
    slopvac()
        .args(["explain", "core:no.such-rule"])
        .assert()
        .code(2)
        .stdout(predicate::str::is_empty())
        .stderr(predicate::str::starts_with(
            "error[unknown-rule]: unknown rule: core:no.such-rule.",
        ));
}

/// A `--category` that no plugin ships is a usage error, not an empty listing. The binary runs
/// through the fork fence, as the snapbox tests of `cli_env_non_utf8.rs` run it.
#[test]
fn an_unknown_category_is_a_usage_error_that_lists_the_categories() {
    use slopvac_fs::fork_fence::FencedCommand as _;
    let mut cmd = std::process::Command::new(snapbox::cmd::cargo_bin!("slopvac"));
    cmd.args(["rules", "--category", "no-such-category"])
        .current_dir("/")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1");
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd.env_remove(var);
    }
    let out = cmd.output_fenced().expect("run slopvac");
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty(), "{:?}", out.stdout);
    let stderr = String::from_utf8(out.stderr).expect("utf-8");
    assert!(stderr.starts_with("error[usage]: "), "{stderr}");
    assert!(stderr.contains("\"no-such-category\""), "{stderr}");
    assert!(stderr.contains("core:ai-residue"), "{stderr}");
}

/// An example with no `good` text prints that it has none, and its note. The empty `good` text
/// has a unit test in `inspect.rs`, because no core rule ships one.
#[test]
fn explain_markdown_tells_an_absent_good_from_a_present_one_and_prints_a_note() {
    let absent = stdout(&[
        "explain",
        "core:ai-tells-structure.cataphoric-lead-in-remainder",
        "--format",
        "md",
    ]);
    assert!(absent.contains("`good`: none."), "{absent}");
    assert!(
        absent.contains("Note: preserve: in a procedure, the size tells the reader"),
        "{absent}"
    );
    assert!(!absent.contains("so the fix deletes the text"), "{absent}");

    let present = stdout(&[
        "explain",
        "core:ai-tells-agentic.formulaic-universal-heading",
        "--format",
        "md",
    ]);
    assert!(
        present.contains(
            "`good`:\n\n  ```text\n  Every number in the ledger traces to a source record."
        ),
        "{present}"
    );
}

#[test]
fn bare_2x_rule_id_points_at_migrate() {
    slopvac()
        .args(["explain", "ai-residue.chat-leakage"])
        .assert()
        .code(2)
        .stderr(
            predicate::str::starts_with("error[unknown-rule]: ")
                .and(predicate::str::contains("slopvac migrate")),
        );
}

#[test]
fn removed_options_point_at_the_replacement() {
    for args in [
        &["explain", CHAT_LEAKAGE, "--profile", "strict"][..],
        &["explain", CHAT_LEAKAGE, "--rules-dir", "x"][..],
    ] {
        slopvac()
            .args(args)
            .assert()
            .code(2)
            .stderr(predicate::str::starts_with("error[removed-option]: --"));
    }
}

#[test]
fn config_must_exist() {
    slopvac()
        .args(["rules", "--config", "/nonexistent/slopvac.toml"])
        .assert()
        .code(2)
        .stderr(predicate::str::starts_with("error[config-not-found]: "));
}

#[test]
fn a_missing_absolute_config_path_is_redacted() {
    // A real temporary directory gives an absolute path on every platform.
    let outside = tempfile::Builder::new()
        .prefix("SENTINEL-user-4471")
        .tempdir()
        .unwrap();
    let missing = outside.path().join("proj").join("slopvac.toml");
    // Run from another directory, so the path is outside the working directory.
    let work = tempfile::tempdir().unwrap();
    let out = slopvac()
        .current_dir(work.path())
        .args(["rules", "--config"])
        .arg(&missing)
        .output()
        .expect("run");
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        err.contains("--config <external>/slopvac.toml: no such file"),
        "{err}"
    );
    assert!(!err.contains("SENTINEL-user-4471"), "{err}");
}

#[test]
fn config_that_exists_is_accepted() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("slopvac.toml");
    std::fs::write(&file, "schema_version = 3\n").unwrap();
    slopvac()
        .args(["rules", "--category", "ai-residue", "--config"])
        .arg(&file)
        .assert()
        .code(0);
}

#[test]
fn bad_filter_values_are_usage_errors() {
    for args in [
        &["rules", "--kind", "nonsense"][..],
        &["rules", "--format", "yaml"][..],
        &["rules", "--genre", "Not A Genre"][..],
    ] {
        slopvac()
            .args(args)
            .assert()
            .code(2)
            .stderr(predicate::str::starts_with("error[usage]: "));
    }
}

/// A config file in a fresh directory.
fn config(text: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("slopvac.toml");
    std::fs::write(&file, text).unwrap();
    (dir, file)
}

fn rule_json(args: &[&str], file: &std::path::Path) -> Value {
    let mut all = args.to_vec();
    all.extend(["--format", "json", "--config", file.to_str().unwrap()]);
    json(&all)
}

#[test]
fn a_qualified_rule_key_works_too() {
    let (_dir, file) = config(
        "schema_version = 3\n\n[rules]\n\"core:ai-residue.chat-leakage\" = \"suggestion\"\n",
    );
    let v = rule_json(&["explain", CHAT_LEAKAGE], &file);
    assert_eq!(v["effective_severity"], "suggestion");
}

#[test]
fn a_rule_entry_beats_a_category_entry_in_the_same_file() {
    let (_dir, file) = config(
        "schema_version = 3\n\n[categories]\nai-residue = \"warning\"\n\n[rules]\n\"ai-residue.chat-leakage\" = \"suggestion\"\n",
    );
    let v = rule_json(&["explain", CHAT_LEAKAGE], &file);
    assert_eq!(v["effective_severity"], "suggestion");
}

#[test]
fn a_bundled_style_changes_severities_and_names_the_style() {
    // The google preset turns the semicolon rule off.
    let (_dir, file) = config("schema_version = 3\nstyles = [\"google\"]\n");
    let v = rule_json(&["explain", "core:ste-punctuation.semicolon-used"], &file);
    assert_eq!(v["effective_severity"], "off");
    assert_eq!(
        v["severity_from"],
        "style plugin:core/styles/google.toml:22:1"
    );
}

#[test]
fn a_project_entry_beats_a_style() {
    let (_dir, file) = config(
        "schema_version = 3\nstyles = [\"google\"]\n\n[rules]\n\"ste-punctuation.semicolon-used\" = \"error\"\n",
    );
    let v = rule_json(&["explain", "core:ste-punctuation.semicolon-used"], &file);
    assert_eq!(v["effective_severity"], "error");
    assert_eq!(v["severity_from"], "project slopvac.toml:5:1");
}

#[test]
fn the_profile_severity_shift_moves_rules_that_no_entry_names() {
    // chat-leakage ships as error and cannot go higher; a warning rule moves to error.
    let (_dir, file) =
        config("schema_version = 3\n\n[profile]\nname = \"normal\"\nseverity_shift = -1\n");
    let v = rule_json(&["explain", CHAT_LEAKAGE], &file);
    assert_eq!(v["effective_severity"], "warning");
    let up = config("schema_version = 3\n\n[profile]\nname = \"normal\"\nseverity_shift = 2\n");
    let w = rule_json(&["explain", CHAT_LEAKAGE], &up.1);
    assert_eq!(
        w["effective_severity"], "error",
        "results clamp at the ends"
    );
}

/// An inherited style level moves with the profile `severity_shift`, and `explain` shows the
/// level that `lint` reports (slopvac-8l4.3.81). The `ste` style puts `ste-punctuation` at
/// `suggestion` (the lowest shifted level, so -1 clamps there); no config entry names the semicolon rule, so the shift applies to the style level.
#[test]
fn nightly_a_style_level_is_shifted_by_the_profile_in_explain_and_lint() {
    const SEMICOLON: &str = "core:ste-punctuation.semicolon-used";
    for (shift, level) in [
        (0, "suggestion"),
        (1, "warning"),
        (2, "error"),
        (-1, "suggestion"),
    ] {
        let (_dir, file) = config(&format!(
            "schema_version = 3\nstyles = [\"ste\"]\n\n[profile]\nname = \"normal\"\nseverity_shift = {shift}\n"
        ));
        let doc = file.with_file_name("doc.md");
        std::fs::write(
            &doc,
            "# Title\n\nThe team ships on Friday; the docs follow.\n",
        )
        .unwrap();
        let v = rule_json(&["explain", SEMICOLON], &file);
        assert_eq!(v["effective_severity"], level, "explain, shift {shift}");
        let out = slopvac()
            .args(["lint", "--format", "json", "--config"])
            .arg(&file)
            .arg(&doc)
            .output()
            .unwrap();
        let report: Value = serde_json::from_slice(&out.stdout).expect("json report");
        let seen: Vec<&str> = report["documents"][0]["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["rule_id"] == SEMICOLON)
            .map(|f| f["severity"].as_str().unwrap())
            .collect();
        assert_eq!(seen, [level], "lint, shift {shift}");
    }
}

#[test]
fn text_and_markdown_show_the_configured_severity() {
    let (_dir, file) =
        config("schema_version = 3\n\n[rules]\n\"ai-residue.chat-leakage\" = \"off\"\n");
    let path = file.to_str().unwrap();
    let text = stdout(&["explain", CHAT_LEAKAGE, "--config", path]);
    assert!(text.contains("severity: off"), "{text}");
    assert!(
        text.contains("configured: off (project slopvac.toml:4:1); it ships as error"),
        "{text}"
    );
    let md = stdout(&["explain", CHAT_LEAKAGE, "--format", "md", "--config", path]);
    assert!(
        md.contains("- Severity: `error`; configured: `off` (project slopvac\\.toml:4:1)"),
        "{md}"
    );
    let table = stdout(&["rules", "--category", "ai-residue", "--config", path]);
    let row: Vec<&str> = table.lines().next().unwrap().split_whitespace().collect();
    assert_eq!(&row[..3], [CHAT_LEAKAGE, "pattern", "off"]);
}

#[test]
fn an_unconfigured_run_reports_the_shipped_severity_without_a_source() {
    let v = json(&["explain", CHAT_LEAKAGE, "--format", "json"]);
    assert_eq!(v["effective_severity"], "error");
    assert!(v.get("severity_from").is_none());
}

#[test]
fn the_nearest_config_applies_without_config_flag() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\n\n[rules]\n\"ai-residue.chat-leakage\" = \"warning\"\n",
    )
    .unwrap();
    let out = slopvac()
        .current_dir(dir.path())
        .args(["explain", CHAT_LEAKAGE, "--format", "json"])
        .assert()
        .code(0)
        .get_output()
        .stdout
        .clone();
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["effective_severity"], "warning");
}

#[test]
fn a_2x_config_is_refused_with_its_code() {
    let (_dir, file) = config("profile = \"strict\"\n");
    slopvac()
        .args(["rules", "--config"])
        .arg(&file)
        .assert()
        .code(2)
        .stderr(predicate::str::starts_with(
            "error[config-legacy-version]: this file has no `schema_version`",
        ));
}

#[test]
fn an_unknown_style_is_named_with_the_styles_that_ship() {
    let (_dir, file) = config("schema_version = 3\nstyles = [\"chicago\"]\n");
    slopvac()
        .args(["rules", "--config"])
        .arg(&file)
        .assert()
        .code(2)
        .stderr(predicate::str::starts_with(
            "error[unknown-style]: unknown style \"chicago\"; the styles that ship are: ",
        ));
}

/// A judgement rule whose 2.x normal level differs from the level it ships with: it ships at
/// `suggestion`, and the 2.x normal profile reviews it at `error` (`core:legacy-normal`).
const CONCRETE_FLOOR: &str = "core:orwell.concrete-floor";

/// A `core:legacy-*` style ships, so `rules` and `explain` read the levels it sets.
#[test]
fn rules_lists_the_judgement_rules_of_a_genre_under_a_legacy_style() {
    let (_dir, file) = config("schema_version = 3\nstyles = [\"core:legacy-normal\"]\n");
    let v = rule_json(
        &["rules", "--kind", "judgement", "--genre", "consumer"],
        &file,
    );
    let entry = v["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == CONCRETE_FLOOR)
        .expect("the judgement rule is listed");
    assert_eq!(entry["effective_severity"], "error");
}

#[test]
fn explain_reads_the_level_that_a_legacy_style_sets() {
    let (_dir, file) = config("schema_version = 3\nstyles = [\"core:legacy-normal\"]\n");
    let v = rule_json(&["explain", CONCRETE_FLOOR], &file);
    assert_eq!(v["effective_severity"], "error");
}

/// A base config and a project config that extends it, in one directory.
fn extended(base: &str, project: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("base.toml"),
        format!("schema_version = 3\n\n{base}"),
    )
    .unwrap();
    let file = dir.path().join("slopvac.toml");
    std::fs::write(
        &file,
        format!("schema_version = 3\nextends = [\"base.toml\"]\n\n{project}"),
    )
    .unwrap();
    (dir, file)
}

#[test]
fn a_project_bare_key_beats_an_extended_qualified_key() {
    let (_d, file) = extended(
        "[rules]\n\"core:ai-residue.chat-leakage\" = \"error\"\n",
        "[rules]\n\"ai-residue.chat-leakage\" = \"suggestion\"\n",
    );
    let v = rule_json(&["explain", CHAT_LEAKAGE], &file);
    assert_eq!(v["effective_severity"], "suggestion");
    assert_eq!(v["severity_from"], "project slopvac.toml:5:1");
}

#[test]
fn a_project_qualified_key_beats_an_extended_bare_key() {
    let (_d, file) = extended(
        "[rules]\n\"ai-residue.chat-leakage\" = \"warning\"\n",
        "[rules]\n\"core:ai-residue.chat-leakage\" = \"suggestion\"\n",
    );
    let v = rule_json(&["explain", CHAT_LEAKAGE], &file);
    assert_eq!(v["effective_severity"], "suggestion");
}

#[test]
fn a_qualified_category_key_is_read() {
    let (_d, file) =
        config("schema_version = 3\n\n[categories]\n\"core:ai-residue\" = \"warning\"\n");
    let v = rule_json(&["explain", CHAT_LEAKAGE], &file);
    assert_eq!(v["effective_severity"], "warning");
}

#[test]
fn a_project_category_beats_an_extended_rule_entry_whatever_the_spelling() {
    let (_d, file) = extended(
        "[rules]\n\"core:ai-residue.chat-leakage\" = \"error\"\n",
        "[categories]\n\"core:ai-residue\" = \"suggestion\"\n",
    );
    let v = rule_json(&["explain", CHAT_LEAKAGE], &file);
    assert_eq!(v["effective_severity"], "suggestion");
}

#[test]
fn the_ste_style_lowers_a_rule_through_its_category() {
    // The STE preset sets the ste-punctuation category to suggestion and names no rule in it.
    // The rule ships as a warning.
    let (_d, file) = config("schema_version = 3\nstyles = [\"ste\"]\n");
    let v = rule_json(&["explain", "core:ste-punctuation.semicolon-used"], &file);
    assert_eq!(v["severity"], "warning");
    assert_eq!(v["effective_severity"], "suggestion");
    assert_eq!(
        v["severity_from"],
        "style plugin:core/styles/ste.toml:12:21"
    );
}

#[test]
fn a_category_entry_leaves_a_judgement_rule_alone_but_a_rule_entry_sets_it() {
    // concrete-floor is a judgement rule that ships as a suggestion; the orwell category
    // holds checked rules too.
    let (_d, by_category) = config("schema_version = 3\n\n[categories]\norwell = \"error\"\n");
    let v = rule_json(&["explain", JUDGEMENT], &by_category);
    assert_eq!(
        v["effective_severity"], "suggestion",
        "a category does not set it"
    );
    assert!(v.get("severity_from").is_none());
    let checked = rule_json(&["explain", "core:orwell.not-un"], &by_category);
    assert_eq!(
        checked["effective_severity"], "error",
        "checked rules follow the category"
    );

    let (_e, by_rule) = config(
        "schema_version = 3\n\n[categories]\norwell = \"off\"\n\n[rules]\n\"orwell.concrete-floor\" = \"error\"\n",
    );
    let v = rule_json(&["explain", JUDGEMENT], &by_rule);
    assert_eq!(v["effective_severity"], "error");
}

#[test]
fn a_config_diagnostic_never_prints_an_absolute_path_or_source_excerpt() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("slopvac.toml");
    std::fs::write(
        &file,
        "schema_version = 3\nextends = [\"/home/SENTINEL-user-1234/base.toml\"]\n",
    )
    .unwrap();
    let work = tempfile::tempdir().unwrap();
    let out = slopvac()
        .current_dir(work.path())
        .args(["rules", "--config"])
        .arg(&file)
        .output()
        .expect("run");
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        err.starts_with(
            "error[config-extends-missing]: cannot read the extended config `<external>/base.toml`"
        ),
        "{err}"
    );
    assert!(!err.contains("SENTINEL"), "{err}");
    assert!(!err.contains(&dir.path().display().to_string()), "{err}");
    assert!(
        err.contains(" --> <external>/slopvac.toml:2:12") || err.contains("slopvac.toml:2:12"),
        "{err}"
    );
    assert!(
        !err.contains("extends = ["),
        "the source excerpt leaked: {err}"
    );
}

#[test]
fn a_config_path_with_spaces_is_redacted_whole() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("slopvac.toml");
    std::fs::write(
        &file,
        "schema_version = 3\nextends = [\"/home/SENTINEL user 1234/my base.toml\"]\n",
    )
    .unwrap();
    let work = tempfile::tempdir().unwrap();
    let out = slopvac()
        .current_dir(work.path())
        .args(["explain", CHAT_LEAKAGE, "--config"])
        .arg(&file)
        .output()
        .expect("run");
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        err.contains("`<external>/my base.toml`"),
        "the file name is kept: {err}"
    );
    for leaked in ["SENTINEL", "1234", "/home"] {
        assert!(!err.contains(leaked), "{leaked} leaked: {err}");
    }
}

#[test]
fn a_config_path_inside_the_working_directory_is_shown_relative() {
    let work = tempfile::tempdir().unwrap();
    std::fs::write(
        work.path().join("slopvac.toml"),
        "schema_version = 3\nextends = [\"conf dir/missing.toml\"]\n",
    )
    .unwrap();
    let out = slopvac()
        .current_dir(work.path())
        .args(["rules", "--config", "slopvac.toml"])
        .output()
        .expect("run");
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert!(err.contains("`conf dir/missing.toml`"), "{err}");
    assert!(err.contains(" --> slopvac.toml:2:12"), "{err}");
    assert!(!err.contains(&work.path().display().to_string()), "{err}");
}

/// Run `rules --config` on a config with the given text, from another directory.
fn refused(text: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("slopvac.toml");
    std::fs::write(&file, text).unwrap();
    let work = tempfile::tempdir().unwrap();
    let out = slopvac()
        .current_dir(work.path())
        .args(["rules", "--config"])
        .arg(&file)
        .output()
        .expect("run");
    assert_eq!(out.status.code(), Some(2));
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn a_quoted_absolute_path_in_a_diagnostic_message_is_redacted() {
    // Three producers quote the user's value: a bad enum, a bad key and a bad name.
    for text in [
        "schema_version = 3\nlocale = \"/home/SENTINEL user 1234/secret dir\"\n",
        "schema_version = 3\nprofile = \"/home/SENTINEL user 1234/secret dir\"\n",
        "schema_version = 3\n\"/home/SENTINEL user 1234/secret dir\" = 1\n",
        "schema_version = 3\n\n[rules]\n\"/home/SENTINEL user 1234/secret dir\" = \"off\"\n",
    ] {
        let err = refused(text);
        for leaked in ["SENTINEL", "1234", "/home"] {
            assert!(!err.contains(leaked), "{leaked} leaked for {text:?}: {err}");
        }
        assert!(err.contains("<external>/secret dir"), "{err}");
    }
}

#[test]
fn every_diagnostic_after_the_first_keeps_its_code() {
    let err = refused("schema_version = 3\nlocale = \"klingon\"\nbogus = true\n");
    let mut lines = err.lines().filter(|l| l.starts_with("error["));
    assert!(
        lines
            .next()
            .unwrap()
            .starts_with("error[config-invalid-value]: "),
        "{err}"
    );
    assert!(
        lines
            .next()
            .is_some_and(|l| l.starts_with("error[config-unknown-key]: unknown key `bogus`")),
        "the second diagnostic lost its code: {err}"
    );
}

/// A readable external base file and a project config that extends it, in sibling directories.
fn external_base(base: &str, project_extra: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let outer = tempfile::Builder::new()
        .prefix("SENTINEL-outer")
        .tempdir()
        .unwrap();
    let shared = outer.path().join("shared dir");
    let proj = outer.path().join("proj");
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::write(shared.join("base.toml"), base).unwrap();
    std::fs::write(
        proj.join("slopvac.toml"),
        format!("schema_version = 3\nextends = [\"../shared dir/base.toml\"]\n{project_extra}"),
    )
    .unwrap();
    let file = proj.join("slopvac.toml");
    (outer, file)
}

fn refused_at(file: &std::path::Path) -> String {
    let work = tempfile::tempdir().unwrap();
    let out = slopvac()
        .current_dir(work.path())
        .args(["rules", "--config"])
        .arg(file)
        .output()
        .expect("run");
    assert_eq!(out.status.code(), Some(2));
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn an_invalid_value_in_a_readable_external_base_hides_its_directories() {
    let (outer, file) = external_base("schema_version = 3\nlocale = \"klingon\"\n", "");
    let err = refused_at(&file);
    assert!(err.starts_with("error[config-invalid-value]: "), "{err}");
    assert!(err.contains(" --> <external>/base.toml:2:10"), "{err}");
    for leaked in [
        "SENTINEL",
        "shared dir",
        &outer.path().display().to_string(),
    ] {
        assert!(!err.contains(leaked), "{leaked} leaked: {err}");
    }
}

#[test]
fn an_extends_cycle_through_an_external_file_hides_its_directories() {
    let (outer, file) = external_base(
        "schema_version = 3\nextends = [\"../proj/slopvac.toml\"]\n",
        "",
    );
    let err = refused_at(&file);
    assert!(err.starts_with("error[config-extends-cycle]: "), "{err}");
    assert!(err.contains("<external>/base.toml"), "{err}");
    for leaked in [
        "SENTINEL",
        "shared dir",
        &outer.path().display().to_string(),
    ] {
        assert!(!err.contains(leaked), "{leaked} leaked: {err}");
    }
}

const TERM_CASING: &str = "core:terms.casing";

#[test]
fn a_terms_only_listing_names_the_core_plugin() {
    let v = json(&["rules", "--category", "terms", "--format", "json"]);
    assert_eq!(v["plugin"], "core");
    assert_eq!(v["plugins"], serde_json::json!(["core"]));
    let rules = v["rules"].as_array().unwrap();
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0]["plugin"], "core");
}

#[test]
fn the_full_listing_names_core_once_and_each_entry_its_own() {
    let v = json(&["rules", "--format", "json"]);
    assert_eq!(v["plugins"], serde_json::json!(["core"]));
    let plugin_of = |list: &str, id: &str| {
        v[list]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["id"] == id)
            .unwrap_or_else(|| panic!("{id} is listed"))["plugin"]
            .clone()
    };
    assert_eq!(plugin_of("rules", CHAT_LEAKAGE), "core");
    assert_eq!(plugin_of("rules", TERM_CASING), "core");
    assert_eq!(plugin_of("categories", "ai-residue"), "core");
    assert_eq!(plugin_of("categories", "terms"), "core");
}

#[test]
fn rules_lists_the_term_casing_rule() {
    let v = json(&["rules", "--format", "json"]);
    let rule = v["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == TERM_CASING)
        .expect("the term-casing rule is listed");
    assert_eq!(rule["category"], "terms");
}

#[test]
fn explain_finds_the_term_casing_rule() {
    let text = stdout(&["explain", TERM_CASING]);
    assert!(text.starts_with(TERM_CASING), "{text}");
}

const CASING: &str = "core:terms.casing";

fn rule_ids(args: &[&str]) -> Vec<String> {
    json(args)["rules"]
        .as_array()
        .expect("rules")
        .iter()
        .map(|r| r["id"].as_str().expect("id").to_owned())
        .collect()
}

#[test]
fn a_qualified_category_filter_lists_the_rules_of_that_plugin() {
    let ids = rule_ids(&["rules", "--category", "core:terms", "--format", "json"]);
    assert_eq!(ids, [CASING]);
}

mod compat {
    mod preserve {
        use super::super::*;

        /// The `id` and `category` of each rule that `slopvac rules <args> --format json` lists.
        fn listed(args: &[&str]) -> Vec<(String, String)> {
            let v = json(&[&["rules"], args, &["--format", "json"]].concat());
            v["rules"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| {
                    let field = |k: &str| r[k].as_str().unwrap().to_owned();
                    (field("id"), field("category"))
                })
                .collect()
        }

        /// PR-justified: three `rules` runs, one per category selection. The union of two
        /// categories is the 2.x `--category` behavior, and only the listing command applies it.
        /// Compat: opt:rules:--category, behavior:inspection-filters
        #[test]
        fn category_lists_the_rules_of_each_named_category() {
            let orwell = listed(&["--category", "orwell"]);
            let both = listed(&["--category", "orwell", "--category", "ai-residue"]);
            assert_ne!(orwell, []);
            assert!(orwell.iter().all(|(_, c)| c == "orwell"), "{orwell:?}");
            assert!(both.iter().all(|(_, c)| c == "orwell" || c == "ai-residue"));
            assert!(both.iter().any(|(id, _)| id == CHAT_LEAKAGE), "{both:?}");
            assert_eq!(
                both.len(),
                orwell.len() + listed(&["--category", "ai-residue"]).len()
            );
        }

        /// `reference` recommends the ste categories and not `ai-residue`.
        /// Compat: opt:rules:--genre, behavior:inspection-filters
        #[test]
        fn genre_lists_the_rules_of_the_categories_it_recommends() {
            let all = listed(&[]);
            let reference = listed(&["--genre", "reference"]);
            assert!(reference.len() < all.len());
            assert!(reference.iter().all(|r| all.contains(r)));
            assert!(
                reference.iter().any(|(_, c)| c == "ste-words"),
                "{reference:?}"
            );
            assert!(
                !reference.iter().any(|(id, _)| id == CHAT_LEAKAGE),
                "{reference:?}"
            );
            assert!(all.iter().any(|(id, _)| id == CHAT_LEAKAGE));
        }

        /// The text rows, the JSON list and the Markdown headings name the same rules, in the
        /// same order; `--json` and `--md` are the same as `--format json` and `--format md`.
        /// PR-justified: six `rules` runs: the baseline list, the three formats and the two short
        /// flags. The test compares the renders of one listing, so each render needs its run.
        /// Compat: opt:rules:--format, behavior:inspection-formats
        #[test]
        fn rules_lists_the_same_rules_in_text_json_and_md() {
            let ids: Vec<String> = listed(&["--category", "orwell"])
                .into_iter()
                .map(|r| r.0)
                .collect();
            assert_eq!(ids.len(), 4, "{ids:?}");
            let text = stdout(&["rules", "--category", "orwell", "--format", "text"]);
            let rows: Vec<&str> = text
                .lines()
                .filter_map(|l| l.split_whitespace().next())
                .filter(|first| first.starts_with("core:"))
                .collect();
            assert_eq!(rows, ids);
            let md = stdout(&["rules", "--category", "orwell", "--format", "md"]);
            let headings: Vec<&str> = md
                .lines()
                .filter_map(|l| l.strip_prefix("### `"))
                .filter_map(|l| l.split('`').next())
                .collect();
            assert_eq!(headings, ids);
            assert_eq!(stdout(&["rules", "--category", "orwell", "--md"]), md);
            assert_eq!(
                json(&["rules", "--category", "orwell", "--json"]),
                json(&["rules", "--category", "orwell", "--format", "json"])
            );
        }

        /// PR-justified: three `explain` runs, one per 2.x format. Each format is a separate render
        /// path of the command, so one run cannot stand in for another.
        /// Compat: opt:explain:--format, behavior:inspection-formats
        #[test]
        fn explain_shows_one_rule_in_text_json_and_md() {
            let v = json(&["explain", CHAT_LEAKAGE, "--format", "json"]);
            assert_eq!(v["schema_version"], 3);
            assert_eq!(v["id"], CHAT_LEAKAGE);
            assert_eq!(v["category"], "ai-residue");
            let name = v["name"].as_str().unwrap();
            let text = stdout(&["explain", CHAT_LEAKAGE, "--format", "text"]);
            assert_eq!(
                text.lines().next(),
                Some(format!("{CHAT_LEAKAGE} -- {name}").as_str())
            );
            let md = stdout(&["explain", CHAT_LEAKAGE, "--format", "md"]);
            let heading = format!("### `{CHAT_LEAKAGE}`: {name}");
            assert!(md.lines().any(|l| l == heading), "{md}");
        }

        /// Compat: cmd:rules
        #[test]
        fn rules_text_row_shows_id_kind_severity_scope_and_source() {
            let text = stdout(&["rules", "--category", "ai-residue"]);
            let row: Vec<&str> = text.lines().next().unwrap().split_whitespace().collect();
            assert_eq!(&row[..4], [CHAT_LEAKAGE, "pattern", "error", "prose"]);
        }

        /// Compat: opt:rules:--kind, behavior:inspection-filters
        #[test]
        fn category_and_kind_filters_combine() {
            let text = stdout(&["rules", "--category", "orwell", "--kind", "judgement"]);
            let lines: Vec<&str> = text.lines().collect();
            assert_eq!(lines.len(), 2, "{text}");
            assert!(lines[0].starts_with("core:orwell.concrete-floor "));
            assert_eq!(lines[1], "1 rule(s) in 1 category(ies)");
        }

        /// Compat: cmd:explain
        #[test]
        fn explain_text_shows_the_rule_in_full() {
            let text = stdout(&["explain", CHAT_LEAKAGE]);
            assert!(
                text.starts_with("core:ai-residue.chat-leakage -- Delete chat-session leakage\n"),
                "{text}"
            );
            assert!(
                text.contains("kind: pattern   severity: error   scope: prose"),
                "{text}"
            );
            assert!(
                text.contains(
                    "<!-- slopvac-allow: rule=core:ai-residue.chat-leakage reason=quotation -->"
                ),
                "{text}"
            );
            assert!(
                text.contains(&format!("Page: {}", chat_leakage_page())),
                "{text}"
            );
        }

        /// Compat: opt:explain:--config
        #[test]
        fn a_rules_entry_changes_the_effective_severity_and_names_its_line() {
            let (_dir, file) =
                config("schema_version = 3\n\n[rules]\n\"ai-residue.chat-leakage\" = \"off\"\n");
            let v = rule_json(&["explain", CHAT_LEAKAGE], &file);
            assert_eq!(v["severity"], "error", "the shipped level stays visible");
            assert_eq!(v["effective_severity"], "off");
            assert_eq!(v["severity_from"], "project slopvac.toml:4:1");
        }

        /// Compat: opt:rules:--config
        #[test]
        fn a_category_entry_sets_every_rule_in_it() {
            let (_dir, file) =
                config("schema_version = 3\n\n[categories]\norwell = \"suggestion\"\n");
            let v = rule_json(&["rules", "--category", "orwell"], &file);
            let rules = v["rules"].as_array().unwrap();
            assert_eq!(rules.len(), 4);
            assert!(
                rules
                    .iter()
                    .all(|r| r["effective_severity"] == "suggestion")
            );
        }
    }
}
