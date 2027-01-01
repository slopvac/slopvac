//! The RST adapter against fake interpreters.
//!
//! Each fake is a shell script, so these tests run on Unix. The JSON fixtures under
//! `tests/fixtures/rst` come from the real driver on docutils 0.23.2 (`generate.py`), so the
//! position mapping runs on real docutils output without Python on the test machine.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![allow(
    clippy::allow_attributes_without_reason,
    reason = "TEMPORARY: burn-down in slopvac-8l4.3.50"
)]
#![cfg(unix)]
#![allow(clippy::assert_is_empty, clippy::cloned_ref_to_slice_refs)]

use crate::common;

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::time::Duration;

use slopvac_engine::rst::trust::{OverrideError, SkipReason, Skipped, check_override, discover};
use slopvac_engine::rst::{
    ARGS_BEFORE_DRIVER, DRIVER, INHERITED_ENV, RstAdapter, RstError, RstOptions, RstParse,
    parse_rst, restricted_path,
};
use slopvac_model::Span;
use slopvac_parse::{BlockKind, Container, TokenKind};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/rst");

/// What the probe interpreter saw.
struct Probe {
    argc: String,
    first_args: Vec<String>,
    driver: String,
    env: Vec<(String, String)>,
    cwd: String,
    cwd_entries: String,
}

/// The fake interpreters of one test: the directory that holds them goes with the test.
struct Fakes {
    /// Shared for the life of the test, so no other test writes a script during a launch.
    _launching: std::sync::RwLockReadGuard<'static, ()>,
    dir: tempfile::TempDir,
    probe: Probe,
}

impl Fakes {
    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
}

/// Write an executable script.
fn script(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A tree of links that the override and discovery checks read and nothing runs, so it takes
/// neither script lock. `project` is the project root, `other` a root that holds none of it,
/// and every chain ends at `outside/python3`.
fn trust_links() -> tempfile::TempDir {
    let guard = common::private_dir("rst-links");
    let dir = guard.path();
    for file in ["outside/python3", "project/bin/python3"] {
        let path = dir.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    for made in [
        "other",
        "project/.venv/bin",
        "chain",
        "hop",
        "links",
        "path/file-link",
        "path/dir-link",
        "path/outside",
    ] {
        fs::create_dir_all(dir.join(made)).unwrap();
    }
    let link = |target: &Path, name: &str| symlink(target, dir.join(name)).unwrap();
    // Links inside the project that lead out of it: the repository controls them.
    link(&dir.join("outside/python3"), "project/.venv/bin/python");
    link(&dir.join("outside"), "project/outside");
    // Links outside the project whose chain passes through it and ends outside it: by a file
    // link, by a directory link, by a relative target and by `..`.
    link(&dir.join("project/.venv/bin/python"), "chain/file-link");
    link(&dir.join("project/outside/python3"), "chain/dir-link");
    link(Path::new("../project/.venv/bin/python"), "chain/relative");
    link(
        &dir.join("project/bin/../../outside/python3"),
        "chain/climb",
    );
    // A chain that stays outside the project, a loop, and a link that ends inside.
    link(&dir.join("outside/python3"), "hop/python3");
    link(Path::new("../hop/python3"), "chain/outside");
    link(Path::new("loop-b"), "chain/loop-a");
    link(Path::new("loop-a"), "chain/loop-b");
    link(&dir.join("project/bin/python3"), "links/python3");
    // `PATH` entries outside the project whose `python3` resolves outside it: by a file link
    // through the project, by a directory link through it, as an entry that is a directory
    // link through it, and by a relative chain that stays outside it.
    link(
        &dir.join("project/.venv/bin/python"),
        "path/file-link/python3",
    );
    link(
        &dir.join("project/outside/python3"),
        "path/dir-link/python3",
    );
    link(&dir.join("project/outside"), "path/entry-link");
    link(Path::new("../../hop/python3"), "path/outside/python3");
    guard
}

/// The fixtures of the two tests that see which path the kernel executed.
struct NamedPathFakes {
    /// Shared for the life of the test, as [`Fakes`] holds it.
    _launching: std::sync::RwLockReadGuard<'static, ()>,
    dir: tempfile::TempDir,
}

impl NamedPathFakes {
    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
}

/// An interpreter that records the path it was executed by, a link chain to it that stays
/// outside the project, and one that passes through the project.
fn named_path_fakes() -> NamedPathFakes {
    let guard = common::private_dir("rst-named");
    let writing = common::script_writing();
    let dir = guard.path();
    script(
        &dir.join("argv-bin/python3"),
        &format!(
            "printf '%s' \"$0\" > '{}'\n\
             cat >/dev/null\n\
             printf '{{\"docutils\":\"0.0\",\"nodes\":[]}}'",
            dir.join("argv0").display()
        ),
    );
    fs::create_dir_all(dir.join("hop-outside")).unwrap();
    fs::create_dir_all(dir.join("chain-outside")).unwrap();
    symlink(
        dir.join("argv-bin/python3"),
        dir.join("hop-outside/python3"),
    )
    .unwrap();
    symlink("../hop-outside/python3", dir.join("chain-outside/python3")).unwrap();
    fs::create_dir_all(dir.join("project/.venv/bin")).unwrap();
    fs::create_dir_all(dir.join("chain-inside")).unwrap();
    symlink(
        dir.join("argv-bin/python3"),
        dir.join("project/.venv/bin/python"),
    )
    .unwrap();
    symlink(
        dir.join("project/.venv/bin/python"),
        dir.join("chain-inside/python3"),
    )
    .unwrap();
    drop(writing);
    NamedPathFakes {
        _launching: common::process_launching(),
        dir: guard,
    }
}

/// Every script is written before the test starts a process. A script that is still open
/// for writing when another thread forks cannot be executed (ETXTBSY).
///
/// Builds the fixture scripts. A test keeps one live `Fakes`: it holds the read side
/// of the script lock, so a second one on the same thread would wait forever.
fn fakes() -> Fakes {
    let guard = common::private_dir("rst-fakes");
    let writing = common::script_writing();
    let dir = guard.path().to_owned();
    for entry in fs::read_dir(FIXTURES).unwrap().flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "json") {
            let name = path.file_stem().unwrap().to_str().unwrap();
            script(
                &dir.join(format!("json-{name}")),
                &format!("cat >/dev/null\ncat '{}'", path.display()),
            );
        }
    }
    fs::write(dir.join("bad-shebang"), "#!/no/such/interpreter\n").unwrap();
    fs::set_permissions(dir.join("bad-shebang"), fs::Permissions::from_mode(0o755)).unwrap();
    script(&dir.join("sleeper"), "exec sleep 1000");
    script(
        &dir.join("flood"),
        "cat >/dev/null\nprintf 'xxxxxxxxxxxxxxxxxxxx'",
    );
    script(
        &dir.join("failing"),
        "cat >/dev/null\necho boom >&2\nexit 7",
    );
    script(&dir.join("no-docutils"), "cat >/dev/null\nexit 3");
    script(&dir.join("old-docutils"), "cat >/dev/null\nexit 4");
    script(&dir.join("not-json"), "cat >/dev/null\nprintf '<html>'");
    script(
        &dir.join("probe"),
        "d=$(dirname \"$0\")\n\
         echo $# > \"$d/probe.argc\"\n\
         printf '%s\\n' \"$1\" \"$2\" \"$3\" \"$4\" \"$5\" > \"$d/probe.args\"\n\
         printf '%s' \"$6\" > \"$d/probe.driver\"\n\
         env > \"$d/probe.env\"\n\
         pwd -P > \"$d/probe.cwd\"\n\
         ls -A > \"$d/probe.ls\"\n\
         cat > /dev/null\n\
         printf '{\"docutils\":\"0.0\",\"nodes\":[]}'",
    );
    // Discovery layouts. Probes pass for a script that exits 0.
    script(&dir.join("trusted/python3"), "exit 0");
    script(&dir.join("trusted-python-only/python"), "exit 0");
    script(&dir.join("no-docutils-bin/python3"), "exit 1");
    script(&dir.join("project/bin/python3"), "exit 0");
    script(&dir.join("project/bin/python"), "exit 0");
    script(&dir.join("open/python3"), "exit 0");
    script(
        &dir.join("marker-bin/python3"),
        "touch \"$(dirname \"$0\")/ran\"\nexit 0",
    );
    script(
        &dir.join("marker-bin-b/python3"),
        "touch \"$(dirname \"$0\")/ran\"\nexit 0",
    );
    fs::set_permissions(dir.join("open"), fs::Permissions::from_mode(0o777)).unwrap();
    fs::create_dir_all(dir.join("links")).unwrap();
    symlink(dir.join("project/bin/python3"), dir.join("links/python3")).unwrap();
    fs::create_dir_all(dir.join("empty")).unwrap();

    drop(writing);
    let launching = common::process_launching();
    let mut options = RstOptions::default();
    options.interpreter = Some(dir.join("probe"));
    parse_rst("probe input\n", &options).expect("the probe interpreter runs");
    let text = |name: &str| fs::read_to_string(dir.join(name)).unwrap();
    let probe = Probe {
        argc: text("probe.argc").trim().to_owned(),
        first_args: text("probe.args").lines().map(str::to_owned).collect(),
        driver: text("probe.driver"),
        env: text("probe.env")
            .lines()
            .filter_map(|l| l.split_once('=').map(|(a, b)| (a.to_owned(), b.to_owned())))
            .collect(),
        cwd: text("probe.cwd").trim().to_owned(),
        cwd_entries: text("probe.ls"),
    };
    Fakes {
        _launching: launching,
        dir: guard,
        probe,
    }
}

