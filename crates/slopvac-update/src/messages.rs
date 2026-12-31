//! The messages `slopvac-update` reports: error codes, the update notice, sentences and fixed phrases.
//!
//! Three catalogs hold them. [`UpdateMessage`] has one entry per published code and the update
//! notice. `UpdateText` holds sentences with parameters. `UpdatePhrase` holds fixed phrases,
//! which callers read as `&'static str` through `as_static`. The binary registers the three
//! through `error_entries`, `text_entries` and `phrase_entries`.

use slopvac_messages::{Catalog, Entry};

/// The error codes and the notice of `slopvac self update` and the update check.
///
/// The enum is public because the update lock and the pipeline return the lock refusals as
/// errors, and because `offline-network-needed` is shared: the binary's `report` command renders
/// it with its own command name.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub enum UpdateMessage {
    /// `self update` ran on an install that the slopvac installer does not manage.
    #[code("self-update-unmanaged")]
    #[message("this install ({method}) is not managed by the slopvac installer; {advice}")]
    SelfUpdateUnmanaged {
        /// The install method id.
        method: String,
        /// What to do instead.
        advice: String,
    },
    /// A command that needs the network ran with offline mode on.
    #[code("offline-network-needed")]
    #[message("offline: {command} needs the network")]
    OfflineNetworkNeeded {
        /// The command that needs the network, as the user types it after `slopvac`.
        command: String,
    },
    /// Asking the registry for the newest version failed.
    #[code("update-check-failed")]
    #[message("{detail}")]
    UpdateCheckFailed {
        /// The failure, as text.
        detail: String,
    },
    /// The download, extraction or replacement of the binary failed.
    #[code("self-update-failed")]
    #[message("{detail}")]
    SelfUpdateFailed {
        /// The failure, as text.
        detail: String,
    },
    /// The signature check refused the downloaded archive.
    #[code("update-verification-failed")]
    #[message("{detail}")]
    UpdateVerificationFailed {
        /// The failure, as text.
        detail: String,
    },
    /// The newest release is a prerelease, which `self update` never installs.
    #[code("update-prerelease-refused")]
    #[message("{detail}")]
    UpdatePrereleaseRefused {
        /// The failure, as text.
        detail: String,
    },
    /// A newer release exists. The advice names the upgrade command or the releases page.
    #[code("update-available")]
    #[notice("slopvac {latest} is available (you have {current}). {advice}")]
    UpdateAvailable {
        /// The newest release.
        latest: String,
        /// The running version.
        current: String,
        /// The upgrade command or the releases page, and the migrate hint for a new major version.
        advice: String,
    },
    /// Another `self update` held the update lock for the whole 60-second wait.
    #[code("update-in-progress")]
    #[message("another slopvac update is running (lock file {file}); try again when it finishes")]
    InProgress {
        /// Lock file name.
        file: String,
    },
    /// The update lock file is a symbolic link, has more than one hard link, belongs to another user or has a mode looser than 0600.
    #[code("update-lock-unsafe")]
    #[message("refusing to use the update lock {file}: {problem}")]
    LockUnsafe {
        /// Lock file name.
        file: String,
        /// What is wrong with it.
        problem: String,
    },
    /// An earlier update died part-way and the installed binary matches no known build, or the update record is unreadable.
    #[code("update-interrupted")]
    #[message(
        "an earlier update was interrupted and the installed binary is not one it knows; \
         check the installed slopvac. {hint}"
    )]
    Interrupted {
        /// What to do next, which depends on whether another update holds the lock.
        hint: String,
    },
    /// No update record vouches for the installed binary and it did not report a version when run.
    #[code("update-version-unknown")]
    #[message(
        "cannot tell which version of slopvac is installed ({reason}); refusing to install over \
         it. Check that the installed slopvac runs, then run the update again"
    )]
    VersionUnknown {
        /// Why the executable's version is unknown.
        reason: String,
    },
}

