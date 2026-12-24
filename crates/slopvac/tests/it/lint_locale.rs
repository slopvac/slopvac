//! The spelling locale reaches `slopvac lint`, `slopvac rules` and `slopvac explain`.
//!
//! The locale is a scalar setting that every layer can set: the project config, a matching
//! `[[overrides]]` block, the front matter, an inline directive and `--locale`, highest last
//! (`docs/contract/config.md`, sections 1.1 and 1.2). When no layer sets it the locale is
//! `en-US`, and `und` turns the spelling check off. The words in `terms.allow` skip the check
//! (`docs/contract/config.md`, section 4).
//!
//! The spelling rule ships off, so [`project`] turns it on with a `rules` entry, as a project
//! does. [`project_as_shipped`] leaves it as shipped.
//!
//! The generated rule is `core:spelling.locale-variant` (`crates/slopvac-engine/src/locale.rs`). Its
//! table holds the pairs `behavior`/`behaviour` and `color`/`colour`, and `color` is on the
//! identifier allowlist, so `en-GB` never flags it.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use rstest::rstest;
use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

const SPELLING: &str = "core:spelling.locale-variant";

/// Line 3 has the en-GB `behaviour`, line 5 the en-US `behavior` and line 7 the en-GB
/// `colour`. Each word starts at column 5, after `The `.
const BODY: &str = "# Notes\n\nThe behaviour of the parser is stable.\n\nThe behavior of the lexer is stable.\n\nThe colour of the logo is blue.\n";

/// What `en-US` flags in [`BODY`]: `behaviour` and `colour`.
const US: [(u64, u64); 2] = [(3, 5), (7, 5)];
/// What `en-GB` flags in [`BODY`]: `behavior`.
const GB: [(u64, u64); 1] = [(5, 5)];

const EMPTY: &str = "schema_version = 3\n";
const CONFIG_GB: &str = "schema_version = 3\nlocale = \"en-GB\"\n";
const CONFIG_UND: &str = "schema_version = 3\nlocale = \"und\"\n";

/// A front-matter block of five lines that sets `en-GB`.
fn front_matter_gb() -> String {
    format!("---\nslopvac:\n  v: 3\n  locale: en-GB\n---\n{BODY}")
}

/// A command for the built binary in `dir`, with no setting from the environment.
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

/// The entry that turns the spelling rule on.
const ENABLE: &str = "\n[rules]\n\"core:spelling.locale-variant\" = \"warning\"\n";

/// A project with `config`, the spelling rule turned on, and each `(path, text)` file.
fn project(config: &str, files: &[(&str, &str)]) -> tempfile::TempDir {
    project_as_shipped(&format!("{config}{ENABLE}"), files)
}

/// A project with `config` as written and each `(path, text)` file.
fn project_as_shipped(config: &str, files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), config).expect("write config");
    for (path, text) in files {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(&path, text).expect("write file");
    }
    dir
}

/// The JSON report of `slopvac lint --format json <extra> <targets>` in `dir`.
fn lint(dir: &Path, extra: &[&str], targets: &[&str]) -> Value {
    let out = slopvac(dir)
        .args(["lint", "--format", "json"])
        .args(extra)
        .args(targets)
        .output()
        .expect("run");
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("a JSON report ({e}): {out:?}"))
}

