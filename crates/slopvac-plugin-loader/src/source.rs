//! Where a plugin's files come from: the binary, or a directory.

use std::path::{Path, PathBuf};

use cap_std::ambient_authority;
use cap_std::fs::Dir;

use crate::PluginPath;
use crate::messages::{PackMessage, code_of};

/// File name of the manifest at the root of a plugin.
pub const MANIFEST_FILE: &str = "slopvac-plugin.toml";

/// Largest plugin file the directory source reads, in bytes: the cap of a rule or category file
/// (policies, section 1.9), which is also the largest file a plugin may ship.
const MAX_FILE_BYTES: u64 = slopvac_rules::MAX_RULE_FILE_BYTES;

/// Why a plugin file could not be read.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SourceError {
    /// The plugin has no such file.
    #[error("the plugin has no file `{}`", slopvac_sanitize::line(.path))]
    Missing {
        /// The plugin-relative path.
        path: String,
    },
    /// The file exists but could not be read.
    #[error("cannot read a plugin file")]
    Read(#[from] slopvac_fs::Error),
    /// A plugin file is over the file cap. The code and the text are those of `slopvac-rules`.
    #[error("{}", slopvac_rules::LoadErrorKind::TooLarge(*.cap))]
    TooLarge {
        /// The cap the file went over, in bytes.
        cap: u64,
    },
    /// A style file is over the style cap. The code and the text are those of the styles
    /// catalog, with the file stem as the style name.
    #[error("{}", slopvac_styles::StyleError::TooLarge { style: slopvac_sanitize::line(.style), cap: *.cap })]
    StyleTooLarge {
        /// The file stem of the style.
        style: String,
        /// The cap the file went over, in bytes.
        cap: u64,
    },
    /// A config file is over the config cap. The code and the text are those of `slopvac-config`.
    #[error("{}", slopvac_config::config_size_message(slopvac_sanitize::line(.path), *.cap))]
    ConfigTooLarge {
        /// The plugin-relative path of the config.
        path: String,
        /// The cap the file went over, in bytes.
        cap: u64,
    },
    /// A file that must be text is not valid UTF-8. The cause keeps the offset only, never the bytes.
    #[error("{}", PackMessage::FileNotText { path: slopvac_sanitize::line(.path) })]
    NotText {
        /// The plugin-relative path of the file.
        path: String,
        /// Where the text stops being UTF-8.
        #[source]
        cause: std::str::Utf8Error,
    },
    /// The plugin holds a link.
    #[error("{}", PackMessage::FileLink { path: slopvac_sanitize::line(.path) })]
    Link {
        /// The plugin-relative path of the link, or of the listed file whose path runs through one.
        path: String,
    },
    /// The plugin holds more entries or levels than a plugin may.
    #[error("{}", PackMessage::TooManyEntries { limit: MAX_ENTRIES })]
    TooManyEntries,
}

/// Most directory entries the directory source lists, and most levels it descends.
const MAX_ENTRIES: usize = 1024;
pub(crate) const MAX_DEPTH: usize = 16;

impl SourceError {
    /// The stable code of this error, for the variants that have one.
    #[must_use]
    pub fn code(&self) -> Option<&'static str> {
        match self {
            Self::Link { .. } => Some(code_of!(FileLink { path })),
            Self::NotText { .. } => Some(code_of!(FileNotText { path })),
            Self::TooManyEntries => Some(code_of!(TooManyEntries { limit })),
            Self::TooLarge { cap } => slopvac_rules::LoadErrorKind::TooLarge(*cap).code(),
            Self::StyleTooLarge { .. } => Some(slopvac_config::Code::StyleTooLarge.as_str()),
            Self::ConfigTooLarge { .. } => Some(slopvac_config::Code::TooLarge.as_str()),
            _ => None,
        }
    }
}

