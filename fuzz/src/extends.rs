//! The `extends` guard of the `config_extends` property (`cases.rs`): the harness never reads a host file.
//!
//! `docs/contract/config.md` section 2.1 lets an `extends` entry name a path, and the output
//! contract of `explain-config` shows a target above the config root as `<external>/<file>`
//! (line 139), so the loader may follow such a path. The target does not assert a refusal. It
//! skips an input whose entries could leave the per-input project directory.
//!
//! `slopvac-config` expands no `~`, environment variable or glob in an entry: the loader joins
//! the entry to the directory of the file that names it and normalises it lexically
//! (`crates/slopvac-config/src/load.rs:942` to `:946`). It treats an entry with a `:` that is
//! not absolute as a plugin reference (`load.rs:1014`). So the forms to keep out are an absolute
//! path, a leading `~` (a plain relative name to the loader, but a home path to a shell or a
//! later version) and a `..` that rises above the root.

use std::collections::{BTreeMap, HashSet};
use std::path::{Component, Path, PathBuf};

use slopvac_config::tree::{Value, parse_toml};

use crate::budget::{CONFIG_FILE_BYTES, EXTENDS_BYTES, EXTENDS_DEPTH};

/// The string entries of the top-level `extends` array of a config file. A file that is not
/// UTF-8 or not TOML gives none, because the loader refuses it before it follows any path.
#[must_use]
pub fn entries(bytes: &[u8]) -> Vec<String> {
    #[cfg(test)]
    tests::PARSES.with(|c| c.set(c.get() + 1));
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
/// in `dir` (relative to the root). A plugin reference is no path, so it stays.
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

/// Why the case probe refused a scratch directory.
///
/// This is a contributor tool, not the CLI: it renders its own messages and does not use the
/// message registry or `thiserror` (`docs/engineering.md:13,21,249`).
#[derive(Debug)]
pub enum ProbeKind {
    /// The probe file could not be written.
    Write(std::io::Error),
    /// The lookup of the folded name failed, so the volume's behaviour is unknown.
    Indeterminate(std::io::Error),
    /// The volume folds case.
    Folds,
    /// The volume does not fold case, but the probe file could not be removed.
    Cleanup(std::io::Error),
}

/// A refusal of the case probe. `cleanup` holds the failure to remove what the probe wrote,
/// when there was one: the refusal and the leftover file are both reported.
#[derive(Debug)]
pub struct ProbeError {
    /// The directory that was probed.
    pub dir: PathBuf,
    /// What went wrong.
    pub kind: ProbeKind,
    /// The error from removing the probe file, if that failed too.
    pub cleanup: Option<std::io::Error>,
}

impl std::fmt::Display for ProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let dir = self.dir.display();
        match &self.kind {
            ProbeKind::Write(e) => write!(f, "cannot probe {dir}: {e}")?,
            ProbeKind::Indeterminate(e) => {
                write!(f, "cannot tell whether {dir} folds case: {e}")?;
            }
            ProbeKind::Folds => write!(
                f,
                "config_extends needs a case-sensitive scratch directory, but {dir} folds case. \
                 Point TMPDIR at a case-sensitive scratch directory (Linux tmpfs or ext4 is the \
                 supported one)."
            )?,
            ProbeKind::Cleanup(e) => write!(f, "cannot remove the probe file in {dir}: {e}")?,
        }
        if let Some(e) = &self.cleanup {
            write!(f, "; the probe file was not removed: {e}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ProbeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.kind {
            ProbeKind::Write(e) | ProbeKind::Indeterminate(e) | ProbeKind::Cleanup(e) => Some(e),
            ProbeKind::Folds => self.cleanup.as_ref().map(|e| e as _),
        }
    }
}

