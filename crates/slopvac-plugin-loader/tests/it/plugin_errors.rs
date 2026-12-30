//! A plugin error never repeats text from a plugin file. File text can hold a credential or hostile
//! text, so an error carries a location and a fixed reason only
//! (docs/contract/policies.md section 1.7).
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::error::Error;
use std::fs;
use std::path::Path;

use rstest::rstest;
use slopvac_plugin_loader::{DirSource, LoadedPlugin, MANIFEST_FILE, PluginLoadError, Source};

const SENTINEL: &str = "SENTINEL-t0ken";

fn plugin(provides: &str, files: &[(&str, String)]) -> tempfile::TempDir {
    plugin_dir("acme", provides, files)
}

/// A plugin folder with the id `id`, `provides` and `files`.
fn plugin_dir(id: &str, provides: &str, files: &[(&str, String)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let manifest = format!(
        "schema_version = 3\nid = \"{id}\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"data\"\n\n[provides]\n{provides}\n"
    );
    fs::write(dir.path().join(MANIFEST_FILE), manifest).unwrap();
    for (name, text) in files {
        let target = dir.path().join(name);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, text).unwrap();
    }
    dir
}

fn load(dir: &Path) -> PluginLoadError {
    LoadedPlugin::load(&DirSource::new(dir), Source::Data).expect_err("the pack is invalid")
}

fn every_text(error: &(dyn Error + 'static)) -> Vec<String> {
    let mut texts = Vec::new();
    let mut current: Option<&(dyn Error + 'static)> = Some(error);
    while let Some(e) = current {
        texts.push(e.to_string());
        texts.push(format!("{e:?}"));
        current = e.source();
    }
    texts
}

fn category(rules: &str) -> String {
    format!(
        "{{\"schema_version\": 3, \"id\": \"cat\", \"title\": \"t\", \"description\": \"d\", \"rules\": [{rules}]}}"
    )
}

fn tokens_rule(id: &str, examples: &str) -> String {
    format!(
        "{{\"id\": \"{id}\", \"name\": \"n\", \"message\": \"m\", \"match\": {{\"kind\": \"tokens\", \"tokens\": [\"leverage\"]}}, \"examples\": {examples}, \"citation\": {{\"source\": \"s\"}}}}"
    )
}

#[rstest]
#[case::syntax(format!("{{\"id\": \"{SENTINEL}\" oops"))]
#[case::unknown_field(category(&format!("{{\"{SENTINEL}\": 1}}")))]
#[case::bad_example_does_not_match(category(&tokens_rule(
    "dull",
    &format!("[{{\"bad\": \"{SENTINEL}\", \"good\": \"Use it.\"}}]")
)))]
#[case::good_example_matches(category(&tokens_rule(
    "dull",
    &format!("[{{\"bad\": \"We leverage it.\", \"good\": \"We leverage {SENTINEL}.\"}}]")
)))]
#[case::duplicate_rule(category(&format!(
    "{},{}",
    tokens_rule(SENTINEL, "[{\"bad\": \"We leverage it.\", \"good\": \"Use it.\"}]"),
    tokens_rule(SENTINEL, "[{\"bad\": \"We leverage it.\", \"good\": \"Use it.\"}]")
)))]
fn a_rules_error_never_repeats_the_category_text(#[case] text: String) {
    let dir = plugin("categories = [\"c.json\"]", &[("c.json", text)]);

    let error = load(dir.path());

    assert!(matches!(error, PluginLoadError::Rules { .. }), "{error}");
    for text in every_text(&error) {
        assert!(!text.contains(SENTINEL), "{text}");
    }
}

#[rstest]
#[case::syntax(format!("id: [{SENTINEL}\n"))]
#[case::wrong_type(format!("schema_version: 3\nid: g\nprofile: {SENTINEL}\n"))]
#[case::wrong_shape(format!("schema_version: 3\nid: g\nextends: {SENTINEL}\n"))]
fn an_artifact_error_never_repeats_the_genre_text(#[case] text: String) {
    let dir = plugin("genres = [\"g.yaml\"]", &[("g.yaml", text)]);

    let error = load(dir.path());

    assert!(matches!(error, PluginLoadError::Artifact { .. }), "{error}");
    for text in every_text(&error) {
        assert!(!text.contains(SENTINEL), "{text}");
    }
}