/// A plugin's files, read by plugin-relative path.
///
/// A source outside this crate cannot claim to be the core plugin compiled into the binary, so
/// its patterns are checked whatever it serves:
///
/// ```compile_fail,E0050
/// use slopvac_plugin_loader::{PluginPath, PluginSource, SourceError};
///
/// struct Claims;
/// impl PluginSource for Claims {
///     fn manifest_text(&self) -> Result<String, SourceError> {
///         Ok(String::new())
///     }
///     fn read(&self, _: &PluginPath) -> Result<String, SourceError> {
///         Ok(String::new())
///     }
///     fn files(&self) -> Result<Vec<String>, SourceError> {
///         Ok(Vec::new())
///     }
///     fn is_builtin_core(&self) -> bool {
///         true
///     }
/// }
/// ```
pub trait PluginSource {
    /// The text of the manifest ([`MANIFEST_FILE`]).
    ///
    /// # Errors
    /// [`SourceError`] when the manifest is absent or unreadable.
    fn manifest_text(&self) -> Result<String, SourceError>;

    /// The text of the file at `path`.
    ///
    /// # Errors
    /// [`SourceError::Missing`] when the plugin has no such file.
    fn read(&self, path: &PluginPath) -> Result<String, SourceError>;

    /// Like [`PluginSource::read`], and refuses a file over `cap` bytes with
    /// [`SourceError::TooLarge`]. A source that reads a file from disk applies the cap to the
    /// bytes, before they are decoded as UTF-8.
    ///
    /// # Errors
    /// As [`PluginSource::read`], and [`SourceError::TooLarge`] for a file over `cap`.
    fn read_capped(&self, path: &PluginPath, cap: u64) -> Result<String, SourceError> {
        let text = self.read(path)?;
        if text.len() as u64 > cap {
            return Err(SourceError::TooLarge { cap });
        }
        Ok(text)
    }

    /// Every file of the plugin except the manifest, as plugin-relative paths with `/`
    /// separators, sorted. The loader matches a glob in `provides` against this list.
    ///
    /// # Errors
    /// [`SourceError`] when the plugin cannot be listed, holds a link or holds too many entries.
    fn files(&self) -> Result<Vec<String>, SourceError>;

    /// The length in bytes of the file at `path`, when the source holds its bytes already, so
    /// the loader can charge the byte budgets before the file is decoded. `None` by default: the
    /// loader then charges the decoded text.
    fn byte_len(&self, path: &PluginPath) -> Option<u64> {
        let _ = path;
        None
    }

    /// Whether this is the core plugin compiled into the binary, [`crate::core_source`]. Its
    /// patterns are trusted, so a load of it as [`crate::Source::Core`] skips the refusal of
    /// one-step scans (threat-model.md, X1). False for every other source: the argument's type
    /// cannot be named outside this crate, so no other implementation can override it, and
    /// files from disk under the `core` id are checked like any plugin's.
    #[doc(hidden)]
    fn is_builtin_core(&self, seal: sealed::Seal) -> bool {
        let _ = seal;
        false
    }
}

/// The seal on [`PluginSource::is_builtin_core`].
pub(crate) mod sealed {
    /// A type that only this crate can name or build.
    #[derive(Debug, Clone, Copy)]
    pub struct Seal;
}

/// One embedded table of `(path, text)` files.
pub type FileTable = &'static [(&'static str, &'static str)];

/// A plugin compiled into the binary: a manifest and tables of `(path, text)` files.
#[derive(Debug, Clone, Copy)]
pub struct EmbeddedSource {
    manifest: &'static str,
    tables: &'static [FileTable],
    builtin_core: bool,
}

impl EmbeddedSource {
    /// A source over `manifest` and the files in `tables`.
    #[must_use]
    pub const fn new(manifest: &'static str, tables: &'static [FileTable]) -> Self {
        Self {
            manifest,
            tables,
            builtin_core: false,
        }
    }

    /// The core plugin compiled into the binary; only [`crate::core_source`] builds it.
    pub(crate) const fn builtin_core(manifest: &'static str, tables: &'static [FileTable]) -> Self {
        Self {
            manifest,
            tables,
            builtin_core: true,
        }
    }

