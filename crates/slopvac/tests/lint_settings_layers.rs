//! The layers above the project config reach the settings of each document: its `slopvac:`
//! front-matter block, its inline directives, the genre chain and the packs' styles
//! (`docs/contract/config.md`, section 1.1).

use std::fs;
use std::path::PathBuf;

use assert_cmd::Command;
use serde_json::Value;

mod support;

#[allow(
    clippy::expect_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
fn slopvac() -> Command {
    let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
    cmd.env("SLOPVAC_NO_UPDATE_CHECK", "1");
    cmd.current_dir(support::neutral_dir());
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd.env_remove(var);
    }
    cmd.env("NO_COLOR", "1");
    cmd
}

const CONFIG: &str = "schema_version = 3\n\n[terms]\nfiles = [\"terms.toml\"]\n";
const TERMS_FILE: &str =
    "schema_version = 3\n\n[[terms]]\nterm = \"Zorblax\"\nkind = \"product\"\n";
const BODY: &str = "# Title\n\nThe team deploys zorblax on Friday.\n";

#[allow(
    clippy::expect_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
/// A project with `config`, a terms file and the document `doc.md`.
fn project(config: &str, doc: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), config).expect("config");
    fs::write(dir.path().join("terms.toml"), TERMS_FILE).expect("terms");
    let path = dir.path().join("doc.md");
    fs::write(&path, doc).expect("doc");
    (dir, path)
}

#[allow(
    clippy::expect_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
fn rule_ids(path: &std::path::Path) -> Vec<String> {
    let out = slopvac()
        .args(["lint", "--format", "json"])
        .arg(path)
        .output()
        .expect("run");
    let report: Value = serde_json::from_slice(&out.stdout).expect("json report");
    report["documents"][0]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| f["rule_id"].as_str().expect("id").to_owned())
        .collect()
}

#[allow(
    clippy::expect_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
fn explain(path: &std::path::Path) -> String {
    let out = slopvac()
        .args(["lint", "--explain-config"])
        .arg(path)
        .output()
        .expect("run");
    String::from_utf8(out.stdout).expect("utf-8")
}

#[test]
fn the_front_matter_block_sets_terms_allow_for_its_document() {
    let doc = format!("---\nslopvac:\n  v: 3\n  terms:\n    allow: [zorblax]\n---\n{BODY}");
    let (_dir, path) = project(CONFIG, &doc);
    assert_eq!(rule_ids(&path), Vec::<String>::new());
}

const SEMICOLON: &str = "ste-punctuation.semicolon-used";
const SEMICOLON_BODY: &str = "# Title\n\nThe team ships on Friday; the docs follow.\n";
/// The config that lets a document's block set `categories` and `rules` (the default list does not).
const LEVELS_CONFIG: &str =
    "schema_version = 3\n\n[frontmatter]\nallow = [\"categories\", \"rules\"]\n";

#[allow(
    clippy::expect_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
/// The severities that lint reports for the semicolon rule in `doc.md`.
fn semicolon_levels(config: &str, block: &str) -> Vec<String> {
    let doc = format!("{block}{SEMICOLON_BODY}");
    let (_dir, path) = project(config, &doc);
    let out = slopvac()
        .args(["lint", "--format", "json"])
        .arg(&path)
        .output()
        .expect("run");
    let report: Value = serde_json::from_slice(&out.stdout).expect("json report");
    report["documents"][0]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|f| f["rule_id"] == format!("core:{SEMICOLON}"))
        .map(|f| f["severity"].as_str().expect("severity").to_owned())
        .collect()
}

