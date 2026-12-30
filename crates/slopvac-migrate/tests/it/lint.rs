//! Before and after findings from the engine.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use crate::support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};
use slopvac_migrate::{
    EngineLinter, Error, Finding, Linter, Options, Phase, RenameTable, command, plan, run,
};
use slopvac_model::PluginId;
use slopvac_rules::{CompileOptions, RuleSet};

/// A tokens rule `stale-figure` on "leverage" that lists the exception `dead-metaphor`.
/// The 2.x id `orwell.stale-figure` is in the rename table.
fn stale_figure() -> Value {
    json!({
        "id": "stale-figure", "name": "n", "message": "Found {match}.", "severity": "warning",
        "match": {"kind": "tokens", "tokens": ["leverage"]},
        "exceptions": [{"name": "dead-metaphor"}],
        "citation": {"source": "s"}
    })
}

/// An engine over one core category `orwell` holding [`stale_figure`].
fn linter() -> EngineLinter {
    linter_with(&[stale_figure()])
}

fn linter_with(rules: &[Value]) -> EngineLinter {
    let category = json!({
        "schema_version": 3, "id": "orwell", "title": "t", "description": "d",
        "rules": rules
    });
    let set = RuleSet::from_sources(
        &PluginId::new("core").unwrap(),
        [(PathBuf::from("orwell.json"), category.to_string())],
        &CompileOptions::default(),
    )
    .unwrap();
    EngineLinter::new(vec![set], Box::new(support::NoConfig))
}

fn write(root: &Path, name: &str, text: &str) {
    let p = root.join(name);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn counts(findings: &[Finding]) -> Vec<(&str, usize)> {
    findings
        .iter()
        .map(|f| (f.rule.as_str(), f.count))
        .collect()
}

#[test]
fn a_2x_bare_id_suppression_holds_on_the_before_side() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "doc.md",
        "<!-- slopvac-allow: rule=orwell.stale-figure reason=dead-metaphor -->\nPlease leverage it.\n\nWe leverage more.\n",
    );
    // The document has no steering block, so the managed block is never written.
    let p = plan(dir.path(), &RenameTable::bundled(), Options::default(), "").unwrap();
    let linter = linter();

    let before = linter
        .lint(dir.path(), Phase::Before, &p.before_overlay(dir.path()))
        .unwrap();
    let after = linter
        .lint(dir.path(), Phase::After, &p.overlay(dir.path()))
        .unwrap();

    // 2.x accepts the bare id, so on both sides it suppresses the paragraph below it and
    // no other, and no side reports it as an invalid suppression.
    assert_eq!(counts(&before), [("core:orwell.stale-figure", 1)]);
    assert_eq!(counts(&after), [("core:orwell.stale-figure", 1)]);
}

/// The comparison reads a selected document in a built-in directory, which its walk holds back,
/// on both sides: the finding in `vendor/a.md` is counted before and after. The document in
/// `node_modules/`, which is not selected, adds none (slopvac-kjzt.17).
#[test]
fn a_selected_document_in_a_held_directory_is_linted_on_both_sides() {
    let dir = tempfile::tempdir().unwrap();
    for doc in ["vendor/a.md", "node_modules/a.md"] {
        write(dir.path(), doc, "Please leverage it.\n");
    }
    let selected = [PathBuf::from("vendor/a.md")];
    let linter = linter();

    let before = linter
        .lint_selected(dir.path(), Phase::Before, &[], &selected)
        .unwrap();
    let after = linter
        .lint_selected(dir.path(), Phase::After, &[], &selected)
        .unwrap();

    assert_eq!(counts(&before), [("core:orwell.stale-figure", 1)]);
    assert_eq!(counts(&after), [("core:orwell.stale-figure", 1)]);
}