/// Sentences with parameters: success lines, advice, error details and policy problems.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum UpdateText {
    /// `self update` found nothing newer.
    #[code("self-update-up-to-date")]
    #[text("slopvac {current} is up to date.")]
    UpToDate { current: String },
    /// `self update` replaced the binary.
    #[code("self-update-done")]
    #[text("Updated slopvac {current} to {latest}.")]
    Updated { current: String, latest: String },
    /// `self update` cannot place its cache because a variable that names a directory is not UTF-8.
    #[code("update-cache-var-not-utf8")]
    #[text("environment variable {var} is not valid UTF-8")]
    CacheVarNotUtf8 { var: String },
    /// Advice for an install that has its own upgrade command.
    #[code("self-update-advice-run")]
    #[text("run `{command}`")]
    AdviceRun { command: String },
    /// Notice advice for an install that has its own upgrade command.
    #[code("update-notice-upgrade-with")]
    #[text("Upgrade with `{command}`.")]
    UpgradeWith { command: String },
    /// Notice advice followed by the hint for a new major version.
    #[code("update-notice-advice-and-hint")]
    #[text("{advice} {hint}")]
    AdviceAndHint { advice: String, hint: String },
    /// The response was larger than the fetch limit.
    #[code("update-fetch-too-large")]
    #[text("response is larger than {limit} bytes")]
    FetchTooLarge {
        #[count]
        limit: u64,
    },
    /// A download failed.
    #[code("update-pipeline-download-failed")]
    #[text("download of {asset} failed: {detail}")]
    DownloadFailed { asset: String, detail: String },
    /// The requested version is not newer than the running one.
    #[code("update-pipeline-not-newer")]
    #[text("refusing to install {requested}: it is not newer than the running {current}")]
    NotNewer { requested: String, current: String },
    /// The requested version is a prerelease.
    #[code("update-pipeline-prerelease")]
    #[text(
        "refusing to install {version}: it is a prerelease, and self update installs stable releases only"
    )]
    Prerelease { version: String },
    /// The signature check refused the archive.
    #[code("update-pipeline-verify-refused")]
    #[text("refusing to install: {detail}")]
    VerifyRefused { detail: String },
    /// The archive could not be read.
    #[code("update-pipeline-archive-unreadable")]
    #[text("cannot read the archive: {detail}")]
    ArchiveUnreadable { detail: String },
    /// The new binary could not be written over the old one.
    #[code("update-pipeline-replace-failed")]
    #[text("cannot replace the installed binary: {detail}")]
    ReplaceFailed { detail: String },
    /// The signature or the key does not parse.
    #[code("update-verify-invalid")]
    #[text("invalid signature or key: {detail}")]
    VerifyInvalid { detail: String },
    /// The signature names another release or file.
    #[code("update-verify-wrong-release")]
    #[text(
        "the signature is for a different release or file: expected `{expected}`, signed `{signed}`"
    )]
    VerifyWrongRelease { expected: String, signed: String },
    /// The update lock file could not be opened, read, written or locked.
    #[code("update-lock-io")]
    #[text("cannot use the update lock {file}: {detail}")]
    LockIo { file: String, detail: String },
    /// Why the installed version is unknown: the executable's name and the reason.
    #[code("update-version-reason")]
    #[text("{name}: {reason}")]
    VersionReason { name: String, reason: String },
    /// The installed executable did not start.
    #[code("update-probe-spawn")]
    #[text("it did not start: {detail}")]
    ProbeSpawn { detail: String },
    /// The installed executable did not report its version in time.
    #[code("update-probe-timeout")]
    #[text("it did not answer within {seconds} s")]
    ProbeTimeout { seconds: String },
    /// The installed executable exited with a failure.
    #[code("update-probe-failed")]
    #[text("it exited with {status}")]
    ProbeFailed { status: String },
    /// The installed executable wrote more than the output cap.
    #[code("update-probe-too-large")]
    #[text("its output is larger than {limit} bytes")]
    ProbeTooLarge {
        #[count]
        limit: u64,
    },
    /// The output of the installed executable could not be read.
    #[code("update-probe-read")]
    #[text("cannot read its output: {detail}")]
    ProbeRead { detail: String },
    /// Advice after an interrupted update when no other update runs.
    #[code("update-hint-remove-lock")]
    #[text("No other update is running, so remove {name} beside it and run the update again.")]
    HintRemoveLock { name: String },
    /// Advice after an interrupted update when the lock state is unknown.
    #[code("update-hint-check-then-remove")]
    #[text(
        "Make sure that no slopvac update is running before you remove {name}, then run the update again."
    )]
    HintCheckThenRemove { name: String },
}

