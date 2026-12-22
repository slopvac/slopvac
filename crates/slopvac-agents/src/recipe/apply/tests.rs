//! In-process tests of the recipe commit and removal: the steps between validation and the
//! rename, a failure after the rename, and directories that several entries share. The
//! thread-local stage hook ([`hook::set`]) and the directory sync fault of `slopvac-fs` inject
//! each event, so no test sleeps or races.

use std::path::Path;

use slopvac_plugins::hooks::RecipeFile;

use super::{Owner, Policy, Recipe, Report};
use crate::recipe::hook;
use crate::recipe::journal::{self, Journal, State};

/// A checkout and a state directory beside it, and a recipe of `acme:zed` over them.
struct Fixture {
    _scratch: tempfile::TempDir,
    root: std::path::PathBuf,
    state: std::path::PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("project");
        let state = scratch.path().join("state");
        std::fs::create_dir(&root).unwrap();
        Self {
            _scratch: scratch,
            root,
            state,
        }
    }

    fn recipe(&self) -> Recipe {
        let owner = Owner {
            plugin: "acme".into(),
            harness: "zed".into(),
            trust_hash: "sha256:00".into(),
        };
        Recipe::new(&self.root, &self.state, owner, Policy::default()).unwrap()
    }

    fn journal(&self) -> Journal {
        let recipe = self.recipe();
        journal::open(&self.state, &recipe.root_id().unwrap())
            .unwrap()
            .1
    }

    fn state_of(&self, path: &str) -> Option<State> {
        let journal = self.journal();
        journal.find(path).map(|i| journal.entries[i].state)
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.root.join(rel)).unwrap()
    }
}

fn write(path: &str, content: &str) -> RecipeFile {
    serde_json::from_value(serde_json::json!({
        "path": path, "action": "write", "content": content
    }))
    .unwrap()
}

fn codes(report: &Report) -> Vec<&str> {
    report
        .errors
        .iter()
        .map(crate::error::AgentsError::code)
        .collect()
}

/// Run `f` with the in-process hook `hook` set, and clear it after.
fn hooked<T>(on: impl FnMut(&str, &str) + 'static, f: impl FnOnce() -> T) -> T {
    hook::set(on);
    let out = f();
    hook::clear();
    out
}

/// Review P1: a file that appears after validation, before a later `Create` commits, is not
/// adopted as the entry's before identity and is not replaced.
#[test]
fn a_file_that_appears_between_validation_and_a_later_create_is_kept() {
    let fx = Fixture::new();
    let root = fx.root.clone();
    let plan = [
        write("a.md", "a\n"),
        write("b.md", "b\n"),
        write("c.md", "c\n"),
    ];
    let report = hooked(
        move |point, path| {
            if (point, path) == ("done", "a.md") {
                std::fs::write(root.join("b.md"), "foreign\n").unwrap();
            }
        },
        || fx.recipe().apply(&plan),
    );
    assert_eq!(report.exit, 2);
    assert_eq!(
        codes(&report),
        ["recipe-target-changed", "recipe-apply-partial"]
    );
    assert_eq!(fx.read("b.md"), "foreign\n");
    assert_eq!(fx.state_of("a.md"), Some(State::Done));
    assert_eq!(fx.state_of("b.md"), None);
    assert!(!fx.root.join("c.md").exists());
    // Both reports come from the same outcomes: the committed, failed and unattempted paths are
    // rows, and each row has a line that names its path and its state.
    let rows: Vec<(&str, &str)> = report
        .rows
        .iter()
        .map(|r| (r.path.as_str(), r.state))
        .collect();
    assert_eq!(
        rows,
        [
            ("a.md", "committed"),
            ("b.md", "failed"),
            ("c.md", "not-attempted")
        ]
    );
    assert_eq!(report.lines.len(), report.rows.len(), "{:?}", report.lines);
    for (line, row) in report.lines.iter().zip(&report.rows) {
        assert!(line.contains(&row.path), "{line}");
    }
    assert!(report.lines[1].starts_with("failed "), "{:?}", report.lines);
    assert!(
        report.lines[2].starts_with("not-attempted "),
        "{:?}",
        report.lines
    );
}

/// Removal is scoped to the owner: two harnesses of one plugin share a checkout, and removing one
/// keeps the files of the other and its journal entries.
#[test]
fn remove_keeps_the_files_and_entries_of_a_sibling_harness() {
    let fx = Fixture::new();
    let sibling = |harness: &str| {
        let owner = Owner {
            plugin: "acme".into(),
            harness: harness.into(),
            trust_hash: "sha256:00".into(),
        };
        Recipe::new(&fx.root, &fx.state, owner, Policy::default()).unwrap()
    };
    assert_eq!(sibling("zed").apply(&[write("zed.md", "zed\n")]).exit, 0);
    assert_eq!(sibling("vim").apply(&[write("vim.md", "vim\n")]).exit, 0);
    let removed = sibling("vim").remove();
    assert_eq!((removed.exit, codes(&removed)), (0, Vec::new()));
    assert!(!fx.root.join("vim.md").exists());
    assert_eq!(fx.read("zed.md"), "zed\n");
    assert_eq!(fx.state_of("zed.md"), Some(State::Done));
    assert_eq!(fx.state_of("vim.md"), None);
}