#[test]
fn a_2x_suppression_of_a_removed_rule_is_not_a_finding_on_the_before_side() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "doc.md",
        "<!-- slopvac-allow: rule=ste-words.inconsistent-term-for-same-thing reason=r -->\nPlease leverage it.\n",
    );
    let p = plan(dir.path(), &RenameTable::bundled(), Options::default(), "").unwrap();

    let before = linter()
        .lint(dir.path(), Phase::Before, &p.before_overlay(dir.path()))
        .unwrap();

    assert_eq!(counts(&before), [("core:orwell.stale-figure", 1)]);
}

/// A suppression above a paragraph, then a directive of a removed rule on its own line
/// between that paragraph and the next.
const BETWEEN_PARAGRAPHS: &str = "<!-- slopvac-allow: rule=orwell.stale-figure reason=dead-metaphor -->\nPlease leverage it.\n<!-- slopvac-allow: rule=ste-words.inconsistent-term-for-same-thing reason=r -->\nWe leverage more.\n";

#[test]
fn a_removed_rule_directive_keeps_the_paragraph_boundary_on_both_sides() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "doc.md", BETWEEN_PARAGRAPHS);
    let p = plan(dir.path(), &RenameTable::bundled(), Options::default(), "").unwrap();
    let linter = linter();

    let before = linter
        .lint(dir.path(), Phase::Before, &p.before_overlay(dir.path()))
        .unwrap();
    let after = linter
        .lint(dir.path(), Phase::After, &p.overlay(dir.path()))
        .unwrap();

    // The removed-rule directive ends the first paragraph, so the first suppression does
    // not reach the second paragraph, and its finding stays.
    assert_eq!(counts(&before), [("core:orwell.stale-figure", 1)]);
    assert_eq!(counts(&after), [("core:orwell.stale-figure", 1)]);
}

#[test]
fn the_written_file_keeps_the_paragraph_boundary_of_a_removed_rule_directive() {
    let dir = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    write(dir.path(), "doc.md", BETWEEN_PARAGRAPHS);
    let linter = linter();
    let m = command().get_matches_from(["migrate", dir.path().to_str().unwrap(), "--write"]);
    let (mut out, mut err) = (Vec::new(), Vec::new());

    let code = run(&m, &linter, "", cache.path(), &mut out, &mut err);

    assert_eq!(code, 0, "{}", String::from_utf8_lossy(&err));
    // Linted from disk, the migrated file still holds the second paragraph's finding.
    let written = linter.lint(dir.path(), Phase::After, &[]).unwrap();
    assert_eq!(counts(&written), [("core:orwell.stale-figure", 1)]);
}

#[test]
fn a_directive_over_more_than_one_line_does_not_widen_the_suppression_above_it() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "doc.md",
        "<!-- slopvac-allow: rule=core:orwell.stale-figure reason=dead-metaphor -->\n<!-- slopvac-allow: rule=ste-words.inconsistent-term-for-same-thing reason=r\n-->\nPlease leverage it.\n",
    );
    let p = plan(dir.path(), &RenameTable::bundled(), Options::default(), "").unwrap();
    let linter = linter();

    let before = linter
        .lint(dir.path(), Phase::Before, &p.before_overlay(dir.path()))
        .unwrap();
    let after = linter
        .lint(dir.path(), Phase::After, &p.overlay(dir.path()))
        .unwrap();

    // The first directive covers the `-->` line, so the prose keeps its finding. The
    // second directive does not end on its own line, so the engine reports it, as 2.x did.
    let expected = [
        ("core:meta.invalid-suppression", 1),
        ("core:orwell.stale-figure", 1),
    ];
    assert_eq!(counts(&before), expected);
    assert_eq!(counts(&after), expected);
}

#[test]
fn backup_directories_at_any_depth_are_not_linted() {
    for backup in [
        ".slopvac/migrate-backup/20261120T064000Z",
        "nested/.slopvac/migrate-backup/20261120T064000Z",
    ] {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "doc.md", "Please leverage it.\n");
        write(dir.path(), "nested/doc.md", "Please leverage it.\n");
        write(
            dir.path(),
            &format!("{backup}/doc.md"),
            "Please leverage it.\n",
        );

        let before = linter().lint(dir.path(), Phase::Before, &[]).unwrap();

        assert_eq!(
            counts(&before),
            [("core:orwell.stale-figure", 2)],
            "{backup}"
        );
    }
}

