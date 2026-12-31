//! The cached update notice (`docs/contract/policies.md`, sections 1.2 and 1.3).
//!
//! Reading the notice never touches the network. A refresh runs only for the commands in
//! [`REFRESH_COMMANDS`], only when the cache is older than 24 hours, and never under `CI` or an
//! opt-out. Offline mode gives a command no refresh and no notice. It also runs when stderr is not a terminal, because agents
//! read notices from machine output. A failed refresh is silent and leaves the cache alone.

use std::env::VarError;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use schemars::JsonSchema;
use semver::Version;
use serde::{Deserialize, Serialize};
use slopvac_messages::Catalog;
use slopvac_model::{absent_not_null, x_extensions};
use thiserror::Error;

use crate::fetch::{FetchError, Fetcher};
use crate::install::InstallMethod;
use crate::messages::{UpdateMessage, UpdatePhrase, UpdateText};

/// Commands that may start a refresh.
pub const REFRESH_COMMANDS: [&str; 4] = ["lint", "doctor", "prime", "self update"];
/// How long a cached answer stays fresh.
pub const CACHE_TTL_SECS: u64 = 24 * 60 * 60;
/// Longest a refresh may delay a command.
pub const REFRESH_DEADLINE: Duration = Duration::from_millis(1500);
const MAX_REGISTRY_BYTES: u64 = 4 * 1024 * 1024;
/// A release with its asset list is up to about 100 KiB, and the list holds 100 of them.
const MAX_RELEASE_LIST_BYTES: u64 = 16 * 1024 * 1024;
const GITHUB_LATEST: &str = "https://api.github.com/repos/slopvac/slopvac/releases/latest";
/// The newest releases, for when the latest release is not a stable app release.
const GITHUB_RELEASES: &str = "https://api.github.com/repos/slopvac/slopvac/releases?per_page=100";
const PYPI_JSON: &str = "https://pypi.org/pypi/slopvac/json";

/// Reads an environment variable as `std::env::var` does, so a value that is not UTF-8 stays
/// distinguishable from an unset one.
pub type LookupFn<'a> = &'a dyn Fn(&str) -> Result<String, VarError>;

/// Reads an environment variable.
pub type VarFn<'a> = &'a dyn Fn(&str) -> Option<String>;

/// A machine-readable fact in the shape of `Notice` in `schemas/v3/lint-report.schema.json`.
///
/// The schema allows only `x-` keys beyond `code`, `level` and `message`. The fields are in
/// alphabetical order of their keys, the order the document has always printed them in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "UpdateNotice", transform = x_extensions)]
pub struct Notice {
    /// Always `update-available`.
    #[schemars(extend("const" = "update-available"))]
    pub code: String,
    /// Always `info`.
    #[schemars(extend("const" = "info"))]
    pub level: String,
    /// Human message. Not an interface.
    pub message: String,
    /// The running version.
    #[serde(rename = "x-current")]
    pub current: String,
    /// The newest release.
    #[serde(rename = "x-latest")]
    pub latest: String,
    /// Set when the release is a new major version.
    #[serde(
        rename = "x-migrate-hint",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(transform = absent_not_null)]
    pub migrate_hint: Option<String>,
    /// The command that upgrades this install, when the channel is known.
    #[serde(
        rename = "x-upgrade-command",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(transform = absent_not_null)]
    pub upgrade_command: Option<String>,
}

impl Notice {
    /// The one line `prime` prints.
    #[must_use]
    pub fn prime_line(&self) -> String {
        self.message.clone()
    }
}

/// Build the notice when `latest` is newer than `current`.
#[must_use]
pub fn notice_for(current: &str, latest: &str, method: InstallMethod) -> Option<Notice> {
    let cur = Version::parse(current).ok()?;
    let new = Version::parse(latest).ok()?;
    if new <= cur {
        return None;
    }
    let upgrade_command = method.upgrade_command().map(str::to_owned);
    let migrate_hint =
        (new.major > cur.major).then(|| UpdatePhrase::MigrateHint.as_static().to_owned());
    let mut advice = match &upgrade_command {
        Some(command) => UpdateText::UpgradeWith {
            command: command.clone(),
        }
        .to_string(),
        None => UpdatePhrase::SeeReleases.as_static().to_owned(),
    };
    if let Some(hint) = &migrate_hint {
        advice = UpdateText::AdviceAndHint {
            advice,
            hint: hint.clone(),
        }
        .to_string();
    }
    let message = UpdateMessage::UpdateAvailable {
        latest: latest.to_owned(),
        current: current.to_owned(),
        advice,
    };
    Some(Notice {
        code: message.code().to_owned(),
        level: "info".to_owned(),
        message: message.to_string(),
        current: current.to_owned(),
        latest: latest.to_owned(),
        upgrade_command,
        migrate_hint,
    })
}

/// A cached registry answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Unix seconds of the check.
    pub checked_at: u64,
    /// The newest version the registry named.
    pub latest: String,
}

/// The on-disk cache file.
#[derive(Debug, Clone)]
pub struct Cache {
    path: PathBuf,
}