fn using(interpreter: &Path) -> RstOptions {
    let mut options = RstOptions::default();
    options.interpreter = Some(interpreter.to_owned());
    options
}

fn read_source(name: &str) -> String {
    fs::read_to_string(format!("{FIXTURES}/{name}.rst.in")).unwrap()
}

/// Parse the fixture `name` through its recorded driver output.
fn parse_fixture(name: &str) -> (String, RstParse) {
    let fakes = fakes();
    let source = read_source(name);
    let parsed = parse_rst(&source, &using(&fakes.path(&format!("json-{name}")))).unwrap();
    (source, parsed)
}

fn slice(source: &str, span: Span) -> &str {
    &source[span.start()..span.end()]
}

/// The projected text and the source text of every block that has a projection.
fn prose(source: &str, parsed: &RstParse) -> Vec<(String, String)> {
    parsed
        .document
        .blocks
        .iter()
        .filter_map(|b| {
            b.projection
                .as_ref()
                .map(|p| (p.text().to_owned(), slice(source, b.span).to_owned()))
        })
        .collect()
}

fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items
        .iter()
        .map(|&(a, b)| (a.to_owned(), b.to_owned()))
        .collect()
}

fn path_list(dirs: &[&Path]) -> std::ffi::OsString {
    std::env::join_paths(dirs).unwrap()
}

// --- trust: which interpreter may run ---------------------------------------------------

fn found(search: &std::ffi::OsStr, roots: &[PathBuf]) -> (Option<PathBuf>, Vec<SkipReason>) {
    let result = discover(search, roots, |_| true);
    (
        result.interpreter,
        result.skipped.into_iter().map(|s| s.reason).collect(),
    )
}

#[test]
fn python3_comes_before_python() {
    let fakes = fakes();
    let both = path_list(&[&fakes.path("trusted-python-only"), &fakes.path("trusted")]);
    assert_eq!(found(&both, &[]).0, Some(fakes.path("trusted/python3")));
}

