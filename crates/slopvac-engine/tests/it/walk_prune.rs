//! A directory walk leaves out the built-in directories of the default `exclude` list without
//! opening them, unless the config that governs the parent re-includes one
//! (`docs/contract/config.md`, section 4).
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::fs;
use std::path::Path;

use slopvac_engine::discover::{Options, discover};
use tempfile::TempDir;

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A project root: a `.git` directory stops the search for a config above it.
fn project() -> TempDir {
    let dir = TempDir::new().unwrap();
    fs::create_dir(dir.path().join(".git")).unwrap();
    dir
}

fn walked(root: &Path) -> Vec<String> {
    let found = discover(&[root.to_str().unwrap()], Options::default()).unwrap();
    let canonical = fs::canonicalize(root).unwrap();
    found
        .files
        .iter()
        .map(|f| {
            let path = fs::canonicalize(&f.path).unwrap();
            path.strip_prefix(&canonical)
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

/// The directories of the built-in `exclude` list.
const BUILT_IN: [&str; 9] = [
    "node_modules",
    "apm_modules",
    ".venv",
    "venv",
    "dist",
    "build",
    "vendor",
    "target",
    "__pycache__",
];

fn seed(root: &Path) {
    for dir in BUILT_IN.iter().chain([&"docs"]) {
        write(root, &format!("{dir}/a.md"), "");
    }
}

#[test]
fn a_walk_without_a_config_leaves_out_every_built_in_directory() {
    let dir = project();
    seed(dir.path());
    assert_eq!(walked(dir.path()), ["docs/a.md"]);
}

/// The walk leaves a built-in directory out before it opens it: an inotify watch on each one
/// sees no open, while the watch on `docs`, which the walk reads, sees one. The `ignore`
/// crate's serial walker opens each directory before its filter can skip it, so a walk built on
/// it fails this test.
#[cfg(target_os = "linux")]
#[test]
fn a_walk_never_opens_a_built_in_directory_that_it_leaves_out() {
    use std::collections::BTreeSet;
    use std::mem::MaybeUninit;

    use rustix::fs::inotify::{self, CreateFlags, ReadFlags, WatchFlags};

    let dir = project();
    seed(dir.path());
    let fd = inotify::init(CreateFlags::NONBLOCK | CreateFlags::CLOEXEC).unwrap();
    let mut names = std::collections::HashMap::new();
    for name in BUILT_IN.iter().chain([&"docs"]) {
        let wd = inotify::add_watch(&fd, dir.path().join(name), WatchFlags::OPEN).unwrap();
        names.insert(wd, *name);
    }

    assert_eq!(walked(dir.path()), ["docs/a.md"]);

    let mut buf = [MaybeUninit::<u8>::uninit(); 8192];
    let mut reader = inotify::Reader::new(&fd, &mut buf);
    let mut opened = BTreeSet::new();
    while let Ok(event) = reader.next() {
        if event.events().contains(ReadFlags::OPEN) && event.file_name().is_none() {
            opened.insert(names[&event.wd()]);
        }
    }
    assert_eq!(opened, BTreeSet::from(["docs"]));
}

#[test]
fn a_negated_pattern_opens_the_built_in_directory() {
    let dir = project();
    seed(dir.path());
    write(
        dir.path(),
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"!vendor/\"]\n",
    );
    // `!vendor/` is unanchored, so the walk may match at any depth and opens every built-in
    // directory. Which of their files lint keeps is the `exclude` matcher's business, which
    // `default_exclude_walk.rs` in the CLI tests checks.
    let got = walked(dir.path());
    assert!(got.contains(&"vendor/a.md".to_owned()), "{got:?}");
    assert!(got.contains(&"docs/a.md".to_owned()), "{got:?}");
}

#[test]
fn an_anchored_pattern_opens_only_the_directory_it_names() {
    let dir = project();
    seed(dir.path());
    write(
        dir.path(),
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"!/vendor/**\"]\n",
    );
    assert_eq!(walked(dir.path()), ["docs/a.md", "vendor/a.md"]);
}

#[test]
fn a_pattern_the_user_adds_never_prunes() {
    let dir = project();
    write(dir.path(), "drafts/a.md", "");
    write(dir.path(), "docs/a.md", "");
    write(
        dir.path(),
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"drafts/\"]\n",
    );
    assert_eq!(walked(dir.path()), ["docs/a.md", "drafts/a.md"]);
}

#[test]
fn the_nearest_config_of_the_parent_governs() {
    let dir = project();
    write(dir.path(), "slopvac.toml", "schema_version = 3\n");
    write(dir.path(), "vendor/a.md", "");
    write(dir.path(), "pkg/vendor/a.md", "");
    write(
        dir.path(),
        "pkg/slopvac.toml",
        "schema_version = 3\nexclude = [\"!vendor/\"]\n",
    );
    assert_eq!(walked(dir.path()), ["pkg/vendor/a.md"]);
}

#[test]
fn a_config_that_fails_to_load_opens_every_directory_below_it() {
    let dir = project();
    write(dir.path(), "slopvac.toml", "schema_version = [\n");
    write(dir.path(), "vendor/a.md", "");
    assert_eq!(walked(dir.path()), ["vendor/a.md"]);
}

#[test]
fn a_version_control_directory_is_never_opened_whatever_the_config_says() {
    let dir = project();
    write(
        dir.path(),
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"!**\"]\n",
    );
    write(dir.path(), ".hg/a.md", "");
    write(dir.path(), ".jj/a.md", "");
    write(dir.path(), "docs/a.md", "");
    assert_eq!(walked(dir.path()), ["docs/a.md"]);
}
