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

use crate::budget::{CONFIG_FILE_BYTES, EXTENDS_BYTES};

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
        entries(content).iter().any(|entry| leaves_root(dir, entry))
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

/// The fill of the files: how the first byte of the `config_extends` input pads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fill {
    /// Every file as written.
    None,
    /// The project config grows to exactly `CONFIG_FILE_BYTES`.
    RootAtCap,
    /// The project config grows to one byte over `CONFIG_FILE_BYTES`.
    RootOverCap,
    /// The first [`pad_limit`] extended files the loader reaches grow to one byte over.
    ExtendedOverCap,
    /// The project config and the first extended files the loader reaches ([`pad_limit`] files
    /// in all) grow to exactly `CONFIG_FILE_BYTES`.
    AllAtCap,
}

impl Fill {
    /// 0 to 3 pick a fill, and the other 12 of 16 values of a byte leave the files as written.
    #[must_use]
    pub const fn from_byte(byte: u8) -> Self {
        match byte % 16 {
            0 => Self::RootAtCap,
            1 => Self::RootOverCap,
            2 => Self::ExtendedOverCap,
            3 => Self::AllAtCap,
            _ => Self::None,
        }
    }
}

/// The name of the project config in the map of files.
pub const ROOT: &str = "slopvac.toml";

/// How many files a whole-bundle fill may pad: just enough to push the bytes the loader reads
/// past the extends budget (`EXTENDS_BYTES`, 8 MiB), at one file of 1 MiB each, plus one.
///
/// Padding more adds nothing the oracle can see in the common case: the loader stops at the
/// budget with `config-budget-exceeded` (and at once on a file over the cap), so the files
/// past that point are never read, yet each costs 1 MiB of TOML parsing, writing and removing.
/// A bundle of 179 files padded in full moved about 180 MiB per input and ran past the 10 s
/// libFuzzer timeout. A count that follows from the pinned budget, and not a fixed number,
/// keeps one source for the limit.
#[must_use]
pub const fn pad_limit() -> usize {
    (EXTENDS_BYTES / CONFIG_FILE_BYTES) as usize + 1
}

/// The files the loader reads under `root`, in the order it first enters them, the root
/// first: depth first over the `extends` entries in order, each file once, a pack reference
/// and a file that is not in `files` left out (`load.rs:895-990`; the walk of
/// `budget::survey` follows the same edges). It reads the bytes it is given.
fn reached(files: &BTreeMap<PathBuf, Vec<u8>>, root: &Path) -> Vec<PathBuf> {
    fn walk(files: &BTreeMap<PathBuf, Vec<u8>>, at: &Path, seen: &mut Vec<PathBuf>) {
        seen.push(at.to_path_buf());
        let dir = at.parent().unwrap_or(Path::new(""));
        for name in entries(&files[at]) {
            if name.contains(':') {
                continue;
            }
            let target = slopvac_fs::lexical_normalize(&dir.join(&name));
            if files.contains_key(&target) && !seen.contains(&target) {
                walk(files, &target, seen);
            }
        }
    }
    let mut seen = Vec::new();
    if files.contains_key(root) {
        walk(files, root, &mut seen);
    }
    seen
}