/// Refuse a scratch directory on a case-insensitive volume (the macOS default).
///
/// The oracle in `budget::survey` keys files by exact name, so an `extends` entry `A.toml`
/// beside a file `a.toml` is `Missing` to it. On a case-insensitive volume the loader opens
/// `a.toml` and loads, and the target would panic on a false finding. Two bundle files whose
/// names differ only in case would also overwrite each other there. The probe writes `Probe`
/// and looks for `probe`, then removes what it wrote, on every path.
///
/// # Errors
/// A [`ProbeError`] when `dir` is case-insensitive, when the probe cannot run, or when the
/// lookup is indeterminate (the I/O cause is kept, and is never read as "not folded").
pub fn require_case_sensitive(dir: &Path) -> Result<(), ProbeError> {
    probe_with(dir, |p| p.try_exists())
}

/// [`require_case_sensitive`] with the lookup of the folded name injected.
fn probe_with(
    dir: &Path,
    exists: impl FnOnce(&Path) -> std::io::Result<bool>,
) -> Result<(), ProbeError> {
    let upper = dir.join("CaseProbe");
    let fail = |kind, cleanup| ProbeError {
        dir: dir.to_path_buf(),
        kind,
        cleanup,
    };
    if let Err(e) = std::fs::write(&upper, b"") {
        // A partial write can leave the file behind.
        let cleanup = match std::fs::remove_file(&upper) {
            Err(c) if c.kind() != std::io::ErrorKind::NotFound => Some(c),
            _ => None,
        };
        return Err(fail(ProbeKind::Write(e), cleanup));
    }
    let looked = exists(&dir.join("caseprobe"));
    let cleanup = std::fs::remove_file(&upper).err();
    match looked {
        Err(e) => Err(fail(ProbeKind::Indeterminate(e), cleanup)),
        Ok(true) => Err(fail(ProbeKind::Folds, cleanup)),
        Ok(false) => cleanup.map_or(Ok(()), |e| Err(fail(ProbeKind::Cleanup(e), None))),
    }
}

/// Why [`private_scratch`] gave no directory. The causes stay typed until the target prints
/// them.
#[derive(Debug)]
pub enum ScratchError {
    /// The directory could not be created.
    Create(std::io::Error),
    /// The probe refused the directory, and it was removed.
    Refused(ProbeError),
    /// The probe refused the directory, and removing it failed too.
    RefusedAndKept {
        /// The refusal.
        refusal: ProbeError,
        /// The directory left behind.
        path: PathBuf,
        /// Why it was not removed.
        cause: std::io::Error,
    },
}

impl std::fmt::Display for ScratchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Create(e) => write!(f, "cannot create the scratch directory: {e}"),
            Self::Refused(r) => write!(f, "{r}"),
            Self::RefusedAndKept {
                refusal,
                path,
                cause,
            } => write!(
                f,
                "{refusal}; the scratch directory {} was not removed: {cause}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for ScratchError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Create(e) | Self::RefusedAndKept { cause: e, .. } => Some(e),
            Self::Refused(r) => Some(r),
        }
    }
}

/// Make a private scratch directory and probe it. The caller owns the directory, which is
/// removed when it drops. The directory is removed on every refusal, and a failure to remove
/// it is reported with the refusal.
///
/// # Errors
/// A [`ScratchError`] for the operator.
pub fn private_scratch(prefix: &str) -> Result<tempfile::TempDir, ScratchError> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(prefix);
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
    let dir = builder.tempdir().map_err(ScratchError::Create)?;
    match require_case_sensitive(dir.path()) {
        Ok(()) => Ok(dir),
        Err(refusal) => {
            let path = dir.path().to_path_buf();
            Err(match dir.close() {
                Ok(()) => ScratchError::Refused(refusal),
                Err(cause) => ScratchError::RefusedAndKept {
                    refusal,
                    path,
                    cause,
                },
            })
        }
    }
}

/// The path an `extends` entry of a file in `dir` names, as the loader joins and normalises it
/// (`load.rs:942` to `:946`). A plugin reference names no file, so it gives none.
#[must_use]
pub fn edge_target(dir: &Path, entry: &str) -> Option<PathBuf> {
    (!entry.contains(':')).then(|| slopvac_fs::lexical_normalize(&dir.join(entry)))
}