/// A front-matter `categories` or `rules` level reaches lint for its document, and a `rules`
/// entry beats a `categories` entry (slopvac-8l4.3.78; `docs/contract/config.md`, section 3).
#[test]
fn front_matter_category_and_rule_levels_reach_lint() {
    let plain = semicolon_levels(LEVELS_CONFIG, "");
    // STE ships off, so without a block the rule does not report.
    assert_eq!(plain, Vec::<String>::new(), "the level without a block");
    let by_category =
        "---\nslopvac:\n  v: 3\n  categories:\n    ste-punctuation:\n      severity: error\n---\n";
    assert_eq!(semicolon_levels(LEVELS_CONFIG, by_category), ["error"]);
    let by_rule = format!("---\nslopvac:\n  v: 3\n  rules:\n    {SEMICOLON}: warning\n---\n");
    assert_eq!(semicolon_levels(LEVELS_CONFIG, &by_rule), ["warning"]);
    let both = format!(
        "---\nslopvac:\n  v: 3\n  categories:\n    ste-punctuation:\n      severity: error\n  rules:\n    {SEMICOLON}: warning\n---\n"
    );
    assert_eq!(semicolon_levels(LEVELS_CONFIG, &both), ["warning"]);
    let lower = format!("---\nslopvac:\n  v: 3\n  rules:\n    {SEMICOLON}: suggestion\n---\n");
    assert_eq!(semicolon_levels(LEVELS_CONFIG, &lower), ["suggestion"]);
    let off = format!("---\nslopvac:\n  v: 3\n  rules:\n    {SEMICOLON}: \"off\"\n---\n");
    assert_eq!(semicolon_levels(LEVELS_CONFIG, &off), Vec::<String>::new());
}

/// A category that no plugin defines, set in a document's block, is refused as the config
/// file's key is: `config-unknown-category`, exit 2, naming the document and the category and
/// echoing no other text of it (`docs/contract/config.md`, section 4).
#[test]
fn a_front_matter_category_that_no_plugin_defines_is_refused() {
    let block =
        "---\nslopvac:\n  v: 3\n  categories:\n    no-such-category:\n      severity: error\n---\n";
    let doc = format!("{block}# Title\n\nSENTINEL-BODY-TEXT stays in the document.\n");
    let (_dir, path) = project(LEVELS_CONFIG, &doc);
    let out = slopvac()
        .args(["lint", "--format", "json"])
        .arg(&path)
        .output()
        .expect("run");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "stderr: {stderr}");
    assert!(
        stderr.contains("error[config-unknown-category]"),
        "{stderr}"
    );
    assert!(stderr.contains("doc.md"), "names the document: {stderr}");
    assert!(stderr.contains("\"no-such-category\""), "{stderr}");
    assert!(!stderr.contains("SENTINEL") && !stdout.contains("SENTINEL"));
}

/// A document with an unknown front matter category and a bad inline directive reports both.
#[test]
fn an_unknown_front_matter_category_still_reports_the_directive_errors() {
    let doc = "---\nslopvac:\n  v: 3\n  categories:\n    no-such-category:\n      severity: error\n---\n<!-- slopvac: network.offline=true -->\n# Title\n";
    let (_dir, path) = project(LEVELS_CONFIG, doc);
    let out = slopvac()
        .args(["lint", "--format", "json"])
        .arg(&path)
        .output()
        .expect("run");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "stderr: {stderr}");
    assert!(stderr.contains("config-unknown-category"), "{stderr}");
    assert!(stderr.contains("config-unknown-key"), "{stderr}");
}

/// `--explain-config` refuses the same front matter as lint, drops the block and keeps the
/// record of the input (`docs/contract/config.md`, section 1.4.1).
#[test]
fn explain_config_refuses_an_unknown_front_matter_category_as_lint_does() {
    let doc = "---\nslopvac:\n  v: 3\n  categories:\n    no-such-category:\n      severity: error\n---\n# Title\n";
    let (_dir, path) = project(LEVELS_CONFIG, doc);
    let out = slopvac()
        .args(["lint", "--explain-config"])
        .arg(&path)
        .output()
        .expect("run");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "stderr: {stderr}");
    assert!(stderr.contains("config-unknown-category"), "{stderr}");
    assert!(stderr.contains("doc.md"), "{stderr}");
    assert!(
        stdout.contains("doc.md"),
        "the input keeps its record: {stdout}"
    );
    assert!(!stdout.contains("no-such-category"), "{stdout}");
}

/// A refused front matter block contributes nothing to `--explain-config`, the genre it
/// declares included: the record equals the one of the document without the block.
#[test]
fn a_refused_front_matter_block_does_not_choose_the_explained_genre() {
    let refused = "---\nslopvac:\n  v: 3\n  genre: informal\n  categories:\n    no-such-category:\n      severity: error\n---\n# Title\n";
    let config = "schema_version = 3\n\n[frontmatter]\nallow = [\"categories\", \"genre\"]\n";
    let (_dir, path) = project(config, refused);
    let (_plain_dir, plain_path) = project(config, "# Title\n");
    let genre_lines = |path: &std::path::Path| {
        let out = slopvac()
            .args(["lint", "--explain-config"])
            .arg(path)
            .output()
            .expect("run");
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| l.contains("genre") || l.starts_with("profile."))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let with_refused = genre_lines(&path);
    assert!(
        with_refused.iter().all(|l| !l.contains("informal")),
        "{with_refused:?}"
    );
    assert_eq!(with_refused, genre_lines(&plain_path));
}