#[cfg(unix)]
#[test]
fn an_unreadable_backup_directory_is_never_read() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "doc.md", "Please leverage it.\n");
    write(
        dir.path(),
        ".slopvac/migrate-backup/20261120T064000Z/doc.md",
        "Please leverage it.\n",
    );
    let backup = dir.path().join(".slopvac/migrate-backup");
    fs::set_permissions(&backup, fs::Permissions::from_mode(0o000)).unwrap();

    let before = linter().lint(dir.path(), Phase::Before, &[]);

    fs::set_permissions(&backup, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(counts(&before.unwrap()), [("core:orwell.stale-figure", 1)]);
}

#[test]
fn documents_beside_the_backup_directory_are_linted() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), ".slopvac/doc.md", "Please leverage it.\n");
    write(dir.path(), ".slopvac/other/doc.md", "Please leverage it.\n");

    let before = linter().lint(dir.path(), Phase::Before, &[]).unwrap();

    assert_eq!(counts(&before), [("core:orwell.stale-figure", 2)]);
}

#[test]
fn mdx_prose_is_linted_and_jsx_is_not() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "doc.mdx",
        "import { Note } from './note'\n\nPlease leverage it.\n\n<Note title=\"leverage\" />\n\n{props.leverage}\n",
    );

    let before = linter().lint(dir.path(), Phase::Before, &[]).unwrap();

    // The paragraph counts. The import, the JSX attribute and the expression, which is
    // not a string literal, are code.
    assert_eq!(counts(&before), [("core:orwell.stale-figure", 1)]);
}

#[test]
fn a_warning_that_part_of_the_check_did_not_run_fails_the_lint() {
    // The engine runs only the sentence style of capitalization, so a title-style rule
    // leaves every document with a warning-level unchecked notice.
    let title_case = json!({
        "id": "title-heading", "name": "n", "message": "m", "severity": "warning",
        "match": {"kind": "capitalization", "style": "title"},
        "citation": {"source": "s"}
    });
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "doc.md", "Please leverage it.\n");

    let result = linter_with(&[stale_figure(), title_case]).lint(dir.path(), Phase::Before, &[]);

    let Err(Error::Lint(message)) = result else {
        panic!("expected a lint failure, got {result:?}");
    };
    assert!(message.contains("rule-style-not-implemented"), "{message}");
    assert_eq!(Error::Lint(message).code(), "migrate-lint-failed");
}

/// A [`slopvac_migrate::Configure`] double that gives every document per-document genres and
/// the declared genre `genre`, as the CLI does for a document whose `slopvac:` block names one.
struct Declaring(Option<&'static str>);

impl slopvac_migrate::Configure for Declaring {
    fn check_root(
        &self,
        _root: &Path,
        _config_dir: &Path,
        _config: Option<&str>,
        _layers: &mut slopvac_migrate::Layers<'_>,
    ) -> Result<(), Error> {
        Ok(())
    }

    fn load<'a>(
        &'a self,
        _dir: &Path,
        _config: Option<&str>,
        _layers: &mut slopvac_migrate::Layers<'_>,
    ) -> Result<slopvac_migrate::SettingsOf<'a>, Error> {
        let declared = self.0.map(str::to_owned);
        Ok(Box::new(move |_, _| {
            let mut settings = slopvac_engine::Settings::new(
                slopvac_model::NonEmptyString::new("normal").unwrap(),
                slopvac_model::GenreResult {
                    id: slopvac_model::GenreRef::new("consumer").unwrap(),
                    source: slopvac_model::GenreSource::Default,
                    reasons: Vec::new(),
                },
            );
            settings.genre_assignments = Some(Vec::new());
            Ok(slopvac_migrate::DocumentSettings::new(settings)
                .with_declared_genre(declared.clone()))
        }))
    }
}

