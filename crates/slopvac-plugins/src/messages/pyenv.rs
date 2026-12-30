//! The messages of managed Python environments and the plugin index: sentences with parameters
//! and fixed phrases.
//!
//! [`PyenvText`] holds sentences with named parameters. [`PyenvPhrase`] holds fixed phrases,
//! which callers read as `&'static str` through `as_static`. The published codes of the plugin
//! index notices are in [`codes`]; the other errors of this area are free-form text. The path
//! helpers at the end build the `what` of an I/O failure.

use std::path::Path;

use slopvac_messages::{Catalog, Entry};

/// The published codes of the plugin index notices (policies.md, section 3.5).
pub(crate) mod codes {
    pub(crate) const INDEX_FETCH_FAILED: &str = "index-fetch-failed";
    pub(crate) const INDEX_SIGNATURE_INVALID: &str = "index-signature-invalid";
    pub(crate) const INDEX_REVOCATIONS_UNAVAILABLE: &str = "index-revocations-unavailable";
    pub(crate) const INDEX_KEY_REVOKED: &str = "index-key-revoked";
    pub(crate) const INDEX_ROLLBACK: &str = "index-rollback";
    pub(crate) const OFFLINE_NETWORK_NEEDED: &str = "offline-network-needed";
}

/// Sentences of the Python environment builder, the lock reader, the manifest reader and the
/// plugin index.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum PyenvText {
    /// The lock is malformed.
    #[code("plugins-pyenv-lock-refused")]
    #[text("the Python lock is refused: {detail}")]
    LockRefused { detail: String },
    /// A package is not a wheel inside the artifact.
    #[code("plugins-pyenv-source-only")]
    #[text(
        "package `{package}` is not a vendored wheel ({source_kind}); slopvac builds environments from locked wheels only and runs no build backend"
    )]
    SourceOnly {
        package: String,
        source_kind: String,
    },
    /// The `[plugin]` table of the plugin manifest cannot select an environment.
    #[code("plugins-pyenv-manifest-unusable")]
    #[text("the manifest {path} cannot select a Python environment: {reason}")]
    ManifestUnusable {
        #[display_path]
        path: String,
        reason: String,
    },
    /// No environment is built for the plugin tree.
    #[code("plugins-pyenv-env-missing")]
    #[text(
        "no Python environment is built for plugin `{plugin}` ({python}); run `slopvac plugins sync`"
    )]
    EnvMissing { plugin: String, python: String },
    /// A locked wheel is missing, misnamed or does not match its hash.
    #[code("plugins-pyenv-wheel-refused")]
    #[text("wheel of `{package}` refused: {why}")]
    WheelRefused { package: String, why: String },
    /// The installer setup is unusable.
    #[code("plugins-pyenv-installer-refused")]
    #[text("the Python installer is refused: {detail}")]
    InstallerRefused { detail: String },
    /// No uv to build an environment with.
    #[code("plugins-pyenv-no-uv")]
    #[text(
        "no trusted `uv` was found on `PATH` to build the plugin's Python environment with; the rule is the `runtime` entry in docs/contract/plugins.md; one setup that passes is the uv executable in `$HOME/.local/bin`, on `PATH`, when only you and root can write along that whole path"
    )]
    UvNotFound,
    /// uv's interpreter directory is a relative path.
    #[code("plugins-pyenv-python-dir-relative")]
    #[text(
        "the directory of uv's managed interpreters is a relative path; set `UV_PYTHON_INSTALL_DIR` to an absolute directory that only you can write"
    )]
    PythonDirRelative,
    /// uv's interpreter directory is inside the project.
    #[code("plugins-pyenv-python-dir-inside")]
    #[text(
        "the directory of uv's managed interpreters is inside the project; set `UV_PYTHON_INSTALL_DIR` to a directory outside it that only you can write"
    )]
    PythonDirInside,
    /// uv's interpreter directory, or a directory above it, is writable by others.
    #[code("plugins-pyenv-python-dir-open")]
    #[text(
        "the directory of uv's managed interpreters, or a directory above it, can be changed by another user; set `UV_PYTHON_INSTALL_DIR` to a directory that only you can write"
    )]
    PythonDirOpen,
    /// Offline, and no managed interpreter matches the request.
    #[code("plugins-pyenv-offline-python-missing")]
    #[text(
        "offline: no uv-managed Python matches `{request}`; run once online, or install it with `uv python install`"
    )]
    OfflinePythonMissing { request: String },
    /// The head of a failed uv or interpreter run.
    #[code("plugins-pyenv-step-head")]
    #[text("{step} failed ({status}):")]
    StepHead { step: String, status: String },
    /// A failed run: its head, then the end of its error output.
    #[code("plugins-pyenv-step-output")]
    #[text("{head} {output}")]
    StepOutput { head: String, output: String },
    /// The environment changed after its build.
    #[code("plugins-pyenv-env-changed")]
    #[text(
        "the Python environment changed: `{path}` {why}; rebuild it and run `slopvac plugins trust <id>` for the plugin that owns it"
    )]
    EnvChanged {
        #[display_path]
        path: String,
        why: String,
    },
    /// The environment holds something it may not, or passes a bound.
    #[code("plugins-pyenv-env-refused")]
    #[text("the Python environment is refused: {detail}")]
    EnvRefused { detail: String },
    /// The environment record is damaged.
    #[code("plugins-pyenv-record-damaged")]
    #[text("the environment record {path} is damaged: {why}")]
    RecordDamaged {
        #[display_path]
        path: String,
        why: String,
    },
    /// A file system operation failed.
    #[code("plugins-pyenv-io-failed")]
    #[text("{what}: {cause}")]
    IoFailed { what: String, cause: String },
    /// An installer path is not absolute.
    #[code("plugins-pyenv-not-absolute")]
    #[text("`{path}` is not an absolute path")]
    NotAbsolute {
        #[display_path]
        path: String,
    },
    /// The installer interpreter request is not a plain version request.
    #[code("plugins-pyenv-not-a-request")]
    #[text("`{request}` is not a Python version request")]
    NotARequest { request: String },
    /// Something changed while the build ran.
    #[code("plugins-pyenv-during-build")]
    #[text("{why} during the build, before trust")]
    DuringBuild { why: String },
    /// A key to remove is not a store key.
    #[code("plugins-pyenv-not-store-key")]
    #[text("`{key}` is not a store key")]
    NotStoreKey { key: String },
    /// Reading a file or directory.
    #[code("plugins-pyenv-reading")]
    #[text("reading {path}")]
    Reading {
        #[display_path]
        path: String,
    },
    /// Inspecting a path.
    #[code("plugins-pyenv-inspecting")]
    #[text("inspecting {path}")]
    Inspecting {
        #[display_path]
        path: String,
    },
    /// Reading a symbolic link.
    #[code("plugins-pyenv-reading-link")]
    #[text("reading link {path}")]
    ReadingLink {
        #[display_path]
        path: String,
    },
    /// Making a path read-only.
    #[code("plugins-pyenv-protecting")]
    #[text("protecting {path}")]
    Protecting {
        #[display_path]
        path: String,
    },
    /// Removing a file.
    #[code("plugins-pyenv-removing")]
    #[text("removing {path}")]
    Removing {
        #[display_path]
        path: String,
    },
    /// Creating a directory.
    #[code("plugins-pyenv-creating")]
    #[text("creating {path}")]
    Creating {
        #[display_path]
        path: String,
    },
    /// Restricting a directory to its owner.
    #[code("plugins-pyenv-securing")]
    #[text("securing {path}")]
    Securing {
        #[display_path]
        path: String,
    },
    /// The environment root is a link or not a directory.
    #[code("plugins-pyenv-not-directory")]
    #[text("{path} is a link or not a directory")]
    NotDirectory {
        #[display_path]
        path: String,
    },
    /// The environment passes the entry bound.
    #[code("plugins-pyenv-too-many-entries")]
    #[text("the environment has more than {nodes} entries")]
    TooManyEntries {
        #[count]
        nodes: usize,
    },
    /// The environment passes the depth bound.
    #[code("plugins-pyenv-too-deep")]
    #[text("the environment is deeper than {depth} levels")]
    TooDeep {
        #[count]
        depth: usize,
    },
    /// The environment passes the size bound.
    #[code("plugins-pyenv-too-many-bytes")]
    #[text("the environment holds more than {bytes} bytes")]
    TooManyBytes {
        #[count]
        bytes: u64,
    },
    /// The environment holds a special file.
    #[code("plugins-pyenv-special-file")]
    #[text("`{rel}` is a special file")]
    SpecialFile {
        #[display_path]
        rel: String,
    },
    /// A link target is not UTF-8.
    #[code("plugins-pyenv-link-target-not-utf8")]
    #[text("`{rel}` has a link target that is not UTF-8")]
    LinkTargetNotUtf8 {
        #[display_path]
        rel: String,
    },
    /// The lock version is not 1.x.
    #[code("plugins-pyenv-lock-version-unsupported")]
    #[text("lock-version {version} is not supported; 1.x is")]
    LockVersionUnsupported { version: String },
    /// A package name is not a distribution name.
    #[code("plugins-pyenv-bad-package-name")]
    #[text("package name `{name}` is not a distribution name")]
    BadPackageName { name: String },
    /// A package version is not exact.
    #[code("plugins-pyenv-version-not-exact")]
    #[text("version `{version}` is not exact")]
    VersionNotExact { version: String },
    /// An environment marker is refused.
    #[code("plugins-pyenv-marker-refused")]
    #[text("marker `{marker}` is refused: {why}")]
    MarkerRefused { marker: String, why: String },
    /// A wheel path or file has a problem.
    #[code("plugins-pyenv-path-problem")]
    #[text("`{path}`: {reason}")]
    PathProblem {
        #[display_path]
        path: String,
        reason: String,
    },
    /// A locked wheel is not a regular file.
    #[code("plugins-pyenv-wheel-not-regular")]
    #[text("`{path}` is not a regular file")]
    WheelNotRegular {
        #[display_path]
        path: String,
    },
    /// A locked wheel does not match its hash.
    #[code("plugins-pyenv-wheel-hash-mismatch")]
    #[text("`{path}` has sha256 {actual}; the lock pins {pinned}")]
    WheelHashMismatch {
        #[display_path]
        path: String,
        actual: String,
        pinned: String,
    },
    /// The lock pins one wheel path to two different hashes.
    #[code("plugins-pyenv-wheel-pin-conflict")]
    #[text("`{path}` is pinned to two hashes: {first} and {second}")]
    WheelPinConflict {
        #[display_path]
        path: String,
        first: String,
        second: String,
    },
    /// A wheel holds an entry that may not be installed.
    #[code("plugins-pyenv-wheel-holds")]
    #[text("`{path}` holds `{name}`, {why}")]
    WheelHolds {
        #[display_path]
        path: String,
        #[display_path]
        name: String,
        why: String,
    },
    /// The wheels would expand past the environment bounds.
    #[code("plugins-pyenv-wheels-too-big")]
    #[text(
        "the wheels declare {entries} entries and {bytes} bytes; an environment holds at most {max_entries} entries and 1 GiB"
    )]
    WheelsTooBig {
        #[count]
        entries: u64,
        #[count]
        bytes: u64,
        #[count]
        max_entries: usize,
    },
    /// A wheel path does not end in `.whl`.
    #[code("plugins-pyenv-not-a-wheel")]
    #[text("`{path}` is not a wheel")]
    NotAWheel {
        #[display_path]
        path: String,
    },
    /// A wheel is not named for its package and version.
    #[code("plugins-pyenv-not-wheel-of-package")]
    #[text("`{path}` is not a wheel of {package} {version}")]
    NotWheelOfPackage {
        #[display_path]
        path: String,
        package: String,
        version: String,
    },
    /// A wheel has no sha256.
    #[code("plugins-pyenv-no-sha256")]
    #[text("`{path}` has no sha256")]
    NoSha256 {
        #[display_path]
        path: String,
    },
    /// A wheel sha256 is malformed.
    #[code("plugins-pyenv-bad-sha256")]
    #[text("`{path}` has a malformed sha256")]
    BadSha256 {
        #[display_path]
        path: String,
    },
    /// The built index would pass the size limit.
    #[code("plugins-index-too-big-to-build")]
    #[text("the index would be {size} bytes; the limit is {limit}")]
    IndexTooBigToBuild {
        #[count]
        size: usize,
        #[count]
        limit: usize,
    },
    /// The index document passes the size limit.
    #[code("plugins-index-too-big")]
    #[text("the index is {size} bytes; the limit is {limit}")]
    IndexTooBig {
        #[count]
        size: usize,
        #[count]
        limit: usize,
    },
    /// The index document is not valid JSON.
    #[code("plugins-index-not-json")]
    #[text("not valid JSON: {reason}")]
    NotJson { reason: String },
    /// A key appears twice.
    #[code("plugins-index-repeated-key")]
    #[text("repeated key `{key}`")]
    RepeatedKey { key: String },
    /// A key is not known.
    #[code("plugins-index-unknown-key")]
    #[text("unknown key `{key}`")]
    UnknownKey { key: String },
    /// A required key is missing.
    #[code("plugins-index-missing-key")]
    #[text("missing key `{key}`")]
    MissingKey { key: String },
    /// A value has the wrong type.
    #[code("plugins-index-key-must-be")]
    #[text("`{key}` must be {what}")]
    KeyMustBe { key: String, what: String },
    /// An entry version does not parse.
    #[code("plugins-index-version-invalid")]
    #[text("`{version}`: {reason}")]
    VersionInvalid { version: String, reason: String },
    /// An entry kind is neither `data` nor `code`.
    #[code("plugins-index-kind-invalid")]
    #[text("`{kind}` is not a plugin kind (`data` or `code`)")]
    KindInvalid { kind: String },
    /// The index lists more entries than the limit.
    #[code("plugins-index-too-many-index-entries")]
    #[text("more than {max} entries")]
    TooManyIndexEntries {
        #[count]
        max: usize,
    },
    /// A value is too short or too long.
    #[code("plugins-index-length-between")]
    #[text("{what} must have {min} to {max} characters, not {n}")]
    LengthBetween {
        what: String,
        #[count]
        min: usize,
        #[count]
        max: usize,
        #[count]
        n: usize,
    },
    /// An id or namespace is not valid.
    #[code("plugins-index-id-invalid")]
    #[text(
        "`{value}` is not a valid {key} (lowercase letters, digits and `-`, starting with a letter)"
    )]
    IdInvalid { value: String, key: String },
    /// An id or namespace is reserved.
    #[code("plugins-index-id-reserved")]
    #[text("`{value}` is reserved for the built-in plugin and is never listed")]
    IdReserved { value: String },
    /// A version number is too large.
    #[code("plugins-index-version-number-too-large")]
    #[text("major, minor and patch must be at most {max}")]
    VersionNumberTooLarge {
        #[count]
        max: u64,
    },
    /// The `slopvac_api` is out of range.
    #[code("plugins-index-api-out-of-range")]
    #[text("slopvac_api must be 1 to {max}")]
    ApiOutOfRange {
        #[count]
        max: u64,
    },
    /// A namespace and id pair appears twice.
    #[code("plugins-index-listed-twice")]
    #[text("plugin `{namespace}/{id}` is listed twice")]
    ListedTwice { namespace: String, id: String },
    /// A rejected index document or entry.
    #[code("plugins-index-error-line")]
    #[text("{pointer}: {message}")]
    IndexErrorLine { pointer: String, message: String },
    /// The default index artifact does not have the shape of an index artifact.
    #[code("plugins-index-signed-layout")]
    #[text("the default index artifact is malformed: {why}")]
    SignedLayout { why: String },
    /// The signature of the default index is refused.
    #[code("plugins-index-signed-refused")]
    #[text("the default index signature is refused: {why}")]
    SignedRefused { why: String },
    /// The default index is older than the floor that the cache holds.
    #[code("plugins-index-signed-rollback")]
    #[text("the default index is older than the one already accepted: {why}")]
    SignedRollback { why: String },
    /// A step of the plugin index cache failed.
    #[code("plugins-index-cache-io")]
    #[text("plugin index cache: could not {what}: {why}")]
    IndexCacheIo { what: String, why: String },
    /// The first line of a search hit.
    #[code("plugins-index-search-head")]
    #[text("{namespace}/{id} {version} ({kind}, needs slopvac API {api})")]
    SearchHead {
        namespace: String,
        id: String,
        version: String,
        kind: String,
        #[count]
        api: u64,
    },
    /// An indented line of a search hit.
    #[code("plugins-index-search-indented")]
    #[text("{text}")]
    SearchIndented { text: String },
    /// The source line of a search hit.
    #[code("plugins-index-search-source")]
    #[text("source: {origin}")]
    SearchSource { origin: String },
    /// The publisher key line of a search hit.
    #[code("plugins-index-search-key")]
    #[text("publisher key: {key_id} (fingerprint {fingerprint})")]
    SearchKey { key_id: String, fingerprint: String },
    /// The warning for a hit that claims a first-party namespace.
    #[code("plugins-index-search-reserved")]
    #[text("warning: claims first-party namespace `{namespace}`; not verified")]
    SearchReserved { namespace: String },
}