#[test]
fn an_inline_directive_sets_terms_allow_for_its_document() {
    let doc = format!("<!-- slopvac: terms.allow=zorblax -->\n{BODY}");
    let (_dir, path) = project(CONFIG, &doc);
    assert_eq!(rule_ids(&path), Vec::<String>::new());
}

#[test]
fn an_assigned_genre_contributes_its_chain_to_the_config_stack() {
    let config = "schema_version = 3\n\n[[genres]]\nfiles = [\"**\"]\ngenre = \"internal\"\n";
    let (_dir, path) = project(config, BODY);
    let text = explain(&path);
    let line = text
        .lines()
        .find(|l| l.contains("history-internal-reference"))
        .unwrap_or_else(|| panic!("no genre rule level: {text}"));
    assert!(line.contains("genre"), "{line}");
}

#[test]
fn a_pack_qualified_style_loads_from_the_core_pack() {
    let config = "schema_version = 3\nstyles = [\"core:ste\"]\n";
    let (_dir, path) = project(config, BODY);
    let text = explain(&path);
    assert!(text.contains("categories.ste-safety.severity"), "{text}");
}

#[allow(
    clippy::expect_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
/// Lint `dir`'s `path` and return the document object of the JSON report.
fn document_at(dir: &std::path::Path, path: &str) -> Value {
    let out = slopvac()
        .args(["lint", "--format", "json"])
        .arg(dir.join(path))
        .output()
        .expect("run");
    let report: Value = serde_json::from_slice(&out.stdout).expect("json report");
    report["documents"][0].clone()
}

#[test]
fn a_detected_genre_feeds_its_profile_into_the_settings() {
    // `reference/` is a path signal for the `reference` genre, whose file sets `profile:
    // strict`. No config or front matter names a genre, so detection chooses it.
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").expect("config");
    fs::create_dir(dir.path().join("reference")).expect("dir");
    fs::write(dir.path().join("reference/e.md"), BODY).expect("doc");
    let doc = document_at(dir.path(), "reference/e.md");
    assert_eq!(doc["genre"]["source"], "detected", "{doc}");
    assert_eq!(doc["genre"]["id"], "reference", "{doc}");
    assert_eq!(doc["profile"], "strict", "{doc}");
}

#[test]
fn an_explicit_genre_outranks_the_detected_one_and_keeps_its_source() {
    // The path says `reference`; the front matter says `informal` (profile: relaxed).
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").expect("config");
    fs::create_dir(dir.path().join("reference")).expect("dir");
    let text = format!("---\nslopvac:\n  v: 3\n  genre: informal\n---\n{BODY}");
    fs::write(dir.path().join("reference/e.md"), text).expect("doc");
    let doc = document_at(dir.path(), "reference/e.md");
    assert_eq!(doc["genre"]["source"], "explicit", "{doc}");
    assert_eq!(doc["genre"]["id"], "informal", "{doc}");
    assert_eq!(doc["profile"], "relaxed", "{doc}");
}

#[allow(
    clippy::expect_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
/// A run over `doc.md` with `text`: the exit code, the standard error and the report.
fn run_doc(text: &str) -> (Option<i32>, String, Value) {
    let (_dir, path) = project("schema_version = 3\n", text);
    let out = slopvac()
        .args(["lint", "--format", "json"])
        .arg(&path)
        .output()
        .expect("run");
    let report = serde_json::from_slice(&out.stdout).expect("json report");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        report,
    )
}

