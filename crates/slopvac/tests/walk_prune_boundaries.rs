//! Which directories a walk leaves out. Only a default directory of `exclude` (`node_modules`,
//! `target` and the rest) is pruned, while the config that governs the walk where it meets one
//! still lists that entry; the walk never opens it, so a config inside is not reached. A
//! pattern the user adds never prunes: each file meets the `exclude` of its own nearest config.
//! A config that fails to load prunes nothing and is reported. `lint` and `validate` agree.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use rstest::rstest;
use serde_json::Value;
use slopvac_cli::engine::{EngineLinter, LintRequest, Linter};
use slopvac_config::validate::{NoContentChecks, Report, validate};
use snapbox::cmd::{Command, cargo_bin};

/// A [`Presets`](slopvac_config::Presets) with no packs, for the in-process `validate` runs.
struct NoPresets;

impl slopvac_config::Presets for NoPresets {
    fn style(&self, _name: &str) -> Option<Vec<slopvac_config::Setting>> {
        None
    }

    fn genre_chain(&self, _name: &str) -> Vec<Vec<slopvac_config::Setting>> {
        Vec::new()
    }

    fn pack_config(&self, _name: &str) -> Option<slopvac_config::PackFile> {
        None
    }
}

/// The code of the bad directive that [`write_bad`] writes.
const DIRECTIVE: &str = "config-unknown-key";

/// Whether a problem's file is a Markdown document rather than a config file.
fn is_document(file: &str) -> bool {
    Path::new(file).extension().is_some_and(|e| e == "md")
}

/// A document with an invalid directive: `validate` names it, and `lint` lists it as read.
fn write_bad(root: &Path, rel: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
    fs::write(path, "<!-- slopvac: kept_doc=code -->\nText.\n").expect("write");
}

fn config(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
    fs::write(path, text).expect("config");
}

/// A temporary project. The `.git` directory ends config discovery at its root, so no config
/// above the temporary directory takes part.
fn repo() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = fs::canonicalize(dir.path()).expect("canonical");
    fs::create_dir(root.join(".git")).expect("git");
    (dir, root)
}

fn command(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(cargo_bin!("slopvac"))
        .current_dir(dir)
        .env("SLOPVAC_OFFLINE", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1")
        .args(args)
        .output()
        .expect("run")
}

/// The document paths `lint <target>` read, from its JSON report.
fn linted(dir: &Path, target: &str) -> BTreeSet<String> {
    let out = command(dir, &["lint", target, "--format", "json"]);
    let json: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("a JSON report ({e}): {out:?}"));
    json["documents"]
        .as_array()
        .expect("documents")
        .iter()
        .map(|d| d["path"].as_str().expect("path").to_owned())
        .map(|p| p.strip_prefix("./").map_or(p.clone(), str::to_owned))
        .collect()
}

/// The typed report of `validate <target>` run from `dir`.
fn report(dir: &Path, target: &str) -> Report {
    validate(
        dir,
        None,
        &[PathBuf::from(target)],
        &NoPresets,
        &NoContentChecks,
    )
}

/// The documents `validate <target>` named. Each carries a bad directive, so each is reported,
/// and nothing else may be: every problem is a document problem.
fn validated(dir: &Path, target: &str) -> BTreeSet<String> {
    let report = report(dir, target);
    let named: BTreeSet<String> = report
        .problems
        .iter()
        .map(|p| p.file.strip_prefix("./").unwrap_or(&p.file).to_owned())
        .collect();
    let want = u8::from(!named.is_empty());
    assert_eq!(report.exit_code(), want, "validate {target}: {report:?}");
    // The bad directive is the only problem: one per document, none from a config file.
    assert!(
        report.problems.len() == named.len()
            && report.problems.iter().all(|p| {
                is_document(&p.file) && p.code.is_some_and(|c| c.as_str() == DIRECTIVE)
            }),
        "validate {target}: only document problems: {report:?}"
    );
    // The command agrees with the library on the exit status.
    let out = command(dir, &["validate", target]);
    assert_eq!(out.status.code(), Some(i32::from(want)), "{out:?}");
    named
}

/// Both commands read `expected` for `target`, which is a path from `dir`.
fn both_read(dir: &Path, target: &str, expected: &[&str]) {
    let want: BTreeSet<String> = expected.iter().map(|p| (*p).to_owned()).collect();
    let (lint, validate) = (linted(dir, target), validated(dir, target));
    assert!(
        lint == want && validate == want,
        "target {target}: lint read {lint:?}, validate read {validate:?}, want {want:?}"
    );
}