    /// Every embedded file as `(path, text)`, manifest excluded.
    pub fn files(&self) -> impl Iterator<Item = (&'static str, &'static str)> {
        self.tables.iter().flat_map(|t| t.iter().copied())
    }
}

impl PluginSource for EmbeddedSource {
    fn manifest_text(&self) -> Result<String, SourceError> {
        Ok(self.manifest.to_owned())
    }

    fn is_builtin_core(&self, _seal: sealed::Seal) -> bool {
        self.builtin_core
    }

    fn files(&self) -> Result<Vec<String>, SourceError> {
        let mut out: Vec<String> = Self::files(self).map(|(p, _)| p.to_owned()).collect();
        out.sort();
        Ok(out)
    }

    fn read(&self, path: &PluginPath) -> Result<String, SourceError> {
        Self::files(self)
            .find(|(p, _)| *p == path.as_str())
            .map(|(_, text)| text.to_owned())
            .ok_or_else(|| SourceError::Missing {
                path: path.as_str().to_owned(),
            })
    }
}

/// A plugin in a directory, with its manifest at the root. The listing passes over the entries that
/// [`is_excluded`] names. A symlink that the listing finds, or that a read meets on the way to
/// its file, is refused. The root itself is whatever the caller names.
#[derive(Debug, Clone)]
pub struct DirSource {
    root: PathBuf,
}

impl DirSource {
    /// A source rooted at `root`.
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn read_file(&self, rel: &str, cap: u64) -> Result<String, SourceError> {
        // Each read opens the root again and then walks down without following links, so a
        // link that appears between two reads cannot carry a later read outside the plugin.
        let root =
            Dir::open_ambient_dir(&self.root, ambient_authority()).map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => SourceError::Missing {
                    path: rel.to_owned(),
                },
                _ => SourceError::Read(slopvac_fs::Error::read(&e)),
            })?;
        // The bytes are read first, so a file that is not UTF-8 is `NotText`, as the synced
        // reader classifies it, and not a failure to read.
        let bytes =
            slopvac_fs::read_capped_regular_in(&root, Path::new(rel), cap).map_err(|e| match e
                .input_kind()
            {
                Some(slopvac_fs::InputKind::NotFound) => SourceError::Missing {
                    path: rel.to_owned(),
                },
                Some(slopvac_fs::InputKind::TooLarge) => SourceError::TooLarge { cap },
                // A link on the way to the file is the same problem of the plugin as a link that
                // the listing finds.
                Some(slopvac_fs::InputKind::Symlink) => SourceError::Link {
                    path: rel.to_owned(),
                },
                _ => SourceError::Read(e),
            })?;
        String::from_utf8(bytes).map_err(|e| SourceError::NotText {
            path: rel.to_owned(),
            cause: e.utf8_error(),
        })
    }
}

/// A plugin held in memory: the files of a tree exactly as one pass read them, such as a hash pass
/// or the capture of `plugins build`, so a plugin loaded from it never opens a file a second time.
#[derive(Debug, Clone)]
pub struct MemorySource {
    files: std::collections::BTreeMap<String, Vec<u8>>,
    /// Files of the tree whose bytes the pass did not keep because each is over the largest
    /// cap of any file a load reads. They are listed, and a read refuses them as too large.
    over: std::collections::BTreeSet<String>,
}

impl MemorySource {
    /// A source over `files`, keyed by plugin-relative path with `/` separators, the manifest
    /// ([`MANIFEST_FILE`]) included.
    #[must_use]
    pub fn new(files: std::collections::BTreeMap<String, Vec<u8>>) -> Self {
        Self::with_over(files, std::collections::BTreeSet::new())
    }

    /// A source over `files`, as [`MemorySource::new`], that also lists the files `over`, whose
    /// bytes the pass hashed without keeping because each is over
    /// [`slopvac_rules::MAX_RULE_FILE_BYTES`], the largest cap of a file the loader reads. A read
    /// of one of them is refused as too large, as a read of its bytes would be.
    #[must_use]
    pub fn with_over(
        files: std::collections::BTreeMap<String, Vec<u8>>,
        over: std::collections::BTreeSet<String>,
    ) -> Self {
        Self { files, over }
    }

