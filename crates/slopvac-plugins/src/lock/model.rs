use std::collections::HashSet;
use std::fmt;
use std::str::FromStr;

use semver::Version;

use crate::messages::sync::{self as messages, SyncPhrase};

/// Largest lock file the reader accepts, in bytes. Checked before parsing.
pub const MAX_LOCK_BYTES: usize = 1024 * 1024;
/// Most plugins in one lock file.
pub const MAX_PLUGINS: usize = 1000;
/// Largest `slopvac_api` value: [`slopvac_model::ApiVersion::MAX`], the bound the manifest and the index share.
pub const MAX_API_VERSION: u64 = slopvac_model::ApiVersion::MAX as u64;
/// Most `requires` entries in one plugin.
pub const MAX_REQUIRES: usize = 256;
/// Longest string value, in bytes.
pub const MAX_STRING_BYTES: usize = 4096;

/// A rejected value, with the reason. The text is raw; `Display` escapes it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", sanitize(.0))]
pub struct ValueError(String);

impl ValueError {
    /// A rejection with `message`, which must not repeat the rejected value.
    pub(super) fn new(message: &str) -> Self {
        Self(message.to_owned())
    }

    /// The reason as built, for a caller that escapes it itself.
    pub(super) fn raw(&self) -> &str {
        &self.0
    }
}

/// Longest message, in characters. A longer one is cut and ends in `...`, so a
/// hostile value cannot flood the output.
const MAX_MESSAGE_CHARS: usize = 512;

/// Replaces unsafe characters (and newlines) with `\u{..}` so that text from a
/// lock file cannot forge or hide output when it is printed, and cuts long text.
pub(super) fn sanitize(text: &str) -> String {
    match text.char_indices().nth(MAX_MESSAGE_CHARS) {
        Some((cut, _)) => format!("{}...", slopvac_sanitize::line(&text[..cut])),
        None => slopvac_sanitize::line(text),
    }
}

fn bad<T>(message: impl AsRef<str>) -> Result<T, ValueError> {
    Err(ValueError(message.as_ref().to_owned()))
}

/// A lock file error. `pointer` is a JSON Pointer into the file
/// (for example `/plugins/0/digest`); it is empty for a whole-file error.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", messages::lock_error(pointer, message))]
pub struct LockError {
    /// JSON Pointer to the offending value.
    pub pointer: String,
    /// What is wrong. Unsafe characters from the file are escaped.
    pub message: String,
}

impl LockError {
    /// Keys a lock file may hold. A pointer segment outside this set came from the file.
    const KEYS: [&'static str; 12] = [
        "schema_version",
        "plugins",
        "id",
        "kind",
        "version",
        "slopvac_api",
        "source",
        "digest",
        "signature",
        "key_id",
        "not_before",
        "requires",
    ];

    /// Where the lock file is wrong, with nothing the file said. The parser message can echo
    /// the rejected value, so only the location survives, and only the segments that are lock
    /// keys or array indexes: any other segment shows as `*`.
    #[must_use]
    pub fn diagnostic(&self) -> String {
        use crate::messages::cli::CliText;
        if self.pointer.is_empty() {
            return slopvac_messages::render(&CliText::LockDiagnosticWhole);
        }
        let shown: Vec<&str> = self
            .pointer
            .split('/')
            .skip(1)
            .map(|seg| {
                if Self::KEYS.contains(&seg)
                    || (!seg.is_empty()
                        && seg.len() <= 6
                        && seg.bytes().all(|b| b.is_ascii_digit()))
                {
                    seg
                } else {
                    "*"
                }
            })
            .collect();
        slopvac_messages::render(&CliText::LockDiagnosticAt {
            pointer: format!("/{}", shown.join("/")),
        })
    }

    pub(super) fn new(pointer: impl Into<String>, message: impl AsRef<str>) -> Self {
        Self {
            pointer: pointer.into(),
            message: sanitize(message.as_ref()),
        }
    }
}