/// The directories each command's walk opened, run in-process: `lint` through the engine and
/// `validate` through the library. Both record through the walk crate's test hook.
fn opened(root: &Path) -> [(&'static str, Vec<PathBuf>); 2] {
    let request = LintRequest {
        root: root.to_path_buf(),
        targets: vec![root.to_path_buf()],
        ..LintRequest::default()
    };
    let (outcome, lint) = slopvac_fs::record_opens(|| EngineLinter.lint(&request));
    assert!(
        outcome.incomplete.iter().all(|e| e.code == DIRECTIVE),
        "{:?}",
        outcome.incomplete
    );
    let (report, validate) = slopvac_fs::record_opens(|| report(root, "."));
    assert!(report.exit_code() < 2, "{report:?}");
    [("lint", lint), ("validate", validate)]
}

/// The directories at or below `dirs` among `opened`, relative to `root`.
fn opened_below(root: &Path, opened: &[PathBuf], dirs: &[&str]) -> Vec<String> {
    opened
        .iter()
        .filter_map(|p| {
            let real = fs::canonicalize(p).unwrap_or_else(|_| p.clone());
            let below = real.strip_prefix(root).ok()?.to_path_buf();
            dirs.iter()
                .any(|d| below.starts_with(d))
                .then(|| below.display().to_string())
        })
        .collect()
}

/// A configured repository that keeps the default `exclude`. Neither walk opens a directory at
/// or below `node_modules` or `target`, however deep the tree inside is and whatever it holds.
#[test]
fn a_configured_walk_opens_no_default_directory() {
    let (_dir, root) = repo();
    config(&root, "slopvac.toml", "schema_version = 3\n");
    write_bad(&root, "docs/a.md");
    let defaults = [
        "node_modules",
        "target",
        "docs/node_modules",
        "docs/sub/target",
    ];
    for d in defaults {
        write_bad(&root, &format!("{d}/one/two/three/four/x.md"));
        config(
            &root,
            &format!("{d}/one/slopvac.toml"),
            "schema_version = 3\nexclude = []\n",
        );
        fs::create_dir_all(root.join(d).join("one/two/.git")).expect("git");
    }
    for (command, opened) in opened(&root) {
        let inside = opened_below(&root, &opened, &defaults);
        eprintln!(
            "{command}: opened {} directories, {} at or below the default ones",
            opened.len(),
            inside.len()
        );
        assert_eq!(inside, Vec::<String>::new(), "{command} opened {opened:?}");
        // The hook saw the walk: the root, docs and docs/sub at least. An empty list proves
        // nothing.
        let seen = opened_below(&root, &opened, &["docs"]);
        assert!(
            opened.len() >= 3 && seen.len() >= 2,
            "{command} opened {opened:?}"
        );
    }
    both_read(&root, ".", &["docs/a.md"]);
}

/// A user pattern never prunes: the outer `exclude` covers `docs/**`, and the child config of
/// `docs` (or of `sandbox`) re-admits its files, as before the list became a setting.
#[rstest]
#[case::docs_from_the_root("docs", ".")]
#[case::docs_as_the_target("docs", "docs")]
#[case::sandbox_from_the_root("sandbox", ".")]
#[case::sandbox_as_the_target("sandbox", "sandbox")]
fn a_child_config_governs_a_directory_the_outer_exclude_names(
    #[case] name: &str,
    #[case] target: &str,
) {
    let (_dir, root) = repo();
    config(
        &root,
        "slopvac.toml",
        &format!("schema_version = 3\nexclude = [\"{name}/**\"]\n"),
    );
    config(
        &root,
        &format!("{name}/slopvac.toml"),
        "schema_version = 3\nexclude = []\n",
    );
    write_bad(&root, &format!("{name}/a.md"));
    write_bad(&root, &format!("{name}/deep/b.md"));
    both_read(
        &root,
        target,
        &[&format!("{name}/a.md"), &format!("{name}/deep/b.md")],
    );
}

/// A config inside a default directory is not reached, with a config at the root or with none.
#[rstest]
#[case::configured(Some("schema_version = 3\n"))]
#[case::configless(None)]
fn a_config_inside_a_default_directory_is_not_reached(#[case] outer: Option<&str>) {
    let (_dir, root) = repo();
    if let Some(text) = outer {
        config(&root, "slopvac.toml", text);
    }
    write_bad(&root, "a.md");
    config(
        &root,
        "node_modules/pkg/slopvac.toml",
        "schema_version = 3\nexclude = []\n",
    );
    write_bad(&root, "node_modules/pkg/b.md");
    config(
        &root,
        "target/child/slopvac.toml",
        "schema_version = 3\nexclude = [\n",
    );
    write_bad(&root, "target/a.md");
    write_bad(&root, "target/child/b.md");
    both_read(&root, ".", &["a.md"]);
}

/// A config that sets its own `exclude` extends the default list, so the walk still leaves out
/// every default directory: neither command opens a directory at or below `node_modules` or
/// `target`.
#[rstest]
#[case::a_user_pattern("exclude = [\"drafts/**\"]")]
#[case::an_empty_list("exclude = []")]
fn a_user_exclude_keeps_the_default_directories_closed(#[case] exclude: &str) {
    let (_dir, root) = repo();
    config(
        &root,
        "slopvac.toml",
        &format!("schema_version = 3\n{exclude}\n"),
    );
    write_bad(&root, "a.md");
    write_bad(&root, "drafts/d.md");
    let defaults = ["node_modules", "target"];
    for d in defaults {
        write_bad(&root, &format!("{d}/pkg/x.md"));
    }
    for (command, opened) in opened(&root) {
        let inside = opened_below(&root, &opened, &defaults);
        eprintln!(
            "{exclude}: {command} opened {} directories, {} at or below the default ones",
            opened.len(),
            inside.len()
        );
        assert_eq!(inside, Vec::<String>::new(), "{command} opened {opened:?}");
        assert!(!opened.is_empty(), "{command} opened nothing");
    }
    let expected: &[&str] = if exclude.contains("drafts") {
        &["a.md"]
    } else {
        &["a.md", "drafts/d.md"]
    };
    both_read(&root, ".", expected);
}

/// A `!` pattern that reaches below a default directory makes the walk enter it, as in
/// gitignore. An anchored pattern leaves the other default directories closed. An unanchored
/// one, such as `!node_modules/`, could match a `node_modules` below `target`, so the walk
/// enters `target` too, and reads only what the matcher keeps.
#[rstest]
#[case::every_file("exclude = [\"!node_modules/**\"]", true, &["node_modules/keep/b.md", "node_modules/pkg/a.md"])]
#[case::the_directory("exclude = [\"!node_modules/\"]", false, &["node_modules/keep/b.md", "node_modules/pkg/a.md"])]
#[case::the_anchored_directory("exclude = [\"!/node_modules/\"]", true, &["node_modules/keep/b.md", "node_modules/pkg/a.md"])]
#[case::a_reaching_reinclude(
    "exclude = [\"**/node_modules/**\", \"!node_modules/keep/**\"]",
    true,
    &["node_modules/keep/b.md"]
)]
fn a_config_that_lets_go_of_a_default_directory_walks_it(
    #[case] exclude: &str,
    #[case] target_closed: bool,
    #[case] expected: &[&str],
) {
    let (_dir, root) = repo();
    config(
        &root,
        "slopvac.toml",
        &format!("schema_version = 3\n{exclude}\n"),
    );
    write_bad(&root, "node_modules/pkg/a.md");
    write_bad(&root, "node_modules/keep/b.md");
    write_bad(&root, "target/pkg/c.md");
    for (command, opened) in opened(&root) {
        let inside = opened_below(&root, &opened, &["node_modules"]);
        assert!(
            inside.iter().any(|d| d == "node_modules"),
            "{command} opened {opened:?}"
        );
        let target = opened_below(&root, &opened, &["target"]);
        assert_eq!(
            target.is_empty(),
            target_closed,
            "{command} opened {opened:?}"
        );
    }
    both_read(&root, ".", expected);
}