/// Pad `files` as `fill` says and return the padded map.
///
/// A fill over the whole bundle spends at most [`pad_limit`] files, and spends them on distinct
/// files that the loader reaches: the project config (for `AllAtCap`, which counts it) and then
/// the files reachable through `extends`, in the order the loader reads them. A file nothing
/// extends is never read, so padding it can only hide the budget refusal that the padding is
/// meant to provoke.
///
/// The walk pads on visit. It enters a file, pads it if its fill says so and a slot is left,
/// and only then reads its `extends` entries, from the padded bytes. Padding can change a parse
/// (a bare trailing CR followed by the padding newline turns a file that names no path into one
/// that names several), so the edges that the walk follows are the edges the loader sees. The
/// oracle (`survey`) and [`escapes`] run on the returned bytes.
///
/// The walk is bounded. `None`, `RootAtCap` and `RootOverCap` read no file but the root. The
/// others stop once the slots are spent, enter no file deeper than the loader's extends depth
/// ([`EXTENDS_DEPTH`], the project config at level 0), and do not follow a plugin reference, a
/// missing file or a file already entered.
#[must_use]
pub fn pad(files: BTreeMap<PathBuf, Vec<u8>>, fill: Fill) -> BTreeMap<PathBuf, Vec<u8>> {
    let cap = usize::try_from(CONFIG_FILE_BYTES).expect("1 MiB fits in usize");
    let root = Path::new(ROOT);
    let (to, with_root) = match fill {
        Fill::None => return files,
        Fill::RootAtCap | Fill::RootOverCap => {
            let to = if fill == Fill::RootAtCap {
                cap
            } else {
                cap + 1
            };
            let mut files = files;
            if let Some(content) = files.get_mut(root) {
                pad_to(content, to);
            }
            return files;
        }
        Fill::ExtendedOverCap => (cap + 1, false),
        Fill::AllAtCap => (cap, true),
    };
    let mut files = files;
    if !files.contains_key(root) {
        return files;
    }
    let mut slots = pad_limit();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    // One frame per file on the path: its directory and the entries still to follow.
    let mut frames: Vec<(PathBuf, std::vec::IntoIter<String>)> = Vec::new();
    let mut next = Some(root.to_path_buf());
    loop {
        if let Some(at) = next.take() {
            seen.insert(at.clone());
            let content = files.get_mut(&at).expect("a visited file is in the map");
            if slots > 0 && (with_root || at != root) {
                pad_to(content, to);
                slots -= 1;
            }
            if slots == 0 {
                break;
            }
            // The project config is level 0, so a frame count of `EXTENDS_DEPTH` is the
            // deepest level the loader enters.
            let entries = if frames.len() < EXTENDS_DEPTH {
                entries(content)
            } else {
                Vec::new()
            };
            let dir = at.parent().unwrap_or(Path::new("")).to_path_buf();
            frames.push((dir, entries.into_iter()));
        }
        let Some((dir, rest)) = frames.last_mut() else {
            break;
        };
        match rest.next() {
            None => {
                frames.pop();
            }
            Some(entry) => {
                next =
                    edge_target(dir, &entry).filter(|t| files.contains_key(t) && !seen.contains(t));
            }
        }
    }
    files
}