macro_rules! string_newtype {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(String);

        impl $name {
            /// The value as written in the file.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

string_newtype!(
    /// A plugin id: `^[a-z][a-z0-9-]*$`.
    PluginId
);
string_newtype!(
    /// A content digest: `sha256:` plus 64 lowercase hex digits.
    Digest
);
string_newtype!(
    /// A minisign key id: 16 uppercase hex digits.
    KeyId
);
string_newtype!(
    /// A UTC `notBefore` time, `YYYY-MM-DDTHH:MM:SSZ`. Fixed width, so string
    /// order is chronological order.
    NotBefore
);

impl FromStr for PluginId {
    type Err = ValueError;

    fn from_str(s: &str) -> Result<Self, ValueError> {
        if s.len() > MAX_STRING_BYTES {
            return bad(messages::id_too_long(MAX_STRING_BYTES));
        }
        let mut chars = s.chars();
        let ok = chars.next().is_some_and(|c| c.is_ascii_lowercase())
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if ok {
            Ok(Self(s.to_owned()))
        } else {
            bad(messages::id_invalid(s))
        }
    }
}

impl FromStr for Digest {
    type Err = ValueError;

    fn from_str(s: &str) -> Result<Self, ValueError> {
        let ok = s.strip_prefix("sha256:").is_some_and(|hex| {
            hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        });
        if ok {
            Ok(Self(s.to_owned()))
        } else {
            bad(messages::digest_invalid())
        }
    }
}

impl Digest {
    /// The digest that stands for a path source that the lock does not content-lock: the hash of
    /// the source text alone. It names the path, never its content, so an edit to the project
    /// directory leaves it as it is, and a trust record keyed on it follows the working tree.
    #[must_use]
    pub fn of_path_source(rel: &str) -> Self {
        use sha2::{Digest as _, Sha256};
        let hash = Sha256::digest(format!("slopvac-path-source:{rel}").as_bytes());
        Self(format!("sha256:{}", crate::extract::hex(&hash)))
    }
}

impl KeyId {
    /// Whether `text` is a key id: 16 uppercase hex digits. The one rule for lock and statement.
    #[must_use]
    pub(crate) fn is_well_formed(text: &str) -> bool {
        text.len() == 16 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F'))
    }
}

impl FromStr for KeyId {
    type Err = ValueError;

    fn from_str(s: &str) -> Result<Self, ValueError> {
        if Self::is_well_formed(s) {
            Ok(Self(s.to_owned()))
        } else {
            bad(messages::key_id_invalid())
        }
    }
}

impl FromStr for NotBefore {
    type Err = ValueError;

    fn from_str(s: &str) -> Result<Self, ValueError> {
        let format_error = || ValueError(messages::time_invalid(s));
        let b = s.as_bytes();
        if b.len() != 20 {
            return Err(format_error());
        }
        let fixed = [
            (4, b'-'),
            (7, b'-'),
            (10, b'T'),
            (13, b':'),
            (16, b':'),
            (19, b'Z'),
        ];
        let separators_ok = fixed.iter().all(|&(i, c)| b[i] == c);
        let digits_ok = b
            .iter()
            .enumerate()
            .all(|(i, c)| fixed.iter().any(|&(j, _)| i == j) || c.is_ascii_digit());
        if !(separators_ok && digits_ok) {
            return Err(format_error());
        }
        let num = |range: std::ops::Range<usize>| s[range].parse::<u32>().unwrap_or(u32::MAX);
        let (year, month, day) = (num(0..4), num(5..7), num(8..10));
        let (hour, minute, second) = (num(11..13), num(14..16), num(17..19));
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let days = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            _ => return Err(format_error()),
        };
        if (1..=days).contains(&day) && hour < 24 && minute < 60 && second < 60 {
            Ok(Self(s.to_owned()))
        } else {
            Err(format_error())
        }
    }
}

/// What a plugin is: a data plugin, or a code plugin that also runs a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PluginKind {
    /// A data plugin: rules, styles, genres, terms and taggers. No code.
    Data,
    /// A code plugin: adds a command for the host to run as a subprocess.
    Code,
}

