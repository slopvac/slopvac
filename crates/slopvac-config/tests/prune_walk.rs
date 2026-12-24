//! Pruning never changes what a walk checks. For generated `exclude` lists and generated trees
//! of nested configs, nested repositories and broken configs, the walk that leaves out the
//! directories `DirPruner` names and the walk that enters everything check the same documents
//! once each file meets the filter of its own nearest config.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::NoPresets;
use proptest::prelude::*;
use slopvac_config::{DirPruner, Discovery, LoadedConfig, load};

const NAMES: &[&str] = &["a", "drafts", "keep", "node_modules", "target", "vendor"];

const PATTERNS: &[&str] = &[
    "drafts/**",
    "!drafts/keep ",
    "!drafts/keep/**",
    "**/target/**",
    "node_modules/",
    "vendor",
    "!keep/**",
    "a/**",
    "!target/keep/**",
    "**/*.md",
    "!**/keep",
];

/// What a generated directory holds besides `x.md`.
#[derive(Debug, Clone, Copy)]
enum Extra {
    Nothing,
    Repository,
    /// A config that excludes nothing.
    OpenConfig,
    /// A config that excludes `drafts/**`.
    DraftsConfig,
    /// A config that does not parse.
    BrokenConfig,
    /// A nested repository with its own config.
    RepositoryAndConfig,
}

fn tree() -> impl Strategy<Value = BTreeMap<Vec<&'static str>, Extra>> {
    let path = prop::collection::vec(prop::sample::select(NAMES.to_vec()), 1..=3);
    let extra = prop::sample::select(vec![
        Extra::Nothing,
        Extra::Nothing,
        Extra::Repository,
        Extra::OpenConfig,
        Extra::DraftsConfig,
        Extra::BrokenConfig,
        Extra::RepositoryAndConfig,
    ]);
    prop::collection::vec((path, extra), 1..=8)
        .prop_map(|entries| entries.into_iter().collect::<BTreeMap<_, _>>())
}

fn build(root: &Path, patterns: &[&str], tree: &BTreeMap<Vec<&str>, Extra>) {
    let list = serde_json::to_string(patterns).unwrap();
    fs::write(
        root.join("slopvac.toml"),
        format!("schema_version = 3\nexclude = {list}\n"),
    )
    .unwrap();
    for (parts, extra) in tree {
        let dir = parts.iter().fold(root.to_path_buf(), |p, n| p.join(n));
        // A file on the way would block the directory: skip a path that crosses one.
        if fs::create_dir_all(&dir).is_err() {
            continue;
        }
        let config = match extra {
            Extra::OpenConfig | Extra::RepositoryAndConfig => {
                Some("schema_version = 3\nexclude = []\n")
            }
            Extra::DraftsConfig => Some("schema_version = 3\nexclude = [\"drafts/**\"]\n"),
            Extra::BrokenConfig => Some("schema_version = 3\nexclude = [\n"),
            Extra::Nothing | Extra::Repository => None,
        };
        if let Some(text) = config {
            fs::write(dir.join("slopvac.toml"), text).unwrap();
        }
        if matches!(extra, Extra::Repository | Extra::RepositoryAndConfig) {
            fs::create_dir_all(dir.join(".git")).unwrap();
        }
    }
    // Every directory holds one document.
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        fs::write(dir.join("x.md"), "Text.\n").unwrap();
        for entry in fs::read_dir(&dir).unwrap().flatten() {
            if entry.file_type().unwrap().is_dir() && entry.file_name() != ".git" {
                dirs.push(entry.path());
            }
        }
    }
}

/// Every file under `dir`, entering only the directories that `enter` admits.
fn files_under(dir: &Path, enter: &dyn Fn(&Path) -> bool, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if entry.file_type().unwrap().is_dir() {
            if entry.file_name() != ".git" && enter(&path) {
                files_under(&path, enter, out);
            }
        } else {
            out.push(path);
        }
    }
}

/// What the filter makes of each file: `None` when its own nearest config, or the built-in list
/// when none governs, excludes it; its path, with a marker when the config fails to load.
fn checked(
    root: &Path,
    files: &[PathBuf],
    discovery: &Discovery<'_>,
    defaults: &LoadedConfig,
) -> Vec<String> {
    let mut out: Vec<String> = files
        .iter()
        .filter_map(|file| {
            let shown = file.strip_prefix(root).unwrap().display().to_string();
            match discovery.nearest(file.parent().unwrap()) {
                Ok(Some(config)) => {
                    let rel = file.strip_prefix(&config.root).unwrap();
                    (!config.is_excluded(rel)).then_some(shown)
                }
                Ok(None) => {
                    (!defaults.is_excluded(file.strip_prefix(root).unwrap())).then_some(shown)
                }
                Err(_) => Some(format!("{shown} (config error)")),
            }
        })
        .collect();
    out.sort();
    out
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn the_pruned_walk_checks_what_the_whole_walk_checks(
        patterns in prop::sample::subsequence(PATTERNS.to_vec(), 0..=4),
        tree in tree(),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        build(&root, &patterns, &tree);
        let defaults_dir = tempfile::tempdir().unwrap();
        let defaults_toml = defaults_dir.path().join("slopvac.toml");
        fs::write(&defaults_toml, "schema_version = 3\n").unwrap();
        let defaults = load(&defaults_toml, &NoPresets).unwrap();
        let discovery = Discovery::new(&NoPresets);
        let top: Option<Arc<LoadedConfig>> = discovery.nearest(&root).ok().flatten();
        // A pattern list the matcher rejects is a config error that pruning has no part in.
        prop_assume!(top.is_some());
        let pruner = DirPruner::new(top).for_walk(&root);

        let mut whole = Vec::new();
        files_under(&root, &|_| true, &mut whole);
        let mut pruned = Vec::new();
        files_under(&root, &|d| !pruner.prunes(d), &mut pruned);

        prop_assert_eq!(
            checked(&root, &pruned, &discovery, &defaults),
            checked(&root, &whole, &discovery, &defaults),
            "exclude = {:?}, tree = {:?}",
            patterns,
            tree
        );
    }
}