/// Review P1: when the directory sync after the rename fails, the file is in place and the
/// `pending` entry stays, so the next run's recovery proves the write and marks it `done`.
#[test]
fn a_sync_failure_after_the_rename_keeps_the_pending_entry_for_recovery() {
    let fx = Fixture::new();
    let plan = [write("a.md", "a\n")];
    let report = hooked(
        |point, path| {
            if (point, path) == ("guarded", "a.md") {
                // The next directory sync of this thread is the one after the rename.
                slopvac_fs::fault::fail_directory_sync(0, 1, 5);
            }
        },
        || fx.recipe().apply(&plan),
    );
    slopvac_fs::fault::clear_directory_sync();
    assert_eq!(report.exit, 2);
    assert_eq!(codes(&report), ["setup-io", "recipe-apply-partial"]);
    assert_eq!(fx.read("a.md"), "a\n");
    assert_eq!(fx.state_of("a.md"), Some(State::Pending));

    // Review P1: recovery syncs the directory before it marks the entry `done`. When that sync
    // fails too, the entry stays `pending` and the run stops before validation.
    slopvac_fs::fault::fail_directory_sync(0, 1, 5);
    let failed = fx
        .recipe()
        .apply(&[write("a.md", "a\n"), write("b.md", "b\n")]);
    slopvac_fs::fault::clear_directory_sync();
    assert_eq!((failed.exit, codes(&failed)), (2, vec!["setup-io"]));
    assert_eq!(fx.state_of("a.md"), Some(State::Pending));
    assert!(!fx.root.join("b.md").exists());

    let again = fx.recipe().apply(&plan);
    assert_eq!((again.exit, codes(&again)), (0, Vec::new()));
    assert_eq!(fx.state_of("a.md"), Some(State::Done));
    let removed = fx.recipe().remove();
    assert_eq!((removed.exit, codes(&removed)), (0, Vec::new()));
    assert!(!fx.root.join("a.md").exists());
}

/// Review P1, the unlink: when the directory sync after a removal's unlink fails, and the sync
/// of recovery fails as well, the `pending` remove entry stays until a sync succeeds.
#[test]
fn a_sync_failure_after_an_unlink_keeps_the_pending_entry_until_recovery_syncs() {
    let fx = Fixture::new();
    assert_eq!(fx.recipe().apply(&[write("a.md", "a\n")]).exit, 0);
    let report = hooked(
        |point, path| {
            if (point, path) == ("guarded", "a.md") {
                // The next directory sync of this thread is the one after the unlink.
                slopvac_fs::fault::fail_directory_sync(0, 1, 5);
            }
        },
        || fx.recipe().remove(),
    );
    slopvac_fs::fault::clear_directory_sync();
    assert_eq!((report.exit, codes(&report)), (2, vec!["setup-io"]));
    assert!(!fx.root.join("a.md").exists());
    assert_eq!(fx.state_of("a.md"), Some(State::Pending));

    slopvac_fs::fault::fail_directory_sync(0, 1, 5);
    let failed = fx.recipe().remove();
    slopvac_fs::fault::clear_directory_sync();
    assert_eq!((failed.exit, codes(&failed)), (2, vec!["setup-io"]));
    assert_eq!(fx.state_of("a.md"), Some(State::Pending));

    let removed = fx.recipe().remove();
    assert_eq!((removed.exit, codes(&removed)), (0, Vec::new()));
    assert_eq!(fx.journal().entries, Vec::new());
}

/// Review P2: two files in one directory that setup created. The directory's record survives
/// the removal of the file that created it, so the directory goes once both files are gone.
#[test]
fn a_created_directory_shared_by_two_files_is_pruned_after_both() {
    let fx = Fixture::new();
    let plan = [write("d/x.md", "x\n"), write("d/y.md", "y\n")];
    assert_eq!(fx.recipe().apply(&plan).exit, 0);
    let removed = fx.recipe().remove();
    assert_eq!((removed.exit, codes(&removed)), (0, Vec::new()));
    assert!(!fx.root.join("d").exists());
    assert_eq!(fx.journal().entries, Vec::new());
}

/// Boundary of the above: a file that setup did not write keeps the shared directory.
#[test]
fn a_created_directory_that_holds_a_user_file_stays() {
    let fx = Fixture::new();
    let plan = [write("d/x.md", "x\n"), write("d/y.md", "y\n")];
    assert_eq!(fx.recipe().apply(&plan).exit, 0);
    std::fs::write(fx.root.join("d/user.txt"), "mine\n").unwrap();
    let removed = fx.recipe().remove();
    assert_eq!((removed.exit, codes(&removed)), (0, Vec::new()));
    assert_eq!(fx.read("d/user.txt"), "mine\n");
    assert!(!Path::new(&fx.root.join("d/x.md")).exists());
    assert_eq!(fx.journal().entries, Vec::new());
}

/// Review P2: a deny-list row and an `--allow-path` row without the flag have their own codes.
#[test]
fn a_denied_path_and_a_path_that_needs_the_flag_have_their_own_codes() {
    let fx = Fixture::new();
    for (path, code) in [
        (".env", "recipe-path-denied"),
        (".github/CODEOWNERS", "recipe-path-needs-allow"),
        ("PROGRA~1", "recipe-path-refused"),
    ] {
        let report = fx.recipe().apply(&[write(path, "x\n")]);
        assert_eq!((report.exit, codes(&report)), (2, vec![code]), "{path}");
        assert!(!fx.root.join(path).exists(), "{path}");
    }
}