impl PluginKind {
    /// The spelling in the file.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Data => "data",
            Self::Code => "code",
        }
    }
}

impl FromStr for PluginKind {
    type Err = ValueError;

    fn from_str(s: &str) -> Result<Self, ValueError> {
        match s {
            "data" => Ok(Self::Data),
            "code" => Ok(Self::Code),
            _ => bad(messages::kind_invalid(s)),
        }
    }
}

/// The shape of a [`Source`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SourceKind {
    /// An `oci://` reference.
    Oci(String),
    /// An `https://` release archive URL.
    Archive(String),
    /// A `git+https://` repository pinned to a full commit.
    Git {
        /// The `https://` repository URL.
        url: String,
        /// The 40-digit lowercase commit hash.
        commit: String,
    },
    /// A path relative to the project root, with forward slashes.
    Path(String),
}

/// Where a locked plugin came from. Built only by parsing, so every value obeys
/// the contract: no `http://`, no user-info, git pinned to a commit, paths
/// relative. Display gives the string stored in the file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Source {
    kind: SourceKind,
}

impl SourceKind {
    /// A stable name for the kind: `oci`, `archive`, `git` or `path`.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Oci(_) => "oci",
            Self::Archive(_) => "archive",
            Self::Git { .. } => "git",
            Self::Path(_) => "path",
        }
    }
}

impl Source {
    /// The parsed shape.
    #[must_use]
    pub fn kind(&self) -> &SourceKind {
        &self.kind
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            SourceKind::Oci(s) | SourceKind::Archive(s) | SourceKind::Path(s) => f.write_str(s),
            SourceKind::Git { url, commit } => write!(f, "git+{url}@{commit}"),
        }
    }
}

/// Mirrors `[A-Za-z][A-Za-z0-9+.-]*:` at the start of the string.
fn has_scheme_prefix(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.find(|c| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))) == Some(':')
}

/// True when the URL authority (the text after `://` up to the first `/`,
/// `?` or `#`) holds user-info. A lock is committed to the repository, so it
/// never carries credentials.
fn has_user_info(after_scheme: &str) -> bool {
    let end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    after_scheme[..end].contains('@')
}

impl FromStr for Source {
    type Err = ValueError;

    fn from_str(s: &str) -> Result<Self, ValueError> {
        parse_kind(s).map(|kind| Self { kind })
    }
}