/// The `(line, column)` of each spelling finding of the document shown as `path`.
fn spelling_at(report: &Value, path: &str) -> Vec<(u64, u64)> {
    let document = report["documents"]
        .as_array()
        .expect("documents")
        .iter()
        .find(|d| d["path"] == path)
        .unwrap_or_else(|| panic!("no document {path}: {report}"));
    document["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|f| f["rule_id"] == SPELLING)
        .map(|f| {
            (
                f["line"].as_u64().expect("line"),
                f["column"].as_u64().expect("column"),
            )
        })
        .collect()
}

/// Shift each position of `at` down by `lines`.
fn below(at: &[(u64, u64)], lines: u64) -> Vec<(u64, u64)> {
    at.iter().map(|&(l, c)| (l + lines, c)).collect()
}

#[rstest]
#[case::the_default_is_en_us(EMPTY, &[], BODY.to_owned(), US.to_vec())]
#[case::the_flag_sets_en_gb(EMPTY, &["--locale", "en-GB"], BODY.to_owned(), GB.to_vec())]
#[case::the_config_sets_en_gb(CONFIG_GB, &[], BODY.to_owned(), GB.to_vec())]
#[case::the_front_matter_sets_en_gb(EMPTY, &[], front_matter_gb(), below(&GB, 5))]
#[case::a_directive_sets_en_gb(
    EMPTY,
    &[],
    format!("<!-- slopvac: locale=en-GB -->\n{BODY}"),
    below(&GB, 1)
)]
#[case::und_flags_neither(CONFIG_UND, &[], BODY.to_owned(), Vec::new())]
#[case::the_flag_outranks_the_config_and_the_front_matter(
    CONFIG_GB,
    &["--locale", "en-US"],
    front_matter_gb(),
    below(&US, 5)
)]
fn the_locale_picks_the_spelling_that_is_flagged(
    #[case] config: &str,
    #[case] flags: &[&str],
    #[case] doc: String,
    #[case] expected: Vec<(u64, u64)>,
) {
    let dir = project(config, &[("doc.md", &doc)]);
    let report = lint(dir.path(), flags, &["doc.md"]);
    assert_eq!(spelling_at(&report, "doc.md"), expected, "{report}");
}

#[test]
fn an_override_sets_the_locale_of_the_files_it_matches_only() {
    let config = "schema_version = 3\n\n[[overrides]]\nfiles = [\"gb/**\"]\nlocale = \"en-GB\"\n";
    let dir = project(config, &[("gb/doc.md", BODY), ("us/doc.md", BODY)]);
    let report = lint(dir.path(), &[], &["gb/doc.md", "us/doc.md"]);
    let got = (
        spelling_at(&report, "gb/doc.md"),
        spelling_at(&report, "us/doc.md"),
    );
    assert_eq!(got, (GB.to_vec(), US.to_vec()), "{report}");
}

#[test]
fn a_terms_allow_word_skips_the_spelling_check() {
    let config = "schema_version = 3\n\n[terms]\nallow = [\"behaviour\"]\n";
    let dir = project(config, &[("doc.md", BODY)]);
    let report = lint(dir.path(), &[], &["doc.md"]);
    assert_eq!(spelling_at(&report, "doc.md"), vec![(7, 5)], "{report}");
}

/// The JSON output of `slopvac <args> --format json` in `dir`. When the command prints no
/// JSON, its standard error as a string, so a refusal shows in the assertion.
fn inspect(dir: &Path, args: &[&str]) -> Value {
    let out = slopvac(dir)
        .args(args)
        .args(["--format", "json"])
        .output()
        .expect("run");
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|_| Value::from(String::from_utf8_lossy(&out.stderr).into_owned()))
}

/// The spelling rule's entry in `slopvac rules --format json` in `dir`, or `null` when the
/// list has none.
fn listed(dir: &Path) -> Value {
    let v = inspect(dir, &["rules"]);
    v["rules"]
        .as_array()
        .expect("rules")
        .iter()
        .find(|r| r["id"] == SPELLING)
        .cloned()
        .unwrap_or(Value::Null)
}

/// The severity of each spelling finding of `doc.md` in `dir`.
fn finding_severities(dir: &Path) -> Vec<String> {
    let report = lint(dir, &[], &["doc.md"]);
    report["documents"][0]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|f| f["rule_id"] == SPELLING)
        .map(|f| f["severity"].as_str().expect("severity").to_owned())
        .collect()
}

#[test]
fn rules_explain_and_lint_report_the_default_spelling_rule_at_warning() {
    // The generated rule ships at `warning`, and the built-in profiles shift nothing
    // (`docs/contract/profiles.md`, section 1).
    let dir = project(EMPTY, &[("doc.md", BODY)]);
    let rule = listed(dir.path());
    let explained = inspect(dir.path(), &["explain", SPELLING]);
    let got = (
        rule["effective_severity"].clone(),
        explained["effective_severity"].clone(),
        rule["match"]["substitutions"]["behaviour"].clone(),
        finding_severities(dir.path()),
    );
    assert_eq!(
        got,
        (
            Value::from("warning"),
            Value::from("warning"),
            Value::from("behavior"),
            vec!["warning".to_owned(), "warning".to_owned()],
        ),
        "{rule}\n{explained}"
    );
}

