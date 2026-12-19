//! The Python SDK through the Rust host, for every hook kind but the tagger.
//!
//! `trust.rs` runs the fence-tagger example of the SDK, which covers the tagger. This file runs
//! `fixtures/sdk_hooks.py`, a plugin built on the SDK with one handler for each other kind, and
//! checks each result as the host decodes it.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![cfg(unix)]

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;
use slopvac_plugins::hooks::{
    CompleteItem, CompleteRequest, Completion, Document, Finding, FindingsDocument, ProviderTask,
    RecipeAction, RecipeFile, Rendered, Span,
};
use slopvac_plugins::protocol::{FeatureSet, HookDecl};
use slopvac_plugins::{Plugin, PluginDeclaration, PluginSpec};

use common::{Allow, cfg, sdk_python};

const HOOKS: [(&str, &str); 6] = [
    ("extractor", "lines"),
    ("fixer", "upper"),
    ("scorer", "count"),
    ("reporter", "summary"),
    ("provider", "echo"),
    ("recipe", "notes"),
];

/// Copy `from` into `to`, skipping byte-code caches.
fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if name == "__pycache__" {
            continue;
        }
        let path = entry.path();
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&path, &to.join(&name));
        } else {
            fs::copy(&path, to.join(&name)).unwrap();
        }
    }
}

/// A plugin tree that holds the fixture as `plugin.py` and the SDK beside it, with the schemas
/// a wheel vendors.
fn install(root: &Path) {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo = crate_dir.join("../..");
    fs::copy(
        crate_dir.join("tests/fixtures/sdk_hooks.py"),
        root.join("plugin.py"),
    )
    .unwrap();
    let sdk = root.join("slopvac_plugin");
    copy_tree(
        &repo.join("packages/slopvac-plugin/src/slopvac_plugin"),
        &sdk,
    );
    let vendored = sdk.join("schemas");
    fs::create_dir_all(&vendored).unwrap();
    for name in ["plugin-protocol.schema.json", "common.schema.json"] {
        fs::copy(repo.join("schemas/v3").join(name), vendored.join(name)).unwrap();
    }
}

fn spec(py: PathBuf, root: &Path) -> PluginSpec {
    PluginSpec {
        name: "sdk-hooks".into(),
        program: py,
        // -B: no byte-code cache in the plugin tree.
        args: vec!["-B".into(), "plugin.py".into()],
        cwd: root.to_path_buf(),
        declaration: PluginDeclaration {
            network: false,
            hooks: HOOKS
                .iter()
                .map(|(kind, id)| HookDecl::new(*kind, *id))
                .collect(),
            features: FeatureSet::default(),
        },
        path_env: "/usr/bin:/bin".into(),
        env: vec![],
    }
}

fn document(text: &str) -> Document {
    Document {
        id: "d".into(),
        text: text.into(),
        media_type: None,
        path: None,
    }
}

fn finding(start: u64, end: u64) -> Finding {
    Finding {
        rule: "core:x".into(),
        severity: "warning".into(),
        span: Span { start, end },
        message: "m".into(),
    }
}

#[test]
fn every_python_sdk_hook_answers_through_the_host() {
    let Some(py) = sdk_python() else {
        return;
    };
    let scratch = tempfile::tempdir().unwrap();
    install(scratch.path());
    let before = snapshot(scratch.path());
    assert!(
        before.contains_key(Path::new("plugin.py")),
        "{:?}",
        before.keys()
    );
    let p = Plugin::start(&spec(py, scratch.path()), &cfg(), &Allow).unwrap();
    assert_eq!(p.negotiated().info.name, "sdk-hooks");

    // "é" is two bytes, so byte and character offsets differ after it.
    let segments = p
        .extract("lines", &[document("é one\n\n  \ntwo\r\n")])
        .unwrap();
    let segments = segments[0].outcome.as_ref().unwrap();
    let spans: Vec<(u64, u64, &str)> = segments
        .iter()
        .map(|s| (s.span.start, s.span.end, s.context.as_str()))
        .collect();
    assert_eq!(spans, [(0, 6, "prose"), (11, 14, "prose")]);

    let findings = FindingsDocument {
        document: document("abc déf"),
        findings: vec![finding(0, 1), finding(4, 8)],
    };
    let edits = p.fix("upper", std::slice::from_ref(&findings)).unwrap();
    let edits = edits[0].outcome.as_ref().unwrap();
    let got: Vec<(u64, u64, u64, &str)> = edits
        .iter()
        .map(|e| (e.finding, e.span.start, e.span.end, e.text.as_str()))
        .collect();
    assert_eq!(got, [(0, 0, 1, "A"), (1, 4, 8, "DÉF")]);

    let scores = p.score("count", &[findings]).unwrap();
    assert_eq!(scores[0].outcome, Ok(Some(1.0)));

    let rendered = p
        .render(
            "summary",
            &json!({"schema_version": 3}),
            &json!({"width": 72}),
        )
        .unwrap();
    assert_eq!(
        rendered,
        Rendered {
            output: "v3 width=72".into(),
            media_type: "text/plain".into(),
        }
    );

    let items = vec![CompleteItem {
        id: "i1".into(),
        text: "abc".into(),
        instruction: None,
    }];
    let request = CompleteRequest::new(ProviderTask::Rewrite, Some("m1".into()), items);
    let answers = p.complete("echo", &request).unwrap();
    assert_eq!(
        answers,
        [Ok(Completion {
            item: "i1".into(),
            text: "cba".into(),
            model: "m1:rewrite".into(),
        })]
    );

    let plan = p.recipe("notes", "claude", &json!({"text": "hi"})).unwrap();
    assert_eq!(
        plan,
        [
            RecipeFile {
                path: "claude/NOTES.md".into(),
                action: RecipeAction::Write,
                content: Some("hi".into()),
            },
            RecipeFile {
                path: "claude/OLD.md".into(),
                action: RecipeAction::Remove,
                content: None,
            },
        ]
    );

    assert!(p.shutdown().clean());
    // Each entry's type, mode and content (a symlink's target, not what it points at), so a
    // new entry anywhere in the tree (a byte-code cache under the SDK included, which `-B` must
    // prevent), a changed file, a file swapped for a link or a mode change fails the test. It
    // compares the tree after shutdown only, so a write the plugin undoes before then passes.
    let after = snapshot(scratch.path());
    let changed: Vec<&PathBuf> = before
        .keys()
        .chain(after.keys())
        .filter(|path| before.get(*path) != after.get(*path))
        .collect();
    assert!(
        changed.is_empty(),
        "the plugin wrote to its tree: {changed:?}"
    );
}

