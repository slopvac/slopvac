//! The configs the planner reads beyond each directory's own: the files that `extends` entries
//! name, and the config above the migration root. Each is bounded as the planner's own reads
//! are (`docs/contract/config.md`, section 5).
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

#[cfg(unix)]
use slopvac_fs::fork_fence::FencedCommand as _;
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};

use slopvac_migrate::{
    Error, Finding, Limits, Linter, Options, Phase, RenameTable, command, plan, plan_with_limits,
    run,
};

const STEERING: &str = "<!-- slopvac:begin -->\nnew\n<!-- slopvac:end -->\n";
const BAD_DIRECTIVE: &str =
    "<!-- slopvac-allow: rule=prose-craft.no-such-rule reason=x -->\nText\n";

fn write(root: &Path, name: &str, text: &str) {
    let p = root.join(name);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn plan_of(root: &Path) -> Result<slopvac_migrate::Plan, Error> {
    plan(root, &RenameTable::bundled(), Options::default(), STEERING)
}

/// A chain of `extends` far deeper than the loader's depth budget ends in a refusal on a
/// default 2 MiB thread stack: the loader stops at its depth budget, so its recursion is
/// bounded whatever the chain. The plan does not take the config as one that excludes
/// nothing.
#[test]
fn a_deep_extends_chain_is_a_bounded_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let links = 200;
    write(
        dir.path(),
        "slopvac.toml",
        "schema_version = 3\nextends = [\"c1.toml\"]\n",
    );
    for i in 1..links {
        write(
            dir.path(),
            &format!("c{i}.toml"),
            &format!("schema_version = 3\nextends = [\"c{}.toml\"]\n", i + 1),
        );
    }
    write(
        dir.path(),
        &format!("c{links}.toml"),
        "schema_version = 3\nexclude = [\"fixtures/\"]\n",
    );
    write(dir.path(), "fixtures/bad.md", BAD_DIRECTIVE);
    let root = dir.path().to_owned();
    let error = std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || plan_of(&root).map(|p| p.documents))
        .unwrap()
        .join()
        .expect("the refusal returns instead of panicking")
        .expect_err("a chain this deep is refused");
    assert_eq!(error.code(), "migrate-lint-failed");
    assert!(
        error.to_string().contains("config-budget-exceeded"),
        "{error}"
    );
}

/// An `extends` entry that names a file in a nested repository is refused before the file is
/// read. The file is unreadable, so a read would fail and leave a config that excludes nothing.
#[cfg(unix)]
#[test]
fn an_extends_into_a_nested_repository_is_refused_unread() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "slopvac.toml",
        "schema_version = 3\nextends = [\"vendored/base.toml\"]\n",
    );
    fs::create_dir_all(dir.path().join("vendored/.git")).unwrap();
    let base = dir.path().join("vendored/base.toml");
    write(
        dir.path(),
        "vendored/base.toml",
        "schema_version = 3\nexclude = [\"fixtures/\"]\n",
    );
    fs::set_permissions(&base, fs::Permissions::from_mode(0o000)).unwrap();
    write(dir.path(), "fixtures/bad.md", BAD_DIRECTIVE);
    let result = plan_of(dir.path());
    fs::set_permissions(&base, fs::Permissions::from_mode(0o644)).unwrap();
    let error = result.expect_err("the nested file is refused");
    assert_eq!(error.code(), "migrate-unsafe-path");
    assert_eq!(
        error.to_string(),
        "unsafe: vendored/base.toml: lies in a nested repository, which migrate does not enter"
    );
}

/// An `extends` entry that leaves the repository of the project root is refused.
#[test]
fn an_extends_outside_the_repository_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("repo/.git")).unwrap();
    write(
        dir.path(),
        "outside.toml",
        "schema_version = 3\nexclude = [\"fixtures/\"]\n",
    );
    write(
        dir.path(),
        "repo/slopvac.toml",
        "schema_version = 3\nextends = [\"../outside.toml\"]\n",
    );
    write(dir.path(), "repo/fixtures/bad.md", BAD_DIRECTIVE);
    let error = plan_of(&dir.path().join("repo")).expect_err("the outside file is refused");
    assert_eq!(error.code(), "migrate-unsafe-path");
    assert_eq!(
        error.to_string(),
        "unsafe: <external>/outside.toml: lies outside the repository of the project root"
    );
}