/// Fixed phrases of the same area. Each reads as a `&'static str`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Catalog)]
pub(crate) enum PyenvPhrase {
    /// Managed environments are not supported on this platform yet.
    #[code("plugins-pyenv-unsupported-platform")]
    #[text(
        "managed Python environments are not supported on Windows yet; slopvac refuses to build or run them"
    )]
    UnsupportedPlatform,
    /// Resolving the interpreter of an environment.
    #[code("plugins-pyenv-resolving-env-interpreter")]
    #[text("resolving the environment's interpreter")]
    ResolvingEnvInterpreter,
    /// Opening the environment lock file.
    #[code("plugins-pyenv-opening-env-lock")]
    #[text("opening the environment lock")]
    OpeningEnvLock,
    /// Locking the environment.
    #[code("plugins-pyenv-locking-env")]
    #[text("locking the environment")]
    LockingEnv,
    /// Creating a staging directory.
    #[code("plugins-pyenv-creating-staging")]
    #[text("creating a staging directory")]
    CreatingStaging,
    /// Moving the environment into place.
    #[code("plugins-pyenv-moving-env")]
    #[text("moving the environment into place")]
    MovingEnv,
    /// Reading the environment store.
    #[code("plugins-pyenv-reading-store")]
    #[text("reading the environment store")]
    ReadingStore,
    /// The step that looks for a managed interpreter.
    #[code("plugins-pyenv-step-find")]
    #[text("uv python find")]
    StepFind,
    /// The step that creates the environment.
    #[code("plugins-pyenv-step-venv")]
    #[text("uv venv")]
    StepVenv,
    /// Writing the requirements file.
    #[code("plugins-pyenv-writing-requirements")]
    #[text("writing the requirements file")]
    WritingRequirements,
    /// The step that installs the wheels.
    #[code("plugins-pyenv-step-pip-install")]
    #[text("uv pip install")]
    StepPipInstall,
    /// The step that compiles bytecode.
    #[code("plugins-pyenv-step-compile")]
    #[text("bytecode compilation")]
    StepCompile,
    /// Resolving the interpreter of a new environment.
    #[code("plugins-pyenv-resolving-new-interpreter")]
    #[text("resolving the new environment's interpreter")]
    ResolvingNewInterpreter,
    /// Creating an output file for a run.
    #[code("plugins-pyenv-creating-output-file")]
    #[text("creating an output file")]
    CreatingOutputFile,
    /// The step that probes the interpreter.
    #[code("plugins-pyenv-step-probe")]
    #[text("interpreter probe")]
    StepProbe,
    /// Reading the probe output.
    #[code("plugins-pyenv-reading-probe")]
    #[text("reading the interpreter probe")]
    ReadingProbe,
    /// Resolving the interpreter.
    #[code("plugins-pyenv-resolving-interpreter")]
    #[text("resolving the interpreter")]
    ResolvingInterpreter,
    /// Resolving the base interpreter.
    #[code("plugins-pyenv-resolving-base")]
    #[text("resolving the base interpreter")]
    ResolvingBase,
    /// Inspecting the interpreter.
    #[code("plugins-pyenv-inspecting-interpreter")]
    #[text("inspecting the interpreter")]
    InspectingInterpreter,
    /// Creating a record file.
    #[code("plugins-pyenv-creating-record-file")]
    #[text("creating a record file")]
    CreatingRecordFile,
    /// Writing the environment record.
    #[code("plugins-pyenv-writing-record")]
    #[text("writing the environment record")]
    WritingRecord,
    /// Replacing the environment record.
    #[code("plugins-pyenv-replacing-record")]
    #[text("replacing the environment record")]
    ReplacingRecord,
    /// A run did not start.
    #[code("plugins-pyenv-did-not-start")]
    #[text("did not start")]
    DidNotStart,
    /// A run timed out.
    #[code("plugins-pyenv-timed-out")]
    #[text("timed out")]
    TimedOut,
    /// A run printed output that cannot be read.
    #[code("plugins-pyenv-unreadable-output")]
    #[text("unreadable output")]
    UnreadableOutput,
    /// The interpreter path is not UTF-8.
    #[code("plugins-pyenv-interpreter-path-not-utf8")]
    #[text("the interpreter path is not UTF-8")]
    InterpreterPathNotUtf8,
    /// The interpreter is not the recorded one.
    #[code("plugins-pyenv-not-recorded-interpreter")]
    #[text("is not the interpreter the build recorded")]
    NotRecordedInterpreter,
    /// An entry is missing.
    #[code("plugins-pyenv-is-missing")]
    #[text("is missing")]
    IsMissing,
    /// An entry has no modification time.
    #[code("plugins-pyenv-no-modification-time")]
    #[text("has no modification time")]
    NoModificationTime,
    /// An entry changed size or modification time.
    #[code("plugins-pyenv-changed-size-or-time")]
    #[text("changed size or modification time")]
    ChangedSizeOrTime,
    /// An entry changed content.
    #[code("plugins-pyenv-changed-content")]
    #[text("changed content")]
    ChangedContent,
    /// An entry was replaced.
    #[code("plugins-pyenv-was-replaced")]
    #[text("was replaced")]
    WasReplaced,
    /// An entry was rewritten.
    #[code("plugins-pyenv-was-rewritten")]
    #[text("was rewritten")]
    WasRewritten,
    /// The record names another tree or interpreter.
    #[code("plugins-pyenv-names-another-tree")]
    #[text("it names another tree or interpreter")]
    NamesAnotherTree,
    /// The record is too large.
    #[code("plugins-pyenv-record-too-large")]
    #[text("larger than 64 MiB")]
    RecordTooLarge,
    /// The record schema is not supported.
    #[code("plugins-pyenv-record-schema")]
    #[text("unsupported schema_version")]
    RecordSchema,
    /// The record is not valid JSON of the expected shape. The parser's own text can quote a
    /// field value, so the reason never carries it.
    #[code("plugins-pyenv-record-unparsable")]
    #[text("not a valid environment record")]
    RecordUnparsable,
    /// A file name is not UTF-8.
    #[code("plugins-pyenv-file-name-not-utf8")]
    #[text("a file name is not UTF-8")]
    FileNameNotUtf8,
    /// A file changed while it was read.
    #[code("plugins-pyenv-changed-while-read")]
    #[text("changed while it was read")]
    ChangedWhileRead,
    /// An entry was added after the build.
    #[code("plugins-pyenv-added-after-build")]
    #[text("added after the build")]
    AddedAfterBuild,
    /// An entry changed in type, size, time, mode or target.
    #[code("plugins-pyenv-entry-changed")]
    #[text("its type, size, modification time, mode or target changed")]
    EntryChanged,
    /// The content of an entry changed.
    #[code("plugins-pyenv-content-changed")]
    #[text("its content changed")]
    ContentChanged,
    /// An entry was removed after the build.
    #[code("plugins-pyenv-removed-after-build")]
    #[text("removed after the build")]
    RemovedAfterBuild,
    /// Inspecting an entry.
    #[code("plugins-pyenv-inspecting-entry")]
    #[text("inspecting an entry")]
    InspectingEntry,
    /// The lock is too large.
    #[code("plugins-pyenv-lock-too-large")]
    #[text("larger than 4 MiB")]
    LockTooLarge,
    /// The lock is not UTF-8.
    #[code("plugins-pyenv-lock-not-utf8")]
    #[text("not UTF-8")]
    LockNotUtf8,
    /// The lock has no version.
    #[code("plugins-pyenv-lock-version-missing")]
    #[text("`lock-version` is missing")]
    LockVersionMissing,
    /// `packages` is not an array.
    #[code("plugins-pyenv-packages-not-array")]
    #[text("`packages` is not an array")]
    PackagesNotArray,
    /// The lock lists too many packages.
    #[code("plugins-pyenv-too-many-packages")]
    #[text("more than 2000 packages")]
    TooManyPackages,
    /// A package is not a table.
    #[code("plugins-pyenv-package-not-table")]
    #[text("a package is not a table")]
    PackageNotTable,
    /// A package has no name.
    #[code("plugins-pyenv-package-no-name")]
    #[text("a package has no name")]
    PackageNoName,
    /// A package has no exact version.
    #[code("plugins-pyenv-no-exact-version")]
    #[text("no exact version")]
    NoExactVersion,
    /// A marker is not a string.
    #[code("plugins-pyenv-marker-not-string")]
    #[text("marker is not a string")]
    MarkerNotString,
    /// A package lists no wheels.
    #[code("plugins-pyenv-no-wheels")]
    #[text("no wheels")]
    NoWheels,
    /// A wheel is not a table.
    #[code("plugins-pyenv-wheel-not-table")]
    #[text("a wheel is not a table")]
    WheelNotTable,
    /// A wheel has no path inside the artifact.
    #[code("plugins-pyenv-wheel-no-path")]
    #[text("a wheel has no `path` inside the artifact; a `url` would need a download")]
    WheelNoPath,
    /// A marker is empty or too long.
    #[code("plugins-pyenv-marker-empty-or-long")]
    #[text("empty or longer than 1000 bytes")]
    MarkerEmptyOrLong,
    /// A marker holds a control or non-ASCII character.
    #[code("plugins-pyenv-marker-control")]
    #[text("a control or non-ASCII character")]
    MarkerControl,
    /// A marker holds a comment or escape character.
    #[code("plugins-pyenv-marker-comment")]
    #[text("a comment or escape character")]
    MarkerComment,
    /// A marker holds a word that starts with a dash.
    #[code("plugins-pyenv-marker-option")]
    #[text("a word that starts with `-`")]
    MarkerOption,
    /// A marker holds a character outside the grammar.
    #[code("plugins-pyenv-marker-grammar")]
    #[text("a character outside the marker grammar")]
    MarkerGrammar,
    /// A marker has an unclosed quote.
    #[code("plugins-pyenv-marker-quote")]
    #[text("an unclosed quote")]
    MarkerQuote,
    /// A wheel entry leaves the install scheme.
    #[code("plugins-pyenv-entry-outside-scheme")]
    #[text("a path outside the install scheme")]
    EntryOutsideScheme,
    /// A wheel entry would replace the interpreter.
    #[code("plugins-pyenv-entry-replaces-interpreter")]
    #[text("which would replace the interpreter or its activation")]
    EntryReplacesInterpreter,
    /// A wheel entry would write into the interpreter directories.
    #[code("plugins-pyenv-entry-writes-interpreter-dirs")]
    #[text("which would write into the interpreter's own directories")]
    EntryWritesInterpreterDirs,
    /// A wheel entry is a startup hook.
    #[code("plugins-pyenv-entry-startup-hook")]
    #[text("a startup hook that would run before trust")]
    EntryStartupHook,
    /// A wheel entry uses an unknown install scheme.
    #[code("plugins-pyenv-entry-unknown-scheme")]
    #[text("an unknown install scheme")]
    EntryUnknownScheme,
    /// A wheel is not a ZIP archive.
    #[code("plugins-pyenv-not-zip")]
    #[text("not a ZIP archive")]
    NotZip,
    /// A wheel is a ZIP64 archive.
    #[code("plugins-pyenv-zip64")]
    #[text("a ZIP64 archive")]
    Zip64,
    /// The central directory lies outside the file.
    #[code("plugins-pyenv-zip-directory-outside")]
    #[text("a central directory outside the file")]
    ZipDirectoryOutside,
    /// The central directory is damaged.
    #[code("plugins-pyenv-zip-directory-damaged")]
    #[text("a damaged central directory")]
    ZipDirectoryDamaged,
    /// An archive entry is ZIP64.
    #[code("plugins-pyenv-zip64-entry")]
    #[text("a ZIP64 entry")]
    Zip64Entry,
    /// An archive entry name is not UTF-8.
    #[code("plugins-pyenv-zip-name-not-utf8")]
    #[text("an entry name that is not UTF-8")]
    ZipNameNotUtf8,
    /// The manifest breaks the plugin manifest contract.
    #[code("plugins-pyenv-manifest-invalid")]
    #[text(
        "it does not meet the plugin manifest contract; `slopvac plugins validate` on the plugin directory names the problem"
    )]
    ManifestInvalid,
    /// `python` is not a version request.
    #[code("plugins-pyenv-python-not-a-request")]
    #[text("`python` is not a Python version request")]
    PythonNotARequest,
    /// `command` is not a relative script path.
    #[code("plugins-pyenv-command-not-a-script")]
    #[text("`command` is not a relative script path inside the plugin")]
    CommandNotAScript,
    /// The request has a pre-release suffix.
    #[code("plugins-pyenv-pre-release")]
    #[text(
        "the `python` request has a pre-release suffix, which a Python version request cannot express"
    )]
    PreRelease,
    /// The request has a part that is not a version.
    #[code("plugins-pyenv-bad-version")]
    #[text("the `python` request has a part that is not a version of one to three numbers")]
    BadVersion,
    /// The request has a number that is too large.
    #[code("plugins-pyenv-number-too-large")]
    #[text("the `python` request has a number that is too large")]
    NumberTooLarge,
    /// The translated request is too long.
    #[code("plugins-pyenv-request-too-long")]
    #[text("the `python` request translates to more than 64 bytes")]
    RequestTooLong,
    /// A number is negative.
    #[code("plugins-index-negative-number")]
    #[text("negative number")]
    NegativeNumber,
    /// A number is not whole.
    #[code("plugins-index-not-whole-number")]
    #[text("not a whole number")]
    NotWholeNumber,
    /// What the reader expects: a whole number.
    #[code("plugins-index-expect-whole")]
    #[text("a non-negative whole number")]
    ExpectWhole,
    /// What the reader expects: the index document.
    #[code("plugins-index-expect-index-document")]
    #[text("an index document (a JSON object)")]
    ExpectIndexDocument,
    /// What the reader expects: an array of entries.
    #[code("plugins-index-expect-entries")]
    #[text("an array of entries")]
    ExpectEntries,
    /// What the reader expects: an entry.
    #[code("plugins-index-expect-entry")]
    #[text("an entry (a JSON object)")]
    ExpectEntry,
    /// What the reader expects: a publisher key.
    #[code("plugins-index-expect-publisher-key")]
    #[text("a publisher key (a JSON object)")]
    ExpectPublisherKey,
    /// `schema_version` is not 3.
    #[code("plugins-index-schema-version-must-be-3")]
    #[text("schema_version must be 3")]
    SchemaVersionMustBe3,
    /// `schema_version` is missing.
    #[code("plugins-index-schema-version-required")]
    #[text("schema_version is required")]
    SchemaVersionRequired,
    /// `plugins` is not an array.
    #[code("plugins-index-plugins-must-be-array")]
    #[text("plugins must be an array")]
    PluginsMustBeArray,
    /// `plugins` is missing.
    #[code("plugins-index-plugins-required")]
    #[text("plugins is required")]
    PluginsRequired,
    /// An entry is not an object.
    #[code("plugins-index-entry-must-be-object")]
    #[text("an entry must be an object")]
    EntryMustBeObject,
    /// An entry sorts before the one that precedes it.
    #[code("plugins-index-out-of-order")]
    #[text("an entry is out of order: entries sort by namespace and then id")]
    EntryOutOfOrder,
    /// `publisher_key` is not an object.
    #[code("plugins-index-publisher-key-must-be-object")]
    #[text("publisher_key must be an object")]
    PublisherKeyMustBeObject,
    /// A string.
    #[code("plugins-index-a-string")]
    #[text("a string")]
    AString,
    /// A positive whole number.
    #[code("plugins-index-a-positive-whole")]
    #[text("a positive whole number")]
    APositiveWhole,
    /// A version carries build metadata.
    #[code("plugins-index-build-metadata")]
    #[text("a version must not carry build metadata")]
    BuildMetadata,
    /// A source is not an accepted form.
    #[code("plugins-index-source-invalid")]
    #[text("not an oci://, https:// or pinned git+https:// source without user-info")]
    SourceInvalid,
    /// A key id is malformed.
    #[code("plugins-index-key-id-invalid")]
    #[text("a key id is 16 uppercase hex digits")]
    KeyIdInvalid,
    /// A fingerprint is malformed.
    #[code("plugins-index-fingerprint-invalid")]
    #[text("a fingerprint is 64 lowercase hex digits")]
    FingerprintInvalid,
    /// The note that index claims are unverified.
    #[code("plugins-index-search-unverified")]
    #[text(
        "unverified: the namespace, source and key come from the index; pin a key with `slopvac plugins pin <namespace> <fingerprint> --key <file>`"
    )]
    SearchUnverified,
    /// No usable plugins key is compiled in, so no default index verifies.
    #[code("plugins-index-signed-no-key")]
    #[text("this build has no usable plugins key, so it cannot verify the default index")]
    SignedNoKey,
    /// The default index is signed by a key other than the compiled plugins key.
    #[code("plugins-index-signed-not-plugins-key")]
    #[text("the index is not signed by the plugins key compiled into slopvac")]
    SignedNotPluginsKey,
    /// The default index artifact does not have the index artifact type.
    #[code("plugins-index-signed-artifact-type")]
    #[text("its artifact type is not the plugin index type")]
    SignedArtifactType,
    /// The default index artifact does not hold exactly one document layer.
    #[code("plugins-index-signed-layers")]
    #[text("it does not hold exactly one plugin index document layer")]
    SignedLayers,
    /// The document does not match the digest or size of its layer.
    #[code("plugins-index-signed-content")]
    #[text("the index document does not match its layer digest and size")]
    SignedContent,
    /// The signed version is not of the form `1.0.<number>`.
    #[code("plugins-index-signed-version-form")]
    #[text("its signed version is not of the form 1.0.<number>")]
    SignedVersionForm,
    /// An index name that cannot name a cache file.
    #[code("plugins-index-cache-name")]
    #[text("the index name cannot name a cache file")]
    IndexCacheName,
    /// The cache holds a default index with a higher floor than the one being written.
    #[code("plugins-index-cache-floor")]
    #[text("the cache already holds a newer default index")]
    IndexCacheFloor,
    /// The cache step: open the cache directory.
    #[code("plugins-index-cache-dir")]
    #[text("open its directory")]
    IndexCacheDir,
    /// The cache step: take the cache lock.
    #[code("plugins-index-cache-lock")]
    #[text("take its lock")]
    IndexCacheLock,
    /// The cache step: replace the cache file.
    #[code("plugins-index-cache-write")]
    #[text("replace its file")]
    IndexCacheWrite,
    /// The cache step: encode the cache file.
    #[code("plugins-index-cache-encode")]
    #[text("encode its file")]
    IndexCacheEncode,
    /// The fetch time or floor given to the index cache is malformed.
    #[code("plugins-index-cache-record")]
    #[text("the fetch time or floor of the index is malformed")]
    IndexCacheRecord,
    /// The revocation list names the compiled plugins key.
    #[code("plugins-index-signed-key-revoked")]
    #[text("the revocation list names the plugins key compiled into slopvac")]
    SignedKeyRevoked,
    /// The `.minisig` layer is over 4 KiB.
    #[code("plugins-index-signed-signature-too-large")]
    #[text("its signature layer is over 4 KiB")]
    SignedSignatureTooLarge,
    /// No revocation list verified against the compiled release root is cached.
    #[code("plugins-index-signed-revocations-unavailable")]
    #[text(
        "no revocation list signed by the slopvac release key is cached; run `slopvac plugins sync` online"
    )]
    SignedRevocationsUnavailable,
}

