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
                .map(|(kind, id)| HookDecl {
                    kind: (*kind).into(),
                    id: (*id).into(),
                })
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
    assert!(before.contains_key("plugin.py"), "{:?}", before.keys());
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
    // Every path and every byte, so a new file anywhere in the tree (a byte-code cache under
    // the SDK included, which `-B` must prevent) or a changed file fails the test.
    let after = snapshot(scratch.path());
    let changed: Vec<&String> = before
        .keys()
        .chain(after.keys())
        .filter(|path| before.get(*path) != after.get(*path))
        .collect();
    assert!(
        changed.is_empty(),
        "the plugin wrote to its tree: {changed:?}"
    );
}

/// Every path under `root`, recursively, relative to it: a directory maps to `None`, a file to
/// its contents.
fn snapshot(root: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Option<Vec<u8>>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if fs::symlink_metadata(&path).unwrap().is_dir() {
                out.insert(name, None);
                walk(root, &path, out);
            } else {
                out.insert(name, Some(fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}