#[test]
fn python_is_used_when_there_is_no_python3() {
    let fakes = fakes();
    let search = path_list(&[&fakes.path("trusted-python-only")]);
    assert_eq!(
        found(&search, &[]).0,
        Some(fakes.path("trusted-python-only/python"))
    );
}

#[test]
fn an_interpreter_without_docutils_is_passed_over() {
    let fakes = fakes();
    let search = path_list(&[&fakes.path("no-docutils-bin"), &fakes.path("trusted")]);
    let result = discover(&search, &[], |p| p != fakes.path("no-docutils-bin/python3"));
    assert_eq!(result.interpreter, Some(fakes.path("trusted/python3")));
    assert_eq!(result.skipped[0].reason, SkipReason::NoDocutils);
}

#[test]
fn an_interpreter_planted_in_the_project_is_never_used() {
    let fakes = fakes();
    let project = fakes.path("project");
    let search = path_list(&[&fakes.path("project/bin")]);
    let (interpreter, reasons) = found(&search, &[project.clone()]);
    assert_eq!(interpreter, None);
    assert_eq!(reasons.len(), 1);
    assert!(matches!(&reasons[0], SkipReason::InsideProject(_)));
}

#[test]
fn a_project_directory_in_front_of_a_trusted_one_loses() {
    let fakes = fakes();
    let search = path_list(&[&fakes.path("project/bin"), &fakes.path("trusted")]);
    let (interpreter, _) = found(&search, &[fakes.path("project")]);
    assert_eq!(interpreter, Some(fakes.path("trusted/python3")));
}

#[test]
fn a_symlink_that_leads_into_the_project_is_not_used() {
    let fakes = fakes();
    let search = path_list(&[&fakes.path("links")]);
    let (interpreter, reasons) = found(&search, &[fakes.path("project")]);
    assert_eq!(interpreter, None);
    assert!(matches!(&reasons[0], SkipReason::InsideProject(_)));
}

/// Discovery takes the override's check of every hop: a `python3` whose `PATH` entry and
/// resolved file both lie outside the project is refused, and never probed, when resolving it
/// passes through the project.
#[test]
fn a_found_link_chain_that_passes_through_the_project_is_refused_unprobed() {
    let links = trust_links();
    let root = links.path().join("project");
    let real_root = fs::canonicalize(&root).unwrap();
    let entries =
        ["path/file-link", "path/dir-link", "path/entry-link"].map(|e| links.path().join(e));
    let mut outcomes = Vec::new();
    let mut expected = Vec::new();
    for entry in entries {
        let candidate = entry.join("python3");
        // Neither endpoint is inside: only the hop between them is.
        assert!(!fs::canonicalize(&entry).unwrap().starts_with(&real_root));
        assert!(
            !fs::canonicalize(&candidate)
                .unwrap()
                .starts_with(&real_root)
        );
        let mut probed = Vec::new();
        let result = discover(&path_list(&[&entry]), &[root.clone()], |p| {
            probed.push(p.to_owned());
            true
        });
        outcomes.push((entry.clone(), result.interpreter, result.skipped, probed));
        let skipped = Skipped {
            path: candidate,
            reason: SkipReason::InsideProject(real_root.clone()),
        };
        expected.push((entry, None, vec![skipped], Vec::new()));
    }
    assert_eq!(outcomes, expected);
}

/// A chain of links that stays outside the project, as `/usr/bin/python3` through
/// `/etc/alternatives`, is probed and found by its path on the search path.
#[test]
fn a_found_link_chain_that_stays_outside_the_project_is_used() {
    let links = trust_links();
    let entry = links.path().join("path/outside");
    let mut probed = Vec::new();
    let result = discover(
        &path_list(&[&entry]),
        &[links.path().join("project")],
        |p| {
            probed.push(p.to_owned());
            true
        },
    );
    assert_eq!(result.interpreter, Some(entry.join("python3")));
    assert_eq!(probed, [entry.join("python3")]);
    assert!(result.skipped.is_empty(), "{:?}", result.skipped);
}

#[test]
fn relative_and_empty_path_entries_are_ignored() {
    let search = std::ffi::OsString::from(":relative/bin:./bin");
    let (interpreter, reasons) = found(&search, &[]);
    assert_eq!(interpreter, None);
    assert_eq!(
        reasons,
        [
            SkipReason::EmptyEntry,
            SkipReason::RelativeEntry,
            SkipReason::RelativeEntry
        ]
    );
}

#[test]
fn a_world_writable_directory_is_not_trusted() {
    let fakes = fakes();
    let search = path_list(&[&fakes.path("open")]);
    let (interpreter, reasons) = found(&search, &[]);
    assert_eq!(interpreter, None);
    assert_eq!(reasons, [SkipReason::WorldWritable]);
}

#[test]
fn an_override_outside_the_project_is_accepted() {
    let fakes = fakes();
    let path = fakes.path("trusted/python3");
    assert_eq!(check_override(&path, &[fakes.path("project")]), Ok(path));
}

#[test]
fn an_override_must_be_absolute() {
    assert_eq!(
        check_override(Path::new("python3"), &[]),
        Err(OverrideError::NotAbsolute)
    );
}

#[test]
fn an_override_inside_the_project_is_refused() {
    let fakes = fakes();
    let result = check_override(&fakes.path("project/bin/python3"), &[fakes.path("project")]);
    assert!(
        matches!(result, Err(OverrideError::InsideProject(_))),
        "{result:?}"
    );
}

#[test]
fn an_override_that_is_not_executable_is_refused() {
    let fakes = fakes();
    assert_eq!(
        check_override(&fakes.path("empty"), &[]),
        Err(OverrideError::NotExecutable)
    );
}

