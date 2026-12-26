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

/// `report` failed with the one error `code`. With `marker`, its text is the marker and no
/// `Display` or `Debug` form of the report holds `path`; without, its text names `path`.
#[track_caller]
fn assert_refused(report: &Report, code: &str, marker: Option<&str>, path: &str) {
    assert_eq!((report.exit, codes(report)), (2, vec![code]), "{report:?}");
    let text = report.errors[0].to_string();
    let shown = format!("{text} {report:?}");
    match marker {
        Some(marker) => {
            assert_eq!(text, marker);
            assert!(!shown.contains(path), "{shown}");
        }
        None => assert!(text.contains(path), "{shown}"),
    }
}

/// A recipe whose plugin receives environment variables withholds every error: each keeps its
/// code, and no `Display` or `Debug` form of the report holds the path the plugin chose. The
/// ungranted control names the path. The cases cover a policy refusal, a refusal built in
/// `check_plan`, a target that exists and a removal of a file the recipe does not own, in each
/// command that validates a plan.
#[test]
fn a_withholding_recipe_keeps_the_code_and_drops_the_path_of_every_error() {
    const GRANTED: &str = "synthetic-granted-91b3d0";
    let merge_without_block: RecipeFile = serde_json::from_value(serde_json::json!({
        "path": format!("{GRANTED}.md"), "action": "merge", "content": "no block\n"
    }))
    .unwrap();
    let remove: RecipeFile = serde_json::from_value(serde_json::json!({
        "path": format!("{GRANTED}.md"), "action": "remove"
    }))
    .unwrap();
    let cases = [
        (
            write(&format!(".env.{GRANTED}"), "x\n"),
            "recipe-path-denied",
        ),
        (merge_without_block, "recipe-path-refused"),
        (
            write(&format!("{GRANTED}.md"), "x\n"),
            "recipe-target-exists",
        ),
        (remove, "recipe-remove-unowned"),
    ];
    let marker = crate::messages::AgentsPhrase::RecipePluginTextWithheld.as_static();
    for (file, code) in cases {
        for withhold in [true, false] {
            let fx = Fixture::new();
            std::fs::write(fx.root.join(format!("{GRANTED}.md")), "theirs\n").unwrap();
            let recipe = fx.recipe().withholding(withhold);
            let plan = std::slice::from_ref(&file);
            let reports = [recipe.show(plan), recipe.check(plan), recipe.apply(plan)];
            let expected = if code == "recipe-target-exists" || code == "recipe-remove-unowned" {
                // Only `--apply` compares the target with the journal.
                &reports[2..]
            } else {
                &reports[..]
            };
            for report in expected {
                assert_refused(report, code, withhold.then_some(marker), GRANTED);
            }
            assert_eq!(fx.read(&format!("{GRANTED}.md")), "theirs\n");
        }
    }
}

/// Every file under `dir`, read whole; a read error fails the test.
fn every_file(dir: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    if !dir.exists() {
        return out;
    }
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(every_file(&path));
        } else {
            let bytes = std::fs::read(&path).unwrap();
            out.push((path, bytes));
        }
    }
    out.sort();
    out
}

/// The journal records the canonical project root as the identity that recovery and removal
/// compare, so a root whose path holds a granted value is refused before any change: `--apply`
/// and `--remove` stage nothing, create no file and publish no journal. A journal that already
/// holds a value granted later is refused the same way and left as it was. The control root
/// applies and removes a safe path.
#[test]
fn a_journal_that_would_hold_a_granted_value_is_refused_before_any_change() {
    const VALUE: &str = "synthetic-root-grant-4c7e";
    const LATER: &str = "synthetic-later-grant-0a9f";
    slopvac_plugins::granted::register(&[(
        "ROOTV".to_owned(),
        slopvac_plugins::EnvValue::from(VALUE.to_owned()),
    )]);
    let owner = || Owner {
        plugin: "acme".into(),
        harness: "zed".into(),
        trust_hash: "sha256:00".into(),
    };
    let plan = [write("AGENTS.md", "x\n")];
    let scratch = tempfile::tempdir().unwrap();
    let state = scratch.path().join("state");

    let root = scratch.path().join(format!("project-{VALUE}"));
    std::fs::create_dir(&root).unwrap();
    let recipe = Recipe::new(&root, &state, owner(), Policy::default()).unwrap();
    for report in [recipe.apply(&plan), recipe.remove()] {
        assert_eq!(
            (report.exit, codes(&report)),
            (2, vec!["recipe-path-refused"]),
            "{report:?}"
        );
        assert!(!format!("{report:?}").contains(VALUE), "{report:?}");
    }
    assert!(!root.join("AGENTS.md").exists());
    for (path, bytes) in every_file(&state) {
        assert!(
            !String::from_utf8_lossy(&bytes).contains(VALUE),
            "{} holds the value",
            path.display()
        );
    }

    let safe = scratch.path().join("project");
    std::fs::create_dir(&safe).unwrap();
    let recipe = Recipe::new(&safe, &state, owner(), Policy::default()).unwrap();
    let later = [write(&format!("{LATER}.md"), "x\n")];
    assert_eq!(codes(&recipe.apply(&later)), Vec::<&str>::new());
    assert_eq!(codes(&recipe.remove()), Vec::<&str>::new());
    assert!(!safe.join(format!("{LATER}.md")).exists());
    assert_eq!(codes(&recipe.apply(&plan)), Vec::<&str>::new());
    assert_eq!(
        std::fs::read_to_string(safe.join("AGENTS.md")).unwrap(),
        "x\n"
    );
    assert_eq!(codes(&recipe.apply(&later)), Vec::<&str>::new());
    let before = every_file(&state);
    assert!(
        before
            .iter()
            .any(|(_, b)| String::from_utf8_lossy(b).contains(LATER)),
        "the journal records the later path"
    );

    slopvac_plugins::granted::register(&[(
        "LATERV".to_owned(),
        slopvac_plugins::EnvValue::from(LATER.to_owned()),
    )]);
    for report in [recipe.apply(&plan), recipe.remove()] {
        assert_eq!(
            (report.exit, codes(&report)),
            (2, vec!["recipe-path-refused"]),
            "{report:?}"
        );
    }
    assert_eq!(every_file(&state), before, "the journal changed");
    assert_eq!(
        std::fs::read_to_string(safe.join("AGENTS.md")).unwrap(),
        "x\n"
    );
}