#[test]
fn rules_and_explain_spell_in_the_configured_locale() {
    let dir = project(CONFIG_GB, &[]);
    let rule = listed(dir.path());
    let explained = inspect(dir.path(), &["explain", SPELLING]);
    let got = (
        rule["match"]["substitutions"]["behavior"].clone(),
        explained["match"]["substitutions"]["behavior"].clone(),
    );
    assert_eq!(
        got,
        (Value::from("behaviour"), Value::from("behaviour")),
        "{rule}\n{explained}"
    );
}

#[test]
fn rules_and_explain_report_the_spelling_rule_off_under_und() {
    let dir = project(CONFIG_UND, &[("doc.md", BODY)]);
    let rule = listed(dir.path());
    let explained = inspect(dir.path(), &["explain", SPELLING]);
    let got = (
        rule["effective_severity"].clone(),
        explained["effective_severity"].clone(),
        finding_severities(dir.path()),
    );
    assert_eq!(
        got,
        (Value::from("off"), Value::from("off"), Vec::<String>::new()),
        "{rule}\n{explained}"
    );
}

/// A config that names `terms.toml`.
const TERMS_CONFIG: &str = "schema_version = 3\n\n[terms]\nfiles = [\"terms.toml\"]\n";

/// A terms file with one entry per `(term, variants)`.
fn terms_file(entries: &[(&str, &[&str])]) -> String {
    let mut out = String::from("schema_version = 3\n");
    for (term, variants) in entries {
        let variants: Vec<String> = variants.iter().map(|v| format!("\"{v}\"")).collect();
        let _ = write!(
            out,
            "\n[[terms]]\nterm = \"{term}\"\nvariants = [{}]\n",
            variants.join(", ")
        );
    }
    out
}

#[test]
fn a_declared_single_word_term_skips_the_spelling_check() {
    let terms = terms_file(&[("colour", &[])]);
    let dir = project(TERMS_CONFIG, &[("doc.md", BODY), ("terms.toml", &terms)]);
    let report = lint(dir.path(), &[], &["doc.md"]);
    assert_eq!(spelling_at(&report, "doc.md"), vec![(3, 5)], "{report}");
}

#[test]
fn a_declared_single_word_variant_skips_the_spelling_check() {
    let terms = terms_file(&[("Paint", &["colour"])]);
    let dir = project(TERMS_CONFIG, &[("doc.md", BODY), ("terms.toml", &terms)]);
    let report = lint(dir.path(), &[], &["doc.md"]);
    assert_eq!(spelling_at(&report, "doc.md"), vec![(3, 5)], "{report}");
}

#[test]
fn without_the_declaration_the_spelling_check_still_fires() {
    let terms = terms_file(&[("zorb", &[])]);
    let dir = project(TERMS_CONFIG, &[("doc.md", BODY), ("terms.toml", &terms)]);
    let report = lint(dir.path(), &[], &["doc.md"]);
    assert_eq!(spelling_at(&report, "doc.md"), US.to_vec(), "{report}");
}

#[test]
fn a_multi_word_term_leaves_the_spelling_check_alone() {
    let terms = terms_file(&[("colour wheel", &["colour palette"])]);
    let dir = project(TERMS_CONFIG, &[("doc.md", BODY), ("terms.toml", &terms)]);
    let report = lint(dir.path(), &[], &["doc.md"]);
    assert_eq!(spelling_at(&report, "doc.md"), US.to_vec(), "{report}");
}

/// Line 3 has the en-GB `normalises` and `colour`, line 5 the en-GB `behaviour`. The two
/// words of line 3 are the two spellings of the bundled bad example.
const EXAMPLE_BODY: &str =
    "# Notes\n\nThe parser normalises the colour value.\n\nThe behaviour of the lexer is stable.\n";

