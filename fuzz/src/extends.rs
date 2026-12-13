//! The `extends` guard of the `config_extends` target: the harness never reads a host file.
//!
//! `docs/contract/config.md` section 2.1 lets an `extends` entry name a path, and the output
//! contract of `explain-config` shows a target above the config root as `<external>/<file>`
//! (line 139), so the loader may follow such a path. The target does not assert a refusal. It
//! skips an input whose entries could leave the per-input project directory.
//!
//! `slopvac-config` expands no `~`, environment variable or glob in an entry: the loader joins
//! the entry to the directory of the file that names it and normalises it lexically
//! (`crates/slopvac-config/src/load.rs:942` to `:946`). It treats an entry with a `:` that is
//! not absolute as a pack reference (`load.rs:1014`). So the forms to keep out are an absolute
//! path, a leading `~` (a plain relative name to the loader, but a home path to a shell or a
//! later version) and a `..` that rises above the root.

use std::path::{Component, Path};

use slopvac_config::tree::{Value, parse_toml};

/// The string entries of the top-level `extends` array of a config file. A file that is not
/// UTF-8 or not TOML gives none, because the loader refuses it before it follows any path.
#[must_use]
pub fn entries(bytes: &[u8]) -> Vec<String> {
    let Some(tree) = std::str::from_utf8(bytes)
        .ok()
        .and_then(|text| parse_toml(text).ok())
    else {
        return Vec::new();
    };
    match tree.get("extends").map(|node| &node.value) {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|i| i.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    }
}

/// Whether the loader could read a file outside the project root for `entry`, named by a file
/// in `dir` (relative to the root). A pack reference is no path, so it stays.
#[must_use]
pub fn leaves_root(dir: &Path, entry: &str) -> bool {
    let path = Path::new(entry);
    if entry.contains(':') && !path.is_absolute() {
        return false;
    }
    if path.is_absolute() || entry.starts_with('~') {
        return true;
    }
    let mut depth = 0usize;
    for component in dir.join(path).components() {
        match component {
            Component::Normal(_) => depth += 1,
            Component::ParentDir => match depth.checked_sub(1) {
                Some(d) => depth = d,
                None => return true,
            },
            Component::RootDir | Component::Prefix(_) => return true,
            Component::CurDir => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_entries_that_stay_inside_or_are_packs() {
        let root = Path::new("");
        assert!(!leaves_root(root, "a.toml"));
        assert!(!leaves_root(root, "./a/../b.toml"));
        assert!(!leaves_root(Path::new("d/e"), "../../x.toml"));
        assert!(!leaves_root(root, "acme:base"));
        assert!(!leaves_root(root, "~:base"));
    }

    #[test]
    fn skips_entries_that_leave_the_root() {
        let root = Path::new("");
        assert!(leaves_root(root, "/etc/passwd"));
        assert!(leaves_root(root, "~/x"));
        assert!(leaves_root(root, "~"));
        assert!(leaves_root(root, "../x.toml"));
        assert!(leaves_root(root, "../../x"));
        assert!(leaves_root(Path::new("d"), "../../x"));
        assert!(leaves_root(root, "a/../../x"));
    }

    #[test]
    fn reads_the_entries_of_a_config() {
        assert_eq!(
            entries(b"schema_version = 3\nextends = [\"a\", 1, \"b:c\"]\n"),
            ["a", "b:c"]
        );
        assert!(entries(b"extends = [").is_empty());
        assert!(entries(&[0xff]).is_empty());
        assert!(entries(b"extends = \"a\"").is_empty());
    }
}