/// The bytes of the journal read are checked, not the journal parsed from them: parsing drops a
/// member it does not know, so a granted value in one would pass a check of the parsed form.
/// `--apply` of a new safe path is refused before any change, and the journal keeps its bytes.
#[test]
fn a_granted_value_in_an_unknown_journal_member_is_refused_before_any_change() {
    const VALUE: &str = "synthetic-unknown-member-7d21";
    let fx = Fixture::new();
    let recipe = fx.recipe();
    assert_eq!(
        codes(&recipe.apply(&[write("AGENTS.md", "x\n")])),
        Vec::<&str>::new()
    );
    let files = every_file(&fx.state);
    let (path, bytes) = files
        .iter()
        .find(|(p, _)| p.extension().is_some_and(|x| x == "json"))
        .expect("the journal is written");
    let mut doc: serde_json::Value = serde_json::from_slice(bytes).unwrap();
    doc.as_object_mut()
        .unwrap()
        .insert("x-note".into(), VALUE.into());
    let edited = serde_json::to_vec_pretty(&doc).unwrap();
    std::fs::write(path, &edited).unwrap();
    assert!(
        fx.journal().find("AGENTS.md").is_some(),
        "the edited journal still parses and is owned"
    );
    slopvac_plugins::granted::register(&[(
        "UNKNOWNV".to_owned(),
        slopvac_plugins::EnvValue::from(VALUE.to_owned()),
    )]);
    let report = recipe.apply(&[write("NEW.md", "y\n")]);
    assert_eq!(
        (report.exit, codes(&report)),
        (2, vec!["recipe-path-refused"]),
        "{report:?}"
    );
    assert!(!format!("{report:?}").contains(VALUE), "{report:?}");
    assert!(!fx.root.join("NEW.md").exists(), "the target was written");
    assert_eq!(std::fs::read(path).unwrap(), edited, "the journal changed");
}

/// A granted value that only the completed journal of a write would hold, its `done` entry, is
/// refused before the target changes: the pending journal holds no value, so the check of the
/// completed form, not the last save after the rename, refuses it, and the run reports 0 files
/// written. The target stays absent and the journal records no entry for it.
#[test]
fn a_granted_value_that_only_the_done_entry_holds_is_refused_before_the_rename() {
    const PATH: &str = "done-only-3f8a.md";
    let plan = [write(PATH, "x\n")];
    let witness = Fixture::new();
    assert_eq!(codes(&witness.recipe().apply(&plan)), Vec::<&str>::new());
    let text = every_file(&witness.state)
        .into_iter()
        .find(|(p, _)| p.extension().is_some_and(|x| x == "json"))
        .map(|(_, b)| String::from_utf8(b).unwrap())
        .expect("the journal is written");
    let start = text.find(&format!("\"{PATH}\"")).expect("the entry");
    let end = start + text[start..].find("\"done\"").expect("a done entry") + "\"done\"".len();
    let value = text[start..end].to_owned();
    assert!(!value.contains("pending"), "{value}");

    let fx = Fixture::new();
    slopvac_plugins::granted::register(&[(
        "DONEV".to_owned(),
        slopvac_plugins::EnvValue::from(value.clone()),
    )]);
    let report = fx.recipe().apply(&plan);
    assert_eq!(
        (report.exit, codes(&report)),
        (2, vec!["recipe-path-refused", "recipe-apply-partial"]),
        "{report:?}"
    );
    assert!(!fx.root.join(PATH).exists(), "the target was written");
    assert_eq!(fx.state_of(PATH), None);
    for (path, bytes) in every_file(&fx.state) {
        assert!(
            !String::from_utf8_lossy(&bytes).contains(&value),
            "{} holds the value",
            path.display()
        );
    }
}