/// A link outside the project but inside its repository points above the repository. An
/// `extends` through it is spelled inside the repository but resolves outside, so it is
/// refused before the file is read.
#[cfg(unix)]
#[test]
fn an_extends_spelled_in_the_repository_that_resolves_outside_is_refused() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir_all(top.join("repo/.git")).unwrap();
    std::os::unix::fs::symlink(&top, top.join("repo/up")).unwrap();
    write(
        &top,
        "outside.toml",
        "schema_version = 3\nexclude = [\"fixtures/\"]\n",
    );
    let outside = top.join("outside.toml");
    write(
        &top,
        "repo/proj/slopvac.toml",
        "schema_version = 3\nextends = [\"../up/outside.toml\"]\n",
    );
    write(&top, "repo/proj/fixtures/bad.md", BAD_DIRECTIVE);
    fs::set_permissions(&outside, fs::Permissions::from_mode(0o000)).unwrap();
    let result = plan_of(&top.join("repo/proj"));
    fs::set_permissions(&outside, fs::Permissions::from_mode(0o644)).unwrap();
    let error = result.expect_err("the file outside the repository is refused");
    assert_eq!(error.code(), "migrate-unsafe-path");
    assert_eq!(
        error.to_string(),
        "unsafe: <external>/outside.toml: lies outside the repository of the project root"
    );
}

/// An `extends` spelled through an alias outside the checkout resolves to a file inside it.
/// The bounds apply to the resolved path, so the file is read.
#[cfg(unix)]
#[test]
fn an_extends_spelled_outside_the_repository_that_resolves_inside_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir_all(top.join("repo/.git")).unwrap();
    std::os::unix::fs::symlink(&top, top.join("alias")).unwrap();
    let base = top.join("alias/repo/shared/base.toml");
    write(
        &top,
        "repo/slopvac.toml",
        &format!(
            "schema_version = 3\nextends = [{:?}]\n",
            base.to_str().unwrap()
        ),
    );
    write(
        &top,
        "repo/shared/base.toml",
        "schema_version = 3\nexclude = [\"fixtures/\"]\n",
    );
    write(&top, "repo/fixtures/bad.md", BAD_DIRECTIVE);
    let planned = plan_of(&top.join("repo"));
    assert!(planned.is_ok(), "{:?}", planned.err());
}

/// On a case-insensitive volume, as the macOS temporary directory is, an alias outside the
/// project points to an ancestor of the root spelled in another case. The file it reaches lies
/// in the repository, so the plan reads it: the bounds compare the path in the case on disk.
#[cfg(target_os = "macos")]
#[test]
fn an_extends_through_an_alias_spelled_in_another_case_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir_all(top.join("repo/.git")).unwrap();
    if fs::canonicalize(top.join("REPO")).is_err() {
        eprintln!("skipped: the temporary directory is on a case-sensitive volume");
        return;
    }
    std::os::unix::fs::symlink(top.join("REPO"), top.join("alias")).unwrap();
    let base = top.join("alias/proj/shared/base.toml");
    write(
        &top,
        "repo/proj/slopvac.toml",
        &format!(
            "schema_version = 3\nextends = [{:?}]\n",
            base.to_str().unwrap()
        ),
    );
    write(
        &top,
        "repo/proj/shared/base.toml",
        "schema_version = 3\nexclude = [\"fixtures/\"]\n",
    );
    write(&top, "repo/proj/fixtures/bad.md", BAD_DIRECTIVE);
    let planned = plan_of(&top.join("repo/proj"));
    assert!(planned.is_ok(), "{:?}", planned.err());
}

/// An alias outside the project resolves to an ancestor of the project root, but its target
/// passes through a link inside the project. That hop is refused, and the message names it.
/// The alias sits in the repository, so the path is spelled inside the repository bounds.
#[cfg(unix)]
#[test]
fn an_alias_whose_target_hops_through_an_in_project_link_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir_all(top.join("repo/.git")).unwrap();
    write(&top, "repo/a/proj/base.toml", "schema_version = 3\n");
    std::os::unix::fs::symlink(top.join("repo/a"), top.join("repo/a/proj/hop")).unwrap();
    std::os::unix::fs::symlink(top.join("repo/a/proj/hop"), top.join("repo/ext")).unwrap();
    let base = top.join("repo/ext/proj/base.toml");
    write(
        &top,
        "repo/a/proj/slopvac.toml",
        &format!(
            "schema_version = 3\nextends = [{:?}]\n",
            base.to_str().unwrap()
        ),
    );
    let error = plan_of(&top.join("repo/a/proj")).expect_err("the in-project hop is refused");
    assert_eq!(error.code(), "migrate-lint-failed");
    assert!(
        error.to_string().contains("hop: this path is a symlink"),
        "{error}"
    );
    assert!(!error.to_string().contains("<external>"), "{error}");
}