#[test]
fn declaring_both_spellings_of_the_bundled_example_still_lints() {
    let terms = terms_file(&[("normalises", &[]), ("colour", &[])]);
    let dir = project(
        TERMS_CONFIG,
        &[("doc.md", EXAMPLE_BODY), ("terms.toml", &terms)],
    );
    let report = lint(dir.path(), &[], &["doc.md"]);
    assert_eq!(spelling_at(&report, "doc.md"), vec![(5, 5)], "{report}");
}

#[test]
fn allowing_both_spellings_of_the_bundled_example_still_lints() {
    let config = "schema_version = 3\n\n[terms]\nallow = [\"normalises\", \"colour\"]\n";
    let dir = project(config, &[("doc.md", EXAMPLE_BODY)]);
    let report = lint(dir.path(), &[], &["doc.md"]);
    assert_eq!(spelling_at(&report, "doc.md"), vec![(5, 5)], "{report}");
}

#[test]
fn a_case_sensitive_term_exempts_its_exact_case_only() {
    let terms = "schema_version = 3\n\n[[terms]]\nterm = \"Colour\"\ncase_sensitive = true\n";
    let body = "# Notes\n\nOpen Colour now.\n\nThe colour of the logo is blue.\n";
    let dir = project(TERMS_CONFIG, &[("doc.md", body), ("terms.toml", terms)]);
    let report = lint(dir.path(), &[], &["doc.md"]);
    assert_eq!(spelling_at(&report, "doc.md"), vec![(5, 5)], "{report}");
}

#[test]
fn groups_with_different_terms_do_not_share_a_spelling_rule() {
    let colour = terms_file(&[("colour", &[])]);
    let behaviour = terms_file(&[("behaviour", &[])]);
    let terms_on = format!("{TERMS_CONFIG}{ENABLE}");
    let empty_on = format!("{EMPTY}{ENABLE}");
    let dir = project(
        EMPTY,
        &[
            ("a/slopvac.toml", &terms_on),
            ("a/terms.toml", &colour),
            ("a/doc.md", BODY),
            ("b/slopvac.toml", &terms_on),
            ("b/terms.toml", &behaviour),
            ("b/doc.md", BODY),
            ("c/slopvac.toml", &empty_on),
            ("c/doc.md", BODY),
        ],
    );
    let report = lint(dir.path(), &[], &["a/doc.md", "b/doc.md", "c/doc.md"]);
    let got = (
        spelling_at(&report, "a/doc.md"),
        spelling_at(&report, "b/doc.md"),
        spelling_at(&report, "c/doc.md"),
    );
    assert_eq!(got, (vec![(3, 5)], vec![(7, 5)], US.to_vec()), "{report}");
}

/// A config whose `terms.allow` lists every default-locale substitution, so no spelling is
/// left to flag.
fn every_spelling_allowed() -> String {
    use slopvac_engine::locale::{Locale, spelling};
    let words: Vec<String> = spelling(Locale::EnUs, &[])
        .expect("en-US has a spelling check")
        .substitutions
        .into_iter()
        .map(|(from, _)| format!("{from:?}"))
        .collect();
    format!(
        "schema_version = 3\n\n[terms]\nallow = [{}]\n",
        words.join(", ")
    )
}

#[test]
fn exempting_every_spelling_leaves_no_spelling_rule_in_lint_rules_or_explain() {
    let dir = project(&every_spelling_allowed(), &[("doc.md", BODY)]);
    let report = lint(dir.path(), &[], &["doc.md"]);
    let rule = listed(dir.path());
    let explained = inspect(dir.path(), &["explain", SPELLING]);
    let got = (
        spelling_at(&report, "doc.md"),
        rule.clone(),
        explained.is_string(),
    );
    assert_eq!(got, (Vec::new(), Value::Null, true), "{rule}\n{explained}");
}

// The spelling rule has its own `spelling` category (lead ruling 2026-12-12), so its findings
// count in the score by default while the STE categories are off, and the `ste-words`
// switches no longer reach it.

const CLEAN: &str = "# Logo\n\nThe color of the logo is blue.\n";
const VARIANT: &str = "# Logo\n\nThe colour of the logo is blue.\n";

/// The `score` of the one document in `report`.
fn document_score(report: &Value) -> f64 {
    report["documents"][0]["score"].as_f64().expect("score")
}