#[test]
fn an_override_through_a_link_inside_the_project_is_refused() {
    let links = trust_links();
    let root = links.path().join("project");
    for named in ["project/.venv/bin/python", "project/outside/python3"] {
        let named = links.path().join(named);
        let result = check_override(&named, &[root.clone()]);
        assert!(
            matches!(result, Err(OverrideError::InsideProject(_))),
            "{}: {result:?}",
            named.display()
        );
    }
}

#[test]
fn an_override_whose_link_chain_passes_through_the_project_is_refused() {
    let links = trust_links();
    let root = links.path().join("project");
    let real_root = fs::canonicalize(&root).unwrap();
    for named in [
        "chain/file-link",
        "chain/dir-link",
        "chain/relative",
        "chain/climb",
    ] {
        let named = links.path().join(named);
        // Neither the file it resolves to nor a directory on the named path is inside.
        assert!(!fs::canonicalize(&named).unwrap().starts_with(&real_root));
        let result = check_override(&named, &[root.clone()]);
        assert_eq!(
            result,
            Err(OverrideError::InsideProject(real_root.clone())),
            "{}",
            named.display()
        );
    }
}

#[test]
fn an_override_chain_is_refused_by_a_project_root_listed_after_one_it_misses() {
    let links = trust_links();
    let roots = [links.path().join("other"), links.path().join("project")];
    assert_eq!(
        check_override(&links.path().join("chain/file-link"), &roots),
        Err(OverrideError::InsideProject(
            fs::canonicalize(&roots[1]).unwrap()
        ))
    );
}

#[test]
fn an_override_whose_link_chain_stays_outside_the_project_is_accepted() {
    let links = trust_links();
    let named = links.path().join("chain/outside");
    assert_eq!(
        check_override(&named, &[links.path().join("project")]),
        Ok(named)
    );
}

#[test]
fn an_override_in_a_link_loop_is_not_executable() {
    let links = trust_links();
    assert_eq!(
        check_override(
            &links.path().join("chain/loop-a"),
            &[links.path().join("project")]
        ),
        Err(OverrideError::NotExecutable)
    );
}

#[test]
fn an_override_link_outside_the_project_that_resolves_into_it_is_refused() {
    let links = trust_links();
    let result = check_override(
        &links.path().join("links/python3"),
        &[links.path().join("project")],
    );
    assert!(
        matches!(result, Err(OverrideError::InsideProject(_))),
        "{result:?}"
    );
}

#[test]
fn an_override_that_leaves_the_project_by_dot_dot_is_refused() {
    let links = trust_links();
    let result = check_override(
        &links.path().join("project/../outside/python3"),
        &[links.path().join("project")],
    );
    assert!(
        matches!(result, Err(OverrideError::InsideProject(_))),
        "{result:?}"
    );
}

/// The override runs by the path as named, which a virtual environment needs to find its
/// `pyvenv.cfg`, and runs at all only when no hop of its link chain is inside the project.
#[test]
fn an_override_link_chain_runs_by_its_named_path_only_when_every_hop_is_outside_the_project() {
    let fakes = named_path_fakes();
    let mut options = using(&fakes.path("chain-inside/python3"));
    options.project_roots = vec![fakes.path("project")];
    let error = parse_rst("text\n", &options).unwrap_err();
    assert!(error.is_missing(), "{error}");
    assert!(!fakes.path("argv0").exists(), "a refused chain ran");
    let named = fakes.path("chain-outside/python3");
    options.interpreter = Some(named.clone());
    parse_rst("text\n", &options).expect("the named interpreter runs");
    let executed = fs::read_to_string(fakes.path("argv0")).expect("it ran");
    assert_eq!(PathBuf::from(executed), named);
}

#[test]
fn a_found_interpreter_runs_by_its_path_on_the_search_path() {
    let fakes = named_path_fakes();
    let mut options = RstOptions::default();
    options.search_path = Some(path_list(&[&fakes.path("hop-outside")]));
    options.project_roots = vec![fakes.path("project")];
    parse_rst("text\n", &options).expect("the found interpreter runs");
    let executed = fs::read_to_string(fakes.path("argv0")).expect("it ran");
    assert_eq!(PathBuf::from(executed), fakes.path("hop-outside/python3"));
}

#[test]
fn a_planted_interpreter_leaves_the_adapter_without_a_converter() {
    let fakes = fakes();
    let mut options = RstOptions::default();
    options.search_path = Some(path_list(&[&fakes.path("project/bin")]));
    options.project_roots = vec![fakes.path("project")];
    let error = parse_rst("text\n", &options).unwrap_err();
    assert!(error.is_missing(), "{error}");
    assert!(error.to_string().contains("inside the project"), "{error}");
}

#[test]
fn a_missing_interpreter_names_the_3x_remedy() {
    let fakes = fakes();
    let mut options = RstOptions::default();
    options.search_path = Some(path_list(&[&fakes.path("empty")]));
    let error = parse_rst("Title\n=====\n", &options).unwrap_err();
    assert!(error.is_missing());
    let message = error.message(&[Path::new("docs/a.rst"), Path::new("docs/b.rst")]);
    assert!(
        message.starts_with("RST target(s) skipped (docs/a.rst, docs/b.rst): "),
        "{message}"
    );
    assert!(message.contains("docutils 0.21 or later"), "{message}");
    assert!(message.contains("SLOPVAC_RST_CONVERTER"), "{message}");
    assert!(!message.contains("rst2html"), "{message}");
}

#[test]
fn an_interpreter_without_docutils_is_a_missing_converter() {
    let fakes = fakes();
    let error = parse_rst("text\n", &using(&fakes.path("no-docutils"))).unwrap_err();
    assert!(error.is_missing(), "{error}");
    let error = parse_rst("text\n", &using(&fakes.path("old-docutils"))).unwrap_err();
    assert!(error.to_string().contains("older than 0.21"), "{error}");
}