/// What the snapshot records for one entry of the tree.
#[derive(Debug, PartialEq, Eq)]
enum Entry {
    Dir { mode: u32 },
    File { mode: u32, bytes: Vec<u8> },
    Link { target: PathBuf },
    Other { mode: u32 },
}

/// Every entry under `root`, recursively, keyed by its path relative to `root`: its type, its
/// mode, and a file's bytes or a symlink's target. A symlink is read, never followed.
///
/// When this test process runs under coverage (`LLVM_PROFILE_FILE` is set, as `cargo llvm-cov`
/// does), the one entry skipped is the LLVM default profile: a regular file named
/// `default*.profraw` at the root of the tree.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Entry> {
    snapshot_with(root, std::env::var_os("LLVM_PROFILE_FILE").is_some())
}

fn snapshot_with(root: &Path, under_coverage: bool) -> BTreeMap<PathBuf, Entry> {
    use std::os::unix::fs::PermissionsExt as _;

    fn walk(root: &Path, dir: &Path, under_coverage: bool, out: &mut BTreeMap<PathBuf, Entry>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let meta = fs::symlink_metadata(&path).unwrap();
            // An instrumented launcher that has no `LLVM_PROFILE_FILE` of its own writes the
            // LLVM default profile into its working directory. That is the build's output, not
            // a write by the plugin; anything else named `.profraw` still counts.
            if under_coverage
                && dir == root
                && meta.file_type().is_file()
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("default") && n.ends_with(".profraw"))
            {
                continue;
            }
            let mode = meta.permissions().mode();
            let kind = meta.file_type();
            let found = if kind.is_symlink() {
                Entry::Link {
                    target: fs::read_link(&path).unwrap(),
                }
            } else if kind.is_dir() {
                walk(root, &path, under_coverage, out);
                Entry::Dir { mode }
            } else if kind.is_file() {
                Entry::File {
                    mode,
                    bytes: fs::read(&path).unwrap(),
                }
            } else {
                Entry::Other { mode }
            };
            out.insert(path.strip_prefix(root).unwrap().to_path_buf(), found);
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, under_coverage, &mut out);
    out
}

/// A tree with `plugin.py` and an identical `same.py` beside it.
fn two_equal_files() -> tempfile::TempDir {
    let scratch = tempfile::tempdir().unwrap();
    fs::write(scratch.path().join("plugin.py"), "print(1)\n").unwrap();
    fs::write(scratch.path().join("same.py"), "print(1)\n").unwrap();
    scratch
}

#[test]
fn the_snapshot_still_sees_profraw_entries_that_are_not_the_root_default_profile() {
    let scratch = tempfile::tempdir().unwrap();
    let before = snapshot_with(scratch.path(), true);

    fs::create_dir(scratch.path().join("x.profraw")).unwrap();
    assert_ne!(
        snapshot_with(scratch.path(), true),
        before,
        "a .profraw directory must be seen"
    );

    fs::create_dir(scratch.path().join("sub")).unwrap();
    let before_nested = snapshot_with(scratch.path(), true);
    fs::write(scratch.path().join("sub").join("default.profraw"), "x").unwrap();
    assert_ne!(
        snapshot_with(scratch.path(), true),
        before_nested,
        "a nested .profraw file must be seen"
    );
}

#[test]
fn the_snapshot_skips_the_root_default_profile_only_under_coverage() {
    let scratch = tempfile::tempdir().unwrap();
    let before = snapshot_with(scratch.path(), false);
    fs::write(scratch.path().join("default_1234.profraw"), "x").unwrap();
    assert_eq!(snapshot_with(scratch.path(), true), before);
    assert_ne!(snapshot_with(scratch.path(), false), before);
}

#[test]
fn the_snapshot_sees_a_file_replaced_by_a_symlink_to_equal_bytes() {
    let scratch = two_equal_files();
    let before = snapshot(scratch.path());
    let plugin = scratch.path().join("plugin.py");
    fs::remove_file(&plugin).unwrap();
    std::os::unix::fs::symlink("same.py", &plugin).unwrap();
    assert_eq!(fs::read(&plugin).unwrap(), b"print(1)\n");
    assert_ne!(snapshot(scratch.path()), before);
}

#[test]
fn the_snapshot_sees_a_mode_change_alone() {
    use std::os::unix::fs::PermissionsExt as _;

    let scratch = two_equal_files();
    let before = snapshot(scratch.path());
    let plugin = scratch.path().join("plugin.py");
    let mut mode = fs::metadata(&plugin).unwrap().permissions();
    mode.set_mode(mode.mode() ^ 0o111);
    fs::set_permissions(&plugin, mode).unwrap();
    assert_ne!(snapshot(scratch.path()), before);
}
