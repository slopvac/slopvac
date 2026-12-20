//! The `self` subtree and its entry points.
//!
//! The CLI mounts [`command`] and calls [`run`] for `slopvac self ...`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use clap::{ArgMatches, Command};
use slopvac_messages::Catalog;

use crate::document::Document;
use crate::fetch::{Fetcher, UreqFetcher};
use crate::install::{self, InstallMethod};
use crate::messages::{UpdateMessage, UpdatePhrase, UpdateText, line};
use crate::notice::{self, Cache, Context, Notice};
use crate::pipeline::{self, DOWNLOAD_BASE, UpdateError};
use crate::verify::{ArtifactVerifier, ReleaseVerifier};

/// A boxed environment reader.
pub type OwnedVar = Box<dyn Fn(&str) -> Option<String>>;

/// Environment access that tells a value that is not UTF-8 from an unset variable.
pub type OwnedLookup = Box<dyn Fn(&str) -> Result<String, std::env::VarError>>;

/// Environment variables this crate reads.
pub const ENV_VARS: [&str; 11] = [
    "CI",
    "NO_UPDATE_NOTIFIER",
    "SLOPVAC_NO_UPDATE_CHECK",
    "DO_NOT_TRACK",
    "AXOUPDATER_CONFIG_PATH",
    "XDG_CONFIG_HOME",
    "LOCALAPPDATA",
    "HOME",
    "CARGO_HOME",
    "SLOPVAC_CACHE_DIR",
    "XDG_CACHE_HOME",
];

/// A command failure: a stable kebab-case code and a message. The CLI exits 2 for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// Stable code.
    pub code: &'static str,
    /// Human message. Not an interface.
    pub message: String,
}

impl Failure {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    fn from_message(message: &UpdateMessage) -> Self {
        Self::new(message.code(), message.to_string())
    }
}