/// Lint follows a symlinked config and `migrate` does not, so a symlinked config above the
/// root, or a symlinked `extends` file, stops the plan with a message that names the link.
#[cfg(unix)]
#[test]
fn a_symlinked_config_above_the_root_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "real.toml",
        "schema_version = 3\nexclude = [\"sub/fixtures/\"]\n",
    );
    std::os::unix::fs::symlink("real.toml", dir.path().join("slopvac.toml")).unwrap();
    write(dir.path(), "sub/fixtures/bad.md", BAD_DIRECTIVE);
    let error = plan_of(&dir.path().join("sub")).expect_err("the symlink is refused");
    assert_eq!(error.code(), "migrate-lint-failed");
    assert!(
        error
            .to_string()
            .contains("<external>/slopvac.toml: this path is a symlink"),
        "{error}"
    );
}

/// A dangling `slopvac.toml` above the root is refused with the link's name, not skipped.
#[cfg(unix)]
#[test]
fn a_dangling_config_symlink_above_the_root_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("missing.toml", dir.path().join("slopvac.toml")).unwrap();
    write(dir.path(), "sub/fixtures/bad.md", BAD_DIRECTIVE);
    let error = plan_of(&dir.path().join("sub")).expect_err("the dangling link is refused");
    assert_eq!(error.code(), "migrate-lint-failed");
    assert!(
        error
            .to_string()
            .contains("<external>/slopvac.toml: this path is a symlink"),
        "{error}"
    );
}

#[cfg(unix)]
#[test]
fn a_symlinked_extends_file_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "slopvac.toml",
        "schema_version = 3\nextends = [\"link.toml\"]\n",
    );
    write(
        dir.path(),
        "base.toml",
        "schema_version = 3\nexclude = [\"fixtures/\"]\n",
    );
    std::os::unix::fs::symlink("base.toml", dir.path().join("link.toml")).unwrap();
    write(dir.path(), "fixtures/bad.md", BAD_DIRECTIVE);
    let error = plan_of(dir.path()).expect_err("the symlink is refused");
    assert_eq!(error.code(), "migrate-lint-failed");
    assert!(
        error
            .to_string()
            .contains("link.toml: this path is a symlink"),
        "{error}"
    );
}

/// A symlinked `sub/slopvac.toml` is the nearest config for lint, so the plan refuses instead
/// of falling back to the parent config that excludes `sub/**`.
#[cfg(unix)]
#[test]
fn a_symlinked_nested_config_is_refused_not_skipped() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"sub/**\"]\n",
    );
    write(dir.path(), "real.toml", "schema_version = 3\n");
    write(dir.path(), "sub/a.md", BAD_DIRECTIVE);
    std::os::unix::fs::symlink("../real.toml", dir.path().join("sub/slopvac.toml")).unwrap();
    let error = plan_of(dir.path()).expect_err("the symlink is refused");
    assert_eq!(error.code(), "migrate-lint-failed");
    assert!(
        error
            .to_string()
            .contains("sub/slopvac.toml: this path is a symlink"),
        "{error}"
    );
}

/// A symlinked `sub/slopvac.toml` governs the held `sub/vendor/` for lint, which follows it, so
/// the plan refuses it rather than deciding from the root config whether lint opens `vendor/`.
/// The linked config re-includes `vendor/`, and the only document is below it.
#[cfg(unix)]
#[test]
fn a_symlinked_config_that_governs_a_held_directory_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "slopvac.toml", "schema_version = 3\n");
    write(
        dir.path(),
        "shared/reincluding.toml",
        "schema_version = 3\nexclude = [\"!vendor/\"]\n",
    );
    write(dir.path(), "sub/vendor/a.md", BAD_DIRECTIVE);
    std::os::unix::fs::symlink(
        "../shared/reincluding.toml",
        dir.path().join("sub/slopvac.toml"),
    )
    .unwrap();
    let error = plan_of(dir.path()).expect_err("the symlink is refused");
    assert_eq!(error.code(), "migrate-lint-failed");
    assert!(
        error
            .to_string()
            .contains("sub/slopvac.toml: this path is a symlink"),
        "{error}"
    );
}