/// Pad `files` as `fill` says and return the padded map.
///
/// A fill over the whole bundle spends at most [`pad_limit`] files, and spends them on distinct
/// files that the loader reaches: the project config (for `AllAtCap`, which counts it) and then
/// the files reachable through `extends`, in the order the loader reads them. A file nothing
/// extends is never read, so padding it can only hide the budget refusal that the padding is
/// meant to provoke. The walk reads the unpadded bytes, because the padding follows from it.
/// The oracle (`survey`) and [`escapes`] run on the returned bytes. The rare input in which
/// padding changes a parse (the bare CR of [`pad_to`]) therefore changes only which files get
/// padded and not the correctness of the oracle or of the guard.
#[must_use]
pub fn pad(files: BTreeMap<PathBuf, Vec<u8>>, fill: Fill) -> BTreeMap<PathBuf, Vec<u8>> {
    let cap = usize::try_from(CONFIG_FILE_BYTES).expect("1 MiB fits in usize");
    let root = Path::new(ROOT);
    let (to, with_root, take) = match fill {
        Fill::None => return files,
        Fill::RootAtCap => (cap, true, 0),
        Fill::RootOverCap => (cap + 1, true, 0),
        Fill::ExtendedOverCap => (cap + 1, false, pad_limit()),
        Fill::AllAtCap => (cap, true, pad_limit() - 1),
    };
    let mut chosen: Vec<PathBuf> = Vec::new();
    if with_root {
        chosen.push(root.to_path_buf());
    }
    chosen.extend(
        reached(&files, root)
            .into_iter()
            .filter(|p| p != root)
            .take(take),
    );
    let mut files = files;
    for path in chosen {
        if let Some(content) = files.get_mut(&path) {
            pad_to(content, to);
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;
    use slopvac_config::{Code, ConfigError, PackFile, Presets, Setting, load};

    type Files = BTreeMap<PathBuf, Vec<u8>>;

    fn put(files: &mut Files, name: &str, extends: &[&str]) {
        let list: Vec<String> = extends.iter().map(|e| format!("\"{e}\"")).collect();
        let body = format!("schema_version = 3\nextends = [{}]\n", list.join(", "));
        files.insert(PathBuf::from(name), body.into_bytes());
    }

    /// The root extends a chain of ten files, and nine more files sit beside it that nothing
    /// extends. They sort before the chain, as a bundle that lists them first would.
    fn buried_chain() -> Files {
        let mut files = Files::new();
        for i in 1..=9 {
            put(&mut files, &format!("a{i}.toml"), &[]);
        }
        for i in 1..=10 {
            let next = format!("d{:02}.toml", i + 1);
            let name = format!("d{i:02}.toml");
            if i < 10 {
                put(&mut files, &name, &[&next]);
            } else {
                put(&mut files, &name, &[]);
            }
        }
        put(&mut files, ROOT, &["d01.toml"]);
        files
    }

    struct NoPresets;

    impl Presets for NoPresets {
        fn style(&self, _name: &str) -> Option<Vec<Setting>> {
            None
        }

        fn genre_chain(&self, _name: &str) -> Vec<Vec<Setting>> {
            Vec::new()
        }

        fn pack_config(&self, _name: &str) -> Option<PackFile> {
            None
        }
    }

    /// The codes of a real load of `files`.
    fn run(files: &Files) -> Result<(), Vec<&'static str>> {
        let dir = tempfile::tempdir().expect("tempdir");
        for (rel, body) in files {
            std::fs::write(dir.path().join(rel), body).expect("write");
        }
        match load(&dir.path().join(ROOT), &NoPresets) {
            Ok(_) => Ok(()),
            Err(ConfigError::TooLarge { .. }) => Err(vec![Code::TooLarge.as_str()]),
            Err(ConfigError::Rejected(r)) => {
                Err(r.diagnostics.iter().map(|d| d.code.as_str()).collect())
            }
            Err(_) => Err(vec!["other"]),
        }
    }

    fn sizes(files: &Files, over: usize) -> Vec<&str> {
        files
            .iter()
            .filter(|(_, c)| c.len() >= over)
            .map(|(p, _)| p.to_str().expect("utf8"))
            .collect()
    }

    #[test]
    fn a_fill_spends_its_files_on_the_ones_the_loader_reaches() {
        let cap = CONFIG_FILE_BYTES as usize;
        let files = buried_chain();
        assert_eq!(files.len(), 20);

        let all = pad(files.clone(), Fill::AllAtCap);
        assert_eq!(all[Path::new(ROOT)].len(), cap, "the root is padded");
        let padded = sizes(&all, cap);
        assert_eq!(padded.len(), pad_limit(), "{padded:?}");
        assert!(
            padded.iter().all(|p| *p == ROOT || p.starts_with('d')),
            "only reached files are padded: {padded:?}"
        );
        assert_eq!(run(&all), Err(vec!["config-budget-exceeded"]));

        let over = pad(files.clone(), Fill::ExtendedOverCap);
        assert!(over[Path::new(ROOT)].len() < cap, "the root is not padded");
        let padded = sizes(&over, cap + 1);
        assert_eq!(padded.len(), pad_limit(), "{padded:?}");
        assert!(padded.iter().all(|p| p.starts_with('d')), "{padded:?}");
        assert_eq!(run(&over), Err(vec!["config-too-large"]));
    }

    #[test]
    fn a_179_file_bundle_pads_only_what_the_budget_needs() {
        let mut files = Files::new();
        let names: Vec<String> = (0..178).map(|i| format!("f{i:03}.toml")).collect();
        let list: Vec<&str> = names.iter().map(String::as_str).collect();
        put(&mut files, ROOT, &list);
        for name in &names {
            put(&mut files, name, &[]);
        }
        let all = pad(files.clone(), Fill::AllAtCap);
        let n = sizes(&all, CONFIG_FILE_BYTES as usize).len();
        assert_eq!(n, pad_limit());
        assert_eq!(n, 9);
        assert!(
            n as u64 * CONFIG_FILE_BYTES > EXTENDS_BYTES,
            "the padded total exceeds the extends budget"
        );
        assert_eq!(pad(files.clone(), Fill::None), files);
        let root = pad(files, Fill::RootOverCap);
        assert_eq!(sizes(&root, CONFIG_FILE_BYTES as usize), [ROOT]);
    }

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
        let filled: BTreeMap<PathBuf, Vec<u8>> = [(PathBuf::from("slopvac.toml"), padded)].into();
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