/// Everything `self update` and the notice read from the outside world.
pub struct Runtime {
    /// Offline mode is on.
    pub offline: bool,
    /// `[network] update_check`.
    pub config_update_check: Option<bool>,
    /// The running version.
    pub current: String,
    /// Resolved path of the running executable.
    pub exe: PathBuf,
    /// Environment access.
    pub var: OwnedVar,
    /// Unix seconds now.
    pub now: u64,
    /// HTTP.
    pub fetcher: Arc<dyn Fetcher + Send + Sync>,
    /// Signature check for downloads.
    pub verifier: Box<dyn ArtifactVerifier>,
    /// Where release assets live.
    pub download_base: String,
    /// Target triple, `None` on an unsupported platform.
    pub target: Option<&'static str>,
    /// Cache file, `None` when no cache directory exists.
    pub cache: Option<Cache>,
    /// The variable that made the cache location unknown because its value is not valid UTF-8.
    /// `self update` refuses with it; the notice goes without a cache.
    pub cache_error: Option<&'static str>,
    /// Fingerprint of the running binary taken when the process started, for the update's
    /// check that nobody replaced it. `None` takes it when `self update` begins.
    pub running_sha: Option<String>,
    /// Called each time `self update` finds the update lock held by another update and waits
    /// for it. `None` waits silently.
    pub on_lock_wait: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Runtime {
    /// The real process: current executable, real environment and clock, real network.
    #[must_use]
    pub fn system(offline: bool, current: &str, config_update_check: Option<bool>) -> Self {
        Self::with_var(
            offline,
            current,
            config_update_check,
            Box::new(|k| std::env::var(k).ok()),
        )
    }

    /// Like [`Runtime::system`], reading variables through `var`. [`ENV_VARS`] lists the names read.
    #[must_use]
    pub fn with_var(
        offline: bool,
        current: &str,
        config_update_check: Option<bool>,
        var: OwnedVar,
    ) -> Self {
        Self::with_lookup(
            offline,
            current,
            config_update_check,
            Box::new(move |k| var(k).ok_or(std::env::VarError::NotPresent)),
        )
    }

    /// Like [`Runtime::with_var`], for a lookup that reports a value that is not UTF-8.
    #[must_use]
    pub fn with_lookup(
        offline: bool,
        current: &str,
        config_update_check: Option<bool>,
        lookup: OwnedLookup,
    ) -> Self {
        let exe = std::env::current_exe()
            .and_then(std::fs::canonicalize)
            .unwrap_or_default();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let (cache, cache_error) = match Cache::default_for(&*lookup) {
            Ok(cache) => (cache, None),
            Err(slopvac_fs::Error::NotUtf8Env { var }) => (None, Some(var)),
            // `Cache::default_for` fails only for a variable that is not UTF-8.
            Err(_) => (None, None),
        };
        let var: OwnedVar = Box::new(move |k| lookup(k).ok());
        Self {
            offline,
            config_update_check,
            current: current.to_owned(),
            exe,
            var,
            now,
            fetcher: Arc::new(UreqFetcher::new(std::time::Duration::from_secs(30))),
            verifier: Box::new(ReleaseVerifier::default()),
            download_base: DOWNLOAD_BASE.to_owned(),
            target: pipeline::target_triple(),
            cache,
            cache_error,
            running_sha: None,
            on_lock_wait: None,
        }
    }

    /// How this binary was installed.
    #[must_use]
    pub fn method(&self) -> InstallMethod {
        install::detect(&self.exe, &*self.var)
    }

    /// The update notice for `command` (`lint`, `self update`, ...), or `None` for `--version`.
    ///
    /// Refreshes the 24-hour cache when the command may. Never fails: errors mean no notice.
    #[must_use]
    pub fn notice(&self, command: Option<&str>) -> Option<Notice> {
        let ctx = Context {
            command,
            offline: self.offline,
            config_update_check: self.config_update_check,
            var: &*self.var,
            now: self.now,
            current: &self.current,
            method: self.method(),
        };
        notice::notice(
            &ctx,
            self.cache.as_ref()?,
            Some(Arc::clone(&self.fetcher)),
            notice::REFRESH_DEADLINE,
        )
    }
}

/// The `self` subtree.
#[must_use]
pub fn command() -> Command {
    Command::new("self")
        .about(UpdatePhrase::SelfAbout.as_static())
        .subcommand_required(true)
        .subcommand(
            Command::new("update")
                .about(UpdatePhrase::SelfUpdateAbout.as_static())
                .long_about(UpdatePhrase::SelfUpdateLongAbout.as_static()),
        )
}

/// Run a `self` subcommand. `matches` is the match set of [`command`]. Returns the text for stdout.
pub fn run(matches: &ArgMatches, rt: &Runtime) -> Result<String, Failure> {
    match matches.subcommand() {
        Some(("update", _)) => self_update(rt),
        // `usage` is the CLI's shared code, so the catalog holds the text only.
        _ => Err(Failure::new(
            "usage",
            UpdatePhrase::UnknownSubcommand.as_static(),
        )),
    }
}

fn self_update(rt: &Runtime) -> Result<String, Failure> {
    let method = rt.method();
    if method != InstallMethod::Installer {
        let advice = method.upgrade_command().map_or_else(
            || UpdatePhrase::AdviceDownload.as_static().to_owned(),
            |command| {
                UpdateText::AdviceRun {
                    command: command.to_owned(),
                }
                .to_string()
            },
        );
        return Err(Failure::from_message(&UpdateMessage::SelfUpdateUnmanaged {
            method: method.id().to_owned(),
            advice,
        }));
    }
    if rt.offline {
        return Err(Failure::from_message(
            &UpdateMessage::OfflineNetworkNeeded {
                command: "self update".to_owned(),
            },
        ));
    }
    if let Some(var) = rt.cache_error {
        return Err(Failure::from_message(&UpdateMessage::SelfUpdateFailed {
            detail: UpdateText::CacheVarNotUtf8 {
                var: var.to_owned(),
            }
            .to_string(),
        }));
    }
    // The fingerprint must come before any external work: the network lookup below gives
    // another installer time to replace the file, and a later fingerprint would credit that
    // new file to this older process.
    let running_sha = rt
        .running_sha
        .clone()
        .or_else(|| pipeline::running_fingerprint(&rt.exe));
    let latest = notice::latest_version(&*rt.fetcher, false).map_err(|e| {
        Failure::from_message(&UpdateMessage::UpdateCheckFailed {
            detail: e.to_string(),
        })
    })?;
    if notice::notice_for(&rt.current, &latest, method).is_none() {
        return Ok(line(&UpdateText::UpToDate {
            current: rt.current.clone(),
        }));
    }
    let target = rt.target.ok_or_else(|| {
        Failure::from_message(&UpdateMessage::SelfUpdateFailed {
            detail: UpdateError::UnsupportedPlatform.to_string(),
        })
    })?;
    let host = pipeline::Host::new(&rt.exe, running_sha);
    let host = match &rt.on_lock_wait {
        Some(observer) => host.on_lock_wait(&**observer),
        None => host,
    };
    pipeline::update(
        &*rt.fetcher,
        &*rt.verifier,
        &rt.download_base,
        &rt.current,
        &latest,
        target,
        &host,
    )
    .map_err(|e| match e {
        UpdateError::Refused(ref message) => Failure::from_message(message),
        other => {
            let detail = other.to_string();
            Failure::from_message(&match other {
                UpdateError::Verify(_) => UpdateMessage::UpdateVerificationFailed { detail },
                UpdateError::Prerelease(_) => UpdateMessage::UpdatePrereleaseRefused { detail },
                _ => UpdateMessage::SelfUpdateFailed { detail },
            })
        }
    })?;
    if let Some(cache) = &rt.cache {
        let _ = cache.write(&notice::Entry {
            checked_at: rt.now,
            latest: latest.clone(),
        });
    }
    Ok(line(&UpdateText::Updated {
        current: rt.current.clone(),
        latest,
    }))
}

/// The schema and extension-API versions this build supports, which the binary takes from the
/// crates that own them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Supported {
    /// Supported `schema_version` values for each versioned artifact, by artifact name.
    pub schema_versions: BTreeMap<&'static str, Vec<u64>>,
    /// Supported `slopvac_api` values.
    pub slopvac_api: Vec<u64>,
}

/// The `slopvac --version --json` document.
#[must_use]
pub fn version_json(rt: &Runtime, supported: &Supported) -> String {
    let notices: Vec<Notice> = rt.notice(None).into_iter().collect();
    Document::new(&rt.current, rt.method().id(), supported, notices).to_line()
}