/// The document is linted under the genre that its settings say it declares. The genre
/// `change-comms` turns the history rule off, and the default genre `consumer` keeps it at
/// `warning`.
#[rstest::rstest]
#[case::declared_change_comms(Some("change-comms"), 0)]
#[case::no_declaration(None, 1)]
fn the_lint_uses_the_genre_the_settings_declare(
    #[case] declared: Option<&'static str>,
    #[case] expected: usize,
) {
    let history = json!({
        "id": "history-internal-reference", "name": "n", "message": "Found {match}.",
        "severity": "warning",
        "match": {"kind": "tokens", "tokens": ["leverage"]},
        "citation": {"source": "s"}
    });
    let category = json!({
        "schema_version": 3, "id": "docs-discipline", "title": "t", "description": "d",
        "rules": [history]
    });
    let set = RuleSet::from_sources(
        &PluginId::new("core").unwrap(),
        [(PathBuf::from("docs-discipline.json"), category.to_string())],
        &CompileOptions::default(),
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "doc.md", "We leverage it.\n");

    let findings = EngineLinter::new(vec![set], Box::new(Declaring(declared)))
        .lint(dir.path(), Phase::After, &[])
        .unwrap();

    let count = findings
        .iter()
        .find(|f| f.rule == "core:docs-discipline.history-internal-reference")
        .map_or(0, |f| f.count);
    assert_eq!(count, expected, "{findings:?}");
}

/// A deferred linter over the `orwell` category that counts how often its rule sets are built.
fn counting_linter() -> (EngineLinter, Arc<AtomicUsize>) {
    let built = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&built);
    let category = json!({
        "schema_version": 3, "id": "orwell", "title": "t", "description": "d",
        "rules": [stale_figure()]
    });
    let linter = EngineLinter::deferred(
        Box::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            RuleSet::from_sources(
                &PluginId::new("core").unwrap(),
                [(PathBuf::from("orwell.json"), category.to_string())],
                &CompileOptions::default(),
            )
            .map(|set| vec![Arc::new(set)])
            .map_err(|e| Error::Lint(e.to_string()))
        }),
        Box::new(support::NoConfig),
    );
    (linter, built)
}

fn migrate_with(linter: &EngineLinter, root: &Path, flags: &[&str]) -> i32 {
    let cache = tempfile::tempdir().unwrap();
    let mut args = vec!["migrate", root.to_str().unwrap()];
    args.extend_from_slice(flags);
    let m = command().get_matches_from(args);
    run(
        &m,
        linter,
        "",
        cache.path(),
        &mut Vec::new(),
        &mut Vec::new(),
    )
}

#[test]
fn a_restore_builds_no_rule_sets() {
    let dir = tempfile::tempdir().unwrap();
    let (linter, built) = counting_linter();

    migrate_with(&linter, dir.path(), &["--restore"]);

    assert_eq!(built.load(Ordering::SeqCst), 0);
}

#[test]
fn an_empty_plan_builds_no_rule_sets() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "doc.md", "Plain text.\n");
    let (linter, built) = counting_linter();

    assert_eq!(migrate_with(&linter, dir.path(), &[]), 0);

    assert_eq!(built.load(Ordering::SeqCst), 0);
}

#[test]
fn a_plan_that_lints_builds_the_rule_sets_once() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "doc.md", BETWEEN_PARAGRAPHS);
    let (linter, built) = counting_linter();

    assert_eq!(migrate_with(&linter, dir.path(), &[]), 0);

    // The before and after sides share one build.
    assert_eq!(built.load(Ordering::SeqCst), 1);
}

/// A [`slopvac_migrate::Configure`] double that records the root config text each lint hands
/// to `check_root`, and refuses a root config that reads `refuse`.
struct RootRecording(Arc<std::sync::Mutex<Vec<Option<String>>>>);