/// A relative path that is safe to create under the scratch directory: plain components only,
/// and ASCII only. The ASCII rule is deliberate. APFS aliases NFC and NFD spellings of a name,
/// even on a case-sensitive volume, and the case probe cannot see that, so the oracle's exact
/// name match would disagree with the loader. An ASCII name has one spelling.
#[must_use]
pub fn writable(name: &str) -> Option<PathBuf> {
    let path = Path::new(name);
    let plain = name.is_ascii()
        && path.components().all(|c| matches!(c, Component::Normal(_)))
        && path.components().next().is_some();
    plain.then(|| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use slopvac_config::{Code, ConfigError, PluginFile, Presets, Setting, load};

    type Files = BTreeMap<PathBuf, Vec<u8>>;

    thread_local! {
        /// How many files `entries` has read on this thread.
        pub(super) static PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    fn parses_during<T>(f: impl FnOnce() -> T) -> (T, usize) {
        let before = PARSES.with(std::cell::Cell::get);
        let out = f();
        (out, PARSES.with(std::cell::Cell::get) - before)
    }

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

        fn plugin_config(&self, _name: &str) -> Option<PluginFile> {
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

    #[test]
    fn a_generated_name_is_ascii_only() {
        assert_eq!(writable("a/b.toml"), Some(PathBuf::from("a/b.toml")));
        // NFC and NFD spellings of one name, which APFS treats as the same file.
        assert_eq!(writable("caf\u{e9}.toml"), None);
        assert_eq!(writable("cafe\u{301}.toml"), None);
        assert_eq!(writable("../a.toml"), None);
        assert_eq!(writable(""), None);
    }

    #[test]
    fn a_case_folding_volume_is_the_one_the_probe_refuses() {
        // The bundle of the bead: the root extends `A.toml`, the bundle holds `a.toml`.
        let mut files = Files::new();
        put(&mut files, ROOT, &["A.toml"]);
        put(&mut files, "a.toml", &[]);
        assert!(matches!(
            crate::budget::survey(&files, Path::new(ROOT)),
            crate::budget::Shape::Missing
        ));
        let dir = tempfile::tempdir().expect("tempdir");
        let folds = run(&files).is_ok();
        let verdict = require_case_sensitive(dir.path());
        // The loader finds `a.toml` exactly where the probe says the volume folds case, so the
        // target either refuses to start or the oracle is right.
        assert_eq!(verdict.is_err(), folds, "{verdict:?}");
        if let Err(e) = verdict {
            assert!(matches!(e.kind, ProbeKind::Folds), "{e:?}");
            assert!(e.to_string().contains("case-sensitive"), "{e}");
        }
        assert_eq!(std::fs::read_dir(dir.path()).expect("list").count(), 0);
    }

    #[test]
    fn the_probe_names_an_unwritable_directory() {
        let dir = tempfile::tempdir().expect("tempdir");
        let gone = dir.path().join("missing");
        let e = require_case_sensitive(&gone).expect_err("no such directory");
        assert!(matches!(e.kind, ProbeKind::Write(_)), "{e:?}");
        assert!(e.to_string().contains("cannot probe"), "{e}");
    }

    #[test]
    fn an_indeterminate_lookup_is_an_error_with_its_cause_and_cleans_up() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cause = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let e = probe_with(dir.path(), |_| Err(cause)).expect_err("indeterminate");
        assert!(
            matches!(&e.kind, ProbeKind::Indeterminate(c) if c.kind() == std::io::ErrorKind::PermissionDenied),
            "{e:?}"
        );
        assert!(e.cleanup.is_none());
        assert!(std::error::Error::source(&e).is_some());
        assert!(e.to_string().contains("cannot tell"), "{e}");
        assert_eq!(std::fs::read_dir(dir.path()).expect("list").count(), 0);
    }

    #[test]
    fn a_failed_cleanup_is_reported_with_the_refusal() {
        let dir = tempfile::tempdir().expect("tempdir");
        let probe = dir.path().join("CaseProbe");
        // The lookup removes the probe file first, so the cleanup that follows fails.
        let e = probe_with(dir.path(), |_| {
            std::fs::remove_file(&probe).expect("remove");
            Ok(true)
        })
        .expect_err("folds");
        assert!(matches!(e.kind, ProbeKind::Folds), "{e:?}");
        assert!(e.cleanup.is_some(), "{e:?}");
        assert!(e.to_string().contains("was not removed"), "{e}");
    }

    #[test]
    fn a_cleanup_only_failure_renders_as_a_cleanup_failure() {
        let dir = tempfile::tempdir().expect("tempdir");
        let probe = dir.path().join("CaseProbe");
        let e = probe_with(dir.path(), |_| {
            std::fs::remove_file(&probe).expect("remove");
            Ok(false)
        })
        .expect_err("cleanup");
        assert!(matches!(e.kind, ProbeKind::Cleanup(_)), "{e:?}");
        assert!(e.cleanup.is_none());
        let text = e.to_string();
        assert!(text.contains("cannot remove the probe file"), "{text}");
        assert!(!text.contains("cannot probe"), "{text}");
        assert!(std::error::Error::source(&e).is_some());
    }

    #[test]
    fn a_clean_lookup_passes_and_leaves_nothing() {
        let dir = tempfile::tempdir().expect("tempdir");
        probe_with(dir.path(), |_| Ok(false)).expect("not folded");
        assert_eq!(std::fs::read_dir(dir.path()).expect("list").count(), 0);
    }

    #[test]
    fn the_private_scratch_is_given_only_when_the_probe_passes_and_drops_clean() {
        let folds = run(&{
            let mut f = Files::new();
            put(&mut f, ROOT, &["A.toml"]);
            put(&mut f, "a.toml", &[]);
            f
        })
        .is_ok();
        match private_scratch("slopvac-fuzz-test-") {
            Ok(dir) => {
                assert!(!folds);
                let path = dir.path().to_path_buf();
                assert!(path.is_dir());
                drop(dir);
                assert!(!path.exists(), "{} was left behind", path.display());
            }
            Err(e) => {
                assert!(folds, "{e}");
                assert!(e.to_string().contains("case-sensitive"), "{e}");
            }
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

    /// A root whose `extends` line ends in a bare CR, over an eight-file chain. The root does
    /// not parse until the padding newline follows the CR, and then it names the chain.
    #[test]
    fn padding_a_root_that_only_parses_when_padded_still_reaches_its_chain() {
        let mut files = Files::new();
        for i in 1..=8 {
            let name = format!("c{i}.toml");
            if i < 8 {
                put(&mut files, &name, &[&format!("c{}.toml", i + 1)]);
            } else {
                put(&mut files, &name, &[]);
            }
        }
        files.insert(
            PathBuf::from(ROOT),
            b"schema_version = 3\nextends = [\"c1.toml\"]\r".to_vec(),
        );
        assert!(entries(&files[Path::new(ROOT)]).is_empty());
        let all = pad(files, Fill::AllAtCap);
        assert_eq!(sizes(&all, CONFIG_FILE_BYTES as usize).len(), pad_limit());
        assert_eq!(run(&all), Err(vec!["config-budget-exceeded"]));
    }

    #[test]
    fn a_root_only_fill_parses_no_other_file() {
        let mut files = Files::new();
        let names: Vec<String> = (0..20).map(|i| format!("f{i:02}.toml")).collect();
        let list: Vec<&str> = names.iter().map(String::as_str).collect();
        put(&mut files, ROOT, &list);
        for name in &names {
            put(&mut files, name, &[]);
        }
        for fill in [Fill::None, Fill::RootAtCap, Fill::RootOverCap] {
            let (_, n) = parses_during(|| pad(files.clone(), fill));
            assert_eq!(n, 0, "{fill:?} parses no file");
        }
        let (_, n) = parses_during(|| pad(files.clone(), Fill::AllAtCap));
        assert!(n <= pad_limit(), "the walk stops with the slots: {n}");
    }

    #[test]
    fn the_walk_stops_with_the_slots_on_a_long_chain() {
        let mut files = Files::new();
        put(&mut files, ROOT, &["l01.toml"]);
        for i in 1..=EXTENDS_DEPTH + 10 {
            put(
                &mut files,
                &format!("l{i:02}.toml"),
                &[&format!("l{:02}.toml", i + 1)],
            );
        }
        let (_, n) = parses_during(|| pad(files, Fill::ExtendedOverCap));
        assert!(n <= pad_limit() + 1, "{n}");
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
    fn keeps_entries_that_stay_inside_or_are_plugins() {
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