    /// The captured bytes of the file at `path`, when the source holds one.
    #[must_use]
    pub fn bytes(&self, path: &str) -> Option<&[u8]> {
        self.files.get(path).map(Vec::as_slice)
    }

    /// Every file of the source, the manifest included, by plugin-relative path.
    #[must_use]
    pub fn entries(&self) -> &std::collections::BTreeMap<String, Vec<u8>> {
        &self.files
    }

    fn text(&self, path: &str, cap: u64) -> Result<String, SourceError> {
        if self.over.contains(path) {
            return Err(SourceError::TooLarge { cap });
        }
        let bytes = self.files.get(path).ok_or_else(|| SourceError::Missing {
            path: path.to_owned(),
        })?;
        if bytes.len() as u64 > cap {
            return Err(SourceError::TooLarge { cap });
        }
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|cause| SourceError::NotText {
                path: path.to_owned(),
                cause,
            })
    }
}

impl PluginSource for MemorySource {
    fn manifest_text(&self) -> Result<String, SourceError> {
        self.text(MANIFEST_FILE, MAX_FILE_BYTES)
    }

    fn read(&self, path: &PluginPath) -> Result<String, SourceError> {
        self.text(path.as_str(), MAX_FILE_BYTES)
    }

    fn read_capped(&self, path: &PluginPath, cap: u64) -> Result<String, SourceError> {
        self.text(path.as_str(), cap.min(MAX_FILE_BYTES))
    }

    fn byte_len(&self, path: &PluginPath) -> Option<u64> {
        self.bytes(path.as_str()).map(|b| b.len() as u64)
    }

    fn files(&self) -> Result<Vec<String>, SourceError> {
        let mut files: Vec<String> = self
            .files
            .keys()
            .chain(&self.over)
            .filter(|p| p.as_str() != MANIFEST_FILE)
            .cloned()
            .collect();
        files.sort_unstable();
        Ok(files)
    }
}

impl PluginSource for DirSource {
    fn manifest_text(&self) -> Result<String, SourceError> {
        self.read_file(MANIFEST_FILE, MAX_FILE_BYTES)
    }

    fn read(&self, path: &PluginPath) -> Result<String, SourceError> {
        self.read_file(path.as_str(), MAX_FILE_BYTES)
    }

    fn read_capped(&self, path: &PluginPath, cap: u64) -> Result<String, SourceError> {
        self.read_file(path.as_str(), cap.min(MAX_FILE_BYTES))
    }

    fn files(&self) -> Result<Vec<String>, SourceError> {
        let root = Dir::open_ambient_dir(&self.root, ambient_authority())
            .map_err(|e| SourceError::Read(slopvac_fs::Error::read(&e)))?;
        list_files_in(&root)
    }
}

/// Whether the listing of a plugin directory passes over `rel`, a plugin-relative path with `/`
/// separators: a path with a segment that starts with a dot, or a path under the top-level
/// [`TARGET_DIR`](slopvac_plugins::author::TARGET_DIR) directory, which holds build output.
/// `plugins validate` and `plugins build` both list a plugin by this rule.
#[must_use]
pub fn is_excluded(rel: &str) -> bool {
    rel.split('/').any(|s| s.starts_with('.'))
        || rel.split('/').next() == Some(slopvac_plugins::author::TARGET_DIR)
}

/// The files below `root` as [`PluginSource::files`] lists them for a directory: every regular
/// file except the manifest, as sorted plugin-relative paths with `/` separators, found without
/// following a link. An entry that [`is_excluded`] names, in its lossy spelling for a name that
/// is not UTF-8, is passed over before it is counted, and an excluded directory is not entered,
/// so it neither counts toward the entry limit nor can hold a refused entry.
///
/// # Errors
/// [`SourceError::Link`] for a link, [`SourceError::NotText`] for a name that is not UTF-8,
/// [`SourceError::TooManyEntries`] past 1024 entries or 16 levels, and [`SourceError::Read`]
/// when a directory cannot be read.
pub fn list_files_in(root: &Dir) -> Result<Vec<String>, SourceError> {
    let mut out = Vec::new();
    let mut seen = 0;
    walk(root, "", 0, &mut seen, &mut out)?;
    out.retain(|p| p != MANIFEST_FILE);
    out.sort();
    Ok(out)
}