/// The outer `exclude` covers `sandbox/**`, but `sandbox` is a nested repository with no config.
#[rstest]
#[case::project_root(".")]
#[case::the_directory("sandbox")]
fn a_nested_repository_is_a_boundary_for_the_outer_exclude(#[case] target: &str) {
    let (_dir, root) = repo();
    config(
        &root,
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"sandbox/**\"]\n",
    );
    fs::create_dir_all(root.join("sandbox/.git")).expect("git");
    write_bad(&root, "sandbox/a.md");
    both_read(&root, target, &["sandbox/a.md"]);
}

/// A user pattern does not prune, so a repository or config deep below it still governs.
#[test]
fn a_boundary_deep_below_a_user_excluded_directory_governs() {
    let (_dir, root) = repo();
    config(
        &root,
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"sandbox/**\"]\n",
    );
    fs::create_dir_all(root.join("sandbox/one/two/.git")).expect("git");
    write_bad(&root, "sandbox/one/two/a.md");
    config(
        &root,
        "sandbox/three/slopvac.toml",
        "schema_version = 3\nexclude = []\n",
    );
    write_bad(&root, "sandbox/three/b.md");
    write_bad(&root, "sandbox/c.md");
    both_read(&root, ".", &["sandbox/one/two/a.md", "sandbox/three/b.md"]);
}