/// Names a path in the `what` of an I/O failure as policies section 1.7 shows it: relative to
/// the project `root` when it lies physically under it, else as `<external>/<file name>`.
///
/// A relative path or root resolves against the working directory, and the operating system
/// resolves links in both, so a link inside the project that points out of it shows as
/// external. A path that cannot be resolved also shows as external
/// ([`slopvac_fs::display_physical`] fails closed).
pub(crate) fn shown(path: &Path, root: &Path) -> String {
    let Ok(cwd) = std::env::current_dir() else {
        return slopvac_fs::display_external(path);
    };
    let (path, root) = (cwd.join(path), cwd.join(root));
    // Physical resolution only classifies; the name shown is the one the operation was given,
    // never the target of a final symlink.
    match (
        slopvac_fs::resolve_physical(&path),
        slopvac_fs::resolve_physical(&root),
    ) {
        (Some(p), Some(r)) if p.starts_with(&r) => slopvac_fs::display_under_root(&p, &r),
        _ => slopvac_fs::display_external(&path),
    }
}

/// `Reading` for `path`.
pub(crate) fn reading(path: &Path, root: &Path) -> String {
    PyenvText::Reading {
        path: shown(path, root),
    }
    .to_string()
}

/// `Inspecting` for `path`.
pub(crate) fn inspecting(path: &Path, root: &Path) -> String {
    PyenvText::Inspecting {
        path: shown(path, root),
    }
    .to_string()
}