/// Fixed phrases: command help, advice, fetch and archive failures. Each reads as a `&'static str`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Catalog)]
pub(crate) enum UpdatePhrase {
    /// Command help for `self`.
    #[code("self-about")]
    #[text("Manage this installation.")]
    SelfAbout,
    /// Command help for `self update`.
    #[code("self-update-about")]
    #[text("Update slopvac to the latest release.")]
    SelfUpdateAbout,
    /// Long command help for `self update`.
    #[code("self-update-long-about")]
    #[text(
        "Print the command that upgrades slopvac through the channel that installed it, such as uv, pip, Homebrew or mise, and exit 2. For an install it cannot place, it names the releases page. It replaces the binary itself only when a cargo-dist install receipt lists it, and then only with a download that carries a valid minisign signature."
    )]
    SelfUpdateLongAbout,
    /// A `self` subcommand that the command tree does not define.
    #[code("self-unknown-subcommand")]
    #[text("unknown `self` subcommand")]
    UnknownSubcommand,
    /// Advice for an install with no upgrade command.
    #[code("self-update-advice-download")]
    #[text("download a release from https://github.com/slopvac/slopvac/releases")]
    AdviceDownload,
    /// Notice advice for an install with no upgrade command.
    #[code("update-notice-see-releases")]
    #[text("See https://github.com/slopvac/slopvac/releases.")]
    SeeReleases,
    /// Notice hint for a new major version.
    #[code("update-notice-migrate-hint")]
    #[text("This is a new major version. Run `slopvac migrate` to update your configuration.")]
    MigrateHint,
    /// The URL is not HTTPS.
    #[code("update-fetch-not-https")]
    #[text("refusing a non-HTTPS URL")]
    FetchNotHttps,
    /// A redirect led to a host that does not serve releases.
    #[code("update-fetch-redirect-host")]
    #[text("refusing a redirect to a host that does not serve GitHub releases")]
    FetchRedirectHost,
    /// The redirect limit was passed.
    #[code("update-fetch-too-many-redirects")]
    #[text("too many redirects")]
    FetchTooManyRedirects,
    /// Redirects are refused in this build.
    #[code("update-fetch-redirects-refused")]
    #[text("redirects are refused")]
    FetchRedirectsRefused,
    /// A redirect named no target.
    #[code("update-fetch-redirect-no-location")]
    #[text("redirect without a Location")]
    FetchRedirectNoLocation,
    /// This platform has no archive that `self update` reads.
    #[code("update-pipeline-unsupported-platform")]
    #[text("self update does not support this platform; download a release archive instead")]
    UnsupportedPlatform,
    /// The archive holds no `slopvac` binary.
    #[code("update-pipeline-no-binary")]
    #[text("the archive does not contain a `slopvac` binary")]
    NoBinary,
    /// The binary in the archive is over the size limit.
    #[code("update-pipeline-binary-too-large")]
    #[text("binary is too large")]
    BinaryTooLarge,
    /// The installed binary has no parent directory to write beside.
    #[code("update-pipeline-no-parent")]
    #[text("no parent directory")]
    NoParentDirectory,
    /// The lock file is not a regular file.
    #[code("update-lock-not-regular")]
    #[text("it is not a regular file")]
    LockNotRegular,
    /// The lock file has more than one hard link.
    #[code("update-lock-hard-links")]
    #[text("it has more than one hard link")]
    LockHardLinks,
    /// Another user owns the lock file.
    #[code("update-lock-other-owner")]
    #[text("it is owned by another user")]
    LockOtherOwner,
    /// The lock file mode is looser than 0600.
    #[code("update-lock-loose-mode")]
    #[text("its mode is looser than 0600")]
    LockLooseMode,
    /// The lock file is a symbolic link.
    #[code("update-lock-symlink")]
    #[text("it is a symbolic link")]
    LockSymlink,
    /// The installed binary changed between the version check and the record write.
    #[code("update-lock-binary-changed")]
    #[text("the installed binary changed after its version was checked")]
    LockBinaryChanged,
    /// The installed binary is not the build the update wrote.
    #[code("update-lock-binary-not-written")]
    #[text("the installed binary is not the build this update wrote")]
    LockBinaryNotWritten,
    /// The installed executable's output is not a slopvac version document.
    #[code("update-probe-unparseable")]
    #[text("its output is not a slopvac version document")]
    ProbeUnparseable,
    /// Advice after an interrupted update when another update holds the lock.
    #[code("update-hint-wait")]
    #[text("Another slopvac update is running; wait for it to finish, then run the update again.")]
    HintWait,
    /// The registry answered in an unexpected shape.
    #[code("update-registry-unexpected")]
    #[text("unexpected registry response")]
    RegistryUnexpected,
    /// The release has no signature for the artifact.
    #[code("update-verify-missing")]
    #[text("the release has no signature for this artifact")]
    VerifyMissing,
    /// The signature does not match the bytes.
    #[code("update-verify-rejected")]
    #[text("the signature does not verify")]
    VerifyRejected,
    /// The signature text is not UTF-8.
    #[code("update-verify-not-utf8")]
    #[text("signature is not UTF-8")]
    VerifyNotUtf8,
}

/// The entries of `UpdateMessage`: one per code, and the update notice.
#[must_use]
pub fn error_entries() -> &'static [Entry] {
    UpdateMessage::entries()
}

/// The entries of `UpdateText`: sentences with parameters.
#[must_use]
pub fn text_entries() -> &'static [Entry] {
    UpdateText::entries()
}

/// The entries of `UpdatePhrase`: fixed phrases.
#[must_use]
pub fn phrase_entries() -> &'static [Entry] {
    UpdatePhrase::entries()
}

/// `text` followed by the newline that ends a line of command output.
pub(crate) fn line(text: &impl ToString) -> String {
    let mut out = text.to_string();
    out.push('\n');
    out
}