/// The `spelling` row of the category table of the one document in `report`.
fn spelling_row(report: &Value) -> &Value {
    report["documents"][0]["categories"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["category"] == "spelling"))
        .expect("a spelling category row")
}

#[test]
fn a_spelling_finding_lowers_the_score_by_default() {
    let dir = project(EMPTY, &[("clean.md", CLEAN), ("variant.md", VARIANT)]);
    let clean = lint(dir.path(), &[], &["clean.md"]);
    let variant = lint(dir.path(), &[], &["variant.md"]);
    assert_eq!(spelling_at(&variant, "variant.md").len(), 1, "{variant}");
    assert!(
        document_score(&variant) < document_score(&clean),
        "{} vs {}",
        document_score(&variant),
        document_score(&clean)
    );
}

#[test]
fn disabling_ste_words_leaves_the_spelling_rule_and_its_score_alone() {
    let dir = project(EMPTY, &[("variant.md", VARIANT)]);
    let base = lint(dir.path(), &[], &["variant.md"]);
    let disabled = lint(dir.path(), &["--disable", "ste-words"], &["variant.md"]);
    assert_eq!(spelling_at(&disabled, "variant.md").len(), 1, "{disabled}");
    assert!((document_score(&disabled) - document_score(&base)).abs() < f64::EPSILON);
    // Switching `ste-words` off zeroes that category's weight only: the `spelling`
    // category keeps its finding, its score and its place in the document score (#969).
    assert_eq!(spelling_row(&disabled), spelling_row(&base), "{disabled}");
    assert_eq!(spelling_row(&disabled)["findings"], 1, "{disabled}");
}

#[test]
fn selecting_ste_words_does_not_select_the_spelling_rule() {
    let dir = project(EMPTY, &[("variant.md", VARIANT)]);
    let selected = lint(dir.path(), &["--category", "ste-words"], &["variant.md"]);
    assert!(
        spelling_at(&selected, "variant.md").is_empty(),
        "{selected}"
    );
    // Selecting `ste-words` leaves `spelling` out: no finding, so a clean category score.
    assert_eq!(spelling_row(&selected)["findings"], 0, "{selected}");
    assert!((spelling_row(&selected)["score"].as_f64().unwrap() - 100.0).abs() < f64::EPSILON);
}

#[test]
fn the_strict_legacy_style_still_fails_the_gate_on_spelling() {
    let strict = "schema_version = 3\nstyles = [\"core:legacy-strict\"]\n";
    let dir = project_as_shipped(strict, &[("variant.md", VARIANT)]);
    let report = lint(dir.path(), &[], &["variant.md"]);
    assert_eq!(spelling_at(&report, "variant.md").len(), 1, "{report}");
    assert_eq!(report["documents"][0]["gate"]["passed"], false, "{report}");
}

#[test]
fn the_relaxed_legacy_style_turns_the_spelling_rule_off() {
    let relaxed = "schema_version = 3\nstyles = [\"core:legacy-relaxed\"]\n";
    let dir = project_as_shipped(relaxed, &[("variant.md", VARIANT)]);
    let report = lint(dir.path(), &[], &["variant.md"]);
    assert!(spelling_at(&report, "variant.md").is_empty(), "{report}");
}

/// The shared fixture of the four surfaces: a terms file that declares the lowercase `colour` and
/// the `case_sensitive` `behaviour`, and a document with both. `lsp_project` tests read the
/// same files.
const FIXTURE: [(&str, &str); 3] = [
    (
        "slopvac.toml",
        include_str!("../fixtures/spelling_terms/slopvac.toml"),
    ),
    (
        "terms.toml",
        include_str!("../fixtures/spelling_terms/terms.toml"),
    ),
    ("doc.md", include_str!("../fixtures/spelling_terms/doc.md")),
];