/// An `extends` entry that is a FIFO is refused without a read that blocks.
#[cfg(unix)]
#[test]
fn a_fifo_extends_is_refused_not_hung() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "slopvac.toml",
        "schema_version = 3\nextends = [\"pipe.toml\"]\n",
    );
    let fifo = dir.path().join("pipe.toml");
    let made = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status_fenced()
        .unwrap();
    assert!(made.success());
    write(dir.path(), "a.md", "Text\n");
    let root = dir.path().to_owned();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(plan_of(&root).map(|p| p.documents));
    });
    let result = rx
        .recv_timeout(std::time::Duration::from_secs(20))
        .expect("the plan must not hang on a FIFO");
    let error = result.expect_err("the FIFO is refused");
    assert_eq!(error.code(), "migrate-unsafe-path");
    assert!(
        error
            .to_string()
            .contains("pipe.toml: is not a regular file"),
        "{error}"
    );
}

/// A capped read refused from the file's size reads no byte of it and is charged nothing: many
/// configs that extend one oversized file stay within a byte budget that their reads would
/// pass at the cap and one byte more each.
#[test]
fn failed_capped_reads_are_charged_what_they_read() {
    let dir = tempfile::tempdir().unwrap();
    let big = format!("# {}\n", "x".repeat(1024 * 1024 + 16));
    write(
        dir.path(),
        "big.toml",
        &format!("schema_version = 3\n{big}"),
    );
    for i in 0..4 {
        write(
            dir.path(),
            &format!("d{i}/slopvac.toml"),
            "schema_version = 3\nextends = [\"../big.toml\"]\n",
        );
        write(dir.path(), &format!("d{i}/a.md"), "Text\n");
    }
    let plan = plan_with_limits(
        dir.path(),
        &RenameTable::bundled(),
        Options::default(),
        STEERING,
        Limits::new(1000, 2 * 1024 * 1024),
    )
    .unwrap();
    let docs: Vec<PathBuf> = (0..4)
        .map(|i| PathBuf::from(format!("d{i}/a.md")))
        .collect();
    assert_eq!(plan.documents, docs);
}

/// A config above the root that is larger than the run's byte budget.
fn huge_parent(dir: &Path) {
    let filler = format!("# {}\n", "x".repeat(200_000));
    write(
        dir,
        "slopvac.toml",
        &format!("schema_version = 3\n{filler}"),
    );
}

fn small_budget(root: &Path) -> Result<slopvac_migrate::Plan, Error> {
    plan_with_limits(
        root,
        &RenameTable::bundled(),
        Options::default(),
        STEERING,
        Limits::new(1000, 50_000),
    )
}

/// A config above the root is read for every document, since its `exclude` reaches each one
/// (`docs/contract/config.md`, section 2, rule 8). A nearer config does not spare its byte cost.
#[test]
fn a_parent_config_that_a_nearer_config_shadows_is_still_read() {
    let dir = tempfile::tempdir().unwrap();
    huge_parent(dir.path());
    write(dir.path(), "sub/.slopvac.toml", "profile = \"strict\"\n");
    write(dir.path(), "sub/a.md", "Text\n");
    let error = small_budget(&dir.path().join("sub")).unwrap_err();
    let Error::RunLimit { path, what, limit } = &error else {
        panic!("{error:?}");
    };
    assert_eq!((*what, *limit), ("bytes", 50_000));
    // The parent config crossed the budget, not the nearer `sub/.slopvac.toml`.
    assert!(
        path.ends_with("/slopvac.toml") && !path.contains("sub/"),
        "{path}"
    );
}

/// A parent config over the per-file cap is refused from its size before any byte is read,
/// so it costs the run nothing: a run whose byte budget is below that cap, and above what the
/// nearer config and the document hold, still plans the document.
#[test]
fn a_parent_config_over_the_cap_costs_the_budget_nothing() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").unwrap();
    fs::File::options()
        .append(true)
        .open(dir.path().join("slopvac.toml"))
        .unwrap()
        .set_len(slopvac_config::MAX_CONFIG_BYTES + 1)
        .unwrap();
    write(dir.path(), "sub/slopvac.toml", "schema_version = 3\n");
    write(dir.path(), "sub/a.md", "Text\n");
    const { assert!(50_000 < slopvac_config::MAX_CONFIG_BYTES) };
    let plan = small_budget(&dir.path().join("sub")).unwrap();
    assert_eq!(plan.documents, [PathBuf::from("a.md")]);
}