#[test]
fn the_adapter_resolves_the_interpreter_once() {
    let fakes = fakes();
    let adapter = RstAdapter::new(using(&fakes.path("json-sections")));
    let first = adapter.interpreter().unwrap().to_owned();
    assert_eq!(adapter.interpreter().unwrap(), first);
    assert_eq!(first, fakes.path("json-sections"));
}

// --- the process --------------------------------------------------------------------------

#[test]
fn the_interpreter_gets_exactly_the_fixed_arguments() {
    let fakes = fakes();
    let probe = &fakes.probe;
    assert_eq!(probe.argc, "6");
    assert_eq!(probe.first_args, ["-E", "-B", "-X", "utf8", "-c"]);
    assert_eq!(probe.first_args, ARGS_BEFORE_DRIVER);
    assert_eq!(probe.driver, DRIVER);
}

#[test]
fn the_driver_turns_off_file_insertion_and_raw() {
    for needle in [
        "file_insertion_enabled = False",
        "raw_enabled = False",
        "_disable_config = True",
        "report_level = 5",
    ] {
        assert!(DRIVER.contains(needle), "missing {needle}");
    }
}

#[test]
fn the_interpreter_cannot_read_a_docutils_conf() {
    let fakes = fakes();
    let value = fakes
        .probe
        .env
        .iter()
        .find(|(n, _)| n == "DOCUTILSCONFIG")
        .map(|(_, v)| v.as_str());
    assert_eq!(value, Some("/dev/null"));
}

#[test]
fn the_interpreter_inherits_only_listed_variables() {
    let fakes = fakes();
    let mut allowed: Vec<&str> = INHERITED_ENV.to_vec();
    // Set by the adapter, and by the shell that runs the script.
    allowed.extend(["PATH", "DOCUTILSCONFIG", "PWD", "OLDPWD", "SHLVL", "_"]);
    let unexpected: Vec<_> = fakes
        .probe
        .env
        .iter()
        .map(|(n, _)| n.as_str())
        .filter(|n| !allowed.contains(n))
        .collect();
    assert!(
        unexpected.is_empty(),
        "unexpected variables: {unexpected:?}"
    );
}

#[test]
fn the_child_path_holds_only_the_interpreter_directory_and_system_directories() {
    let fakes = fakes();
    let dir = fakes.dir.path().to_owned();
    let value = fakes
        .probe
        .env
        .iter()
        .find(|(n, _)| n == "PATH")
        .map(|(_, v)| v.clone())
        .unwrap();
    assert_eq!(value, format!("{}:/usr/bin:/bin", dir.display()));
    assert_eq!(
        restricted_path(&dir.join("probe")),
        std::ffi::OsString::from(value)
    );
}

#[test]
fn the_interpreter_runs_in_an_empty_private_directory_that_is_removed_after() {
    let fakes = fakes();
    let probe = &fakes.probe;
    assert_eq!(probe.cwd_entries, "");
    let cwd = Path::new(&probe.cwd);
    assert!(!cwd.starts_with(env!("CARGO_MANIFEST_DIR")));
    assert!(!cwd.exists(), "{} was not removed", cwd.display());
}

#[test]
fn the_document_goes_to_stdin_without_its_bom() {
    let fakes = fakes();
    let source = format!("\u{feff}{}", read_source("sections"));
    let parsed = parse_rst(&source, &using(&fakes.path("json-sections"))).unwrap();
    // The recorded lines are the same, and offsets count the three BOM bytes.
    assert_eq!(parsed.document.blocks[0].span.start(), 3);
    assert_eq!(
        slice(&source, parsed.document.blocks[0].span),
        "Release notes"
    );
}

#[test]
fn an_interpreter_that_blocks_is_stopped_at_the_timeout() {
    let fakes = fakes();
    let mut options = using(&fakes.path("sleeper"));
    options.timeout = Duration::from_millis(200);
    let error = parse_rst("text\n", &options).unwrap_err();
    assert!(matches!(error, RstError::Timeout { .. }), "{error}");
}

#[test]
fn output_over_the_cap_is_refused() {
    let fakes = fakes();
    let mut options = using(&fakes.path("flood"));
    options.max_output_bytes = 10;
    let error = parse_rst("text\n", &options).unwrap_err();
    assert!(
        matches!(error, RstError::OutputTooLarge { limit: 10, .. }),
        "{error}"
    );
}

#[test]
fn a_failing_interpreter_reports_status_and_stderr() {
    let fakes = fakes();
    match parse_rst("text\n", &using(&fakes.path("failing"))).unwrap_err() {
        RstError::Failed { status, stderr, .. } => {
            assert_eq!(status, "exit status 7");
            assert_eq!(stderr, "boom");
        }
        other => panic!("unexpected error: {other}"),
    }
}

#[test]
fn output_that_is_not_json_is_refused() {
    let fakes = fakes();
    let error = parse_rst("text\n", &using(&fakes.path("not-json"))).unwrap_err();
    assert!(matches!(error, RstError::InvalidOutput { .. }), "{error}");
}

#[test]
fn an_interpreter_that_cannot_start_is_an_error() {
    let fakes = fakes();
    let error = parse_rst("text\n", &using(&fakes.path("bad-shebang"))).unwrap_err();
    assert!(matches!(error, RstError::Spawn { .. }), "{error}");
}

#[test]
fn an_override_that_does_not_exist_is_a_missing_converter_that_says_so() {
    let fakes = fakes();
    let error = parse_rst("text\n", &using(&fakes.path("no-such-interpreter"))).unwrap_err();
    assert!(error.is_missing(), "{error}");
    assert!(
        error
            .to_string()
            .contains("SLOPVAC_RST_CONVERTER is unusable"),
        "{error}"
    );
}

#[test]
fn the_result_names_the_interpreter_and_docutils() {
    let fakes = fakes();
    let interpreter = fakes.path("json-sections");
    let parsed = parse_rst(&read_source("sections"), &using(&interpreter)).unwrap();
    assert_eq!(parsed.interpreter, interpreter);
    assert_eq!(parsed.docutils, "0.23.2");
}

