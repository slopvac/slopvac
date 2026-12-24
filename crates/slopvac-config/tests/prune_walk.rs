//! The pruned walk leaves out exactly the default directories that the config governing each
//! one's parent does not re-include, and nothing else. A user `exclude` extends the default list. For generated `exclude` lists and generated
//! trees of nested configs, nested repositories and broken configs, the production walk (the
//! walker with [`WalkPruner`]) checks what the whole walk checks, minus the files below such a
//! directory, which an independent oracle names from the generated configs.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

mod common;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use common::NoPresets;
use proptest::prelude::*;
use slopvac_config::{Discovery, Governing, WalkPruner};

const NAMES: &[&str] = &["a", "drafts", "keep", "node_modules", "target", "vendor"];

/// The default directory names in [`NAMES`].
const DEFAULT_NAMES: &[&str] = &["node_modules", "target", "vendor"];

/// The default `exclude` entries, as the built-in list spells them.
const DEFAULT_LIST: &[&str] = &[
    "**/node_modules/**",
    "**/apm_modules/**",
    "**/.venv/**",
    "**/dist/**",
    "**/build/**",
    "**/venv/**",
    "**/vendor/**",
    "**/target/**",
    "**/__pycache__/**",
    "**/CHANGELOG.md",
    "**/.git/**",
];

const PATTERNS: &[&str] = &[
    "**/target/**",
    "**/node_modules/**",
    "**/vendor/** ",
    "node_modules/",
    "drafts/**",
    "!drafts/keep/**",
    "!target/keep/**",
    "!keep.md",
    "!vendor/",
    "!node_modules/**",
    "a/**",
    "**/*.md",
];

/// What a generated directory holds besides `x.md`.
#[derive(Debug, Clone, Copy)]
enum Extra {
    Nothing,
    Repository,
    /// A config that sets `exclude = []`, which keeps the built-in list alone.
    OpenConfig,
    /// A config that keeps the built-in list.
    DefaultConfig,
    /// A config that does not parse.
    BrokenConfig,
    /// A nested repository with its own config.
    RepositoryAndConfig,
}

/// The `exclude` list a generated config states, or `None` for one that fails to load.
fn listed(extra: Extra, root_patterns: &[&str]) -> Option<Vec<String>> {
    let owned = |l: &[&str]| l.iter().map(|p| p.trim_end().to_owned()).collect();
    match extra {
        Extra::OpenConfig | Extra::RepositoryAndConfig => Some(Vec::new()),
        Extra::DefaultConfig => Some(owned(DEFAULT_LIST)),
        Extra::BrokenConfig => None,
        Extra::Nothing | Extra::Repository => Some(owned(root_patterns)),
    }
}

fn tree() -> impl Strategy<Value = BTreeMap<Vec<&'static str>, Extra>> {
    let path = prop::collection::vec(prop::sample::select(NAMES.to_vec()), 1..=3);
    let extra = prop::sample::select(vec![
        Extra::Nothing,
        Extra::Nothing,
        Extra::Repository,
        Extra::OpenConfig,
        Extra::DefaultConfig,
        Extra::BrokenConfig,
        Extra::RepositoryAndConfig,
    ]);
    prop::collection::vec((path, extra), 1..=8)
        .prop_map(|entries| entries.into_iter().collect::<BTreeMap<_, _>>())
}

/// Build the tree. Returns the `exclude` list of each config by its directory, `None` for a
/// config that fails to load.
fn build(
    root: &Path,
    patterns: &[&str],
    tree: &BTreeMap<Vec<&str>, Extra>,
) -> HashMap<PathBuf, Option<Vec<String>>> {
    let mut configs = HashMap::new();
    let list = serde_json::to_string(patterns).unwrap();
    fs::write(
        root.join("slopvac.toml"),
        format!("schema_version = 3\nexclude = {list}\n"),
    )
    .unwrap();
    configs.insert(root.to_path_buf(), listed(Extra::Nothing, patterns));
    for (parts, extra) in tree {
        let dir = parts.iter().fold(root.to_path_buf(), |p, n| p.join(n));
        // A file on the way would block the directory: skip a path that crosses one.
        if fs::create_dir_all(&dir).is_err() {
            continue;
        }
        if let Some(text) = config_text(*extra) {
            fs::write(dir.join("slopvac.toml"), text).unwrap();
            configs.insert(dir.clone(), listed(*extra, patterns));
        }
        if matches!(extra, Extra::Repository | Extra::RepositoryAndConfig) {
            fs::create_dir_all(dir.join(".git")).unwrap();
        }
    }
    write_documents(root);
    configs
}