/// A parent config that a document needs is charged to the run, and passing the budget stops
/// the plan at that config.
#[test]
fn a_parent_config_that_passes_the_budget_stops_the_plan() {
    let dir = tempfile::tempdir().unwrap();
    huge_parent(dir.path());
    write(dir.path(), "sub/a.md", "Text\n");
    let error = small_budget(&dir.path().join("sub")).unwrap_err();
    let Error::RunLimit { path, what, .. } = &error else {
        panic!("{error:?}");
    };
    assert_eq!(*what, "bytes");
    assert!(path.ends_with("slopvac.toml"), "{path}");
}

/// Records the documents each side of the comparison asks for.
#[derive(Default)]
struct Recording {
    asked: RefCell<Vec<(Phase, Vec<PathBuf>)>>,
}

impl Linter for Recording {
    fn lint(
        &self,
        _root: &Path,
        _phase: Phase,
        _overlay: &[(PathBuf, String)],
    ) -> Result<Vec<Finding>, Error> {
        panic!("the comparison lints the selected documents only");
    }

    fn lint_selected(
        &self,
        _root: &Path,
        phase: Phase,
        _overlay: &[(PathBuf, String)],
        documents: &[PathBuf],
    ) -> Result<Vec<Finding>, Error> {
        self.asked.borrow_mut().push((phase, documents.to_vec()));
        Ok(Vec::new())
    }
}

/// The documents `migrate` selects, and that `slopvac lint` selects after the migration
/// (`crates/slopvac/tests/it/migrate.rs`): the root config excludes `fixtures/`, `vendored/` is
/// a nested repository, and `sub/` has a nearer config that excludes nothing.
const SELECTED: [&str; 3] = ["a.md", "docs/b.md", "sub/e.md"];

/// `migrate` passes the exact selected paths to both sides of the comparison.
#[test]
fn the_command_compares_exactly_the_selected_documents() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), ".slopvac.toml", "exclude = [\"fixtures/\"]\n");
    write(dir.path(), "a.md", "Text\n");
    write(dir.path(), "docs/b.md", "Text\n");
    write(dir.path(), "fixtures/c.md", BAD_DIRECTIVE);
    fs::create_dir_all(dir.path().join("vendored/.git")).unwrap();
    write(dir.path(), "vendored/d.md", BAD_DIRECTIVE);
    write(dir.path(), "sub/.slopvac.toml", "profile = \"strict\"\n");
    write(dir.path(), "sub/e.md", "Text\n");
    let linter = Recording::default();
    let m = command().get_matches_from(["migrate", dir.path().to_str().unwrap()]);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let cache = tempfile::tempdir().unwrap();
    let code = run(&m, &linter, STEERING, cache.path(), &mut out, &mut err);
    assert_eq!(code, 0, "{}", String::from_utf8_lossy(&err));
    let selected: Vec<PathBuf> = SELECTED.iter().map(PathBuf::from).collect();
    let mut asked = linter.asked.into_inner();
    for (_, docs) in &mut asked {
        docs.sort();
    }
    assert_eq!(
        asked,
        [(Phase::Before, selected.clone()), (Phase::After, selected)]
    );
}

/// The `exclude` of an enclosing config drops a document under a nested config before the plan
/// reads it, as lint drops it (`docs/contract/config.md`, section 2, rule 8): a bad directive
/// there does not stop the plan, and the 2.x config beside it still migrates.
#[test]
fn a_root_exclude_drops_a_document_under_a_nested_config_from_the_plan() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"sub/**\"]\n",
    );
    write(dir.path(), "sub/slopvac.toml", "schema_version = 3\n");
    write(dir.path(), "sub/a.md", BAD_DIRECTIVE);
    write(dir.path(), "other/.slopvac.toml", "profile = \"strict\"\n");
    write(dir.path(), "other/doc.md", "Text\n");
    let p = plan_of(dir.path()).unwrap();
    assert_eq!(p.documents, [PathBuf::from("other/doc.md")]);
    let mut changed: Vec<&Path> = p.changes.iter().map(|c| c.path.as_path()).collect();
    changed.sort();
    assert_eq!(
        changed,
        [
            Path::new("other/.slopvac.toml"),
            Path::new("other/slopvac.toml")
        ]
    );
}