impl slopvac_migrate::Configure for RootRecording {
    fn check_root(
        &self,
        _root: &Path,
        _config_dir: &Path,
        config: Option<&str>,
        _layers: &mut slopvac_migrate::Layers<'_>,
    ) -> Result<(), Error> {
        self.0.lock().unwrap().push(config.map(str::to_owned));
        if config == Some("refuse") {
            return Err(Error::Lint("root refused".into()));
        }
        Ok(())
    }

    fn load<'a>(
        &'a self,
        dir: &Path,
        config: Option<&str>,
        layers: &mut slopvac_migrate::Layers<'_>,
    ) -> Result<slopvac_migrate::SettingsOf<'a>, Error> {
        support::NoConfig.load(dir, config.filter(|_| false), layers)
    }
}

/// Every document has a nearer config than the root, so no document loads the root config.
/// The lint still checks the root config once per side: the text on disk with no overlay,
/// and the overlay's text when the overlay replaces it. The side that reaches the documents
/// also checks the nested config that covers them.
#[test]
fn the_lint_checks_the_root_config_when_every_document_has_a_nearer_config() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "slopvac.toml", "refuse");
    write(dir.path(), "sub/slopvac.toml", "nested");
    write(dir.path(), "sub/doc.md", "Plain text.\n");
    let set = RuleSet::from_sources(
        &PluginId::new("core").unwrap(),
        [(
            PathBuf::from("orwell.json"),
            json!({
                "schema_version": 3, "id": "orwell", "title": "t", "description": "d",
                "rules": [stale_figure()]
            })
            .to_string(),
        )],
        &CompileOptions::default(),
    )
    .unwrap();
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let linter = EngineLinter::new(vec![set], Box::new(RootRecording(Arc::clone(&seen))));

    let refused = linter.lint(dir.path(), Phase::Before, &[]);
    let overlay = [(dir.path().join("slopvac.toml"), "accept".to_owned())];
    let accepted = linter.lint(dir.path(), Phase::After, &overlay);

    assert!(
        matches!(&refused, Err(Error::Lint(m)) if m == "root refused"),
        "{refused:?}"
    );
    assert!(accepted.is_ok(), "{accepted:?}");
    // The root config on each side, then on the accepted side the nested config that covers
    // the document, which a data-plugin run loads the plugins of.
    assert_eq!(
        *seen.lock().unwrap(),
        [
            Some("refuse".to_owned()),
            Some("accept".to_owned()),
            Some("nested".to_owned())
        ]
    );
}

/// A dangling `slopvac.toml` above the root stops the comparison with the link's name, not a
/// skip to the core defaults.
#[cfg(unix)]
#[test]
fn the_comparison_refuses_a_dangling_config_symlink_above_the_root() {
    let dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("missing.toml", dir.path().join("slopvac.toml")).unwrap();
    write(dir.path(), "sub/doc.md", "Plain text.\n");

    let result = linter().lint(&dir.path().join("sub"), Phase::Before, &[]);

    assert!(
        matches!(&result, Err(e) if e.to_string().contains("<external>/slopvac.toml: this path is a symlink")),
        "{result:?}"
    );
}

/// The comparison lints the documents the plan selected and reads no other: an excluded
/// document that is not UTF-8 does not stop a run whose plan has changes.
#[test]
fn the_comparison_never_reads_an_excluded_document() {
    let dir = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    write(dir.path(), ".slopvac.toml", "exclude = [\"fixtures/**\"]\n");
    write(dir.path(), "doc.md", "Please leverage it.\n");
    fs::create_dir_all(dir.path().join("fixtures")).unwrap();
    fs::write(dir.path().join("fixtures/bad.md"), b"\xff\xfe not UTF-8\n").unwrap();
    let set = RuleSet::from_sources(
        &PluginId::new("core").unwrap(),
        [(
            PathBuf::from("orwell.json"),
            json!({
                "schema_version": 3, "id": "orwell", "title": "t", "description": "d",
                "rules": [stale_figure()]
            })
            .to_string(),
        )],
        &CompileOptions::default(),
    )
    .unwrap();
    let linter = EngineLinter::new(vec![set], Box::new(Declaring(None)));
    let m = command().get_matches_from(["migrate", dir.path().to_str().unwrap()]);
    let (mut out, mut err) = (Vec::new(), Vec::new());

    let code = run(&m, &linter, "", cache.path(), &mut out, &mut err);

    let out = String::from_utf8_lossy(&out);
    assert_eq!(code, 0, "{out}{}", String::from_utf8_lossy(&err));
    assert!(out.contains("slopvac.toml"), "{out}");
}