// --- mapping on docutils output ----------------------------------------------------------

#[test]
fn sections_map_to_the_source_text() {
    let (source, parsed) = parse_fixture("sections");
    let paragraph = source.split("\n\n").nth(1).unwrap().trim_end().to_owned();
    assert_eq!(
        prose(&source, &parsed),
        vec![
            ("Release notes".to_owned(), "Release notes".to_owned()),
            (
                "Welcome to the new release. It is very fast, and \0 is its default. \
                 Escaped *stars* stay literal."
                    .to_owned(),
                paragraph
            ),
            ("Install".to_owned(), "Install".to_owned()),
            (
                "Run the installer, then restart the service.".to_owned(),
                "Run the installer, then restart the service.".to_owned()
            ),
        ]
    );
    let levels: Vec<_> = parsed
        .document
        .blocks
        .iter()
        .filter_map(|b| match b.kind {
            BlockKind::Heading { level } => Some(level),
            _ => None,
        })
        .collect();
    assert_eq!(levels, [1, 2]);
    assert!(parsed.notices.is_empty());
}

#[test]
fn emphasis_markers_stay_outside_the_word_span() {
    let (source, parsed) = parse_fixture("sections");
    let projection = parsed.document.blocks[1].projection.as_ref().unwrap();
    for (word, expected) in [("new", "new"), ("very", "very")] {
        let at = projection.text().find(word).unwrap();
        let span = projection.span_for_bytes(at, at + word.len());
        assert_eq!(slice(&source, span), expected, "{word}");
    }
}

#[test]
fn a_backslash_escape_maps_to_the_backslash_and_the_character() {
    let (source, parsed) = parse_fixture("sections");
    let projection = parsed.document.blocks[1].projection.as_ref().unwrap();
    let at = projection.text().find("*stars*").unwrap();
    let span = projection.span_for_bytes(at, at + "*stars*".len());
    assert_eq!(slice(&source, span), "\\*stars\\*");
    let escapes: Vec<_> = projection
        .tokens()
        .iter()
        .filter(|t| t.kind == TokenKind::Backslash)
        .map(|t| slice(&source, t.src))
        .collect();
    assert_eq!(escapes, ["\\*", "\\*"]);
}

#[test]
fn an_inline_literal_is_a_masked_code_span() {
    let (source, parsed) = parse_fixture("sections");
    let spans: Vec<_> = parsed
        .document
        .code_spans
        .iter()
        .map(|&s| slice(&source, s))
        .collect();
    assert_eq!(spans, ["``fast_path``"]);
    let projection = parsed.document.blocks[1].projection.as_ref().unwrap();
    let at = projection.text().find('\0').unwrap();
    assert_eq!(
        slice(&source, projection.span_for_bytes(at, at + 1)),
        "``fast_path``"
    );
}

#[test]
fn lists_map_each_item_and_know_their_containers() {
    let (source, parsed) = parse_fixture("lists");
    assert_eq!(
        prose(&source, &parsed),
        pairs(&[
            ("Checklist", "Checklist"),
            (
                "First item has emphasis and continues here.",
                "First item has *emphasis*\n  and continues here."
            ),
            ("Second item.", "Second item."),
            ("Numbered one.", "Numbered one."),
            ("Numbered two.", "Numbered two."),
            ("term", "term"),
            ("The definition of the term.", "The definition of the term."),
        ])
    );
    let blocks = &parsed.document.blocks;
    assert_eq!(
        blocks[1].containers,
        [Container::ListItem {
            ordered: false,
            depth: 1
        }]
    );
    assert_eq!(
        blocks[3].containers,
        [Container::ListItem {
            ordered: true,
            depth: 1
        }]
    );
    assert!(blocks[0].containers.is_empty());
}