/// An inline directive is checked like the front-matter block: a field the project does not
/// allow, or a key that is no setting, is an error at its key, and the run is incomplete
/// (docs/contract/config.md, section 1.1, and the exit codes of `docs/engineering.md`).
/// `<!-- slopvac: ` is 14 bytes, so the key starts at column 15 of line 1.
#[rstest::rstest]
#[case::a_field_the_project_does_not_allow("profile=strict", "config-frontmatter-field-denied")]
#[case::a_key_that_is_no_setting("network.offline=true", "config-unknown-key")]
fn a_bad_inline_directive_is_an_error_and_the_run_is_incomplete(
    #[case] payload: &str,
    #[case] code: &str,
) {
    let (status, stderr, _) = run_doc(&format!("<!-- slopvac: {payload} -->\n{BODY}"));
    assert_eq!(status, Some(2), "{stderr}");
    assert!(stderr.contains(code), "{stderr}");
    assert!(stderr.contains("doc.md:1:15:"), "{stderr}");
}

/// A document with more directives than its size allows is refused, and the error states the
/// limit with the message of the registry (`config-list-too-long`). The 1 100 lines of 31 bytes
/// and the 45-byte body make 34 145 bytes, so the cap is 1024 + 34 145 / 32 = 2 091.
#[test]
fn a_document_with_too_many_directives_is_refused_with_the_limit() {
    let lines = "<!-- slopvac: locale=en-GB -->\n".repeat(1_100);
    let (status, stderr, _) = run_doc(&format!("{BODY}{lines}"));
    assert_eq!(status, Some(2), "{stderr}");
    assert!(stderr.contains("config-invalid-value"), "{stderr}");
    assert!(
        stderr.contains("the list holds more than 2091 entries"),
        "{stderr}"
    );
}

#[test]
fn an_inline_genre_is_the_genre_of_the_document_and_of_its_settings() {
    // `informal` has `profile: relaxed` and the directive layer sits above detection.
    let (status, stderr, report) = run_doc(&format!("<!-- slopvac: genre=informal -->\n{BODY}"));
    assert_eq!(status, Some(0), "{stderr}");
    let doc = &report["documents"][0];
    assert_eq!(doc["genre"]["id"], "informal", "{doc}");
    assert_eq!(doc["genre"]["source"], "explicit", "{doc}");
    assert_eq!(doc["profile"], "relaxed", "{doc}");
}

/// The `--explain-config` text of `doc.md` with `text`, in a project with `CONFIG`.
fn explain_doc(text: &str) -> String {
    let (_dir, path) = project(CONFIG, text);
    explain(&path)
}

/// The explanation uses the inputs of the lint (docs/contract/config.md, section 1.4.1): a
/// value from the block or a directive names the document, the line and the column of its key.
#[test]
fn the_explanation_shows_a_front_matter_value_at_its_line_and_column() {
    // `    allow:` sits on line 5, and its key starts at column 5.
    let text = explain_doc("---\nslopvac:\n  v: 3\n  terms:\n    allow: [zorblax]\n---\n# T\n");
    assert!(
        text.contains("terms.allow = [\"zorblax\"]  [front-matter "),
        "{text}"
    );
    assert!(text.contains("doc.md:5:5]"), "{text}");
}

#[test]
fn the_explanation_shows_a_directive_value_at_its_line_and_column() {
    // The directive is on line 3 and `<!-- slopvac: ` is 14 bytes, so the key is at column 15.
    let text = explain_doc("# T\n\n<!-- slopvac: locale=en-GB -->\n");
    assert!(text.contains("locale = \"en-GB\"  [directive "), "{text}");
    assert!(text.contains("doc.md:3:15]"), "{text}");
}

#[test]
fn the_explanation_follows_the_detected_genre() {
    // `reference/` is a path signal for `reference`, whose genre file sets `profile: strict`.
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").expect("config");
    fs::create_dir(dir.path().join("reference")).expect("dir");
    fs::write(dir.path().join("reference/e.md"), BODY).expect("doc");
    let text = explain(&dir.path().join("reference/e.md"));
    assert!(
        text.contains("profile.name = \"strict\"  [genre plugin:core/genres/reference.yaml:4:1]"),
        "{text}"
    );
}

/// A directive that a lint run reports as an error is reported by the explanation too, and the
/// explanation is incomplete (exit 2) as the run is. `<!-- slopvac: ` is 14 bytes, so the key
/// starts at column 15 of line 1.
#[test]
fn the_explanation_reports_a_bad_directive_and_is_incomplete() {
    let (_dir, path) = project(CONFIG, "<!-- slopvac: network.offline=true -->\n# T\n");
    let out = slopvac()
        .args(["lint", "--explain-config"])
        .arg(&path)
        .output()
        .expect("run");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("config-unknown-key"), "{stderr}");
    assert!(stderr.contains("doc.md:1:15:"), "{stderr}");
}