/// A repository whose root config excludes `pkg/sub/**`, migrated from `pkg/`: the config above
/// the root excludes a document that its own nearest config does not (`docs/contract/config.md`,
/// section 2, rule 8).
fn excluded_from_above(top: &Path) -> PathBuf {
    fs::create_dir_all(top.join(".git")).unwrap();
    write(
        top,
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"pkg/sub/**\"]\n",
    );
    write(top, "pkg/.slopvac.toml", "profile = \"strict\"\n");
    write(top, "pkg/sub/a.md", BAD_DIRECTIVE);
    write(top, "pkg/b.md", "Text\n");
    top.join("pkg")
}

/// The plan skips a document that a config above the root excludes, so its bad directive
/// cannot stop the migration.
#[test]
fn an_exclude_above_the_root_drops_a_document_from_the_plan() {
    let dir = tempfile::tempdir().unwrap();
    let root = excluded_from_above(&fs::canonicalize(dir.path()).unwrap());
    let p = plan_of(&root).unwrap();
    assert_eq!(p.documents, [PathBuf::from("b.md")]);
}

/// A config whose unknown key holds 33 nested arrays, one level more than the planner parses.
const TOO_DEEP: &str = "schema_version = 3\nfoo = [[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]\n";

/// A repository at `top` whose root config is `above`, with a document under `pkg/`, and under
/// a nearer `pkg/slopvac.toml` when `nearer` holds.
fn under_above(top: &Path, above: &str, nearer: bool) -> PathBuf {
    fs::create_dir_all(top.join(".git")).unwrap();
    write(top, "slopvac.toml", above);
    if nearer {
        write(top, "pkg/slopvac.toml", "schema_version = 3\n");
    }
    write(top, "pkg/a.md", "Text\n");
    top.join("pkg")
}

/// An enclosing config whose own text nests too deep is skipped, as lint skips an enclosing
/// config that fails to load: the plan selects the document that a nearer config covers.
#[test]
fn an_enclosing_config_that_nests_too_deep_is_skipped() {
    assert_eq!(TOO_DEEP.matches('[').count(), 33);
    let dir = tempfile::tempdir().unwrap();
    let root = under_above(&fs::canonicalize(dir.path()).unwrap(), TOO_DEEP, true);
    assert_eq!(plan_of(&root).unwrap().documents, [PathBuf::from("a.md")]);
}

/// The same config as the nearest config of the document stops the plan with the refusal of
/// its key, file and line.
#[test]
fn a_nearest_config_above_the_root_that_nests_too_deep_stops_the_plan() {
    let dir = tempfile::tempdir().unwrap();
    let root = under_above(&fs::canonicalize(dir.path()).unwrap(), TOO_DEEP, false);
    let error = plan_of(&root).unwrap_err();
    let Error::Dropped(dropped) = &error else {
        panic!("{error:?}");
    };
    let found: Vec<_> = dropped
        .iter()
        .map(|d| (d.file.as_path(), d.key.as_str(), d.line))
        .collect();
    assert_eq!(found, [(Path::new("<external>/slopvac.toml"), "tables", 2)]);
}

/// A 2.x config source between the nearer config and the root config ends the walk above the
/// root, as it ends lint's discovery, so the root config's `exclude` does not reach the
/// document; with no such source it does.
#[rstest::rstest]
#[case::dotfile(Some(("a/.slopvac.toml", "profile = \"strict\"\n")), true)]
#[case::pyproject(Some(("a/pyproject.toml", "[tool.slopvac]\nprofile = \"strict\"\n")), true)]
#[case::no_source(None, false)]
fn a_legacy_source_ends_the_walk_above_the_root(
    #[case] legacy: Option<(&str, &str)>,
    #[case] selected: bool,
) {
    let dir = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir_all(top.join(".git")).unwrap();
    write(
        &top,
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"a/b/**\"]\n",
    );
    if let Some((rel, text)) = legacy {
        write(&top, rel, text);
    }
    write(&top, "a/b/slopvac.toml", "schema_version = 3\n");
    write(&top, "a/b/doc.md", "Text\n");
    let documents = plan_of(&top.join("a/b")).unwrap().documents;
    let expected: &[PathBuf] = if selected {
        &[PathBuf::from("doc.md")]
    } else {
        &[]
    };
    assert_eq!(documents, expected);
}