/// The `slopvac.toml` text that a generated directory holds, if any.
fn config_text(extra: Extra) -> Option<&'static str> {
    match extra {
        Extra::OpenConfig | Extra::RepositoryAndConfig => {
            Some("schema_version = 3\nexclude = []\n")
        }
        Extra::DefaultConfig => Some("schema_version = 3\n"),
        Extra::BrokenConfig => Some("schema_version = 3\nexclude = [\n"),
        Extra::Nothing | Extra::Repository => None,
    }
}

/// Put one document in every directory below `root`, outside `.git`.
fn write_documents(root: &Path) {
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

/// Every file under `dir`, outside `.git`.
fn whole_walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if entry.file_type().unwrap().is_dir() {
            if entry.file_name() != ".git" {
                whole_walk(&path, out);
            }
        } else {
            out.push(path);
        }
    }
}

/// The files the production walk yields: the walker with the shared pruner, fed the nearest
/// config of each directory it enters.
fn pruned_walk(root: &Path, discovery: &Discovery<'_>) -> Vec<PathBuf> {
    let pruner = WalkPruner::new();
    let mut out = Vec::new();
    for entry in ignore::WalkBuilder::new(root)
        .standard_filters(false)
        .hidden(false)
        .follow_links(false)
        .filter_entry({
            let pruner = pruner.clone();
            move |e| pruner.admits(e)
        })
        .build()
    {
        let entry = entry.unwrap();
        pruner.entered(&entry, &|d| Governing::of(discovery.nearest(d)));
        if entry.file_type().is_some_and(|t| t.is_file()) {
            out.push(entry.into_path());
        }
    }
    out
}

/// The oracle: whether a `!` pattern of `list` could match a path at or below `rel`. Each
/// pattern in [`PATTERNS`] has its own answer.
fn reaches(list: &[String], rel: &Path) -> bool {
    let rel: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    list.iter().any(|p| match p.as_str() {
        "!keep.md" | "!vendor/" => true,
        "!drafts/keep/**" | "!target/keep/**" | "!node_modules/**" => {
            let prefix: Vec<&str> = p[1..].trim_end_matches("/**").split('/').collect();
            prefix.iter().zip(&rel).all(|(a, b)| a == b)
        }
        _ => false,
    })
}

/// The oracle: whether the walk may leave out `dir`. Its name is a default one, and the config
/// that governs its parent (the nearest going up, ending at a repository) has no `!` pattern
/// reaching below it: its list extends the built-in one. With no config, the built-in list
/// governs.
fn prunable(root: &Path, dir: &Path, configs: &HashMap<PathBuf, Option<Vec<String>>>) -> bool {
    let name = dir.file_name().unwrap().to_string_lossy().into_owned();
    if !DEFAULT_NAMES.contains(&name.as_str()) {
        return false;
    }
    let mut cur = dir.parent().unwrap();
    loop {
        if let Some(list) = configs.get(cur) {
            return list
                .as_ref()
                .is_some_and(|list| !reaches(list, dir.strip_prefix(cur).unwrap()));
        }
        if cur.join(".git").exists() || cur == root {
            // The root always holds a config, so only a repository ends the search here.
            return true;
        }
        cur = cur.parent().unwrap();
    }
}

/// What the run makes of each file, as `lint` and `validate` admit it: `None` when its nearest
/// config excludes it; its path, with a marker when the config fails to load. A file with no
/// config is checked.
fn checked(root: &Path, files: &[PathBuf], discovery: &Discovery<'_>) -> BTreeSet<String> {
    files
        .iter()
        .filter_map(|file| {
            let shown = file.strip_prefix(root).unwrap().display().to_string();
            match discovery.nearest(file.parent().unwrap()) {
                Ok(Some(config)) => {
                    let rel = file.strip_prefix(&config.root).unwrap();
                    (!config.is_excluded(rel)).then_some(shown)
                }
                Ok(None) => Some(shown),
                Err(_) => Some(format!("{shown} (config error)")),
            }
        })
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn the_pruned_walk_leaves_out_only_the_unreached_default_directories(
        patterns in prop::sample::subsequence(PATTERNS.to_vec(), 0..=4),
        tree in tree(),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let configs = build(&root, &patterns, &tree);
        let discovery = Discovery::new(&NoPresets);

        let mut whole = Vec::new();
        whole_walk(&root, &mut whole);
        let kept: Vec<PathBuf> = whole
            .iter()
            .filter(|f| {
                !f.ancestors()
                    .skip(1)
                    .take_while(|a| *a != root)
                    .any(|a| prunable(&root, a, &configs))
            })
            .cloned()
            .collect();
        let pruned = pruned_walk(&root, &discovery);

        prop_assert_eq!(
            checked(&root, &pruned, &discovery),
            checked(&root, &kept, &discovery),
            "exclude = {:?}, tree = {:?}",
            patterns,
            tree
        );
    }
}