/// `ReadingLink` for `path`.
pub(crate) fn reading_link(path: &Path, root: &Path) -> String {
    PyenvText::ReadingLink {
        path: shown(path, root),
    }
    .to_string()
}

/// `Protecting` for `path`.
pub(crate) fn protecting(path: &Path, root: &Path) -> String {
    PyenvText::Protecting {
        path: shown(path, root),
    }
    .to_string()
}

/// `Removing` for `path`.
pub(crate) fn removing(path: &Path, root: &Path) -> String {
    PyenvText::Removing {
        path: shown(path, root),
    }
    .to_string()
}

/// `Creating` for `path`.
pub(crate) fn creating(path: &Path, root: &Path) -> String {
    PyenvText::Creating {
        path: shown(path, root),
    }
    .to_string()
}

/// `Securing` for `path`.
pub(crate) fn securing(path: &Path, root: &Path) -> String {
    PyenvText::Securing {
        path: shown(path, root),
    }
    .to_string()
}

/// `IndexErrorLine` for a JSON Pointer and an already escaped message. An empty pointer is the
/// whole document and prints as `/`.
pub(crate) fn index_error(pointer: &str, message: &str) -> String {
    PyenvText::IndexErrorLine {
        pointer: if pointer.is_empty() { "/" } else { pointer }.to_owned(),
        message: message.to_owned(),
    }
    .to_string()
}

