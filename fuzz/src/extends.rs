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

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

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

/// Whether any file of `files` has an entry that could leave the project root. `files` holds
/// the final bytes of each file, as the keys of the map name them below the root, and the
/// caller writes exactly these bytes.
///
/// The check must run on the bytes that the loader reads. A fill that turns a file that does
/// not parse into one that does (a bare trailing CR followed by a padding newline) would
/// otherwise hide an entry from the guard and show it to the loader.
#[must_use]
pub fn escapes(files: &BTreeMap<PathBuf, Vec<u8>>) -> bool {
    files.iter().any(|(rel, content)| {
        let dir = rel.parent().unwrap_or(Path::new(""));
        entries(content)
            .iter()
            .any(|entry| leaves_root(dir, entry))
    })
}

/// Fill `content` to `to` bytes with a newline and TOML comment text, so that the fill never
/// adds a key. A longer file stays as it is. The newline can end a line that was open, so the
/// meaning of the file can change: run [`escapes`] on the result.
pub fn pad_to(content: &mut Vec<u8>, to: usize) {
    if content.len() < to {
        content.push(b'\n');
        content.resize(to, b'#');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file that ends in a bare CR. TOML takes only CRLF as a line end, so the file does not
    /// parse and names no path, until `pad_to` puts a newline after the CR.
    const BARE_CR: &[u8] = b"schema_version = 3\nextends = [\"../outside.toml\"]\r";

    #[test]
    fn a_fill_can_make_an_unparsable_escape_visible() {
        assert!(entries(BARE_CR).is_empty(), "the raw file names no path");
        let mut padded = BARE_CR.to_vec();
        pad_to(&mut padded, BARE_CR.len() + 8);
        assert_eq!(entries(&padded), ["../outside.toml"]);
        let raw: BTreeMap<PathBuf, Vec<u8>> =
            [(PathBuf::from("slopvac.toml"), BARE_CR.to_vec())].into();
        assert!(!escapes(&raw), "a guard on the raw bytes misses it");
        let filled: BTreeMap<PathBuf, Vec<u8>> =
            [(PathBuf::from("slopvac.toml"), padded)].into();
        assert!(escapes(&filled), "a guard on the final bytes sees it");
    }

    #[test]
    fn the_guard_reads_the_directory_of_each_file() {
        let body = b"schema_version = 3\nextends = [\"../x.toml\"]\n".to_vec();
        let nested: BTreeMap<PathBuf, Vec<u8>> = [(PathBuf::from("d/a.toml"), body.clone())].into();
        assert!(!escapes(&nested), "../x.toml from d/ stays in the root");
        let root: BTreeMap<PathBuf, Vec<u8>> = [(PathBuf::from("a.toml"), body)].into();
        assert!(escapes(&root));
    }

    #[test]
    fn pad_to_fills_with_comment_text_and_never_shrinks() {
        let mut v = b"a = 1".to_vec();
        pad_to(&mut v, 8);
        assert_eq!(v, b"a = 1\n##");
        pad_to(&mut v, 3);
        assert_eq!(v.len(), 8);
    }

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