/// A [`slopvac_migrate::Configure`] double whose one settings group names the terms file
/// `terms.toml` twice: as itself and through the link `alias.toml`. It records whether both
/// names got the same shared text and how many times the file was parsed.
#[cfg(unix)]
#[derive(Clone, Default)]
struct Aliasing {
    shared: Arc<std::sync::atomic::AtomicBool>,
    parses: Arc<AtomicUsize>,
}

#[cfg(unix)]
impl slopvac_migrate::Configure for Aliasing {
    fn check_root(
        &self,
        _root: &Path,
        _config_dir: &Path,
        _config: Option<&str>,
        _layers: &mut slopvac_migrate::Layers<'_>,
    ) -> Result<(), Error> {
        Ok(())
    }

    fn load<'a>(
        &'a self,
        dir: &Path,
        _config: Option<&str>,
        layers: &mut slopvac_migrate::Layers<'_>,
    ) -> Result<slopvac_migrate::SettingsOf<'a>, Error> {
        support::NoConfig.load(dir, None, layers)
    }

    fn engine(
        &self,
        _key: &str,
        _settings: &slopvac_engine::Settings,
        root: &Path,
        read: &dyn Fn(&Path) -> Result<std::rc::Rc<slopvac_migrate::TermsText>, Error>,
    ) -> Result<Option<slopvac_engine::Engine>, Error> {
        let names = [root.join("terms.toml"), root.join("alias.toml")];
        let texts = names
            .iter()
            .map(|name| read(name))
            .collect::<Result<Vec<_>, _>>()?;
        self.shared
            .store(std::rc::Rc::ptr_eq(&texts[0], &texts[1]), Ordering::SeqCst);
        for (name, text) in names.iter().zip(&texts) {
            text.terms(|text| {
                self.parses.fetch_add(1, Ordering::SeqCst);
                slopvac_terms::TermsFile::parse(&name.display().to_string(), text)
            })
            .map_err(|e| Error::Lint(e.to_string()))?;
        }
        Ok(None)
    }
}

/// One settings group that names a terms file through two names shares one copy of its text
/// and parses it once, so a name added through a link costs no second copy of the file.
#[cfg(unix)]
#[test]
fn two_names_of_one_terms_file_in_a_group_share_its_text_and_parse() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "terms.toml",
        "schema_version = 3\nterms = [{ term = \"Zorbfrob\" }]\n",
    );
    std::os::unix::fs::symlink("terms.toml", dir.path().join("alias.toml")).unwrap();
    write(dir.path(), "doc.md", "Plain text.\n");
    let category = json!({
        "schema_version": 3, "id": "orwell", "title": "t", "description": "d",
        "rules": [stale_figure()]
    });
    let set = RuleSet::from_sources(
        &PluginId::new("core").unwrap(),
        [(PathBuf::from("orwell.json"), category.to_string())],
        &CompileOptions::default(),
    )
    .unwrap();
    let configure = Aliasing::default();

    EngineLinter::new(vec![set], Box::new(configure.clone()))
        .lint(dir.path(), Phase::After, &[])
        .unwrap();

    assert!(
        configure.shared.load(Ordering::SeqCst),
        "the two names got two copies of the text"
    );
    assert_eq!(configure.parses.load(Ordering::SeqCst), 1);
}