pub(crate) fn signed_index_layout(why: &str) -> String {
    PyenvText::SignedLayout {
        why: why.to_owned(),
    }
    .to_string()
}

pub(crate) fn signed_index_refused(why: &str) -> String {
    PyenvText::SignedRefused {
        why: why.to_owned(),
    }
    .to_string()
}

pub(crate) fn signed_index_rollback(why: &str) -> String {
    PyenvText::SignedRollback {
        why: why.to_owned(),
    }
    .to_string()
}

pub(crate) fn index_cache_io(what: &str, why: &str) -> String {
    PyenvText::IndexCacheIo {
        what: what.to_owned(),
        why: why.to_owned(),
    }
    .to_string()
}

/// The catalogs of this area, concatenated.
pub(super) fn entries() -> Vec<Entry> {
    [PyenvText::entries(), PyenvPhrase::entries()].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_final_symlink_out_of_the_project_shows_its_own_name() {
        let tmp = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(tmp.path()).unwrap();
        let project = base.join("project");
        std::fs::create_dir_all(project.join("inside")).unwrap();
        std::fs::create_dir(base.join("outside")).unwrap();
        std::fs::write(base.join("outside/target.txt"), b"x").unwrap();
        let link = project.join("inside/link.txt");
        std::os::unix::fs::symlink(base.join("outside/target.txt"), &link).unwrap();
        assert_eq!(shown(&link, &project), "<external>/link.txt");
    }

    #[test]
    fn helpers_print_the_wording_of_the_errors_they_replace() {
        assert_eq!(index_error("", "boom"), "/: boom");
        assert_eq!(index_error("/plugins/0", "boom"), "/plugins/0: boom");
    }

    #[test]
    fn path_helpers_print_the_path_after_the_verb() {
        let (p, root) = (Path::new("a/b"), Path::new("."));
        assert_eq!(reading(p, root), "reading a/b");
        assert_eq!(inspecting(p, root), "inspecting a/b");
        assert_eq!(reading_link(p, root), "reading link a/b");
        assert_eq!(protecting(p, root), "protecting a/b");
        assert_eq!(removing(p, root), "removing a/b");
        assert_eq!(creating(p, root), "creating a/b");
        assert_eq!(securing(p, root), "securing a/b");
    }

    #[rstest::rstest]
    #[case::inside_the_project("/proj/a/b", "reading a/b")]
    #[case::outside_the_project("/elsewhere/a/b", "reading <external>/b")]
    fn path_helpers_show_a_path_under_the_project_root(#[case] path: &str, #[case] shown: &str) {
        assert_eq!(reading(Path::new(path), Path::new("/proj")), shown);
    }

    #[cfg(unix)]
    #[test]
    fn a_path_through_a_link_that_leaves_the_project_shows_as_external() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("proj");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, project.join("link")).unwrap();
        std::os::unix::fs::symlink(project.join("loop"), project.join("loop")).unwrap();
        assert_eq!(
            reading(&project.join("link/secret.txt"), &project),
            "reading <external>/secret.txt"
        );
        assert_eq!(
            reading(&project.join("loop/x.txt"), &project),
            "reading <external>/x.txt"
        );
        assert_eq!(
            creating(&project.join("plain/x.txt"), &project),
            "creating plain/x.txt"
        );
    }
}