impl Cache {
    /// A cache stored at `path`.
    #[must_use]
    pub fn at(path: PathBuf) -> Self {
        Self { path }
    }

    /// The default location: `SLOPVAC_CACHE_DIR`, else the platform cache directory.
    ///
    /// `Ok(None)` means no variable names a directory. A variable that is set but not valid
    /// UTF-8 is an [`slopvac_fs::Error::NotUtf8Env`] that names it, as for the other cache
    /// directory users.
    ///
    /// # Errors
    ///
    /// The first variable that is read and is not valid UTF-8.
    pub fn default_for(lookup: LookupFn<'_>) -> slopvac_fs::Result<Option<Self>> {
        let non_empty = |name: &'static str| -> slopvac_fs::Result<Option<PathBuf>> {
            match lookup(name) {
                Ok(v) => Ok(Some(v).filter(|v| !v.is_empty()).map(PathBuf::from)),
                Err(VarError::NotPresent) => Ok(None),
                Err(VarError::NotUnicode(_)) => Err(slopvac_fs::Error::NotUtf8Env { var: name }),
            }
        };
        let dir = if let Some(dir) = non_empty("SLOPVAC_CACHE_DIR")? {
            Some(dir)
        } else if cfg!(windows) {
            non_empty("LOCALAPPDATA")?.map(|d| d.join("slopvac"))
        } else {
            let base = match non_empty("XDG_CACHE_HOME")? {
                Some(dir) => Some(dir),
                None => non_empty("HOME")?.map(|h| h.join(".cache")),
            };
            base.map(|d| d.join("slopvac"))
        };
        Ok(dir.map(|dir| Self::at(dir.join("update-check.json"))))
    }

    /// The cached entry, or `None` when missing or unreadable.
    #[must_use]
    pub fn read(&self) -> Option<Entry> {
        let bytes = slopvac_fs::read_capped_regular(
            &self.path,
            MAX_CACHE_BYTES,
            slopvac_fs::ReadOptions::new(),
        )
        .ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    /// Store an entry, durably: the bytes are synced before the rename and the directory after
    /// it, and the parent of every directory on the path is synced too.
    ///
    /// Every directory on the cache path must therefore be readable, not only searchable, so
    /// that it can be opened and synced; otherwise the write fails before it publishes. The
    /// error names the failed operation, not the path. The callers ignore it, because the
    /// notice cache is best-effort.
    pub fn write(&self, entry: &Entry) -> std::io::Result<()> {
        self.write_with(entry, &slopvac_fs::sync_dir_at)
    }

    /// `write`, with the directory sync as a parameter so a test can fail one.
    fn write_with(
        &self,
        entry: &Entry,
        sync: &dyn Fn(&Path) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        let dir = self.path.parent().unwrap_or_else(|| Path::new("."));
        let name = self
            .path
            .file_name()
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
        std::fs::create_dir_all(dir)?;
        // Resolve links first: the entries to flush are those of the directories that hold the
        // cache, not of the lexical prefixes of an override that runs through a link.
        let dir = std::fs::canonicalize(dir)?;
        // Sync the parent of every component of the resolved `dir`, up to the root, whoever
        // created it, so that no writer returns before every entry on the path is flushed.
        for parent in dir.ancestors().skip(1) {
            sync(parent)
                .map_err(|source| std::io::Error::new(source.kind(), ParentSyncError { source }))?;
        }
        let root = cap_std::fs::Dir::open_ambient_dir(&dir, cap_std::ambient_authority())?;
        let bytes = serde_json::to_vec(entry).map_err(std::io::Error::other)?;
        slopvac_fs::write_atomic(
            &root,
            Path::new(name),
            &bytes,
            slopvac_fs::WriteOptions::new(),
        )
        .map_err(std::io::Error::other)
    }

    /// Path of the cache file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// A parent directory could not be opened or synced. The OS error stays the source; the path is
/// left out.
#[derive(Debug, Error)]
#[error("sync a parent directory of the cache: {source}")]
struct ParentSyncError {
    source: std::io::Error,
}

/// Largest cache file read. A real entry is a few dozen bytes.
const MAX_CACHE_BYTES: u64 = 64 * 1024;

fn set(var: VarFn<'_>, name: &str) -> bool {
    var(name).is_some_and(|v| !v.is_empty())
}

/// Whether CI or an opt-out silences the update check and its notice.
///
/// `CI` counts with any value, as in 2.x. `config` is `[network] update_check`.
#[must_use]
pub fn silenced(var: VarFn<'_>, config: Option<bool>) -> bool {
    var("CI").is_some()
        || [
            "NO_UPDATE_NOTIFIER",
            "SLOPVAC_NO_UPDATE_CHECK",
            "DO_NOT_TRACK",
        ]
        .iter()
        .any(|n| set(var, n))
        || config == Some(false)
}

/// Whether `current` is the placeholder version of a build from a checkout, `0.0.0`.
///
/// Every release is newer than it, so a notice would offer the newest release, with the migrate
/// hint, to a build that no release produced.
fn is_development_build(current: &str) -> bool {
    Version::parse(current).is_ok_and(|v| v == Version::new(0, 0, 0))
}

/// Why asking a registry failed.
#[derive(Debug, Error)]
pub enum RegistryError {
    /// Transport failure.
    #[error(transparent)]
    Fetch(#[from] FetchError),
    /// The answer is not what the registry documents.
    #[error("{}", UpdatePhrase::RegistryUnexpected.as_static())]
    Shape,
}

/// Ask the registry for the newest stable version.
///
/// `PyPI` answers for wheel installs. GitHub answers for every other channel. Its latest release
/// counts only when its tag is a stable app tag, `vX.Y.Z`: GitHub can mark a plugin or SDK
/// release as latest (slopvac-8l4.13.177). Otherwise the newest 100 releases are listed, and the
/// highest `vX.Y.Z` among them that is neither a draft nor a prerelease answers.
///
/// Unknown fields: ignored. The replies decode to a `serde_json::Value`, and only `tag_name`,
/// `draft` and `prerelease` (GitHub) or `info.version` (`PyPI`) are read, so the registries may
/// add or drop any other field.
pub fn latest_version(fetcher: &dyn Fetcher, pypi: bool) -> Result<String, RegistryError> {
    if pypi {
        let json = registry_json(fetcher, PYPI_JSON, MAX_REGISTRY_BYTES)?;
        let raw = json
            .pointer("/info/version")
            .and_then(serde_json::Value::as_str)
            .ok_or(RegistryError::Shape)?;
        let version = raw.strip_prefix('v').unwrap_or(raw);
        Version::parse(version).map_err(|_| RegistryError::Shape)?;
        return Ok(version.to_owned());
    }
    let latest = registry_json(fetcher, GITHUB_LATEST, MAX_REGISTRY_BYTES)?;
    if let Some(version) = stable_app_release(&latest) {
        return Ok(version.to_string());
    }
    let list = registry_json(fetcher, GITHUB_RELEASES, MAX_RELEASE_LIST_BYTES)?;
    list.as_array()
        .ok_or(RegistryError::Shape)?
        .iter()
        .filter_map(stable_app_release)
        .max()
        .map(|version| version.to_string())
        .ok_or(RegistryError::Shape)
}

fn registry_json(
    fetcher: &dyn Fetcher,
    url: &str,
    limit: u64,
) -> Result<serde_json::Value, RegistryError> {
    let body = fetcher.get(url, limit)?;
    serde_json::from_slice(&body).map_err(|_| RegistryError::Shape)
}

/// The version of a GitHub release whose tag is `vX.Y.Z` with no prerelease or build part, and
/// whose `draft` and `prerelease` flags are both the boolean `false`. A missing, null or wrongly
/// typed flag is no evidence that the release is published and stable.
fn stable_app_release(release: &serde_json::Value) -> Option<Version> {
    let unmarked = |key: &str| release.get(key).and_then(serde_json::Value::as_bool) == Some(false);
    if !unmarked("draft") || !unmarked("prerelease") {
        return None;
    }
    let tag = release.get("tag_name")?.as_str()?;
    let version = Version::parse(tag.strip_prefix('v')?).ok()?;
    (version.pre.is_empty() && version.build.is_empty()).then_some(version)
}

/// Everything the notice decision needs.
pub struct Context<'a> {
    /// Space-joined command path, such as `lint` or `self update`. `None` for `--version`.
    pub command: Option<&'a str>,
    /// Offline mode is on (sticky, already resolved).
    pub offline: bool,
    /// `[network] update_check` from configuration.
    pub config_update_check: Option<bool>,
    /// Environment access.
    pub var: VarFn<'a>,
    /// Unix seconds now.
    pub now: u64,
    /// The running version.
    pub current: &'a str,
    /// How this binary was installed.
    pub method: InstallMethod,
}

/// Refresh the cache when stale, then return the notice for `ctx.current`, if any.
///
/// `fetcher` is `None` to read the cache only. The refresh waits at most `deadline`.
#[must_use]
pub fn notice(
    ctx: &Context<'_>,
    cache: &Cache,
    fetcher: Option<Arc<dyn Fetcher + Send + Sync>>,
    deadline: Duration,
) -> Option<Notice> {
    if silenced(ctx.var, ctx.config_update_check) || is_development_build(ctx.current) {
        return None;
    }
    // Offline mode silences the check and its notice for every command. Only `--version --json`
    // (no command) still reads the cache, because its document lists the known state.
    if ctx.offline && ctx.command.is_some() {
        return None;
    }
    let may_refresh = ctx.command.is_some_and(|c| REFRESH_COMMANDS.contains(&c));
    let mut entry = cache.read();
    let stale = entry
        .as_ref()
        .is_none_or(|e| ctx.now.saturating_sub(e.checked_at) >= CACHE_TTL_SECS);
    if stale
        && may_refresh
        && let Some(fetcher) = fetcher
        && let Some(fresh) = refresh(fetcher, ctx.method.uses_pypi(), ctx.now, deadline)
    {
        let _ = cache.write(&fresh);
        entry = Some(fresh);
    }
    notice_for(ctx.current, &entry?.latest, ctx.method)
}

fn refresh(
    fetcher: Arc<dyn Fetcher + Send + Sync>,
    pypi: bool,
    now: u64,
    deadline: Duration,
) -> Option<Entry> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = tx.send(latest_version(fetcher.as_ref(), pypi));
    });
    let latest = rx.recv_timeout(deadline).ok()?.ok()?;
    Some(Entry {
        checked_at: now,
        latest,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use slopvac_fs::fork_fence::FencedCommand as _;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Canned {
        body: &'static str,
        calls: AtomicUsize,
        urls: std::sync::Mutex<Vec<String>>,
    }

    impl Canned {
        fn new(body: &'static str) -> Arc<Self> {
            Arc::new(Self {
                body,
                calls: AtomicUsize::new(0),
                urls: std::sync::Mutex::default(),
            })
        }
        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl Fetcher for Canned {
        fn get(&self, url: &str, _limit: u64) -> Result<Vec<u8>, FetchError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.urls.lock().unwrap().push(url.to_owned());
            Ok(self.body.as_bytes().to_vec())
        }
    }

    const GH: &str = r#"{"tag_name":"v3.1.0","draft":false,"prerelease":false}"#;
    const NO_ENV: VarFn<'static> = &|_| None;
    const T0: u64 = 1_000_000;

    fn ctx<'a>(command: Option<&'a str>, var: VarFn<'a>, now: u64) -> Context<'a> {
        Context {
            command,
            offline: false,
            config_update_check: None,
            var,
            now,
            current: "3.0.0",
            method: InstallMethod::Homebrew,
        }
    }

    fn cache() -> (tempfile::TempDir, Cache) {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::at(dir.path().join("c/update-check.json"));
        (dir, cache)
    }

    /// A directory sync that fails with `ENOSPC` when asked to sync exactly `target`.
    fn failing_sync(target: PathBuf) -> impl Fn(&Path) -> std::io::Result<()> {
        move |dir| {
            if dir == target {
                return Err(std::io::Error::from_raw_os_error(28));
            }
            slopvac_fs::sync_dir_at(dir)
        }
    }

    #[rstest::rstest]
    #[case::cache_directory_parent("a/b")]
    #[case::middle_directory("a")]
    #[case::top_created_directory("")]
    fn a_failed_parent_sync_stops_the_first_write(#[case] failing: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let cache = Cache::at(dir.join("a/b/c/update-check.json"));
        let err = cache
            .write_with(&entry(1, "9.9.9"), &failing_sync(dir.join(failing)))
            .unwrap_err();
        let source = err
            .get_ref()
            .and_then(|e| e.downcast_ref::<ParentSyncError>())
            .expect("the error names the operation");
        assert_eq!(source.source.raw_os_error(), Some(28));
        assert!(cache.read().is_none(), "nothing was published");
    }

    #[test]
    fn an_existing_directory_still_syncs_every_parent() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let cache = Cache::at(dir.join("a/b/c/update-check.json"));
        cache.write(&entry(1, "1.0.0")).unwrap();
        let synced = std::cell::RefCell::new(Vec::new());
        cache
            .write_with(&entry(2, "2.0.0"), &|p| {
                synced.borrow_mut().push(p.to_path_buf());
                slopvac_fs::sync_dir_at(p)
            })
            .unwrap();
        let synced = synced.into_inner();
        for want in ["a/b", "a", ""] {
            assert!(synced.contains(&dir.join(want)), "{want:?} synced");
        }
        assert_eq!(cache.read().unwrap().latest, "2.0.0");
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_cache_directory_syncs_the_ancestry_of_its_target() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        std::fs::create_dir_all(root.join("real/cache")).unwrap();
        std::fs::create_dir(root.join("via")).unwrap();
        std::os::unix::fs::symlink(root.join("real/cache"), root.join("via/link")).unwrap();
        let cache = Cache::at(root.join("via/link/update-check.json"));
        let synced = std::cell::RefCell::new(Vec::new());
        cache
            .write_with(&entry(1, "1.0.0"), &|p| {
                synced.borrow_mut().push(p.to_path_buf());
                slopvac_fs::sync_dir_at(p)
            })
            .unwrap();
        let synced = synced.into_inner();
        assert!(
            synced.contains(&root.join("real")),
            "the target's parent is synced"
        );
        assert!(
            !synced.contains(&root.join("via")),
            "the link's own parent is not"
        );
        assert_eq!(cache.read().unwrap().latest, "1.0.0");
    }

    #[test]
    fn first_write_creates_every_missing_ancestor() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::at(dir.path().join("a/b/c/update-check.json"));
        cache.write(&entry(1, "9.9.9")).unwrap();
        assert_eq!(cache.read().unwrap().latest, "9.9.9");
    }

    #[test]
    fn a_file_in_the_middle_of_the_path_keeps_its_os_error() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a"), b"x").unwrap();
        let cache = Cache::at(dir.path().join("a/b/update-check.json"));
        let err = cache.write(&entry(1, "9.9.9")).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::NotADirectory);
    }

    #[test]
    fn a_cold_override_with_a_parent_component_still_writes() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::at(dir.path().join("a/../b/update-check.json"));
        cache.write(&entry(1, "9.9.9")).unwrap();
        assert_eq!(cache.read().unwrap().latest, "9.9.9");
    }

    fn entry(checked_at: u64, latest: &str) -> Entry {
        Entry {
            checked_at,
            latest: latest.into(),
        }
    }

    fn run(ctx: &Context<'_>, cache: &Cache, f: &Arc<Canned>) -> Option<Notice> {
        notice(
            ctx,
            cache,
            Some(Arc::<Canned>::clone(f)),
            Duration::from_secs(5),
        )
    }

    #[test]
    fn stale_cache_refreshes_without_a_terminal_and_names_the_upgrade() {
        let (_d, cache) = cache();
        let f = Canned::new(GH);
        let n = run(&ctx(Some("lint"), NO_ENV, T0), &cache, &f).expect("notice");
        assert_eq!(n.latest, "3.1.0");
        assert_eq!(
            n.upgrade_command.as_deref(),
            Some("brew upgrade slopvac/tap/slopvac")
        );
        assert_eq!(n.migrate_hint, None);
        assert_eq!(cache.read().unwrap(), entry(T0, "3.1.0"));
    }

    #[test]
    fn fresh_cache_does_not_hit_the_network() {
        let (_d, cache) = cache();
        cache.write(&entry(T0, "3.2.0")).unwrap();
        let f = Canned::new(GH);
        let c = ctx(Some("lint"), NO_ENV, T0 + CACHE_TTL_SECS - 1);
        assert_eq!(run(&c, &cache, &f).unwrap().latest, "3.2.0");
        assert_eq!(f.calls(), 0);
    }

    #[test]
    fn cache_older_than_a_day_refreshes() {
        let (_d, cache) = cache();
        cache.write(&entry(T0, "3.2.0")).unwrap();
        let f = Canned::new(GH);
        let c = ctx(Some("doctor"), NO_ENV, T0 + CACHE_TTL_SECS);
        assert_eq!(run(&c, &cache, &f).unwrap().latest, "3.1.0");
        assert_eq!(f.calls(), 1);
        assert_eq!(
            cache.read().unwrap(),
            entry(T0 + CACHE_TTL_SECS, "3.1.0"),
            "the refresh replaces the stale entry on disk"
        );
    }

    #[test]
    fn offline_commands_get_no_notice_and_no_refresh_even_from_a_cache() {
        let (_d, cache) = cache();
        cache.write(&entry(1, "3.5.0")).unwrap();
        let f = Canned::new(GH);
        for command in ["lint", "doctor", "prime", "self update"] {
            let mut c = ctx(Some(command), NO_ENV, T0);
            c.offline = true;
            assert_eq!(run(&c, &cache, &f), None, "{command}");
        }
        assert_eq!(f.calls(), 0);
        assert_eq!(cache.read().unwrap(), entry(1, "3.5.0"));
    }

    #[test]
    fn offline_version_json_still_reads_the_cached_notice() {
        let (_d, cache) = cache();
        cache.write(&entry(1, "3.5.0")).unwrap();
        let f = Canned::new(GH);
        let mut c = ctx(None, NO_ENV, T0);
        c.offline = true;
        assert_eq!(run(&c, &cache, &f).unwrap().latest, "3.5.0");
        assert_eq!(f.calls(), 0);
    }

    #[test]
    fn ci_and_opt_outs_silence_check_and_notice() {
        for name in [
            "CI",
            "NO_UPDATE_NOTIFIER",
            "SLOPVAC_NO_UPDATE_CHECK",
            "DO_NOT_TRACK",
        ] {
            let (_d, cache) = cache();
            cache.write(&entry(1, "9.0.0")).unwrap();
            let f = Canned::new(GH);
            let var = move |k: &str| (k == name).then(|| "1".to_owned());
            assert_eq!(
                run(&ctx(Some("lint"), &var, T0), &cache, &f),
                None,
                "{name}"
            );
            assert_eq!(f.calls(), 0, "{name}");
        }
    }

    #[test]
    fn empty_opt_out_variable_does_not_silence() {
        let (_d, cache) = cache();
        let f = Canned::new(GH);
        let var = |k: &str| (k == "DO_NOT_TRACK").then(String::new);
        assert!(run(&ctx(Some("lint"), &var, T0), &cache, &f).is_some());
    }

    #[test]
    fn config_update_check_false_silences() {
        let (_d, cache) = cache();
        let f = Canned::new(GH);
        let mut c = ctx(Some("lint"), NO_ENV, T0);
        c.config_update_check = Some(false);
        assert_eq!(run(&c, &cache, &f), None);
        assert_eq!(f.calls(), 0);
    }

    #[test]
    fn only_listed_commands_start_a_refresh() {
        for (command, expect) in [
            (Some("lint"), 1),
            (Some("doctor"), 1),
            (Some("prime"), 1),
            (Some("self update"), 1),
            (Some("rules"), 0),
            (Some("completions"), 0),
            (None, 0),
        ] {
            let (_d, cache) = cache();
            let f = Canned::new(GH);
            let _ = run(&ctx(command, NO_ENV, T0), &cache, &f);
            assert_eq!(f.calls(), expect, "{command:?}");
        }
    }

    #[test]
    fn wheel_installs_ask_pypi() {
        let (_d, cache) = cache();
        let f = Canned::new(r#"{"info":{"version":"3.4.0"}}"#);
        let mut c = ctx(Some("lint"), NO_ENV, T0);
        c.method = InstallMethod::Wheel(crate::install::WheelTool::Uv);
        assert_eq!(run(&c, &cache, &f).unwrap().latest, "3.4.0");
        assert_eq!(
            f.urls.lock().unwrap()[0],
            "https://pypi.org/pypi/slopvac/json"
        );
    }

    // Recorded 2026-12-01 from GITHUB_LATEST and PYPI_JSON. Personal names, the release notes and
    // the long description are redacted, and the PyPI release list is cut to two versions.
    const RECORDED_GH: &str = include_str!("../tests/fixtures/recorded/github-release-latest.json");
    const RECORDED_PYPI: &str = include_str!("../tests/fixtures/recorded/pypi-project.json");

    #[test]
    fn a_recorded_github_latest_release_gives_its_tag_without_the_v() {
        let f = Canned::new(RECORDED_GH);
        assert_eq!(latest_version(&*f, false).unwrap(), "2.18.1");
        assert_eq!(*f.urls.lock().unwrap(), [GITHUB_LATEST]);
    }

    /// Answers each URL from a table, and 404 for any other.
    struct Routes {
        bodies: Vec<(&'static str, String)>,
        urls: std::sync::Mutex<Vec<String>>,
    }

    impl Routes {
        fn new(bodies: &[(&'static str, &str)]) -> Self {
            Self {
                bodies: bodies
                    .iter()
                    .map(|(url, body)| (*url, (*body).to_owned()))
                    .collect(),
                urls: std::sync::Mutex::default(),
            }
        }
    }

    impl Fetcher for Routes {
        fn get(&self, url: &str, _limit: u64) -> Result<Vec<u8>, FetchError> {
            self.urls.lock().unwrap().push(url.to_owned());
            self.bodies
                .iter()
                .find(|(at, _)| *at == url)
                .map(|(_, body)| body.as_bytes().to_vec())
                .ok_or_else(|| FetchError::Network(format!("404 {url}")))
        }
    }

    // Recorded 2026-12-26 without a token, redacted as above, with the assets cut and the list
    // cut to its ten newest entries. The SDK release is the reply `releases/latest` gave on
    // 2026-12-25, when GitHub marked it as the latest release (slopvac-8l4.13.177).
    const RECORDED_GH_SDK: &str =
        include_str!("../tests/fixtures/recorded/github-release-latest-sdk.json");
    const RECORDED_GH_LIST: &str = include_str!("../tests/fixtures/recorded/github-releases.json");

    #[test]
    fn a_recorded_sdk_release_as_latest_falls_back_to_the_highest_stable_app_release() {
        let f = Routes::new(&[
            (GITHUB_LATEST, RECORDED_GH_SDK),
            (GITHUB_RELEASES, RECORDED_GH_LIST),
        ]);
        assert_eq!(latest_version(&f, false).unwrap(), "2.18.1");
        assert_eq!(*f.urls.lock().unwrap(), [GITHUB_LATEST, GITHUB_RELEASES]);
    }

    const STABLE_3_0_0: &str = r#"{"tag_name":"v3.0.0","draft":false,"prerelease":false}"#;

    #[rstest::rstest]
    #[case::sdk_tag(r#"{"tag_name":"slopvac-plugin-v9.0.0","draft":false,"prerelease":false}"#)]
    #[case::plugin_tag(r#"{"tag_name":"plugin-terms-v9.0.0","draft":false,"prerelease":false}"#)]
    #[case::candidate_tag(r#"{"tag_name":"rc/v9.0.0-rc.1","draft":false,"prerelease":false}"#)]
    #[case::prerelease_version(r#"{"tag_name":"v9.0.0-rc.1","draft":false,"prerelease":false}"#)]
    #[case::no_v(r#"{"tag_name":"9.0.0","draft":false,"prerelease":false}"#)]
    #[case::draft(r#"{"tag_name":"v9.0.0","draft":true,"prerelease":false}"#)]
    #[case::marked_prerelease(r#"{"tag_name":"v9.0.0","draft":false,"prerelease":true}"#)]
    #[case::missing_draft(r#"{"tag_name":"v9.0.0","prerelease":false}"#)]
    #[case::missing_prerelease(r#"{"tag_name":"v9.0.0","draft":false}"#)]
    #[case::null_draft(r#"{"tag_name":"v9.0.0","draft":null,"prerelease":false}"#)]
    #[case::null_prerelease(r#"{"tag_name":"v9.0.0","draft":false,"prerelease":null}"#)]
    #[case::string_draft(r#"{"tag_name":"v9.0.0","draft":"false","prerelease":false}"#)]
    #[case::string_prerelease(r#"{"tag_name":"v9.0.0","draft":false,"prerelease":"false"}"#)]
    fn the_fallback_skips_every_release_that_is_not_a_stable_app_release(
        #[case] other: &'static str,
    ) {
        let list = format!("[{other},{STABLE_3_0_0}]");
        let f = Routes::new(&[
            (GITHUB_LATEST, r#"{"tag_name":"slopvac-plugin-v0.2.1"}"#),
            (GITHUB_RELEASES, &list),
        ]);
        assert_eq!(latest_version(&f, false).unwrap(), "3.0.0");
    }

    #[test]
    fn the_fallback_takes_the_highest_version_not_the_newest_entry() {
        let f = Routes::new(&[
            (GITHUB_LATEST, r#"{"tag_name":"v3.2.0-rc.1"}"#),
            (
                GITHUB_RELEASES,
                r#"[{"tag_name":"v3.0.2","draft":false,"prerelease":false},
                    {"tag_name":"v3.1.0","draft":false,"prerelease":false},
                    {"tag_name":"v3.0.10","draft":false,"prerelease":false}]"#,
            ),
        ]);
        assert_eq!(latest_version(&f, false).unwrap(), "3.1.0");
    }

    #[rstest::rstest]
    #[case::no_stable_release(r#"[{"tag_name":"rc/v3.0.0-rc.1","draft":false,"prerelease":true}]"#)]
    #[case::not_a_list(r#"{"tag_name":"v3.0.0"}"#)]
    #[case::not_json("<html>")]
    fn a_fallback_without_a_stable_app_release_is_a_shape_error(#[case] list: &'static str) {
        let f = Routes::new(&[
            (GITHUB_LATEST, r#"{"tag_name":"slopvac-plugin-v0.2.1"}"#),
            (GITHUB_RELEASES, list),
        ]);
        assert!(matches!(
            latest_version(&f, false),
            Err(RegistryError::Shape)
        ));
    }

    #[test]
    fn a_recorded_pypi_project_reply_gives_the_info_version() {
        let f = Canned::new(RECORDED_PYPI);
        assert_eq!(latest_version(&*f, true).unwrap(), "2.18.1");
        assert_eq!(f.urls.lock().unwrap()[0], PYPI_JSON);
    }

    #[test]
    fn failed_refresh_is_silent_and_keeps_the_cache() {
        struct Down;
        impl Fetcher for Down {
            fn get(&self, _: &str, _: u64) -> Result<Vec<u8>, FetchError> {
                Err(FetchError::Network("down".into()))
            }
        }
        let (_d, cache) = cache();
        cache.write(&entry(1, "3.1.0")).unwrap();
        let c = ctx(Some("lint"), NO_ENV, T0);
        let n = notice(&c, &cache, Some(Arc::new(Down)), Duration::from_secs(5));
        assert_eq!(n.unwrap().latest, "3.1.0");
        assert_eq!(cache.read().unwrap().checked_at, 1);
    }

    #[test]
    fn slow_refresh_gives_up_at_the_deadline() {
        struct Slow;
        impl Fetcher for Slow {
            fn get(&self, _: &str, _: u64) -> Result<Vec<u8>, FetchError> {
                std::thread::sleep(Duration::from_secs(2));
                Ok(GH.as_bytes().to_vec())
            }
        }
        let (_d, cache) = cache();
        let c = ctx(Some("lint"), NO_ENV, T0);
        let n = notice(&c, &cache, Some(Arc::new(Slow)), Duration::from_millis(50));
        assert_eq!(n, None);
    }

    #[rstest::rstest]
    #[case::fresh_cache(Some(entry(T0, "2.18.1")), 0)]
    #[case::stale_cache(Some(entry(T0 - CACHE_TTL_SECS, "2.18.1")), 0)]
    #[case::no_cache(None, 0)]
    fn a_development_build_gets_no_notice_and_no_refresh(
        #[case] cached: Option<Entry>,
        #[case] calls: usize,
    ) {
        let (_d, cache) = cache();
        if let Some(cached) = &cached {
            cache.write(cached).unwrap();
        }
        let f = Canned::new(r#"{"tag_name":"v2.18.1","draft":false,"prerelease":false}"#);
        let mut c = ctx(Some("lint"), NO_ENV, T0);
        c.current = "0.0.0";
        assert_eq!(run(&c, &cache, &f), None);
        assert_eq!(f.calls(), calls);
    }

    #[test]
    fn a_zero_prerelease_build_still_refreshes_and_gets_a_notice() {
        let (_d, cache) = cache();
        let f = Canned::new(GH);
        let mut c = ctx(Some("lint"), NO_ENV, T0);
        c.current = "0.0.0-rc.1";
        assert_eq!(run(&c, &cache, &f).unwrap().latest, "3.1.0");
        assert_eq!(f.calls(), 1);
    }

    #[test]
    fn notice_for_compares_versions() {
        let m = InstallMethod::Unknown;
        assert!(notice_for("3.0.0", "3.0.0", m).is_none());
        assert!(notice_for("3.1.0", "3.0.9", m).is_none());
        assert!(notice_for("3.1.0-rc.1", "3.1.0", m).is_some());
        assert!(notice_for("garbage", "3.1.0", m).is_none());
    }

    #[test]
    fn major_bump_carries_the_migrate_hint() {
        let n = notice_for("2.9.0", "3.0.0", InstallMethod::Installer).unwrap();
        assert!(
            n.migrate_hint
                .as_deref()
                .unwrap()
                .contains("slopvac migrate")
        );
        assert!(n.message.contains("slopvac migrate"));
        let minor = notice_for("3.0.0", "3.1.0", InstallMethod::Installer).unwrap();
        assert_eq!(minor.migrate_hint, None);
    }

    #[test]
    fn unknown_channel_points_at_releases() {
        let n = notice_for("3.0.0", "3.1.0", InstallMethod::Unknown).unwrap();
        assert_eq!(n.upgrade_command, None);
        assert!(n.message.contains("github.com/slopvac/slopvac/releases"));
    }

    #[test]
    fn notice_serialises_to_the_schema_shape() {
        let n = notice_for("2.0.0", "3.0.0", InstallMethod::Installer).unwrap();
        let v = serde_json::to_value(&n).unwrap();
        let keys: std::collections::BTreeSet<String> =
            v.as_object().unwrap().keys().cloned().collect();
        let want: std::collections::BTreeSet<String> = [
            "code",
            "level",
            "message",
            "x-current",
            "x-latest",
            "x-upgrade-command",
            "x-migrate-hint",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        assert_eq!(keys, want);
        assert_eq!(v["code"], "update-available");
        assert_eq!(v["level"], "info");
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_cache_reads_as_missing_without_blocking() {
        let (dir, cache) = cache();
        std::fs::create_dir_all(dir.path().join("c")).unwrap();
        let status = std::process::Command::new("mkfifo")
            .arg(cache.path())
            .status_fenced()
            .unwrap();
        assert!(status.success());
        assert!(cache.read().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_cache_that_links_to_an_endless_device_reads_as_missing() {
        let (dir, cache) = cache();
        std::fs::create_dir_all(dir.path().join("c")).unwrap();
        std::os::unix::fs::symlink("/dev/zero", cache.path()).unwrap();
        assert!(cache.read().is_none());
    }

    #[test]
    fn an_oversize_cache_reads_as_missing() {
        let (dir, cache) = cache();
        std::fs::create_dir_all(dir.path().join("c")).unwrap();
        let big = format!(
            "{{\"checked_at\":1,\"latest\":\"9.9.9\",\"pad\":\"{}\"}}",
            "x".repeat(usize::try_from(MAX_CACHE_BYTES).unwrap())
        );
        std::fs::write(cache.path(), big).unwrap();
        assert!(cache.read().is_none());
    }

    #[test]
    fn overlapping_writers_never_corrupt_or_leave_temp_files() {
        let (dir, cache) = cache();
        let cache = Arc::new(cache);
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let cache = Arc::clone(&cache);
                std::thread::spawn(move || {
                    for round in 0..10 {
                        cache
                            .write(&entry(i * 100 + round, &format!("3.{i}.{round}")))
                            .expect("write");
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let last = cache.read().expect("parsable after the race");
        assert!(last.latest.starts_with("3."));
        let files: Vec<_> = std::fs::read_dir(dir.path().join("c"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(files, ["update-check.json"]);
    }

    /// A lookup over `vars`; a value in `bad` is not valid UTF-8.
    fn lookup(vars: &[(&str, &str)], bad: &[&str]) -> impl Fn(&str) -> Result<String, VarError> {
        let vars: Vec<(String, String)> = vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        let bad: Vec<String> = bad.iter().map(|b| (*b).to_owned()).collect();
        move |k| {
            if bad.iter().any(|b| b == k) {
                return Err(VarError::NotUnicode(std::ffi::OsString::from("x")));
            }
            vars.iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.clone())
                .ok_or(VarError::NotPresent)
        }
    }

    #[test]
    fn default_cache_path_follows_the_environment() {
        let var = lookup(&[("SLOPVAC_CACHE_DIR", "/c"), ("HOME", "/h")], &[]);
        assert_eq!(
            Cache::default_for(&var).unwrap().unwrap().path(),
            Path::new("/c/update-check.json")
        );
    }

    #[test]
    fn no_variable_means_no_cache() {
        assert!(Cache::default_for(&lookup(&[], &[])).unwrap().is_none());
    }

    #[cfg(not(windows))]
    #[rstest::rstest]
    #[case::override_dir("SLOPVAC_CACHE_DIR", &[("XDG_CACHE_HOME", "/x"), ("HOME", "/h")])]
    #[case::xdg("XDG_CACHE_HOME", &[("HOME", "/h")])]
    #[case::home("HOME", &[])]
    fn a_variable_that_is_not_utf8_is_a_typed_error_naming_it(
        #[case] bad: &'static str,
        #[case] others: &[(&str, &str)],
    ) {
        let err = Cache::default_for(&lookup(others, &[bad])).unwrap_err();
        assert!(
            matches!(err, slopvac_fs::Error::NotUtf8Env { var } if var == bad),
            "{err:?}"
        );
    }
}