/// The `(line, column, text)` of each spelling finding of `doc.md` in `report`.
fn spelling_words(report: &Value) -> Vec<(u64, u64, String)> {
    let document = report["documents"]
        .as_array()
        .expect("documents")
        .iter()
        .find(|d| d["path"] == "doc.md")
        .unwrap_or_else(|| panic!("no doc.md: {report}"));
    document["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|f| f["rule_id"] == SPELLING)
        .map(|f| {
            (
                f["line"].as_u64().expect("line"),
                f["column"].as_u64().expect("column"),
                f["matched_text"].as_str().expect("text").to_owned(),
            )
        })
        .collect()
}

/// `lint`, `rules` and `explain` apply a declared single-word term to the spelling rule alike:
/// the only finding left is the `case_sensitive` `behaviour`, and the rule's table drops the
/// `colour` pair and keeps the `behaviour` one. The language server test in `lsp_project` reads
/// the same fixture.
#[test]
fn lint_rules_and_explain_agree_on_a_declared_single_word_term() {
    let dir = project_as_shipped(FIXTURE[0].1, &FIXTURE[1..]);
    let report = lint(dir.path(), &[], &["doc.md"]);
    assert_eq!(
        spelling_words(&report),
        [(3, 5, "behaviour".to_owned())],
        "{report}"
    );
    let rule = listed(dir.path());
    let explained = inspect(dir.path(), &["explain", SPELLING]);
    let kept = Value::from("behavior");
    for shown in [&rule, &explained] {
        assert_eq!(
            (
                &shown["match"]["substitutions"]["colour"],
                &shown["match"]["substitutions"]["behaviour"],
            ),
            (&Value::Null, &kept),
            "{shown}"
        );
        // The allowlist holds the term, not the case-sensitive one.
        let allow = shown["allowlist"].as_array().expect("allowlist");
        let has = |word: &str| allow.iter().any(|w| w == word);
        assert_eq!((has("colour"), has("behaviour")), (true, false), "{shown}");
    }
}

/// `rules` and `explain` read the terms files as `lint` does, so a terms file the config names
/// that is missing, malformed or over the cap stops them with exit 2, even for a rule that has
/// nothing to do with terms.
#[rstest]
#[case::missing("rules", "missing", "terms-io")]
#[case::missing_explain("explain", "missing", "terms-io")]
#[case::malformed("rules", "malformed", "terms-invalid")]
#[case::malformed_explain("explain", "malformed", "terms-invalid")]
#[case::too_large("rules", "large", "terms-file-too-large")]
#[case::too_large_explain("explain", "large", "terms-file-too-large")]
fn rules_and_explain_refuse_a_terms_file_that_lint_refuses(
    #[case] command: &str,
    #[case] state: &str,
    #[case] code: &str,
) {
    let terms = match state {
        "malformed" => Some("x = [\n".to_owned()),
        "large" => Some("#".repeat(1_048_577)),
        _ => None,
    };
    let files: Vec<(&str, &str)> = terms.iter().map(|t| ("terms.toml", t.as_str())).collect();
    let dir = project(TERMS_CONFIG, &files);
    // An unrelated rule: the refusal does not depend on what is inspected.
    let args: Vec<&str> = if command == "explain" {
        vec![command, "core:terms.casing"]
    } else {
        vec![command, "--category", "terms"]
    };
    let out = slopvac(dir.path()).args(&args).output().expect("run");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        (
            out.status.code(),
            out.stdout.is_empty(),
            stderr.contains(&format!("[{code}]"))
        ),
        (Some(2), true, true),
        "{stderr}"
    );
}

#[test]
fn the_spelling_rule_is_off_until_the_project_turns_it_on() {
    let off = project_as_shipped(EMPTY, &[("doc.md", BODY)]);
    assert_eq!(
        spelling_at(&lint(off.path(), &[], &["doc.md"]), "doc.md"),
        []
    );
    let on = project(EMPTY, &[("doc.md", BODY)]);
    assert_eq!(
        spelling_at(&lint(on.path(), &[], &["doc.md"]), "doc.md"),
        US.to_vec()
    );
    let by_category = project_as_shipped(
        "schema_version = 3\n\n[categories]\n\"core:spelling\" = \"warning\"\n",
        &[("doc.md", BODY)],
    );
    assert_eq!(
        spelling_at(&lint(by_category.path(), &[], &["doc.md"]), "doc.md"),
        US.to_vec()
    );
}