fn parse_kind(s: &str) -> Result<SourceKind, ValueError> {
    if s.len() > MAX_STRING_BYTES {
        return bad(messages::source_too_long(MAX_STRING_BYTES));
    }
    if s.chars().any(slopvac_sanitize::is_unsafe) {
        return bad(SyncPhrase::SourceUnsafe.as_static());
    }
    let no_space = |rest: &str| !rest.is_empty() && !rest.chars().any(char::is_whitespace);
    let no_credentials = || bad(SyncPhrase::SourceCredentials.as_static());
    if let Some(rest) = s.strip_prefix("oci://") {
        return match (no_space(rest), has_user_info(rest)) {
            (false, _) => bad(SyncPhrase::OciWhitespace.as_static()),
            (_, true) => no_credentials(),
            _ => Ok(SourceKind::Oci(s.to_owned())),
        };
    }
    if let Some(rest) = s.strip_prefix("https://") {
        return match (no_space(rest), has_user_info(rest)) {
            (false, _) => bad(SyncPhrase::HttpsWhitespace.as_static()),
            (_, true) => no_credentials(),
            _ => Ok(SourceKind::Archive(s.to_owned())),
        };
    }
    if let Some(rest) = s.strip_prefix("git+https://") {
        let pinned = rest.rsplit_once('@').filter(|(url, commit)| {
            no_space(url)
                && commit.len() == 40
                && commit
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        });
        return match pinned {
            None => bad(SyncPhrase::GitPin.as_static()),
            Some((url, _)) if has_user_info(url) => no_credentials(),
            Some((url, commit)) => Ok(SourceKind::Git {
                url: format!("https://{url}"),
                commit: commit.to_owned(),
            }),
        };
    }
    if s.starts_with("http://") {
        return bad(SyncPhrase::HttpRefused.as_static());
    }
    if has_scheme_prefix(s) {
        return bad(SyncPhrase::SchemeUnknown.as_static());
    }
    if s.starts_with('/') || s.contains('\\') {
        return bad(SyncPhrase::PathAbsolute.as_static());
    }
    if s.contains(':') {
        // `Path::push` treats `C:x` as a drive on Windows, and `a:b` names a stream.
        return bad(SyncPhrase::PathColon.as_static());
    }
    if s.split('/').any(|segment| segment == "..") {
        return bad(SyncPhrase::PathDotDot.as_static());
    }
    if s.chars().next().is_none_or(char::is_whitespace) || s.contains(['\n', '\r']) {
        return bad(SyncPhrase::PathStart.as_static());
    }
    Ok(SourceKind::Path(s.to_owned()))
}

/// A verified minisign signature, as recorded by `plugins sync`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    /// The signing key.
    pub key_id: KeyId,
    /// The `notBefore` time of the signed statement; the rollback floor.
    pub not_before: NotBefore,
}

/// One locked plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockedPlugin {
    /// Plugin id.
    pub id: PluginId,
    /// Data or plugin.
    pub kind: PluginKind,
    /// Semantic version without build metadata.
    pub version: Version,
    /// The extension API the plugin targets (at least 1, no upper bound).
    pub slopvac_api: u64,
    /// Where the bytes came from.
    pub source: Source,
    /// Content digest of the plugin. A path source that names a project directory pins no content:
    /// the lock holds the path alone, and this is [`Digest::of_path_source`] of it.
    pub digest: Digest,
    /// Present when the host verified a signature.
    pub signature: Option<Signature>,
    /// Ids of locked plugins this one needs, sorted and unique.
    pub requires: Vec<PluginId>,
}

impl LockedPlugin {
    /// Whether the lock pins no content for this entry: a path source whose digest is the
    /// stand-in of [`Digest::of_path_source`]. A lock written before the path alone was
    /// recorded can hold a content digest for a path source. That digest is not a stand-in, but
    /// a directory source ignores it too (plugins.md, section 7).
    #[must_use]
    pub fn pins_path_only(&self) -> bool {
        matches!(self.source.kind(), SourceKind::Path(rel) if self.digest == Digest::of_path_source(rel))
    }

    /// The digest that the revocation list can name for this entry. `in_place` says that the
    /// caller opened the path source as a project directory that is read in place; it is ignored
    /// for every other source. A directory has no digest, so it gives none, also when a lock
    /// written before the path alone was recorded still holds a content digest for it (plugins.md,
    /// section 7). Every other tree is identified by its digest, so the list can name it: an OCI,
    /// archive or git source, and a path source that names a project archive or that names
    /// nothing, whose tree is the cached archive of its digest. The list can still name the key
    /// of a signature that the entry records.
    #[must_use]
    pub fn revocable_digest(&self, in_place: bool) -> Option<&Digest> {
        match self.source.kind() {
            SourceKind::Path(_) if in_place => None,
            SourceKind::Path(_)
            | SourceKind::Oci(_)
            | SourceKind::Archive(_)
            | SourceKind::Git { .. } => Some(&self.digest),
        }
    }
}