/// A document of more than 60 words, so that its score reads densities, with four
/// `terms.casing` findings and no other.
const SCORED_BODY: &str = "# Title\n\n\
    The team deploys zorblax on Friday. The build runs zorblax on a small server in the office. \
    Each job writes a zorblax log file to the shared disk. The tests check the parser and the report.\n\n\
    A reviewer reads the change before it merges. The release notes list the fixed bugs. \
    Users install zorblax with one command. The docs explain each option.\n\n\
    The team meets on Monday to plan the week. Support answers questions by email.\n";

#[allow(
    clippy::expect_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
/// The score and the rule ids of [`SCORED_BODY`] under `config`, with the terms file.
fn score_and_rules(config: &str) -> (f64, Vec<String>) {
    let (dir, _) = project(config, SCORED_BODY);
    let doc = document_at(dir.path(), "doc.md");
    let score = doc["score"].as_f64().expect("the document has a score");
    let rules = doc["findings"]
        .as_array()
        .expect("the document has findings")
        .iter()
        .map(|f| f["rule_id"].as_str().expect("id").to_owned())
        .collect();
    (score, rules)
}

/// A category set to off counts for nothing in the document score, as a zero weight does
/// (`docs/contract/profiles.md`, M7), whatever weight a layer gives it. `orwell` has no
/// finding and a weight of 50, so while it counts it lifts the weighted category score. The
/// high density budget keeps the whole-document score from masking the weighted score.
#[test]
fn an_off_category_scores_as_a_category_of_weight_zero() {
    let scored = format!("{CONFIG}\n[thresholds]\nmax_total_per_100_words = 1000.0\n");
    let base = format!("{scored}\n[categories.orwell]\nweight = 50.0\n");
    let (on, on_rules) = score_and_rules(&base);
    let (off, off_rules) = score_and_rules(&format!("{base}severity = \"off\"\n"));
    let (zero, _) = score_and_rules(&format!("{scored}\n[categories.orwell]\nweight = 0.0\n"));
    assert_eq!(on_rules, ["core:terms.casing"; 4]);
    assert_eq!(off_rules, on_rules);
    assert!(
        zero < on,
        "a zero weight lowers the score: {zero} against {on}"
    );
    assert!(
        (off - zero).abs() < 1e-9,
        "off scores {off}, weight 0 scores {zero}, on scores {on}"
    );
}

/// 2.x had no terms category, so a legacy style sets `terms` off: a run that lists only
/// `core:legacy-normal` reports no `terms.casing` finding, though the terms file names a term
/// that the document misspells.
#[test]
fn a_legacy_style_reports_no_term_casing_finding() {
    let legacy = CONFIG.replace(
        "schema_version = 3\n",
        "schema_version = 3\nstyles = [\"core:legacy-normal\"]\n",
    );
    let (_dir, path) = project(CONFIG, BODY);
    assert_eq!(rule_ids(&path), ["core:terms.casing"]);
    let (_dir, path) = project(&legacy, BODY);
    assert_eq!(rule_ids(&path), Vec::<String>::new());
}

/// 2.x had no diagram category, so a legacy style sets `diagram` off and it counts for nothing
/// in the score. The 2.x reference scores the golden input `rule-examples/ste-safety.md` 91.7
/// under the relaxed profile (`tests/golden/v3/parity/relaxed/rule-examples-ste-safety.json`).
/// While `diagram` kept its pack weight of 1.0 at a score of 100, the weighted category score
/// rose to 92.4. The whole-document score is lower under strict and normal and hides the
/// difference there.
#[test]
fn a_legacy_style_leaves_the_diagram_category_out_of_the_score() {
    let input = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/golden/v3/inputs/rule-examples/ste-safety.md");
    let text = fs::read_to_string(input).expect("golden input");
    let config = "schema_version = 3\nprofile = \"relaxed\"\nstyles = [\"core:legacy-relaxed\"]\n";
    let (dir, _) = project(config, &text);
    let doc = document_at(dir.path(), "doc.md");
    let score = doc["score"].as_f64().expect("the document has a score");
    assert!(
        (score - 91.7).abs() < 1e-9,
        "score {score}, 2.x scores 91.7"
    );
}