#[test]
fn literal_blocks_and_directives_map_to_their_lines() {
    let (source, parsed) = parse_fixture("blocks");
    assert_eq!(
        prose(&source, &parsed),
        pairs(&[
            ("Examples", "Examples"),
            ("Call it like this:", "Call it like this:"),
            ("Then read the output.", "Then read the output."),
            (
                "Keep the directive body in mind.",
                "Keep the directive body in mind."
            ),
        ])
    );
    let code: Vec<_> = parsed
        .document
        .blocks
        .iter()
        .filter_map(|b| match &b.kind {
            BlockKind::CodeBlock { body, lang, .. } => Some((slice(&source, *body), lang.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        code,
        [
            ("    run --fast\n    run --slow", None),
            ("   print(\"hello\")", Some("python".to_owned())),
        ]
    );
}

#[test]
fn table_cells_map_to_their_text_with_row_and_column() {
    let (source, parsed) = parse_fixture("table");
    let cells: Vec<_> = parsed
        .document
        .blocks
        .iter()
        .filter_map(|b| match b.kind {
            BlockKind::TableCell { row, column } => Some((row, column, slice(&source, b.span))),
            _ => None,
        })
        .collect();
    assert_eq!(
        cells,
        [
            (0, 0, "Flag"),
            (0, 1, "Meaning"),
            (1, 0, "-q"),
            (1, 1, "Quiet mode"),
            (2, 0, "-v"),
            (2, 1, "Verbose mode"),
        ]
    );
}

#[test]
fn a_contents_directive_adds_no_prose_and_the_titles_map_where_they_are_written() {
    let (source, parsed) = parse_fixture("contents");
    assert_eq!(
        prose(&source, &parsed),
        pairs(&[
            ("Guide", "Guide"),
            ("Setup", "Setup"),
            ("Setup comes first.", "Setup comes first."),
            ("Usage", "Usage"),
            ("Usage comes second.", "Usage comes second."),
        ])
    );
    assert_eq!(
        parsed.document.blocks[1].span.start(),
        source.find("Setup\n-----").unwrap()
    );
}

#[test]
fn include_and_raw_directives_leave_no_content() {
    let (source, parsed) = parse_fixture("inserted");
    let texts: Vec<_> = prose(&source, &parsed).into_iter().map(|p| p.0).collect();
    assert_eq!(texts, ["Safe", "Before the include.", "After the include."]);
}

// --- regressions from the first review ----------------------------------------------------

#[test]
fn a_comment_that_repeats_a_paragraph_does_not_take_its_position() {
    let (source, parsed) = parse_fixture("comment-repeat");
    let phrase = "The deployment guide covers installation.";
    let starts: Vec<_> = parsed
        .document
        .blocks
        .iter()
        .skip(1)
        .map(|b| (b.span.start(), slice(&source, b.span)))
        .collect();
    assert_eq!(
        starts,
        [
            (source.find(phrase).unwrap(), phrase),
            (source.rfind(phrase).unwrap(), phrase),
        ]
    );
    assert_ne!(starts[0].0, starts[1].0);
}

#[test]
fn an_admonition_title_does_not_take_the_body_position() {
    let (source, parsed) = parse_fixture("admonition");
    let kinds: Vec<_> = parsed
        .document
        .blocks
        .iter()
        .map(|b| match &b.kind {
            BlockKind::Admonition(a) => format!("admonition:{}:{:?}", a.kind, a.title),
            _ => "other".to_owned(),
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "other",
            "admonition:admonition:Some(\"Read this first\")",
            "other",
            "admonition:note:None",
            "other",
        ]
    );
    let body = &parsed.document.blocks[2];
    assert_eq!(
        body.span.start(),
        source.find("Read this first, then").unwrap()
    );
    assert_eq!(
        slice(&source, body.span),
        "Read this first, then continue with the guide."
    );
    let inline = &parsed.document.blocks[4];
    assert_eq!(
        slice(&source, inline.span),
        "The note body says read this first too."
    );
}

#[test]
fn link_punctuation_roles_and_references_keep_their_prose() {
    let (source, parsed) = parse_fixture("links");
    let blocks = prose(&source, &parsed);
    assert_eq!(
        blocks[1].0,
        "See the guide, then another one, and read more. Footnote ref and stress, plus inside \
         prose."
    );
    let projection = parsed.document.blocks[1].projection.as_ref().unwrap();
    for (word, expected) in [
        ("the guide", "the guide"),
        ("another one", "another one"),
        ("stress", "stress"),
        ("read more.", "read more."),
    ] {
        let at = projection.text().find(word).unwrap();
        let span = projection.span_for_bytes(at, at + word.len());
        assert_eq!(slice(&source, span), expected, "{word}");
    }
}

#[test]
fn a_paragraph_of_only_literals_keeps_its_code_spans() {
    let (source, parsed) = parse_fixture("links");
    let literal_only: Vec<_> = prose(&source, &parsed)
        .into_iter()
        .filter(|p| {
            p.0.chars()
                .all(|c| c == '\0' || c == ' ' || c == 'a' || c == 'n' || c == 'd')
        })
        .collect();
    assert_eq!(
        literal_only,
        pairs(&[
            ("\0", "``solo_code``"),
            ("\0 and \0", "``one_code`` and ``two_code``"),
        ])
    );
    let codes: Vec<_> = parsed
        .document
        .code_spans
        .iter()
        .map(|&s| slice(&source, s))
        .collect();
    assert_eq!(codes, ["``solo_code``", "``one_code``", "``two_code``"]);
}

#[test]
fn prose_after_a_comment_longer_than_16_kib_is_still_found() {
    let (source, parsed) = parse_fixture("long-comment");
    assert!(source.len() > 20_000);
    assert_eq!(
        prose(&source, &parsed),
        pairs(&[(
            "Real prose after the long comment.",
            "Real prose after the long comment."
        )])
    );
    assert_eq!(
        parsed.document.blocks[0].span.start(),
        source.rfind("Real prose").unwrap()
    );
}

// --- round 2: boundaries, tables, generated text -------------------------------------------

#[test]
fn without_project_boundaries_nothing_on_the_path_is_run() {
    let fakes = fakes();
    // A trusted-looking directory, but the adapter does not know where the project is.
    let marker = fakes.path("marker-bin/ran");
    let _ = fs::remove_file(&marker);
    let mut options = RstOptions::default();
    options.search_path = Some(path_list(&[&fakes.path("marker-bin")]));
    let error = parse_rst("text\n", &options).unwrap_err();
    assert!(error.is_missing(), "{error}");
    assert!(error.to_string().contains("project"), "{error}");
    assert!(
        !marker.exists(),
        "the interpreter ran before the boundaries were known"
    );
}

#[test]
fn with_boundaries_the_same_search_path_runs_the_probe() {
    let fakes = fakes();
    let marker = fakes.path("marker-bin-b/ran");
    let mut options = RstOptions::default();
    options.search_path = Some(path_list(&[&fakes.path("marker-bin-b")]));
    options.project_roots = vec![fakes.path("empty")];
    let _ = parse_rst("text\n", &options);
    assert!(marker.exists(), "the probe did not run");
    let _ = fs::remove_file(&marker);
}

#[test]
fn table_cells_with_the_same_text_keep_their_own_columns() {
    let (source, parsed) = parse_fixture("table-repeat");
    let cells: Vec<_> = parsed
        .document
        .blocks
        .iter()
        .filter_map(|b| match b.kind {
            BlockKind::TableCell { row, column } => {
                Some((row, column, b.span.start(), slice(&source, b.span)))
            }
            _ => None,
        })
        .collect();
    let line_start = |needle: &str| source.find(needle).unwrap();
    let first = line_start("| Same words | Same words |");
    let other = line_start("| Other      | Same words |");
    let grid: Vec<_> = cells.iter().take(4).copied().collect();
    assert_eq!(
        grid,
        [
            (0, 0, first + 2, "Same words"),
            (0, 1, first + 15, "Same words"),
            (1, 0, other + 2, "Other"),
            (1, 1, other + 15, "Same words |\n|            | continued"),
        ]
    );
    let simple: Vec<_> = cells.iter().skip(4).map(|c| (c.0, c.1, c.3)).collect();
    assert_eq!(
        simple,
        [
            (0, 0, "Left"),
            (0, 1, "Left"),
            (1, 0, "Alpha"),
            (1, 1, "Beta")
        ]
    );
    let left = line_start("Left       Left");
    assert_eq!([cells[4].2, cells[5].2], [left, left + 11]);
}

#[test]
fn a_table_is_a_block_that_covers_its_cells_and_borders() {
    let (source, parsed) = parse_fixture("table-repeat");
    let tables: Vec<_> = parsed
        .document
        .blocks
        .iter()
        .filter(|b| b.kind == BlockKind::Table)
        .map(|b| slice(&source, b.span))
        .collect();
    assert_eq!(tables.len(), 2);
    assert!(
        tables[0].starts_with("+----") && tables[0].ends_with("----+"),
        "{}",
        tables[0]
    );
    assert!(
        tables[1].starts_with("=====") && tables[1].ends_with("====="),
        "{}",
        tables[1]
    );
    assert_eq!(parsed.document.blocks[1].kind, BlockKind::Table);
}

#[test]
fn a_contents_directive_leaves_no_notice() {
    let (_, parsed) = parse_fixture("contents");
    assert_eq!(parsed.notices, []);
}

#[test]
fn table_cells_report_their_logical_columns_after_column_and_row_spans() {
    let (source, parsed) = parse_fixture("table-span");
    let cells: Vec<_> = parsed
        .document
        .blocks
        .iter()
        .filter_map(|b| match b.kind {
            BlockKind::TableCell { row, column } => Some((row, column, slice(&source, b.span))),
            _ => None,
        })
        .collect();
    assert_eq!(
        cells,
        [
            (0, 0, "A"),
            (0, 1, "B"),
            (0, 2, "C"),
            (1, 0, "Wide span"),
            (1, 2, "D"),
            (2, 0, "E"),
            (2, 1, "F"),
            (2, 2, "G"),
            (3, 1, "H"),
        ]
    );
    assert_eq!(parsed.notices, []);
}

#[test]
fn prose_nested_in_a_cell_keeps_the_cells_columns() {
    let (source, parsed) = parse_fixture("table-nested");
    let starts: Vec<_> = parsed
        .document
        .blocks
        .iter()
        .filter(|b| b.projection.is_some())
        .map(|b| b.span.start())
        .collect();
    let first = source.find("- same").unwrap();
    let second = first + source[first + 1..].find("- same").unwrap() + 1;
    assert_eq!(starts, [first + 2, second + 2]);
}

#[test]
fn the_decoded_driver_output_is_counted_as_scanned() {
    let (source, parsed) = parse_fixture("sections");
    let json = fs::metadata(format!("{FIXTURES}/sections.json"))
        .unwrap()
        .len();
    assert!(
        parsed.scanned >= usize::try_from(json).unwrap() + source.len(),
        "scanned {} for {json} bytes of output and {} of source",
        parsed.scanned,
        source.len()
    );
}

/// Each code node maps to its content lines, whatever docutils recorded as its line: the last
/// blank line before the next construct, the last line of a doctest, or none inside a list or
/// with options. Math is a code block too, but term exemption does not index it.
#[test]
fn code_blocks_map_to_their_content_lines() {
    let (source, parsed) = parse_fixture("code");
    let code: Vec<_> = parsed
        .document
        .blocks
        .iter()
        .filter_map(|b| match &b.kind {
            BlockKind::CodeBlock { body, .. } => Some(slice(&source, *body)),
            _ => None,
        })
        .collect();
    assert_eq!(
        code,
        [
            "   The rack runs HPE Synergy here",
            ".. math:: HPE Synergy",
            ">>> a\nHPE Synergy\nc",
            "     In a list HPE Synergy",
            "   Numbered HPE Synergy",
        ]
    );
    let unindexed: Vec<_> = parsed
        .document
        .unindexed_code
        .iter()
        .map(|s| slice(&source, *s))
        .collect();
    assert_eq!(unindexed, [".. math:: HPE Synergy"]);
}

/// A literal block in a table cell has lines that cover the cells beside it, so the driver
/// does not confirm them and the block is not indexed.
#[test]
fn an_unconfirmed_code_block_is_not_indexed() {
    let (source, parsed) = parse_fixture("code-cell");
    let unindexed: Vec<_> = parsed
        .document
        .unindexed_code
        .iter()
        .map(|s| slice(&source, *s))
        .collect();
    assert_eq!(unindexed.len(), 1, "{unindexed:?}");
    assert!(unindexed[0].contains("HPE Synergy"), "{unindexed:?}");
}

/// Math keeps the extents of the base driver: the lines from the one docutils recorded, as
/// many as the text has. Code extents for math are a follow-up. It stays out of the indexed
/// code, so term exemption never covers it.
#[test]
fn math_keeps_its_base_extents_and_stays_unindexed() {
    let (source, parsed) = parse_fixture("math");
    let body: Vec<_> = parsed
        .document
        .blocks
        .iter()
        .filter_map(|b| match &b.kind {
            BlockKind::CodeBlock { body, .. } => Some(slice(&source, *body)),
            _ => None,
        })
        .collect();
    assert_eq!(body, [".. math::\n"]);
    let unindexed: Vec<_> = parsed
        .document
        .unindexed_code
        .iter()
        .map(|s| slice(&source, *s))
        .collect();
    assert_eq!(unindexed, [".. math::\n"]);
}