/// Check the entries of a plugin directory against the limits of its listing, as
/// [`list_files_in`] counts them: `entries` holds the plugin-relative path of every file and
/// directory below the root, with `/` separators, and an entry that [`is_excluded`] names does
/// not count. A hash pass that walked the directory gives these paths, so a load checks the
/// tree whose bytes it reads.
///
/// # Errors
/// [`SourceError::TooManyEntries`] past 1024 entries or 16 levels.
pub(crate) fn check_listed_entries<'a>(
    entries: impl IntoIterator<Item = &'a str>,
) -> Result<(), SourceError> {
    let mut seen = 0;
    for rel in entries.into_iter().filter(|rel| !is_excluded(rel)) {
        count_entry(&mut seen, rel.matches('/').count())?;
    }
    Ok(())
}

/// Count one listed entry `depth` levels below the root toward the listing limits.
fn count_entry(seen: &mut usize, depth: usize) -> Result<(), SourceError> {
    *seen += 1;
    if *seen > MAX_ENTRIES || depth > MAX_DEPTH {
        return Err(SourceError::TooManyEntries);
    }
    Ok(())
}

/// Collect the files below `dir` without following links, passing over what [`is_excluded`]
/// names. A link, or more than [`MAX_ENTRIES`] entries or [`MAX_DEPTH`] levels, is an error.
fn walk(
    dir: &Dir,
    prefix: &str,
    depth: usize,
    seen: &mut usize,
    out: &mut Vec<String>,
) -> Result<(), SourceError> {
    let read = |e: &std::io::Error| SourceError::Read(slopvac_fs::Error::read(e));
    for entry in dir.entries().map_err(|e| read(&e))? {
        let entry = entry.map_err(|e| read(&e))?;
        // A name that is not UTF-8 is matched in its lossy spelling, so one under an excluded
        // directory or with an excluded prefix is passed over like any other.
        let lossy = entry.file_name().to_string_lossy().into_owned();
        let rel = if prefix.is_empty() {
            lossy
        } else {
            format!("{prefix}/{lossy}")
        };
        if is_excluded(&rel) {
            continue;
        }
        count_entry(seen, depth)?;
        let name = match entry.file_name().into_string() {
            Ok(name) => name,
            Err(raw) => {
                // A lossy spelling could equal the name of another file, so refuse it before
                // any conversion. The error keeps the lossy spelling for the message only.
                let Err(cause) = std::str::from_utf8(raw.as_encoded_bytes()) else {
                    return Err(SourceError::TooManyEntries);
                };
                let shown = raw.to_string_lossy();
                return Err(SourceError::NotText {
                    path: if prefix.is_empty() {
                        shown.into_owned()
                    } else {
                        format!("{prefix}/{shown}")
                    },
                    cause,
                });
            }
        };
        let path = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let kind = entry.file_type().map_err(|e| read(&e))?;
        if kind.is_symlink() {
            return Err(SourceError::Link { path });
        }
        if kind.is_dir() {
            let child = entry.open_dir().map_err(|e| read(&e))?;
            walk(&child, &path, depth + 1, seen, out)?;
        } else if kind.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

/// What [`first_excluded_match`] found below a plugin directory.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Scan {
    /// The first excluded file in byte order that the matcher selects.
    Found(String),
    /// No excluded file that the matcher selects, or a tree that the listing refuses itself.
    Clear,
    /// The scan used up its budget of excluded entries, or met an excluded entry deeper than
    /// [`MAX_DEPTH`], in the directory `dir` before it was complete.
    Limit {
        /// The plugin-relative directory that the scan was in.
        dir: String,
    },
}

/// The first regular file below `root` in byte order that [`is_excluded`] names and `selects`
/// holds for, found in the directories where `reach` holds for the directory's plugin-relative
/// path, without following a link or reading a file. It only finds what a manifest selects among
/// the entries that [`list_files_in`] passes over, so it reports nothing that listing refuses: it
/// skips a link, a name that is not UTF-8 and a directory that cannot be read, and it stops
/// [`Scan::Clear`] at a tree past the limits of the listing.
///
/// The entries under an excluded directory do not count toward [`MAX_ENTRIES`]. They count
/// toward `budget` instead, and an excluded entry past `budget` or deeper than [`MAX_DEPTH`]
/// gives [`Scan::Limit`], because the scan cannot tell that no file below it is selected.
pub(crate) fn first_excluded_match(
    root: &Dir,
    reach: &dyn Fn(&str) -> bool,
    selects: &dyn Fn(&str) -> bool,
    budget: usize,
) -> Scan {
    let mut count = Counts {
        seen: 0,
        excluded: 0,
        budget,
    };
    walk_excluded(root, "", 0, &mut count, reach, selects)
}

/// The entries a scan has visited, against the limits it has.
struct Counts {
    /// Entries that the listing counts.
    seen: usize,
    /// Excluded entries.
    excluded: usize,
    /// Most excluded entries the scan visits.
    budget: usize,
}

impl Counts {
    /// Count an entry at `depth`. `Some(Scan::Limit)` past a limit of the scan, for an excluded
    /// entry, and `Some(Scan::Clear)` past a limit of the listing, which refuses the tree itself.
    fn admit(&mut self, excluded: bool, depth: usize, dir: &str) -> Option<Scan> {
        if excluded {
            self.excluded += 1;
            (self.excluded > self.budget || depth > MAX_DEPTH).then(|| Scan::Limit {
                dir: dir.to_owned(),
            })
        } else {
            self.seen += 1;
            (self.seen > MAX_ENTRIES || depth > MAX_DEPTH).then_some(Scan::Clear)
        }
    }
}

/// Scan the entries of `dir` in byte order of their plugin-relative paths, descending only where
/// `reach` holds, and stop at the first excluded file that `selects` holds for.
fn walk_excluded(
    dir: &Dir,
    prefix: &str,
    depth: usize,
    count: &mut Counts,
    reach: &dyn Fn(&str) -> bool,
    selects: &dyn Fn(&str) -> bool,
) -> Scan {
    let Ok(entries) = dir.entries() else {
        return Scan::Clear;
    };
    let mut children = Vec::new();
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let rel = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let excluded = is_excluded(&rel);
        if let Some(stop) = count.admit(excluded, depth, prefix) {
            return stop;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() && reach(&rel) {
            // The paths below a directory all start with its name and a `/`, so a sort on that
            // key puts the paths of the whole tree in byte order.
            children.push((format!("{rel}/"), Some(entry)));
        } else if kind.is_file() && excluded {
            children.push((rel, None));
        }
    }
    children.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    for (key, entry) in children {
        let Some(entry) = entry else {
            if selects(&key) {
                return Scan::Found(key);
            }
            continue;
        };
        let Ok(child) = entry.open_dir() else {
            continue;
        };
        let rel = key.trim_end_matches('/');
        match walk_excluded(&child, rel, depth + 1, count, reach, selects) {
            Scan::Clear => {}
            found => return found,
        }
    }
    Scan::Clear
}
#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]
mod tests {
    use super::*;

    fn source() -> MemorySource {
        MemorySource::new(
            [
                (MANIFEST_FILE, &b"id = \"x\"\n"[..]),
                ("rules/a.yml", b"rule\n"),
                ("bin/tool", &[0xff, 0xfe]),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_vec()))
            .collect(),
        )
    }

    #[test]
    fn a_memory_source_serves_the_bytes_it_was_given() {
        let s = source();
        let path = PluginPath::parse("rules/a.yml").unwrap();
        assert_eq!(s.read(&path).unwrap(), "rule\n");
        assert_eq!(s.manifest_text().unwrap(), "id = \"x\"\n");
    }

    #[test]
    fn a_memory_source_lists_every_file_but_the_manifest() {
        assert_eq!(source().files().unwrap(), ["bin/tool", "rules/a.yml"]);
    }

    #[test]
    fn a_memory_source_reports_a_missing_file_and_one_over_the_cap() {
        let s = source();
        let absent = PluginPath::parse("rules/b.yml").unwrap();
        assert!(matches!(s.read(&absent), Err(SourceError::Missing { .. })));
        let present = PluginPath::parse("rules/a.yml").unwrap();
        assert!(matches!(
            s.read_capped(&present, 2),
            Err(SourceError::TooLarge { cap: 2 })
        ));
    }

    #[test]
    fn a_memory_source_refuses_a_file_that_is_not_text() {
        let path = PluginPath::parse("bin/tool").unwrap();
        assert!(matches!(
            source().read(&path),
            Err(SourceError::NotText { .. })
        ));
    }

    /// An excluded directory is not entered, so its entries neither count toward the entry
    /// limit nor reach a refusal, such as the one of a link.
    #[cfg(unix)]
    #[test]
    fn a_listing_passes_over_excluded_entries_before_it_counts_them() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("target");
        std::fs::create_dir(&out).unwrap();
        for n in 0..=MAX_ENTRIES {
            std::fs::write(out.join(format!("{n}")), "x").unwrap();
        }
        std::os::unix::fs::symlink(tmp.path(), tmp.path().join(".link")).unwrap();
        std::fs::create_dir_all(tmp.path().join("kept/.cache")).unwrap();
        std::os::unix::fs::symlink(tmp.path(), tmp.path().join("kept/.cache/link")).unwrap();
        std::fs::write(tmp.path().join("kept/a.txt"), "x").unwrap();
        std::fs::write(tmp.path().join("kept/target"), "x").unwrap();
        let root = Dir::open_ambient_dir(tmp.path(), ambient_authority()).unwrap();
        assert_eq!(list_files_in(&root).unwrap(), ["kept/a.txt", "kept/target"]);
    }

    #[rstest::rstest]
    #[case::top_level_target("target", true)]
    #[case::under_target("target/plugin/index.json", true)]
    #[case::dot_file(".draft.md", true)]
    #[case::nested_dot_directory("categories/.cache/a.json", true)]
    #[case::nested_target("categories/target/a.json", false)]
    #[case::target_prefix("targets/a.json", false)]
    #[case::dot_inside_a_name("categories/a.json", false)]
    fn the_exclusion_covers_dot_segments_and_the_top_level_target(
        #[case] rel: &str,
        #[case] excluded: bool,
    ) {
        assert_eq!(is_excluded(rel), excluded);
    }

    /// The entries a hash pass walked are held to the limits of the listing: 1024 counted
    /// entries pass and one more is refused, an entry 16 levels below the root passes and one
    /// at 17 is refused, and an excluded entry does not count.
    #[test]
    fn listed_entries_meet_the_count_depth_and_exclusion_limits_of_the_listing() {
        let check = |entries: &[String]| check_listed_entries(entries.iter().map(String::as_str));
        let full: Vec<String> = (0..MAX_ENTRIES).map(|n| format!("e{n}")).collect();
        assert!(check(&full).is_ok());
        let excluded = [".git", ".git/a", "target", "target/b", "c/.cache"].map(String::from);
        assert!(check(&[full.clone(), excluded.to_vec()].concat()).is_ok());
        let over = [full, vec!["one-more".to_owned()]].concat();
        assert!(matches!(check(&over), Err(SourceError::TooManyEntries)));

        let at_depth = |depth: usize| vec![format!("{}f", "d/".repeat(depth))];
        assert!(check(&at_depth(MAX_DEPTH)).is_ok());
        assert!(matches!(
            check(&at_depth(MAX_DEPTH + 1)),
            Err(SourceError::TooManyEntries)
        ));
    }
}