/// The gitignore matcher trims trailing whitespace: `!target/keep/** ` re-includes
/// `target/keep`, so the walk enters `target`.
#[test]
fn a_reinclude_with_trailing_whitespace_keeps_its_directory_open() {
    let (_dir, root) = repo();
    config(
        &root,
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"**/target/**\", \"!target/keep/** \"]\n",
    );
    write_bad(&root, "target/keep/a.md");
    write_bad(&root, "target/gone/b.md");
    both_read(&root, ".", &["target/keep/a.md"]);
}

/// The matcher trims trailing whitespace, so `"**/target/** "` is the default entry and still
/// prunes `target`: neither walk opens it.
#[test]
fn a_default_entry_with_trailing_whitespace_still_prunes() {
    let (_dir, root) = repo();
    config(
        &root,
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"**/target/**  \"]\n",
    );
    write_bad(&root, "a.md");
    write_bad(&root, "target/b.md");
    for (command, opened) in opened(&root) {
        let inside = opened_below(&root, &opened, &["target"]);
        assert_eq!(inside, Vec::<String>::new(), "{command} opened {opened:?}");
    }
    both_read(&root, ".", &["a.md"]);
}

/// The problems of a `validate` report that come from a config, as (file, code).
fn config_problems(report: &Report) -> Vec<(String, &'static str)> {
    report
        .problems
        .iter()
        .filter(|p| !is_document(&p.file))
        .map(|p| (p.file.clone(), p.code.map_or("", |c| c.as_str())))
        .collect()
}

/// A config the walk reaches that fails to load prunes nothing and fails the run, whether a
/// document sits below it or not.
#[rstest]
#[case::a_document_inside_its_default_directory(&["pkg/node_modules/a.md"])]
#[case::no_document(&[])]
fn a_malformed_config_reached_by_the_walk_fails_validate(#[case] docs: &[&str]) {
    let (_dir, root) = repo();
    config(&root, "slopvac.toml", "schema_version = 3\n");
    config(
        &root,
        "pkg/slopvac.toml",
        "schema_version = 3\nexclude = [\n",
    );
    for d in docs {
        write_bad(&root, d);
    }
    let report = report(&root, ".");
    assert_eq!(report.exit_code(), 2, "{report:?}");
    let problems = config_problems(&report);
    assert!(
        !problems.is_empty()
            && problems
                .iter()
                .all(|(file, code)| { file.ends_with("slopvac.toml") && *code == "config-parse" }),
        "{report:?}"
    );
    let out = command(&root, &["validate", "."]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
}

/// A target whose config fails to load is reported, even when the default `exclude` would
/// cover every document under it.
#[test]
fn a_failed_target_config_is_reported_and_never_prunes() {
    let (_dir, root) = repo();
    config(
        &root,
        "work/slopvac.toml",
        "schema_version = 3\nexclude = [\n",
    );
    write_bad(&root, "work/apm_modules/a.md");

    let report = report(&root, "work");
    assert_eq!(report.exit_code(), 2, "{report:?}");
    let problems = config_problems(&report);
    assert!(
        problems
            .iter()
            .any(|(file, code)| file.ends_with("slopvac.toml") && *code == "config-parse"),
        "{report:?}"
    );
    let out = command(&root, &["validate", "work"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");

    let out = command(&root, &["lint", "work", "--format", "json"]);
    let json: Value = serde_json::from_slice(&out.stdout).expect("json");
    assert_eq!(out.status.code(), Some(2), "{json}");
    let notices = json["notices"].to_string();
    assert!(notices.contains("work/slopvac.toml"), "{notices}");
}