/// A parsed `.slopvac/plugins.lock`.
///
/// `plugins` is sorted by id and ids are unique, so the model is already in
/// canonical form: `Lockfile::parse(&lock.to_toml()) == Ok(lock)`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Lockfile {
    plugins: Vec<LockedPlugin>,
}

impl Lockfile {
    /// Builds a lock file from entries and checks every invariant the reader
    /// enforces, so [`Lockfile::to_toml`] always writes text that
    /// [`Lockfile::parse`] accepts. Sorts the entries by id and each `requires`.
    /// Error pointers use the positions in `plugins` as given.
    ///
    /// No entry may have the id `core`: that is the built-in plugin, which the
    /// binary compiles in and never locks (`plugins.md`, section 9). `requires`
    /// may name any valid id, locked or not, including `core`.
    pub fn new(mut plugins: Vec<LockedPlugin>) -> Result<Self, LockError> {
        if plugins.len() > MAX_PLUGINS {
            return Err(LockError::new(
                "/plugins",
                messages::too_many_plugins(MAX_PLUGINS),
            ));
        }
        let mut seen = HashSet::with_capacity(plugins.len());
        for (i, plugin) in plugins.iter().enumerate() {
            let at = |key: &str| format!("/plugins/{i}/{key}");
            if plugin.id.as_str() == crate::sign::RESERVED_ID {
                return Err(LockError::new(at("id"), messages::reserved(&plugin.id)));
            }
            if !seen.insert(&plugin.id) {
                return Err(LockError::new(at("id"), messages::locked_twice(&plugin.id)));
            }
            if !plugin.version.build.is_empty() {
                return Err(LockError::new(
                    at("version"),
                    messages::build_metadata(&plugin.version),
                ));
            }
            if plugin.version.to_string().len() > MAX_STRING_BYTES {
                return Err(LockError::new(
                    at("version"),
                    messages::version_too_long(MAX_STRING_BYTES),
                ));
            }
            if !(1..=MAX_API_VERSION).contains(&plugin.slopvac_api) {
                return Err(LockError::new(
                    at("slopvac_api"),
                    messages::api_range(MAX_API_VERSION),
                ));
            }
            if plugin.requires.len() > MAX_REQUIRES {
                return Err(LockError::new(
                    at("requires"),
                    messages::too_many_requires(MAX_REQUIRES),
                ));
            }
            let mut ids = HashSet::with_capacity(plugin.requires.len());
            if let Some(j) = plugin.requires.iter().position(|r| !ids.insert(r)) {
                return Err(LockError::new(
                    format!("{}/{j}", at("requires")),
                    messages::listed_twice(&plugin.requires[j]),
                ));
            }
        }
        plugins.sort_by(|a, b| a.id.cmp(&b.id));
        for plugin in &mut plugins {
            plugin.requires.sort();
        }
        let lock = Self { plugins };
        // Escaping can make the canonical text longer than the entries suggest.
        if lock.to_toml().len() > MAX_LOCK_BYTES {
            return Err(LockError::new(
                "",
                messages::canonical_too_large(MAX_LOCK_BYTES),
            ));
        }
        Ok(lock)
    }

    /// The entries, sorted by id.
    #[must_use]
    pub fn plugins(&self) -> &[LockedPlugin] {
        &self.plugins
    }

    /// The entry for `id`.
    #[must_use]
    pub fn get(&self, id: &PluginId) -> Option<&LockedPlugin> {
        self.plugins
            .binary_search_by(|p| p.id.cmp(id))
            .ok()
            .map(|i| &self.plugins[i])
    }

    /// Reads `.slopvac/plugins.lock` text. Unknown keys are errors and `x-` keys
    /// are ignored.
    pub fn parse(text: &str) -> Result<Self, LockError> {
        super::parse::parse(text)
    }

    /// The canonical text: stable key order, entries sorted by id, LF endings.
    #[must_use]
    pub fn to_toml(&self) -> String {
        super::write::write(self)
    }
}