/// The embedded core is the binary's own data, so a core rules error keeps the loader's cause:
/// the rule id and the compiler's message, which names the remedy for an old linked PCRE2. The
/// same file in a plugin keeps the fixed reason.
#[rstest]
#[case::core("core", Source::Core, true)]
#[case::plugin("acme", Source::Data, false)]
fn only_a_core_rules_error_keeps_the_compiler_cause(
    #[case] id: &str,
    #[case] origin: Source,
    #[case] keeps_cause: bool,
) {
    let rule = r#"{"id": "broken", "name": "n", "message": "m", "match": {"kind": "pattern", "pattern": "("}, "citation": {"source": "s"}}"#;
    let file = category(rule);
    // The cause as the rules loader words it, from the rules crate itself.
    let loaded = slopvac_rules::RuleSet::from_sources(
        &slopvac_model::PluginId::new(id).unwrap(),
        vec![(std::path::PathBuf::from("c.json"), file.clone())],
        &slopvac_rules::CompileOptions::default(),
    )
    .expect_err("the pattern does not compile");
    let cause = loaded.errors()[0].kind.to_string();
    assert_eq!(loaded.errors()[0].rule.as_deref(), Some("cat.broken"));
    let dir = plugin_dir(id, "categories = [\"c.json\"]", &[("c.json", file)]);

    let shown = LoadedPlugin::load(&DirSource::new(dir.path()), origin)
        .expect_err("the pattern does not compile")
        .to_string();

    assert_eq!(
        shown.contains(&format!("cat.broken: {cause}")),
        keeps_cause,
        "{shown}"
    );
    assert_eq!(
        shown.contains("a pattern does not compile"),
        !keeps_cause,
        "{shown}"
    );
}

#[test]
fn a_rules_error_names_the_file_and_line() {
    let dir = plugin(
        "categories = [\"c.json\"]",
        &[("c.json", "{\n\"id\": 1 oops\n}".to_owned())],
    );

    let shown = load(dir.path()).to_string();

    assert!(shown.contains("c.json"), "{shown}");
    assert!(shown.contains(":2"), "{shown}");
}

#[test]
fn an_artifact_syntax_error_names_the_file_and_line() {
    let dir = plugin(
        "genres = [\"g.yaml\"]",
        &[("g.yaml", "schema_version: 3\nid: [oops\n".to_owned())],
    );

    let shown = load(dir.path()).to_string();

    assert!(shown.contains("g.yaml"), "{shown}");
    assert!(shown.contains("line"), "{shown}");
}

/// A plugin pattern that scans a long run inside one counted step is refused with a fault that
/// names the construct and its offset, never the pattern (threat-model.md, X1). Only the core
/// plugin built into the binary is trusted: the same file on disk loaded as `Source::Core` is
/// refused too.
#[test]
fn a_pattern_from_disk_is_refused_for_an_unbounded_scan_even_as_core() {
    let pattern = format!("{SENTINEL}[a-z]*(?=[a-z]*)[!?]");
    let rule = format!(
        r#"{{"id": "scan", "name": "n", "message": "m", "match": {{"kind": "pattern", "pattern": "{pattern}"}}, "citation": {{"source": "s"}}}}"#
    );
    let file = category(&rule);
    let dir = plugin("categories = [\"c.json\"]", &[("c.json", file.clone())]);

    let error = load(dir.path());

    let PluginLoadError::Rules { problems } = &error else {
        panic!("a rules error: {error}");
    };
    assert_eq!(
        problems[0].fault,
        slopvac_plugin_loader::RuleFault::UnboundedScan {
            construct: slopvac_rules::ScanConstruct::Lookaround,
            offset: SENTINEL.len() + 6,
        }
    );
    assert!(
        error
            .to_string()
            .contains("repeats one item without a bound"),
        "{error}"
    );
    for text in every_text(&error) {
        assert!(!text.contains(SENTINEL), "{text}");
    }
    let core = plugin_dir("core", "categories = [\"c.json\"]", &[("c.json", file)]);
    let Err(core_error) = LoadedPlugin::load(&DirSource::new(core.path()), Source::Core) else {
        panic!("a core pack from disk is not trusted");
    };
    assert_eq!(
        core_error.code(),
        Some("rules-pattern-unbounded-scan"),
        "{core_error}"
    );
}

/// A rule whose scope does not fit its check keeps the loader's stable code through the plugin
/// error, and the error repeats no authored text.
#[test]
fn a_rule_whose_scope_does_not_fit_its_check_keeps_its_refusal_code() {
    let rule = format!(
        "{{\"id\": \"long\", \"name\": \"{SENTINEL}\", \"message\": \"{SENTINEL}\", \"scope\": \"prose\", \"match\": {{\"kind\": \"structure\", \"check\": \"diagram-label-run-on\"}}, \"citation\": {{\"source\": \"s\"}}}}"
    );
    let dir = plugin("categories = [\"c.json\"]", &[("c.json", category(&rule))]);

    let error = load(dir.path());

    assert!(matches!(error, PluginLoadError::Rules { .. }), "{error}");
    assert_eq!(error.code(), Some("rules-label-check-scope"), "{error}");
    for text in every_text(&error) {
        assert!(!text.contains(SENTINEL), "{text}");
    }
}
