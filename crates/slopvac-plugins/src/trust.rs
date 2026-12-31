//! The trust store: which plugin contents the user has approved.
//!
//! Trust is a content hash recorded by `slopvac plugins trust` (mise-style, no
//! prompts). Nothing else writes it: [`TrustGate::check`] only reads the store,
//! and the fetch, sync and update code has no handle to [`HeldPins::record_data`] or
//! [`TrustGate::record_trust_held`].
//! A check that allows a spawn writes the private copy of the tree that the
//! plugin runs from, in the run directory ([`TrustGate::with_run_dir`]). CI can
//! name hashes in `SLOPVAC_TRUST`. The store lives in the user's state
//! directory. A file with the same name in a project is never read.
//!
//! The trust hash covers everything that can execute or change what executes
//! (threat model section 5.4): the verified tree hash and the tree's canonical
//! location, the declaration, the program and its arguments, the environment
//! names and values and the `PATH` passed to the plugin, the manifest digest
//! and the publisher key, plus the interpreter identity and environment listing
//! of a managed Python environment ([`crate::pyenv`]). Any change revokes trust.
//!
//! Environment values enter the hash only as HMAC-SHA256 commitments under a
//! per-user key kept in the store (see [`TrustKey`]), so a credential in a
//! plugin's declared environment cannot be guessed offline from the hash that
//! diagnostics and `SLOPVAC_TRUST` show. A changed value still changes the hash.
//!
//! Lookup is by trust hash only (section 5.4). A record also keeps the name,
//! version, source, key and declaration, but they only feed listings and update
//! diffs; "per project" is met because the declaration, arguments and
//! environment are inside the hash.
//!
//! The program must be an absolute path inside the verified tree, reached
//! without symlinks, and the hash tags it `tree:<relative path>`. A program
//! outside the tree (a managed interpreter) is refused unless the gate was given
//! an explicit allowlist entry ([`TrustGate::with_external_programs`]); the hash
//! then carries `external:<absolute path>`. Variables that load code into the
//! child (see [`is_forbidden_env_name`]) are refused outright.
//!
//! A Python plugin with a managed environment ([`TrustGate::with_managed_python`])
//! must run that environment's interpreter with [`crate::pyenv::PYTHON_FLAGS`]
//! first. The hash then carries `managed-python`, the interpreter identity and
//! the environment digest, and every spawn runs the quick environment check
//! (threat model Y5).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::error::scrub_io as scrubbed;
use crate::error::{PluginError, TrustTarget};
use crate::extract::{ExecSource, ExtractError, Snapshot, TreeHash, tree_snapshot, verify_tree_as};
use crate::host::{Launch, PluginSpec, SpawnGate};
use crate::lock::PluginId;
use crate::messages::trust::{self as messages, TrustPhrase, codes};
use crate::oci::Digest;
use crate::protocol::{FeatureSet, HookDecl, PluginDeclaration};
use crate::pyenv::{EnvStore, ManagedEnv, PYTHON_FLAGS, PyEnvError, PythonRuntime, RuntimeResult};
use crate::redacted::{EnvValue, ExternalPath};
use crate::revoke::{RevocationError, RevocationList, RevocationNotice, Revocations};
use crate::run_copy::{Cause, CopyFailure, RUN_DIR, RunCopy, resolve_run_dir};
use crate::sign::{
    PinScope, PublicKey, RotationCause, RotationProof, SignError, canonical_json_of,
    is_reserved_namespace, verify_rotation,
};

mod key;

pub use key::TrustKey;

const FILE_NAME: &str = "trust.json";
const LOCK_NAME: &str = "trust.lock";
const MAX_STORE_BYTES: u64 = 8 << 20;
/// The version this build writes. Version 2 added the registry host of each key pin.
const SCHEMA_VERSION: u32 = 2;

/// Errors from the trust store and its inputs.
#[derive(Debug, Error)]
pub enum TrustError {
    /// The store file is unreadable or invalid. The run exits 2; it is never treated as empty.
    /// The text names the file as `<external>/<file name>`, because the store is in the state
    /// directory, outside every project (policies section 1.7).
    #[error("{}", messages::store_damaged(&slopvac_fs::display_external(.path), .why))]
    Corrupt {
        /// The file. `Debug` shows it as `<external>/<file name>`.
        path: ExternalPath,
        /// What is wrong, as a fixed phrase that quotes nothing from the file.
        why: String,
        /// The text does not parse as JSON. A command then withholds even the fixed reason,
        /// because the parser's text can quote the file.
        not_json: bool,
    },
    /// A file system operation failed.
    #[error("{}", messages::trust_io(.what, &.source.to_string()))]
    Io {
        /// The operation.
        what: String,
        /// The cause.
        #[source]
        source: io::Error,
    },
    /// An entry of `SLOPVAC_TRUST` is not a content hash. The value is the entry's one-based
    /// position, never the entry, which may be a secret (policies.md, section 1.7).
    #[error("{}", messages::not_a_hash(*.0))]
    NotAHash(usize),
    /// The pair of registry host and namespace already has a different pinned key.
    #[error("{}", messages::namespace_bound(.registry, .namespace, .existing))]
    NamespaceBound {
        /// The registry host.
        registry: String,
        /// The namespace.
        namespace: String,
        /// Fingerprint of the key that holds it.
        existing: String,
    },
    /// The namespace is reserved or first-party, so no key can be pinned for it.
    #[error("{}", messages::namespace_reserved(.namespace))]
    ReservedNamespace {
        /// The namespace.
        namespace: String,
    },
    /// The plugin tree failed verification.
    #[error(transparent)]
    Tree(#[from] ExtractError),
    /// The program cannot be tied to the verified tree or the allowlist.
    #[error("{}", messages::program_refused(&.0.render(Path::new("."))))]
    Program(ProgramRefusal),
    /// The environment or `PATH` handed to the plugin is not allowed.
    #[error("{}", messages::environment_refused(.0))]
    Environment(String),
    /// The managed Python environment failed its full check.
    #[error(transparent)]
    PythonEnv(#[from] PyEnvError),
    /// A rotation statement failed verification. A `notBefore` that is not later than the
    /// pin's is a rollback; any other failure makes the rotation invalid.
    #[error("{}", messages::rotation_refused(.0))]
    Rotation(SignError),
    /// The rotation statement cannot be a rotation. The cause is a kind only, because the
    /// parser's text can quote the statement.
    #[error("{}", messages::rotation_statement_refused(*.cause))]
    RotationStatement {
        /// Why, as a kind with a fixed text.
        #[source]
        cause: RotationCause,
    },
    /// A rotation file cannot be read or is over its cap.
    #[error("{}", messages::rotation_file(.file, *.cause))]
    RotationFile {
        /// The file, shown under the project root or as `<external>/<file name>`.
        file: String,
        /// Why, as a kind with no path and no bytes from the file.
        #[source]
        cause: FileCause,
    },
    /// A rotation names a pair of registry host and namespace that has no pinned key.
    #[error("{}", messages::not_pinned(.registry, .namespace))]
    NotPinned {
        /// The registry host.
        registry: String,
        /// The namespace.
        namespace: String,
    },
    /// The key file that `plugins pin --key` names cannot be used.
    #[error("{}", messages::key_invalid(.file, .why))]
    KeyInvalid {
        /// The file, shown under the project root or as `<external>/<file name>`.
        file: String,
        /// Why, as a fixed phrase that quotes nothing from the file.
        why: String,
        /// The same cause as a kind with no path and no bytes from the file.
        #[source]
        cause: FileCause,
    },
    /// The key does not have the fingerprint that the command names.
    #[error("{}", messages::fingerprint_mismatch(.expected, .actual))]
    FingerprintMismatch {
        /// The fingerprint the command names.
        expected: String,
        /// The fingerprint of the key.
        actual: String,
    },
    /// No revocation list was ever fetched, so a rotation cannot rule out a revoked key.
    #[error("{}", messages::rotation_revocations_missing())]
    RevocationsMissing,
    /// The revocation cache could not be read or verified. Spawns are refused.
    #[error(transparent)]
    Revocation(RevocationError),
    /// The revocation list names a key id of the rotation.
    #[error("{}", messages::rotation_key_revoked(.0))]
    Revoked(String),
    /// A write would push the store past the size the reader accepts.
    #[error("{}", messages::store_too_large(*.bytes))]
    TooLarge {
        /// Size the write would have.
        bytes: usize,
    },
    /// Trust records exist but the key they were made under is gone.
    #[error("{}", messages::key_missing(.file))]
    KeyMissing {
        /// The key file as policies section 1.7 shows a path outside the project.
        file: String,
    },
    /// The verified tree has no canonical UTF-8 path, so its location cannot enter the trust
    /// hash. Only the kind of the failure is kept: an `io` error here can carry the path.
    #[error("{}", messages::tree_unresolved(*.0))]
    TreeUnresolved(io::ErrorKind),
    /// A trust record was made under another key than the one in the store.
    #[error("{}", messages::key_mismatch())]
    KeyMismatch,
    /// The key file is not private to the user or does not hold a key.
    #[error("{}", messages::key_unusable(.file, .why))]
    KeyUnusable {
        /// The key file, redacted like [`Self::KeyMissing`]'s.
        file: String,
        /// What is wrong with it.
        why: String,
    },
}

impl TrustError {
    /// Whether this is a damaged store whose damage is a pin holding a key that is not a
    /// minisign public key, or a key that its fingerprint does not name.
    #[must_use]
    pub fn is_invalid_pin_key(&self) -> bool {
        matches!(self, Self::Corrupt { why, .. }
            if why == TrustPhrase::StorePinKey.as_static()
                || why == TrustPhrase::StorePinFingerprint.as_static())
    }

    /// The stable error code (policies.md section 3.5) where one exists.
    #[must_use]
    pub fn code(&self) -> Option<&'static str> {
        match self {
            Self::ReservedNamespace { .. } => Some(codes::NAMESPACE_RESERVED),
            Self::KeyInvalid { .. } => Some(codes::KEY_INVALID),
            Self::FingerprintMismatch { .. } => Some(codes::KEY_FINGERPRINT_MISMATCH),
            Self::NamespaceBound { .. } => Some(codes::NAMESPACE_BOUND),
            Self::NotPinned { .. } => Some(codes::NAMESPACE_NOT_PINNED),
            Self::Rotation(SignError::Rollback(_)) => Some(codes::ROTATION_ROLLBACK),
            Self::Rotation(_) | Self::RotationStatement { .. } | Self::RotationFile { .. } => {
                Some(codes::ROTATION_INVALID)
            }
            Self::Revoked(_) => Some(codes::ROTATION_KEY_REVOKED),
            Self::RevocationsMissing => Some(codes::ROTATION_REVOCATIONS_MISSING),
            Self::NotAHash(_) => Some(codes::TRUST_ENV_INVALID),
            _ => None,
        }
    }
}

/// Why a program cannot be tied to the verified tree or the allowlist.
///
/// Each variant keeps the path as a typed [`ExternalPath`], so `Debug` names no absolute path
/// and the message is rendered where the project root is known: under the root, or as
/// `<external>/<file name>` (policies section 1.7).
#[derive(Debug)]
#[non_exhaustive]
pub enum ProgramRefusal {
    /// The program is a bare or relative path.
    NotAbsolute(ExternalPath),
    /// The program path holds `.` or `..`.
    Dots(ExternalPath),
    /// The program is outside the verified tree and not on the allowlist.
    Outside(ExternalPath),
    /// A part of the program path is not a plain name.
    NotPlain(ExternalPath),
    /// A part of the program path could not be inspected. The error is scrubbed of any path.
    Unreadable {
        /// The part that could not be inspected.
        path: ExternalPath,
        /// The operating system's error with its code kept and any path dropped.
        cause: io::Error,
    },
    /// A part of the program path is a symlink.
    Symlink(ExternalPath),
    /// The program path is not a file in the tree.
    NotFile(ExternalPath),
    /// The program is not the managed interpreter.
    NotManaged {
        /// The program the spec names.
        program: ExternalPath,
        /// The managed interpreter.
        managed: ExternalPath,
    },
    /// The managed interpreter is not started with the fixed flags.
    PythonFlags,
}

impl ProgramRefusal {
    /// The refusal as a sentence, with each path shown under `root` or as
    /// `<external>/<file name>`.
    #[must_use]
    pub fn render(&self, root: &Path) -> String {
        let under = |p: &ExternalPath| PathBuf::from(slopvac_fs::display_under_root(p, root));
        match self {
            Self::NotAbsolute(p) => messages::program_not_absolute(&under(p)),
            Self::Dots(p) => messages::program_dots(&under(p)),
            Self::Outside(p) => messages::program_outside(&under(p)),
            Self::NotPlain(p) => messages::program_not_plain(&under(p)),
            Self::Unreadable { path, cause } => {
                messages::program_unreadable(&under(path), &cause.to_string())
            }
            Self::Symlink(p) => messages::program_symlink(&under(p)),
            Self::NotFile(p) => messages::program_not_file(&under(p)),
            Self::NotManaged { program, managed } => {
                messages::program_not_managed(&under(program), &under(managed))
            }
            Self::PythonFlags => TrustPhrase::PythonFlags.as_static().to_owned(),
        }
    }
}

/// Why a file that `plugins pin` or `plugins rotate` names cannot be used, kept as a kind only.
///
/// It holds no path and no bytes from the file, because the refusal can reach a log or an error
/// chain (policies section 1.7). The path the user named is in the refusal's own text, shown
/// under the project root or as `<external>/<file name>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum FileCause {
    /// The confined read refused the file or failed: not found, not a regular file, over the
    /// cap, not UTF-8, a link, or another failure.
    #[error("{0}")]
    Read(slopvac_fs::InputKind),
    /// The read failed with this I/O error kind.
    #[error("{0}")]
    Io(io::ErrorKind),
    /// The file holds no minisign public key.
    #[error("{}", TrustPhrase::KeyFileNoKey.as_static())]
    NoKey,
}

impl FileCause {
    /// Whether the file is not a regular file: a FIFO, socket, device, directory or a link.
    pub(crate) fn is_not_regular(self) -> bool {
        matches!(
            self,
            Self::Read(slopvac_fs::InputKind::NotRegular | slopvac_fs::InputKind::Symlink)
        )
    }

    fn of(e: &slopvac_fs::Error) -> Self {
        match e {
            slopvac_fs::Error::Input {
                kind: slopvac_fs::InputKind::Io,
                ..
            }
            | slopvac_fs::Error::Io { .. }
            | slopvac_fs::Error::Read { .. } => std::error::Error::source(e)
                .and_then(|s| s.downcast_ref::<io::Error>())
                .map_or(Self::Read(slopvac_fs::InputKind::Io), |s| {
                    Self::Io(s.kind())
                }),
            slopvac_fs::Error::CapExceeded { .. } => Self::Read(slopvac_fs::InputKind::TooLarge),
            slopvac_fs::Error::NotUtf8 { .. } => Self::Read(slopvac_fs::InputKind::NotUtf8),
            _ => Self::Read(e.input_kind().unwrap_or(slopvac_fs::InputKind::Io)),
        }
    }
}

/// Read a file that `plugins pin` or `plugins rotate` names, under `cap`, through the shared
/// confined reader (policies section 1.9): the open does not block, so a FIFO with no writer is
/// refused at once, and only a regular file is read.
fn read_named(path: &Path, cap: u64) -> Result<String, FileCause> {
    slopvac_fs::read_capped_regular_to_string(path, cap, slopvac_fs::ReadOptions::new())
        .map_err(|e| FileCause::of(&e))
}

fn io_err(what: impl Into<String>) -> impl FnOnce(io::Error) -> TrustError {
    let what = what.into();
    move |source| TrustError::Io {
        what,
        source: scrubbed(&source),
    }
}

/// Everything that goes into the trust hash.
#[derive(Debug, Clone)]
pub struct TrustInputs<'a> {
    /// Plugin name.
    pub name: &'a str,
    /// Hash of the verified, extracted tree.
    pub tree: &'a TreeHash,
    /// The canonical path of that tree, which is the plugin's working directory. The same
    /// tree at another location is another trust hash.
    pub location: &'a str,
    /// The declaration from the trusted manifest.
    pub declaration: &'a PluginDeclaration,
    /// The tagged program identity: `tree:<relative path>` or `external:<absolute path>`.
    pub program: &'a str,
    /// Arguments from the manifest.
    pub args: &'a [String],
    /// Names and values of the variables passed to the plugin, in any order.
    pub env: &'a [(String, EnvValue)],
    /// The `PATH` passed to the plugin.
    pub path_env: &'a str,
    /// Digest of the OCI manifest the tree came from.
    pub manifest_digest: Option<&'a str>,
    /// Fingerprint of the publisher key.
    pub key_fingerprint: Option<&'a str>,
    /// Identity of the managed interpreter, for Python plugins.
    pub interpreter: Option<&'a str>,
    /// Hash of the locked dependency set and environment file listing.
    pub environment: Option<&'a str>,
}

/// The canonical input of a code plugin's trust hash. The keys sort in the canonical form.
#[derive(Serialize)]
struct TrustDoc<'a> {
    v: u8,
    name: &'a str,
    tree: &'a str,
    location: &'a str,
    declaration: &'a PluginDeclaration,
    program: &'a str,
    args: &'a [String],
    env: Vec<[String; 2]>,
    path: &'a str,
    manifest: Option<&'a str>,
    key: Option<&'a str>,
    interpreter: Option<&'a str>,
    environment: Option<&'a str>,
}

/// The canonical input of a data plugin's trust hash.
#[derive(Serialize)]
struct DataTrustDoc<'a> {
    v: u8,
    kind: &'a str,
    name: &'a str,
    tree: &'a str,
}

/// The canonical input of the trust hash of a data plugin read in place.
#[derive(Serialize)]
struct DataInPlaceTrustDoc<'a> {
    v: u8,
    kind: &'a str,
    name: &'a str,
    location: &'a str,
}

/// The trust hash of a plugin.
///
/// The hash is the SHA-256 of the canonical JSON (keys sorted by byte, no white space) of one
/// object, version 3. Its keys, in the order the canonical form writes them:
///
/// - `args`: the arguments, in order;
/// - `declaration`: the declaration as it serialises;
/// - `env`: `[name, commitment]` pairs sorted by name. Each commitment is the lowercase hex
///   HMAC-SHA256, under the trust key, of `slopvac trust env v1`, NUL, the name, NUL and the
///   value;
/// - `environment`: the managed environment digest, or `null`;
/// - `interpreter`: the managed interpreter identity, or `null`;
/// - `key`: the publisher key fingerprint, or `null`;
/// - `location`: the canonical path of the tree;
/// - `manifest`: the OCI manifest digest, or `null`;
/// - `name`: the plugin name;
/// - `path`: the `PATH` passed to the plugin;
/// - `program`: the tagged program identity;
/// - `tree`: the tree hash;
/// - `v`: the version, `3`.
///
/// A hash made under another version matches none of these, so an earlier approval fails closed.
///
/// Each environment value enters as an HMAC under `key` (see [`TrustKey`]), so
/// the hash commits to the value without letting anyone test a guess for it.
///
/// # Panics
/// Never: the hash input always serialises.
#[must_use]
pub fn trust_hash(i: &TrustInputs<'_>, key: &TrustKey) -> Digest {
    let mut env: Vec<[String; 2]> = i
        .env
        .iter()
        .map(|(k, v)| [k.clone(), key.commit_env(k, v.expose())])
        .collect();
    env.sort_unstable();
    let doc = TrustDoc {
        v: 3,
        name: i.name,
        tree: i.tree.as_str(),
        location: i.location,
        declaration: i.declaration,
        program: i.program,
        args: i.args,
        env,
        path: i.path_env,
        manifest: i.manifest_digest,
        key: i.key_fingerprint,
        interpreter: i.interpreter,
        environment: i.environment,
    };
    Digest::of(&canonical_json_of(&doc))
}

/// The trust hash of a data plugin: the SHA-256 of the canonical JSON of
/// `{"kind": "data", "name": <name>, "tree": <tree>, "v": 3}`, where `tree` is the content
/// hash that the lock pins. A data plugin runs no code, so its launch is not part of the hash,
/// and the `kind` key keeps the hash apart from every code plugin's (plugins.md, section 5).
///
/// For a project directory read in place, `SLOPVAC_TRUST` names this hash with `tree` set to
/// the stand-in of [`crate::lock::Digest::of_path_source`]: it names the path text, never
/// the lock's digest or the content (policies.md, section 1.6).
#[must_use]
pub fn data_trust_hash(name: &str, tree: &str) -> Digest {
    let doc = DataTrustDoc {
        v: 3,
        kind: "data",
        name,
        tree,
    };
    Digest::of(&canonical_json_of(&doc))
}

/// The trust hash that the trust store records for a data plugin read in place from a project
/// directory: the SHA-256 of the canonical JSON of
/// `{"kind": "data", "location": <location>, "name": <name>, "v": 3}`, where `location` is the
/// canonical absolute path of the directory. The lock pins no content for such a plugin and its
/// digest never enters the hash, so a digest that a lock copies from another plugin trusts
/// nothing, and the same id and relative path in another project is another hash
/// (plugins.md, section 8).
#[must_use]
pub fn data_trust_hash_in_place(name: &str, location: &str) -> Digest {
    let doc = DataInPlaceTrustDoc {
        v: 3,
        kind: "data",
        name,
        location,
    };
    Digest::of(&canonical_json_of(&doc))
}

/// The portable hash that `SLOPVAC_TRUST` names for the data plugin `name` read in place from
/// the project directory at the path source text `rel`: [`data_trust_hash`] of the stand-in
/// [`crate::lock::Digest::of_path_source`]. It covers the id and the path text only, so one value
/// trusts the plugin in every checkout (policies.md, section 1.6).
#[must_use]
pub fn data_env_hash_in_place(name: &str, rel: &str) -> Digest {
    data_trust_hash(name, crate::lock::Digest::of_path_source(rel).as_str())
}

/// What the trust hash of a data plugin covers.
#[derive(Debug, Clone, Copy)]
pub enum DataKey<'a> {
    /// A plugin the lock content-locks: the digest the lock pins, which the load verified the
    /// tree against.
    Locked(&'a str),
    /// A project directory read in place, as the walk from the project root found it: the path
    /// source text `rel`, the directory `dir` and its handle `opened`.
    InPlace {
        /// The path source text of the lock entry.
        rel: &'a str,
        /// The directory, under the project root.
        dir: &'a Path,
        /// The handle that the walk opened and the load reads through.
        opened: &'a cap_std::fs::Dir,
    },
}

impl<'a> DataKey<'a> {
    /// The key of `plugin` installed as `tree`: in place when the load reads a project directory,
    /// whose handle `tree` holds, and the lock's digest for any other source.
    #[must_use]
    pub fn of(plugin: &'a crate::lock::LockedPlugin, tree: &'a crate::sync::VerifiedTree) -> Self {
        match (plugin.source.kind(), &tree.opened) {
            (crate::lock::SourceKind::Path(rel), Some(opened)) => Self::InPlace {
                rel,
                dir: &tree.dir,
                opened: opened.dir(),
            },
            _ => Self::Locked(plugin.digest.as_str()),
        }
    }
}

impl DataKey<'_> {
    /// The hash that `SLOPVAC_TRUST` names for the plugin `name`.
    #[must_use]
    pub fn env_hash(&self, name: &str) -> Digest {
        match self {
            Self::Locked(tree) => data_trust_hash(name, tree),
            Self::InPlace { rel, .. } => data_env_hash_in_place(name, rel),
        }
    }

    /// The hash that `SLOPVAC_TRUST` names for the plugin `name` when it differs from the one
    /// the trust store records: for a directory read in place, and `None` for any other key.
    #[must_use]
    pub fn portable_env_hash(&self, name: &str) -> Option<Digest> {
        match self {
            Self::Locked(_) => None,
            Self::InPlace { rel, .. } => Some(data_env_hash_in_place(name, rel)),
        }
    }

    /// The hash that the trust store records for the plugin `name`.
    ///
    /// # Errors
    /// [`TrustError::TreeUnresolved`] when the directory has no canonical UTF-8 path, or when
    /// that path no longer names the directory of `opened`.
    pub fn store_hash(&self, name: &str) -> Result<Digest, TrustError> {
        match self {
            Self::Locked(tree) => Ok(data_trust_hash(name, tree)),
            Self::InPlace { dir, opened, .. } => Ok(data_trust_hash_in_place(
                name,
                &in_place_location(dir, opened)?,
            )),
        }
    }
}

/// The canonical absolute path of the in-place directory `dir`, checked to name the directory of
/// `opened`: the canonical path resolves every link, so a segment swapped for a link after the
/// walk from the project root would name another directory, and then no location is given.
fn in_place_location(dir: &Path, opened: &cap_std::fs::Dir) -> Result<String, TrustError> {
    use cap_std::fs::MetadataExt as _;
    let location = canonical_location(dir)?;
    let unresolved = |e: io::Error| TrustError::TreeUnresolved(e.kind());
    let at = cap_std::fs::Dir::open_ambient_dir(&location, cap_std::ambient_authority())
        .and_then(|d| d.dir_metadata())
        .map_err(unresolved)?;
    let read = opened.dir_metadata().map_err(unresolved)?;
    if (at.dev(), at.ino()) != (read.dev(), read.ino()) {
        return Err(TrustError::TreeUnresolved(io::ErrorKind::NotFound));
    }
    Ok(location)
}

/// Where the data plugin `name` with the key `key` stands: named in `env` (`SLOPVAC_TRUST`)
/// by [`DataKey::env_hash`], recorded in `store` under [`DataKey::store_hash`], or not trusted.
/// A revocation is the caller's check, against the lock entry, as for a code plugin's load.
/// The digest returned is the store hash.
///
/// # Errors
/// [`TrustError::Corrupt`] for a damaged store, and the errors of [`DataKey::store_hash`].
pub fn data_state(
    store: &TrustStore,
    env: &[Digest],
    name: &str,
    key: &DataKey<'_>,
) -> Result<(Digest, TrustState), TrustError> {
    let env_hash = key.env_hash(name);
    if env.contains(&env_hash) {
        return Ok((env_hash, TrustState::TrustedByEnv));
    }
    let hash = key.store_hash(name)?;
    if store.is_trusted(&hash)? {
        return Ok((hash, TrustState::Trusted));
    }
    let previously_trusted = store.records()?.iter().any(|r| r.name == name);
    Ok((
        hash,
        TrustState::Untrusted {
            changes: Vec::new(),
            previously_trusted,
        },
    ))
}

impl HeldPins {
    /// Record trust in the data plugin `name`, version `version`, from `source`, under the store
    /// hash of `key` ([`DataKey::store_hash`]), under the lock that this guard holds. So the
    /// pins that the caller checked the plugin's signature against are the store's pins when
    /// the record is written. Only `slopvac plugins trust` calls this. A data plugin declares no
    /// hook, no network use and no feature.
    ///
    /// # Errors
    /// Read or write failures, and the errors of [`DataKey::store_hash`].
    pub fn record_data(
        &self,
        name: &str,
        version: &str,
        source: &str,
        key: &DataKey<'_>,
        now: &str,
    ) -> Result<TrustRecord, TrustError> {
        let hash = key.store_hash(name)?;
        self.store.record_with_key_held(&self.lock, |key| {
            Ok(TrustRecord {
                hash: hash.to_string(),
                name: name.to_owned(),
                version: Some(version.to_owned()),
                source: source.to_owned(),
                key_fingerprint: None,
                manifest_digest: None,
                key_id: None,
                trust_key_id: Some(key.id().to_owned()),
                declaration: DeclSummary::of(&PluginDeclaration {
                    network: false,
                    hooks: Vec::new(),
                    features: FeatureSet {
                        required: Vec::new(),
                        optional: Vec::new(),
                    },
                }),
                recorded_at: now.to_owned(),
            })
        })
    }
}

/// The declaration, flattened for storage and for update diffs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeclSummary {
    /// May open connections.
    pub network: bool,
    /// `kind/id`, sorted.
    pub hooks: Vec<String>,
    /// The formats of each hook that lists any, by its `kind/id`, each list sorted. A hook listed
    /// more than once has the union of the formats of its entries. Only a `binary-extractor`
    /// hook lists formats (plugin protocol, section 5.5.1). `None` in a
    /// record that a slopvac without this field wrote, which kept no formats, so the formats of
    /// such a record are unknown, not empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook_formats: Option<BTreeMap<String, Vec<String>>>,
    /// Required features, sorted.
    pub required_features: Vec<String>,
    /// Optional features, sorted.
    pub optional_features: Vec<String>,
}

/// The hook of `h` as a summary names it: `kind/id`.
fn hook_name(h: &HookDecl) -> String {
    format!("{}/{}", h.kind, h.id)
}

impl DeclSummary {
    /// Summarise a declaration.
    #[must_use]
    pub fn of(d: &PluginDeclaration) -> Self {
        let sorted = |v: &[String]| {
            v.iter()
                .cloned()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        };
        Self {
            network: d.network,
            hooks: d
                .hooks
                .iter()
                .map(hook_name)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
            hook_formats: Some(Self::formats_by_hook(&d.hooks)),
            required_features: sorted(&d.features.required),
            optional_features: sorted(&d.features.optional),
        }
    }

    /// The formats of each hook in `hooks` that lists any, by its `kind/id`, each list sorted.
    /// A hook that `hooks` lists more than once gets the union of the formats of its entries,
    /// because the host accepts a hook offered within any entry of the same `kind/id`.
    fn formats_by_hook(hooks: &[HookDecl]) -> BTreeMap<String, Vec<String>> {
        let mut union = BTreeMap::<String, BTreeSet<String>>::new();
        for h in hooks.iter().filter(|h| !h.formats.is_empty()) {
            union
                .entry(hook_name(h))
                .or_default()
                .extend(h.formats.iter().cloned());
        }
        union
            .into_iter()
            .map(|(hook, formats)| (hook, formats.into_iter().collect()))
            .collect()
    }

    /// Human-readable differences from `self` (old) to `new`. Names from the
    /// manifest are escaped, so a line is safe to print as it is.
    ///
    /// The lines come in this order: `network`, the hooks added and removed, the formats each
    /// hook gains and loses, then the required and the optional features added and removed. A
    /// hook that is added or removed gains or loses all of its formats. When `self` records no
    /// formats ([`DeclSummary::hook_formats`] is `None`) and `new` lists any, one line says so
    /// in place of the format lines.
    #[must_use]
    pub fn diff(&self, new: &Self) -> Vec<String> {
        let mut out = Vec::new();
        if self.network != new.network {
            out.push(messages::diff_network(self.network, new.network));
        }
        let set_diff = |out: &mut Vec<String>, label: &str, old: &[String], new: &[String]| {
            for added in new.iter().filter(|x| !old.contains(x)) {
                out.push(messages::diff_added(label, added));
            }
            for removed in old.iter().filter(|x| !new.contains(x)) {
                out.push(messages::diff_removed(label, removed));
            }
        };
        set_diff(
            &mut out,
            TrustPhrase::LabelHook.as_static(),
            &self.hooks,
            &new.hooks,
        );
        let none = BTreeMap::new();
        let after = new.hook_formats.as_ref().unwrap_or(&none);
        match &self.hook_formats {
            Some(before) => Self::format_diff(&mut out, before, after),
            None if !after.is_empty() => out.push(messages::diff_formats_not_recorded()),
            None => {}
        }
        set_diff(
            &mut out,
            TrustPhrase::LabelRequiredFeature.as_static(),
            &self.required_features,
            &new.required_features,
        );
        set_diff(
            &mut out,
            TrustPhrase::LabelOptionalFeature.as_static(),
            &self.optional_features,
            &new.optional_features,
        );
        out
    }

    /// The formats each hook gains and loses from `old` to `new`, by hook in `kind/id` order.
    fn format_diff(
        out: &mut Vec<String>,
        old: &BTreeMap<String, Vec<String>>,
        new: &BTreeMap<String, Vec<String>>,
    ) {
        let none: &[String] = &[];
        for hook in old.keys().chain(new.keys()).collect::<BTreeSet<_>>() {
            let before = old.get(hook).map_or(none, Vec::as_slice);
            let after = new.get(hook).map_or(none, Vec::as_slice);
            for added in after.iter().filter(|f| !before.contains(f)) {
                out.push(messages::diff_format_added(hook, added));
            }
            for removed in before.iter().filter(|f| !after.contains(f)) {
                out.push(messages::diff_format_removed(hook, removed));
            }
        }
    }
}

/// One approval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustRecord {
    /// The trust hash.
    pub hash: String,
    /// Plugin name.
    pub name: String,
    /// Plugin version, when known.
    pub version: Option<String>,
    /// Where the content came from, for example `oci:ghcr.io/acme/p@sha256:...`.
    pub source: String,
    /// Fingerprint of the publisher key, when signed.
    pub key_fingerprint: Option<String>,
    /// Digest of the OCI manifest, so `plugins status` can flag a revoked one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest_digest: Option<String>,
    /// Key id of the publisher key, so `plugins status` can flag a revoked one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_id: Option<String>,
    /// Id of the trust key the hash was made under ([`TrustKey::id`]). A record
    /// without one, or with another id than the store's key, fails closed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust_key_id: Option<String>,
    /// What the plugin declared when it was trusted.
    pub declaration: DeclSummary,
    /// When, as `YYYY-MM-DDTHH:MM:SSZ`. The caller supplies the clock.
    pub recorded_at: String,
}

/// A pinned publisher key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyPin {
    /// Registry host the pin applies to, in ASCII lowercase. Required: a pin without a host
    /// does not parse, so the store is reported as damaged and never read as wider trust.
    pub registry: String,
    /// Namespace the key signs.
    pub namespace: String,
    /// SHA-256 fingerprint shown to the user.
    pub fingerprint: String,
    /// Base64 key.
    pub key: String,
    /// When it was pinned.
    pub pinned_at: String,
    /// The `notBefore` of the rotation that installed this key. A later
    /// rotation must be newer. A first pin has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_before: Option<String>,
}

impl KeyPin {
    /// The pair of registry host and namespace this pin binds.
    #[must_use]
    pub fn scope(&self) -> PinScope {
        PinScope::new(&self.registry, &self.namespace)
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoreFile {
    schema_version: u32,
    #[serde(default)]
    records: Vec<TrustRecord>,
    #[serde(default)]
    pins: Vec<KeyPin>,
}

/// Drop `x-` keys at every depth (policies 3.3: they are ignored; other unknown keys stay errors).
fn strip_extension_keys(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::Object(map) => {
            map.retain(|k, _| !k.starts_with("x-"));
            map.values_mut().for_each(strip_extension_keys);
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(strip_extension_keys),
        _ => {}
    }
}

fn parse_store_file(raw: &[u8], path: &Path) -> Result<StoreFile, TrustError> {
    let corrupt = |why: String| TrustError::Corrupt {
        path: path.into(),
        why,
        not_json: false,
    };
    if raw.len() as u64 > MAX_STORE_BYTES {
        return Err(corrupt(TrustPhrase::StoreOverCap.as_static().into()));
    }
    // The parser's text can quote the file, so a failure keeps a fixed phrase only.
    let invalid = |_| corrupt(TrustPhrase::StoreInvalid.as_static().into());
    let mut value: serde_json::Value =
        serde_json::from_slice(raw).map_err(|_| TrustError::Corrupt {
            path: path.into(),
            why: TrustPhrase::StoreInvalid.as_static().into(),
            not_json: true,
        })?;
    strip_extension_keys(&mut value);
    // Only version 2 is a trust store. Any other version, and a pin without a registry host,
    // is a damaged store: nothing is migrated and nothing is read as a pin on every host.
    if value.get("schema_version") != Some(&serde_json::Value::from(SCHEMA_VERSION)) {
        return Err(corrupt(TrustPhrase::StoreSchema.as_static().into()));
    }
    let no_host = value
        .get("pins")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|pins| {
            pins.iter()
                .any(|p| p.is_object() && p.get("registry").is_none())
        });
    if no_host {
        return Err(corrupt(TrustPhrase::StorePinNoHost.as_static().into()));
    }
    let file: StoreFile = serde_json::from_value(value).map_err(invalid)?;
    // Two pins for one pair, such as `ghcr.io` and `ghcr.io:443`, would let two keys sign for
    // it, and a rotation would replace only one of them.
    let mut scopes = std::collections::BTreeSet::new();
    if !file.pins.iter().all(|p| scopes.insert(p.scope())) {
        return Err(corrupt(TrustPhrase::StorePinDuplicate.as_static().into()));
    }
    // Every pin and every record is checked on each read, so no snapshot and no change goes
    // ahead on a store that is damaged outside the entry it touches.
    let mut keys = Vec::with_capacity(file.pins.len());
    for pin in &file.pins {
        let key = PublicKey::from_base64(&pin.key)
            .map_err(|_| corrupt(TrustPhrase::StorePinKey.as_static().into()))?;
        keys.push((pin, key));
    }
    // The fingerprint is what the user confirmed, and the key is what verifies: a pin whose
    // key is not the key of its fingerprint would authorize a key that nobody confirmed.
    if keys
        .iter()
        .any(|(pin, key)| key.fingerprint() != pin.fingerprint)
    {
        return Err(corrupt(TrustPhrase::StorePinFingerprint.as_static().into()));
    }
    if file.records.iter().any(|r| Digest::parse(&r.hash).is_err()) {
        return Err(corrupt(TrustPhrase::StoreRecordHash.as_static().into()));
    }
    Ok(file)
}

/// Whether `why`, the reason of a [`TrustError::Corrupt`], is one of the store reader's fixed
/// reasons, which hold no text from the file and can be shown.
pub(crate) fn is_fixed_store_reason(why: &str) -> bool {
    [
        TrustPhrase::StoreOverCap,
        TrustPhrase::StoreSchema,
        TrustPhrase::StorePinNoHost,
        TrustPhrase::StorePinDuplicate,
        TrustPhrase::StoreInvalid,
        TrustPhrase::StorePinKey,
        TrustPhrase::StorePinFingerprint,
        TrustPhrase::StoreRecordHash,
    ]
    .iter()
    .any(|p| p.as_static() == why)
}

/// Largest key file that `plugins pin --key` reads.
pub const MAX_KEY_FILE_BYTES: u64 = 4 * 1024;

/// Largest rotation statement or signature file that `plugins rotate` reads.
pub const MAX_ROTATION_FILE_BYTES: u64 = 4 * 1024;

/// One file that `plugins rotate` reads: where it is, and how messages name it (under the
/// project root, or as `<external>/<file name>`).
#[derive(Debug, Clone, Copy)]
pub struct NamedFile<'a> {
    /// The path to read.
    pub path: &'a Path,
    /// The path as messages show it.
    pub shown: &'a str,
}

/// The three files of a rotation: the statement and its two signatures.
#[derive(Debug, Clone, Copy)]
pub struct RotationFiles<'a> {
    /// The canonical rotation statement.
    pub statement: NamedFile<'a>,
    /// The `.minisig` text by the pinned key.
    pub old_signature: NamedFile<'a>,
    /// The `.minisig` text by the new key.
    pub new_signature: NamedFile<'a>,
}

/// A rotation that replaced a pin.
#[derive(Debug, Clone)]
pub struct Rotated {
    /// The new pin.
    pub pin: KeyPin,
    /// The fingerprint of the key it replaced.
    pub old_fingerprint: String,
    /// Revocation notices to print, such as a stale cached list. They do not block.
    pub notices: Vec<RevocationNotice>,
}

/// The new key of a rotation statement, or the scrubbed cause of a statement that cannot be one.
fn rotation_new_key(statement: &[u8]) -> Result<PublicKey, TrustError> {
    crate::sign::rotation_new_key(statement)
        .map_err(|cause| TrustError::RotationStatement { cause })
}

fn read_rotation_file(file: NamedFile<'_>) -> Result<String, TrustError> {
    read_named(file.path, MAX_ROTATION_FILE_BYTES).map_err(|cause| TrustError::RotationFile {
        file: file.shown.to_owned(),
        cause,
    })
}

pub(crate) fn reject_reserved(scope: &PinScope) -> Result<(), TrustError> {
    if is_reserved_namespace(scope.namespace()) {
        return Err(TrustError::ReservedNamespace {
            namespace: scope.namespace().to_owned(),
        });
    }
    Ok(())
}

/// `key` must have the fingerprint that the command names, compared byte for byte.
fn check_fingerprint(expected: &str, key: &PublicKey) -> Result<(), TrustError> {
    let actual = key.fingerprint();
    if actual == expected {
        Ok(())
    } else {
        Err(TrustError::FingerprintMismatch {
            expected: expected.to_owned(),
            actual,
        })
    }
}

/// Largest trust store file the reader accepts.
pub const MAX_STORE_FILE_BYTES: u64 = MAX_STORE_BYTES;

/// The contents of a trust store file, for read-only tools such as `doctor`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustSnapshot {
    /// Plugin approvals.
    pub records: Vec<TrustRecord>,
    /// Pinned publisher keys.
    pub pins: Vec<KeyPin>,
}

/// Parse the bytes of a trust store file with the rules the store itself applies: at most
/// [`MAX_STORE_FILE_BYTES`], unknown keys refused, `x-` keys ignored, `schema_version` 2, and a
/// registry host on every key pin.
///
/// The caller supplies the bytes, so it can read them without blocking and under its own size
/// cap. `path` only names the file in the error.
///
/// # Errors
/// [`TrustError::Corrupt`] for bytes the store would refuse.
pub fn parse_store(raw: &[u8], path: &Path) -> Result<TrustSnapshot, TrustError> {
    let file = parse_store_file(raw, path)?;
    Ok(TrustSnapshot {
        records: file.records,
        pins: file.pins,
    })
}

/// The pins of the trust store, read under its lock, which is held until this drops
/// ([`TrustStore::hold_pins`]).
#[derive(Debug)]
pub struct HeldPins {
    store: TrustStore,
    lock: File,
    pinned: BTreeMap<PinScope, Vec<PublicKey>>,
}

/// Test seams around the pins that [`TrustStore::hold_pins`] holds. Not part of the supported
/// API.
#[cfg(feature = "test-support")]
#[doc(hidden)]
#[derive(Clone, Default)]
pub struct TrustStoreHooks {
    /// Runs when `plugins trust` has checked a signature against the pins it holds, before it
    /// records.
    pub checked: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    /// Runs right after [`TrustStore::hold_pins`] has taken the store's lock and read the pins.
    pub held: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    /// Runs right after a [`HeldPins`] guard releases the store's lock.
    pub released: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
}

#[cfg(feature = "test-support")]
impl std::fmt::Debug for TrustStoreHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TrustStoreHooks").finish_non_exhaustive()
    }
}

#[cfg(feature = "test-support")]
impl Drop for HeldPins {
    fn drop(&mut self) {
        if let Some(hook) = &self.store.hooks.released {
            // Closing the file releases the lock in any case; this releases it before the hook.
            let _ = self.lock.unlock();
            hook();
        }
    }
}

impl HeldPins {
    /// Every pinned key by pair of registry host and namespace, as
    /// [`TrustStore::pinned_map`] gives them.
    #[must_use]
    pub fn pinned(&self) -> &BTreeMap<PinScope, Vec<PublicKey>> {
        &self.pinned
    }
}

/// The per-user trust store.
#[derive(Debug, Clone)]
pub struct TrustStore {
    dir: PathBuf,
    #[cfg(feature = "test-support")]
    hooks: TrustStoreHooks,
}

impl TrustStore {
    /// A store in `dir`, the user's state directory. Nothing is created until a write.
    #[must_use]
    pub fn open(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            #[cfg(feature = "test-support")]
            hooks: TrustStoreHooks::default(),
        }
    }

    /// Test seam: run `hooks` around the pins that this store holds. Not part of the supported
    /// API.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    #[must_use]
    pub fn with_hooks(mut self, hooks: TrustStoreHooks) -> Self {
        self.hooks = hooks;
        self
    }

    /// The file that holds the store's records, which a reader that caches what the records
    /// decided watches.
    #[must_use]
    pub fn path(&self) -> PathBuf {
        self.dir.join(FILE_NAME)
    }

    fn read(&self) -> Result<StoreFile, TrustError> {
        let path = self.path();
        // A dangling link is not a missing store.
        let file = match crate::extract::open_state_file(&path) {
            Ok(Some(f)) => f,
            Ok(None) => {
                return Ok(StoreFile {
                    schema_version: SCHEMA_VERSION,
                    ..StoreFile::default()
                });
            }
            Err(e) => {
                return Err(io_err(messages::opening(&slopvac_fs::display_external(
                    &path,
                )))(e));
            }
        };
        let mut raw = Vec::new();
        file.take(MAX_STORE_BYTES + 1)
            .read_to_end(&mut raw)
            .map_err(io_err(messages::reading(&slopvac_fs::display_external(
                &path,
            ))))?;
        if raw.len() as u64 > MAX_STORE_BYTES {
            return Err(TrustError::Corrupt {
                path: path.into(),
                why: TrustPhrase::StoreOverCap.as_static().into(),
                not_json: false,
            });
        }
        parse_store_file(&raw, &path)
    }

    /// Take the exclusive store lock. It is released when the guard drops.
    fn lock(&self) -> Result<File, TrustError> {
        create_private_dir(&self.dir)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.dir.join(LOCK_NAME))
            .map_err(io_err(TrustPhrase::OpenLock.as_static()))?;
        lock.lock()
            .map_err(io_err(TrustPhrase::LockStore.as_static()))?;
        Ok(lock)
    }

    /// Run `f` on the store under an exclusive lock and write the result atomically.
    fn update<T>(
        &self,
        f: impl FnOnce(&mut StoreFile) -> Result<T, TrustError>,
    ) -> Result<T, TrustError> {
        let lock = self.lock()?;
        let out = self.update_held(&lock, f);
        drop(lock);
        out
    }

    /// [`Self::update`] for a caller that already holds the store lock (`_lock`, from
    /// [`Self::lock`]) and keeps it after the write.
    fn update_held<T>(
        &self,
        _lock: &File,
        f: impl FnOnce(&mut StoreFile) -> Result<T, TrustError>,
    ) -> Result<T, TrustError> {
        let mut file = self.read()?;
        let encode = |_| TrustError::Corrupt {
            path: self.path().into(),
            why: TrustPhrase::StoreInvalid.as_static().into(),
            not_json: false,
        };
        let before = serde_json::to_vec_pretty(&file).map_err(encode)?;
        let out = f(&mut file)?;
        let bytes = serde_json::to_vec_pretty(&file).map_err(encode)?;
        if bytes == before && self.path().exists() {
            // Nothing changed: the file is not rewritten, so a version 1 file keeps its form.
            return Ok(out);
        }
        if bytes.len() as u64 > MAX_STORE_BYTES {
            return Err(TrustError::TooLarge { bytes: bytes.len() });
        }
        let mut tmp = tempfile::Builder::new()
            .prefix(".trust-")
            .tempfile_in(&self.dir)
            .map_err(io_err(TrustPhrase::TempStore.as_static()))?;
        set_private_file(tmp.path())?;
        crate::error::write_temp(&mut tmp, &bytes)
            .map_err(io_err(TrustPhrase::WriteStore.as_static()))?;
        tmp.as_file()
            .sync_all()
            .map_err(io_err(TrustPhrase::SyncStore.as_static()))?;
        tmp.persist(self.path()).map_err(|e| TrustError::Io {
            what: TrustPhrase::ReplaceStore.as_static().into(),
            source: scrubbed(&e.error),
        })?;
        Ok(out)
    }

    /// Whether `hash` has a record.
    ///
    /// # Errors
    /// [`TrustError::Corrupt`] for a damaged store.
    pub fn is_trusted(&self, hash: &Digest) -> Result<bool, TrustError> {
        Ok(self.read()?.records.iter().any(|r| r.hash == hash.as_str()))
    }

    /// Every record.
    ///
    /// # Errors
    /// [`TrustError::Corrupt`] for a damaged store.
    pub fn records(&self) -> Result<Vec<TrustRecord>, TrustError> {
        Ok(self.read()?.records)
    }

    /// The differences of the declaration `new` against the most recent record of plugin
    /// `name` ([`DeclSummary::diff`]), or `None` when no version of the plugin has a record.
    /// The trust gate and `plugins update` both report these lines.
    ///
    /// # Errors
    /// [`TrustError::Corrupt`] for a damaged store.
    pub(crate) fn declaration_changes(
        &self,
        name: &str,
        new: &DeclSummary,
    ) -> Result<Option<Vec<String>>, TrustError> {
        Ok(self
            .read()?
            .records
            .iter()
            .rev()
            .find(|r| r.name == name)
            .map(|r| r.declaration.diff(new)))
    }

    /// Record trust, under a store lock that this call takes. A test seam: `slopvac plugins
    /// trust` records through [`HeldPins`], under the lock that held the pins it checked.
    ///
    /// # Errors
    /// Lock, read or write failures.
    #[cfg(any(test, feature = "test-support"))]
    pub fn record(&self, rec: TrustRecord) -> Result<(), TrustError> {
        self.update(|f| {
            f.schema_version = SCHEMA_VERSION;
            f.records.retain(|r| r.hash != rec.hash);
            f.records.push(rec);
            Ok(())
        })
    }

    /// Remove the record for `hash`. Returns whether one existed.
    ///
    /// # Errors
    /// Lock, read or write failures.
    pub fn forget(&self, hash: &Digest) -> Result<bool, TrustError> {
        self.update(|f| {
            let before = f.records.len();
            f.records.retain(|r| r.hash != hash.as_str());
            Ok(f.records.len() != before)
        })
    }

    /// Pin a publisher key for one pair of registry host and namespace. The first pin binds
    /// the pair to the key; a different key needs a rotation statement
    /// ([`Self::rotate_key`]). A pin on one host never binds the namespace on another.
    ///
    /// # Errors
    /// [`TrustError::NamespaceBound`] when the pair has another key,
    /// [`TrustError::ReservedNamespace`] for `slopvac` and `core`.
    pub fn pin_key(
        &self,
        scope: &PinScope,
        key: &PublicKey,
        now: &str,
    ) -> Result<KeyPin, TrustError> {
        let namespace = scope.namespace();
        if is_reserved_namespace(namespace) {
            return Err(TrustError::ReservedNamespace {
                namespace: namespace.to_owned(),
            });
        }
        let pin = KeyPin {
            registry: scope.registry().to_owned(),
            namespace: namespace.to_owned(),
            fingerprint: key.fingerprint(),
            key: key.to_base64(),
            pinned_at: now.to_owned(),
            not_before: None,
        };
        self.update(|f| {
            f.schema_version = SCHEMA_VERSION;
            if let Some(existing) = f.pins.iter().find(|p| p.scope() == *scope) {
                if existing.fingerprint == pin.fingerprint {
                    return Ok(existing.clone());
                }
                return Err(TrustError::NamespaceBound {
                    registry: scope.registry().to_owned(),
                    namespace: namespace.to_owned(),
                    existing: existing.fingerprint.clone(),
                });
            }
            f.pins.push(pin.clone());
            Ok(pin)
        })
    }

    /// Pin the key in `file` for the pair `scope`, after checking that it has `fingerprint`.
    ///
    /// The steps run in this order, and the first failure stops the call: a reserved
    /// namespace is refused before the file is read; the file is read under
    /// [`MAX_KEY_FILE_BYTES`] and must hold a minisign public key (a `minisign.pub` file or
    /// its base64 line alone); its fingerprint must equal `fingerprint`; then the pin is
    /// written as [`Self::pin_key`] writes it. `shown` names the file in errors, under the
    /// project root or as `<external>/<file name>`, and no error quotes the file.
    ///
    /// # Errors
    /// [`TrustError::ReservedNamespace`], [`TrustError::KeyInvalid`],
    /// [`TrustError::FingerprintMismatch`], [`TrustError::NamespaceBound`], plus store failures.
    pub fn pin_key_file(
        &self,
        scope: &PinScope,
        fingerprint: &str,
        file: &Path,
        shown: &str,
        now: &str,
    ) -> Result<KeyPin, TrustError> {
        reject_reserved(scope)?;
        let invalid = |cause: FileCause| {
            let why = match cause {
                _ if cause.is_not_regular() => TrustPhrase::FileNotRegular,
                FileCause::Read(slopvac_fs::InputKind::TooLarge) => TrustPhrase::KeyFileOverCap,
                FileCause::Read(slopvac_fs::InputKind::NotUtf8) | FileCause::NoKey => {
                    TrustPhrase::KeyFileNoKey
                }
                _ => TrustPhrase::KeyFileUnreadable,
            };
            TrustError::KeyInvalid {
                file: shown.to_owned(),
                why: why.as_static().to_owned(),
                cause,
            }
        };
        let text = read_named(file, MAX_KEY_FILE_BYTES).map_err(invalid)?;
        // The parse error can quote the file, so only its kind is kept.
        let key = PublicKey::from_pub_file(&text).map_err(|_| invalid(FileCause::NoKey))?;
        check_fingerprint(fingerprint, &key)?;
        self.pin_key(scope, &key, now)
    }

    /// Rotate the pin of the pair `scope` from the three files of a rotation, after checking
    /// that the new key has `fingerprint`. Nothing is fetched.
    ///
    /// The steps run in this order, and the first failure stops the call: a reserved
    /// namespace is refused before any file is read; each file is read under
    /// [`MAX_ROTATION_FILE_BYTES`], and the statement's `newKey` must parse; its fingerprint
    /// must equal `fingerprint`; the store lock and then the revocation cache lock are taken and
    /// held through the pin write; the cached revocation list is read, and a machine that never
    /// fetched one is refused; then [`Self::rotate_key`] checks the pin, the proof and the
    /// revocation list, and replaces the pin.
    ///
    /// # Errors
    /// [`TrustError::ReservedNamespace`], [`TrustError::RotationFile`],
    /// [`TrustError::RotationStatement`], [`TrustError::FingerprintMismatch`],
    /// [`TrustError::Revocation`] for a damaged cache, [`TrustError::RevocationsMissing`], and
    /// the errors of [`Self::rotate_key`].
    pub fn rotate_key_files(
        &self,
        scope: &PinScope,
        fingerprint: &str,
        files: &RotationFiles<'_>,
        revocations: &Revocations,
        now: &str,
    ) -> Result<Rotated, TrustError> {
        reject_reserved(scope)?;
        let statement = read_rotation_file(files.statement)?;
        let old_signature = read_rotation_file(files.old_signature)?;
        let new_signature = read_rotation_file(files.new_signature)?;
        let new_key = rotation_new_key(statement.as_bytes())?;
        check_fingerprint(fingerprint, &new_key)?;
        // The list is read under the store lock and the cache lock, and both are held through
        // the pin write, so a refresh that caches a newer list while this call waits is the
        // list it checks.
        let store_lock = self.lock()?;
        let cache_lock = revocations.lock().map_err(TrustError::Revocation)?;
        let current = revocations.cached().map_err(TrustError::Revocation)?;
        if current.fetched_at.is_none() {
            return Err(TrustError::RevocationsMissing);
        }
        let proof = RotationProof {
            statement: statement.as_bytes(),
            old_signature: &old_signature,
            new_signature: &new_signature,
            new_key: &new_key,
        };
        let (old, pin) = self.rotate_held(&store_lock, scope, &proof, &current.list, now)?;
        drop(cache_lock);
        drop(store_lock);
        Ok(Rotated {
            pin,
            old_fingerprint: old.fingerprint,
            notices: current.notices,
        })
    }

    /// Replace the key pinned for the pair `scope` with the new key of a rotation.
    ///
    /// This is the pinning command's confirmation step: the caller has shown
    /// `proof.new_key`'s fingerprint first. Under the store lock it verifies the
    /// proof against the current pin ([`verify_rotation`], with the pin's
    /// `notBefore` as the floor) and refuses a rotation from or to a key on the
    /// revocation list, because a stolen key can sign a rotation to its thief's
    /// key (K5). The new pin records the rotation's `notBefore`.
    ///
    /// A rotation changes the pin only: it does not remove an approval written before it. The
    /// store lock orders it after a `plugins trust` that checked a signature under that lock, so
    /// the approval that trust writes was checked against the old pin. A load checks the signature
    /// against the new pin, and refuses an entry that the old key signed.
    ///
    /// # Errors
    /// [`TrustError::ReservedNamespace`] for `slopvac` and `core`, before the store is read,
    /// [`TrustError::NotPinned`] for a pair with no pin,
    /// [`TrustError::RotationStatement`] for a statement that cannot be a rotation,
    /// [`TrustError::Rotation`] for a proof that fails verification,
    /// [`TrustError::Revoked`] for a revoked key, plus store failures.
    pub fn rotate_key(
        &self,
        scope: &PinScope,
        proof: &RotationProof<'_>,
        revoked: &RevocationList,
        now: &str,
    ) -> Result<KeyPin, TrustError> {
        reject_reserved(scope)?;
        let lock = self.lock()?;
        let out = self.rotate_held(&lock, scope, proof, revoked, now);
        drop(lock);
        out.map(|(_, new)| new)
    }

    /// The rotation itself, under the store lock the caller holds: the pin before and the pin
    /// after.
    fn rotate_held(
        &self,
        lock: &File,
        scope: &PinScope,
        proof: &RotationProof<'_>,
        revoked: &RevocationList,
        now: &str,
    ) -> Result<(KeyPin, KeyPin), TrustError> {
        reject_reserved(scope)?;
        // The statement is parsed here first, so a parse failure is a cause with a fixed text
        // and the parser's text, which can quote the statement, never reaches the error.
        crate::sign::rotation_statement_key(proof.statement)
            .map_err(|cause| TrustError::RotationStatement { cause })?;
        let namespace = scope.namespace();
        let path = self.path();
        self.update_held(lock, |f| {
            let Some(slot) = f.pins.iter_mut().find(|p| p.scope() == *scope) else {
                return Err(TrustError::NotPinned {
                    registry: scope.registry().to_owned(),
                    namespace: namespace.to_owned(),
                });
            };
            let pinned = PublicKey::from_base64(&slot.key).map_err(|_| TrustError::Corrupt {
                path: path.clone().into(),
                why: TrustPhrase::StorePinKey.as_static().into(),
                not_json: false,
            })?;
            let st = verify_rotation(
                proof,
                scope.registry(),
                namespace,
                &pinned,
                slot.not_before.as_deref(),
            )
            .map_err(TrustError::Rotation)?;
            for id in [&st.old_key_id, &st.new_key_id] {
                if revoked.revokes_key(id) {
                    return Err(TrustError::Revoked(id.clone()));
                }
            }
            let new = KeyPin {
                registry: scope.registry().to_owned(),
                namespace: namespace.to_owned(),
                fingerprint: proof.new_key.fingerprint(),
                key: proof.new_key.to_base64(),
                pinned_at: now.to_owned(),
                not_before: Some(st.not_before),
            };
            let old = std::mem::replace(slot, new.clone());
            Ok((old, new))
        })
    }

    /// Take the store's lock and read every pin under it, for a command that publishes what an
    /// earlier snapshot of the pins verified, or that checks a signature against the pins and
    /// records trust under the same lock ([`HeldPins::record_data`]). A `pin` or `rotate` waits
    /// until the guard drops, so the pins it holds stay the store's pins until then. A rotation
    /// that waited keeps the records written under the guard ([`Self::rotate_key`]).
    ///
    /// # Errors
    /// As [`Self::pinned_map`], and [`TrustError::Io`] when the lock cannot be taken.
    pub fn hold_pins(&self) -> Result<HeldPins, TrustError> {
        let lock = self.lock()?;
        let pinned = self.pinned_map()?;
        let held = HeldPins {
            store: self.clone(),
            lock,
            pinned,
        };
        #[cfg(feature = "test-support")]
        if let Some(hook) = &self.hooks.held {
            hook();
        }
        Ok(held)
    }

    /// Every pinned key by pair of registry host and namespace, ready for
    /// [`crate::sign::KeyPolicy::pinned`].
    ///
    /// # Errors
    /// [`TrustError::Corrupt`] for a damaged store or key,
    /// [`TrustError::ReservedNamespace`] for a pin in a reserved namespace.
    pub fn pinned_map(&self) -> Result<BTreeMap<PinScope, Vec<PublicKey>>, TrustError> {
        let mut map: BTreeMap<PinScope, Vec<PublicKey>> = BTreeMap::new();
        for p in self.read()?.pins {
            if is_reserved_namespace(&p.namespace) {
                return Err(TrustError::ReservedNamespace {
                    namespace: p.namespace,
                });
            }
            let key = PublicKey::from_base64(&p.key).map_err(|_| TrustError::Corrupt {
                path: self.path().into(),
                why: TrustPhrase::StorePinKey.as_static().into(),
                not_json: false,
            })?;
            map.entry(p.scope()).or_default().push(key);
        }
        Ok(map)
    }
}

#[cfg(unix)]
fn create_private_dir(dir: &Path) -> Result<(), TrustError> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(io_err(messages::creating(&slopvac_fs::display_external(
            dir,
        ))))?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
        .map_err(io_err(TrustPhrase::SecureDir.as_static()))
}

#[cfg(not(unix))]
fn create_private_dir(dir: &Path) -> Result<(), TrustError> {
    fs::create_dir_all(dir).map_err(io_err(messages::creating(&slopvac_fs::display_external(
        dir,
    ))))
}

#[cfg(unix)]
fn set_private_file(path: &Path) -> Result<(), TrustError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .map_err(io_err(TrustPhrase::SecureFile.as_static()))
}

#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)]
fn set_private_file(_: &Path) -> Result<(), TrustError> {
    Ok(())
}

/// Parse `SLOPVAC_TRUST`: hashes separated by commas or white space.
///
/// # Errors
/// [`TrustError::NotAHash`], with the one-based position of the first entry that is not a
/// `sha256:` content hash. One bad entry voids the whole value.
pub fn parse_trust_env(value: &str) -> Result<Vec<Digest>, TrustError> {
    parse_entries(value).map_err(TrustError::NotAHash)
}

/// The hashes of `value`, or the one-based position of the first entry that is not one.
fn parse_entries(value: &str) -> Result<Vec<Digest>, usize> {
    value
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|t| !t.is_empty())
        .enumerate()
        .map(|(i, t)| Digest::parse(t).map_err(|_| i + 1))
        .collect()
}

/// The value of `SLOPVAC_TRUST`, parsed once and only when a command asks for a trust answer.
///
/// A command that loads or starts no code plugin never asks, so a bad entry cannot stop it.
/// Clones share one parse, so every caller of a run sees the same answer. One bad entry voids
/// the whole value.
#[derive(Clone, Default)]
pub struct TrustEnv {
    raw: std::sync::Arc<str>,
    parsed: std::sync::Arc<std::sync::OnceLock<Result<Vec<Digest>, usize>>>,
}

impl std::fmt::Debug for TrustEnv {
    /// Shows whether the value was parsed and nothing of the value: it can hold a secret that a
    /// person pasted.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TrustEnv")
            .field("parsed", &self.parsed.get().is_some())
            .finish_non_exhaustive()
    }
}

impl TrustEnv {
    /// The value of the variable, unparsed. An unset variable is the empty string.
    #[must_use]
    pub fn new(raw: &str) -> Self {
        Self {
            raw: raw.into(),
            parsed: std::sync::Arc::default(),
        }
    }

    /// The value of the variable as the operating system holds it. A byte sequence of invalid
    /// UTF-8 becomes U+FFFD, which no content hash holds, so the entry that has it is not a
    /// hash and its position is reported like any other bad entry.
    #[must_use]
    pub fn from_os(raw: &std::ffi::OsStr) -> Self {
        Self::new(&raw.to_string_lossy())
    }

    /// The hashes that the variable names, parsed on the first call.
    ///
    /// # Errors
    /// [`TrustError::NotAHash`] with the position of the first entry that is not a content hash.
    pub fn hashes(&self) -> Result<&[Digest], TrustError> {
        match self.parsed.get_or_init(|| parse_entries(&self.raw)) {
            Ok(hashes) => Ok(hashes),
            Err(position) => Err(TrustError::NotAHash(*position)),
        }
    }
}

/// A plugin that sync verified and extracted.
#[derive(Debug, Clone)]
pub struct VerifiedPlugin {
    /// Plugin name.
    pub name: String,
    /// Version, when known.
    pub version: Option<String>,
    /// Source description for the trust record.
    pub source: String,
    /// The extracted tree. The plugin runs from here.
    pub root: PathBuf,
    /// Hash of that tree as extraction computed it.
    pub tree: TreeHash,
    /// Digest of the OCI manifest, when it came from a registry.
    pub manifest_digest: Option<String>,
    /// Fingerprint of the key that signed it.
    pub key_fingerprint: Option<String>,
    /// Key id of the key that signed it, which the revocation list names.
    pub key_id: Option<String>,
    /// Content of `slopvac-plugin.toml` as the pass that hashed the tree read it. Every verified
    /// plugin is a code plugin, and a code plugin has a manifest, so the field is not optional.
    pub manifest: Vec<u8>,
    /// Where the tree takes its execute bits from: a git or directory plugin keeps the modes of
    /// its source, an archive or OCI plugin only the list (plugins.md, section 2).
    pub exec: ExecSource,
    /// The managed Python runtime that the manifest selects, `Ok(None)` for a native plugin, or
    /// the reason a valid request has no Python form. The plugin loader reads it from
    /// [`Self::manifest`] when it builds the plugin, so the gate parses nothing and never opens
    /// the file again. Only the selection of a managed launch enforces the reason: a trust answer
    /// and the plugin's data files need no Python.
    pub runtime: RuntimeResult<Option<PythonRuntime>>,
    /// The project directory that the plugin is read from in place, or `None` for a tree of the
    /// store. The snapshot that a spawn takes resolves it again from the project root through
    /// directory handles and hashes the tree from the last one, so a swapped ancestor is refused,
    /// not followed out of the project.
    pub in_place: Option<crate::sync::InPlace>,
}

/// Whether `name` may not be passed to a plugin: it loads code into the child,
/// changes how the program is found, or is a variable that the host sets itself.
///
/// Matched case-insensitively. Prefixes: `LD_`, `DYLD_`, `PYTHON`, `PERL`,
/// `RUBY`, `NODE_`, `LUA_`. Exact names: `PATH` and `LANG` (the host sets them, and on
/// Windows `SYSTEMROOT` too), `IFS`, `ENV`, `BASH_ENV`, `CDPATH`, `GCONV_PATH`, `LOCPATH`,
/// `NLSPATH`, `HOSTALIASES`, `CLASSPATH`, `JAVA_TOOL_OPTIONS`, `_JAVA_OPTIONS`,
/// `JDK_JAVA_OPTIONS`, `PATHEXT`, `COMSPEC`.
#[must_use]
pub fn is_forbidden_env_name(name: &str) -> bool {
    const PREFIXES: [&str; 7] = ["LD_", "DYLD_", "PYTHON", "PERL", "RUBY", "NODE_", "LUA_"];
    const EXACT: [&str; 14] = [
        "PATH",
        "LANG",
        "IFS",
        "ENV",
        "BASH_ENV",
        "CDPATH",
        "GCONV_PATH",
        "LOCPATH",
        "NLSPATH",
        "HOSTALIASES",
        "CLASSPATH",
        "JAVA_TOOL_OPTIONS",
        "_JAVA_OPTIONS",
        "JDK_JAVA_OPTIONS",
    ];
    let up = name.to_ascii_uppercase();
    PREFIXES.iter().any(|p| up.starts_with(p))
        || EXACT.contains(&up.as_str())
        || up == "PATHEXT"
        || up == "COMSPEC"
        || (cfg!(windows) && up == "SYSTEMROOT")
}

/// Whether the host sets `name` itself: `PATH` and `LANG`, and on Windows `SystemRoot`.
/// Matched case-insensitively. No grant passes one of them over the host's value.
pub(crate) fn is_host_set_env_name(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    up == "PATH" || up == "LANG" || (cfg!(windows) && up == "SYSTEMROOT")
}

/// The most bytes that the variables passed to one plugin take together in the launcher's
/// environment, each counted as `crate::launch::encoded_env_len` counts it.
pub const MAX_PLUGIN_ENV_BYTES: usize = 256 << 10;

/// Why the variables of `spec` may not reach the plugin, or `None` when they may: a bad,
/// forbidden or repeated name, one variable longer than one environment string holds, or more
/// than [`MAX_PLUGIN_ENV_BYTES`] together. Each variable counts the bytes the launcher passes,
/// prefix, `=` and terminator included. On Linux the cap is also what one `execve` of the
/// launcher leaves under the host's soft stack limit once its own arguments, the baseline and
/// every pointer are counted, so a grant that this admits starts. The trust gate asks it at
/// trust and again before every spawn, in the process that spawns.
pub(crate) fn env_refusal(spec: &PluginSpec) -> Option<String> {
    use crate::launch::{MAX_ENV_STRING_BYTES, encoded_env_len, exec_budget, launch_overhead};
    let mut seen = HashSet::new();
    let mut bytes = 0usize;
    for (k, v) in &spec.env {
        if k.is_empty() || k.contains('=') || k.contains('\0') {
            return Some(messages::env_bad_name(k));
        }
        if is_host_set_env_name(k) {
            return Some(messages::env_host_set(k));
        }
        if is_forbidden_env_name(k) {
            return Some(messages::env_forbidden(k));
        }
        if !seen.insert(k.to_ascii_uppercase()) {
            return Some(messages::env_duplicate(k));
        }
        let len = encoded_env_len(k, v.expose());
        if len > MAX_ENV_STRING_BYTES {
            return Some(messages::env_entry_too_large(k, MAX_ENV_STRING_BYTES));
        }
        bytes = bytes.saturating_add(len);
    }
    let cap = exec_budget().map_or(MAX_PLUGIN_ENV_BYTES, |budget| {
        budget
            .saturating_sub(launch_overhead(&spec.args, &spec.path_env, spec.env.len()))
            .min(MAX_PLUGIN_ENV_BYTES)
    });
    (bytes > cap).then(|| messages::env_too_large(cap))
}

fn check_environment(spec: &PluginSpec) -> Result<(), TrustError> {
    let refuse = |why: String| Err(TrustError::Environment(why));
    if let Some(why) = env_refusal(spec) {
        return refuse(why);
    }
    if spec.path_env.is_empty() {
        return refuse(TrustPhrase::PathEmpty.as_static().into());
    }
    for dir in std::env::split_paths(&spec.path_env) {
        if !dir.is_absolute() {
            return refuse(messages::env_path_relative(&dir));
        }
    }
    Ok(())
}

/// The tagged identity of the program, or the reason it is refused.
fn program_id(
    root: &Path,
    program: &Path,
    external: &HashSet<PathBuf>,
) -> Result<String, TrustError> {
    let refuse = |why: ProgramRefusal| Err(TrustError::Program(why));
    if !program.is_absolute() {
        return refuse(ProgramRefusal::NotAbsolute(program.into()));
    }
    if program
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return refuse(ProgramRefusal::Dots(program.into()));
    }
    let Ok(rel) = program.strip_prefix(root) else {
        if external.contains(program) {
            return Ok(format!("external:{}", program.display()));
        }
        return refuse(ProgramRefusal::Outside(program.into()));
    };
    let mut cur = root.to_path_buf();
    let mut parts = Vec::new();
    for c in rel.components() {
        let Component::Normal(name) = c else {
            return refuse(ProgramRefusal::NotPlain(program.into()));
        };
        cur.push(name);
        let meta = fs::symlink_metadata(&cur).map_err(|e| {
            TrustError::Program(ProgramRefusal::Unreadable {
                path: cur.as_path().into(),
                cause: scrubbed(&e),
            })
        })?;
        if meta.file_type().is_symlink() {
            return refuse(ProgramRefusal::Symlink(cur.as_path().into()));
        }
        parts.push(name.to_string_lossy().into_owned());
    }
    if parts.is_empty() || !cur.is_file() {
        return refuse(ProgramRefusal::NotFile(program.into()));
    }
    Ok(format!("tree:{}", parts.join("/")))
}

/// The canonical path of the verified tree, as the trust hash records it. A path that does not
/// resolve, or is not UTF-8, fails closed.
fn canonical_location(root: &Path) -> Result<String, TrustError> {
    fs::canonicalize(root)
        .map_err(|e| TrustError::TreeUnresolved(e.kind()))?
        .into_os_string()
        .into_string()
        .map_err(|_| TrustError::TreeUnresolved(io::ErrorKind::InvalidData))
}

fn hash_for(
    vp: &VerifiedPlugin,
    spec: &PluginSpec,
    external: &HashSet<PathBuf>,
    python: Option<&ManagedEnv>,
    key: &TrustKey,
) -> Result<Digest, TrustError> {
    check_environment(spec)?;
    let location = canonical_location(&vp.root)?;
    let (program, interpreter, environment) = match python {
        None => (program_id(&vp.root, &spec.program, external)?, None, None),
        Some(env) => {
            if spec.program != env.python() {
                return Err(TrustError::Program(ProgramRefusal::NotManaged {
                    program: spec.program.as_path().into(),
                    managed: env.python().into(),
                }));
            }
            if !spec.args.starts_with(&PYTHON_FLAGS.map(String::from)) {
                return Err(TrustError::Program(ProgramRefusal::PythonFlags));
            }
            (
                "managed-python".to_owned(),
                Some(env.interpreter_identity()),
                Some(env.environment_digest().to_string()),
            )
        }
    };
    Ok(trust_hash(
        &TrustInputs {
            name: &vp.name,
            tree: &vp.tree,
            location: &location,
            declaration: &spec.declaration,
            program: &program,
            args: &spec.args,
            env: &spec.env,
            path_env: &spec.path_env,
            manifest_digest: vp.manifest_digest.as_deref(),
            key_fingerprint: vp.key_fingerprint.as_deref(),
            interpreter: interpreter.as_deref(),
            environment: environment.as_deref(),
        },
        key,
    ))
}

/// `dir` as an absolute path, resolved once against the current directory. The spawn changes
/// the working directory before it runs the program, so a relative run directory would no longer
/// lead to the copy.
fn absolute_run_dir(dir: Result<PathBuf, Cause>) -> Result<PathBuf, Cause> {
    let absolute = std::path::absolute(dir?).map_err(|e| Cause::Io(e.kind()))?;
    resolve_run_dir(&absolute)
}

/// Why the per-user cache directory could not be resolved. A variable is named, never its value,
/// and no path is kept.
fn cache_dir_cause(e: &slopvac_fs::Error) -> Cause {
    match *e {
        slopvac_fs::Error::NoHomeDir => Cause::NoHome,
        slopvac_fs::Error::NotUtf8Env { var } => Cause::NotUtf8Env(var),
        ref other => Cause::Io(
            std::error::Error::source(other)
                .and_then(|s| s.downcast_ref::<io::Error>())
                .map_or(io::ErrorKind::Other, io::Error::kind),
        ),
    }
}

/// Where a plugin stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustState {
    /// Recorded in the store.
    Trusted,
    /// Named in `SLOPVAC_TRUST`.
    TrustedByEnv,
    /// On the revocation list. Records for it are inert.
    Revoked,
    /// Not trusted. `changes` lists what differs from earlier trusted versions of the same name.
    Untrusted {
        /// Declaration differences against the most recent trusted record of this name.
        changes: Vec<String>,
        /// Whether any earlier version of this plugin was trusted.
        previously_trusted: bool,
    },
}

/// An entry on the revocation list. Each type revokes on its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Revocation {
    /// One exact trust hash.
    TrustHash(Digest),
    /// Every plugin built from this OCI manifest.
    ManifestDigest(Digest),
    /// Every plugin signed by this publisher key fingerprint.
    PublisherKey(String),
    /// Every plugin signed by the key with this key id (16 hex digits), the
    /// form the signed revocation list uses.
    KeyId(String),
}

/// Decides, before spawn, whether a plugin may run. Read-only.
pub struct TrustGate {
    store: TrustStore,
    env: Vec<Digest>,
    revoked_hashes: HashSet<String>,
    revoked_manifests: HashSet<String>,
    revoked_keys: HashSet<String>,
    revoked_key_ids: HashSet<String>,
    cache: Option<Revocations>,
    external: HashSet<PathBuf>,
    python: HashMap<String, ManagedEnv>,
    launches: HashMap<String, PythonRuntime>,
    plugins: HashMap<String, VerifiedPlugin>,
    /// The trust hash each pinned plugin's launch must have at spawn, by plugin name.
    expected: HashMap<String, Digest>,
    /// The ids of the plugins that the config lists: only their refusals name a trust command.
    configured: Vec<PluginId>,
    /// The absolute run directory, or the reason it could not be resolved.
    run_dir: Result<PathBuf, Cause>,
    /// What a test runs after a spawn resolved a tree read in place and before it takes the
    /// snapshot.
    #[cfg(feature = "test-support")]
    resolve_hook: Option<ResolveHook>,
}

/// What a test runs at the resolve boundary of a spawn.
#[cfg(feature = "test-support")]
type ResolveHook = std::sync::Arc<dyn Fn(&Path) + Send + Sync>;

impl TrustGate {
    /// A gate over `plugins`, the verified plugins of this run.
    #[must_use]
    pub fn new(store: TrustStore, env: Vec<Digest>, plugins: Vec<VerifiedPlugin>) -> Self {
        Self {
            store,
            env,
            revoked_hashes: HashSet::new(),
            revoked_manifests: HashSet::new(),
            revoked_keys: HashSet::new(),
            revoked_key_ids: HashSet::new(),
            cache: None,
            external: HashSet::new(),
            python: HashMap::new(),
            launches: HashMap::new(),
            plugins: plugins.into_iter().map(|p| (p.name.clone(), p)).collect(),
            expected: HashMap::new(),
            configured: Vec::new(),
            run_dir: absolute_run_dir(
                slopvac_fs::cache_dir()
                    .map(|cache| cache.join(RUN_DIR))
                    .map_err(|e| cache_dir_cause(&e)),
            ),
            #[cfg(feature = "test-support")]
            resolve_hook: None,
        }
    }

    /// Pin the launch of the plugin `name` to the trust hash `launch`, the hash its preflight
    /// computed. A spawn whose prepared launch hashes to another value is refused with
    /// `plugin-launch-changed`, before its trust state is read.
    #[must_use]
    pub fn with_expected_launch(mut self, name: &str, launch: Digest) -> Self {
        self.expected.insert(name.to_owned(), launch);
        self
    }

    /// Name the trust command in the refusal of an untrusted plugin whose name is one of `ids`,
    /// the plugins that the config lists. The refusal of any other plugin, such as one that a
    /// listed plugin requires, names none.
    #[must_use]
    pub fn with_configured(mut self, ids: impl IntoIterator<Item = PluginId>) -> Self {
        self.configured.extend(ids);
        self
    }

    /// The refusal target of the plugin `name`, shown as `label`, with the trust command when
    /// the config lists the plugin.
    fn untrusted(&self, name: &str, label: String) -> PluginError {
        let target = TrustTarget::new(label);
        PluginError::Untrusted(
            match self.configured.iter().find(|id| id.as_str() == name) {
                Some(id) => target.with_command(id.clone()),
                None => target,
            },
        )
    }

    /// Call `hook` with the verified root of a tree read in place once a spawn has resolved it
    /// to a handle, right before the snapshot reads the tree, so a test can change the project
    /// at that boundary.
    #[doc(hidden)]
    #[must_use]
    #[cfg(feature = "test-support")]
    pub fn with_resolve_hook(mut self, hook: ResolveHook) -> Self {
        self.resolve_hook = Some(hook);
        self
    }

    /// Make the private copy of each tree that a spawn runs from in `dir`, in place of
    /// `plugin-runs` in the per-user cache directory.
    #[must_use]
    /// A relative `dir` is resolved against the current directory now.
    pub fn with_run_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.run_dir = absolute_run_dir(Ok(dir.into()));
        self
    }

    /// Revocations that must never run, from the revocation list. They win over
    /// the store and `SLOPVAC_TRUST`.
    #[must_use]
    pub fn with_revoked(mut self, list: impl IntoIterator<Item = Revocation>) -> Self {
        for r in list {
            match r {
                Revocation::TrustHash(d) => self.revoked_hashes.insert(d.to_string()),
                Revocation::ManifestDigest(d) => self.revoked_manifests.insert(d.to_string()),
                Revocation::PublisherKey(k) => self.revoked_keys.insert(k.to_ascii_lowercase()),
                Revocation::KeyId(k) => self.revoked_key_ids.insert(k.to_ascii_uppercase()),
            };
        }
        self
    }

    /// Check every spawn against the signed revocation cache. The gate reads
    /// and verifies the cache again at each [`SpawnGate::check`] and
    /// [`Self::state`], so a list that a refresh caches after the gate was
    /// built still stops the next spawn. A cache that fails verification
    /// refuses every spawn ([`TrustError::Revocation`]). A missing cache
    /// revokes nothing (residual risk R3).
    #[must_use]
    pub fn with_revocation_cache(mut self, cache: Revocations) -> Self {
        self.cache = Some(cache);
        self
    }

    /// Allow programs outside the verified tree, by absolute path. Such a path
    /// goes into the trust hash as `external:<path>`. Nothing is allowed by
    /// default; a managed interpreter uses [`Self::with_managed_python`].
    #[must_use]
    pub fn with_external_programs(mut self, paths: impl IntoIterator<Item = PathBuf>) -> Self {
        self.external.extend(paths);
        self
    }

    /// Run `plugin` in its managed Python environment. Its spec must name
    /// [`ManagedEnv::python`] as the program and start its arguments with
    /// [`PYTHON_FLAGS`]; the interpreter identity and environment digest join
    /// the trust hash, and [`ManagedEnv::check_quick`] runs before every spawn.
    #[must_use]
    pub fn with_managed_python(mut self, plugin: impl Into<String>, env: ManagedEnv) -> Self {
        self.python.insert(plugin.into(), env);
        self
    }

    /// Wire every Python plugin among the gate's verified plugins to its
    /// environment in `envs`. A plugin with a [`VerifiedPlugin::runtime`] goes through
    /// [`Self::with_managed_python`] with the environment that `sync` built
    /// for its tree and interpreter request; [`Self::python_launch`] then
    /// gives the program and arguments for its spec.
    ///
    /// The environment is loaded, not checked: [`SpawnGate::check`] runs the
    /// quick check before every spawn.
    ///
    /// # Errors
    /// [`PyEnvError::EnvMissing`] for a plugin that `sync` has not built one
    /// for, and the load failures of [`EnvStore::load`]. The gate is dropped:
    /// a Python plugin never runs half-wired.
    pub fn with_python_plugins(mut self, envs: &EnvStore) -> Result<Self, PyEnvError> {
        let mut names: Vec<String> = self.plugins.keys().cloned().collect();
        names.sort();
        for name in names {
            let vp = &self.plugins[&name];
            // The launch of a managed environment is where a request with no Python form fails.
            let runtime = vp.runtime.clone().map_err(|source| PyEnvError::Manifest {
                path: vp.root.join(crate::pyenv::MANIFEST_FILE).into(),
                source,
            })?;
            let Some(runtime) = runtime else {
                continue;
            };
            let env =
                envs.load(&vp.tree, &runtime.python)?
                    .ok_or_else(|| PyEnvError::EnvMissing {
                        plugin: name.clone(),
                        python: runtime.python.clone(),
                    })?;
            self.python.insert(name.clone(), env);
            self.launches.insert(name, runtime);
        }
        Ok(self)
    }

    /// The program and arguments for the spec of a plugin that
    /// [`Self::with_python_plugins`] wired, or `None` for any other plugin.
    #[must_use]
    pub fn python_launch(&self, plugin: &str) -> Option<(PathBuf, Vec<String>)> {
        let env = self.python.get(plugin)?;
        Some(self.launches.get(plugin)?.launch(env))
    }

    fn revoked(&self, vp: &VerifiedPlugin, hash: &Digest) -> Result<bool, TrustError> {
        if let Some(cache) = &self.cache {
            let list = cache.cached().map_err(TrustError::Revocation)?.list;
            let by_digest = vp
                .manifest_digest
                .as_deref()
                .is_some_and(|m| list.revokes_digest(m));
            let by_key = vp.key_id.as_deref().is_some_and(|k| list.revokes_key(k));
            if by_digest || by_key {
                return Ok(true);
            }
        }
        Ok(self.revoked_hashes.contains(hash.as_str())
            || vp
                .manifest_digest
                .as_ref()
                .is_some_and(|m| self.revoked_manifests.contains(m))
            || vp
                .key_fingerprint
                .as_ref()
                .is_some_and(|k| self.revoked_keys.contains(&k.to_ascii_lowercase()))
            || vp
                .key_id
                .as_ref()
                .is_some_and(|k| self.revoked_key_ids.contains(&k.to_ascii_uppercase())))
    }

    /// The state of a plugin started as `spec`.
    ///
    /// # Errors
    /// [`TrustError::Program`] or [`TrustError::Environment`] for a spec that can
    /// never be trusted, [`TrustError::Revocation`] for a revocation cache that
    /// fails verification, plus store failures.
    pub fn state(
        &self,
        vp: &VerifiedPlugin,
        spec: &PluginSpec,
    ) -> Result<(Digest, TrustState), TrustError> {
        let key = self.store.key()?;
        let hash = hash_for(vp, spec, &self.external, self.python.get(&vp.name), &key)?;
        if self.revoked(vp, &hash)? {
            return Ok((hash, TrustState::Revoked));
        }
        if self.env.contains(&hash) {
            return Ok((hash, TrustState::TrustedByEnv));
        }
        if self.store.is_trusted(&hash)? {
            return Ok((hash, TrustState::Trusted));
        }
        let new = DeclSummary::of(&spec.declaration);
        let changes = self.store.declaration_changes(&vp.name, &new)?;
        Ok((
            hash,
            TrustState::Untrusted {
                previously_trusted: changes.is_some(),
                changes: changes.unwrap_or_default(),
            },
        ))
    }

    /// The checks and record of [`Self::record_trust_held`], under a store lock that this call
    /// takes, with no pins held. A test seam: no production path records trust without holding
    /// the pins that the plugin's signature was checked against.
    ///
    /// # Errors
    /// As [`Self::record_trust_held`].
    #[cfg(any(test, feature = "test-support"))]
    pub fn record_trust(
        &self,
        vp: &VerifiedPlugin,
        spec: &PluginSpec,
        now: &str,
    ) -> Result<TrustRecord, TrustError> {
        let python = self.checked_for_trust(vp)?;
        self.store
            .record_with_key(|key| self.trust_record(vp, spec, python, key, now))
    }

    /// What `slopvac plugins trust` does for a code plugin: verify the tree and, for a managed
    /// Python environment, run its full check, then record the hash under the lock that `pins`
    /// holds, into the store that `pins` read. So the pins that the caller checked the plugin's
    /// signature against are the store's pins when the record is written, and a `pin` or
    /// `rotate` that starts after that check waits until `pins` drops.
    ///
    /// # Errors
    /// [`TrustError::Tree`] when the tree no longer matches,
    /// [`TrustError::PythonEnv`] when the environment does not, a refused
    /// spec, plus store failures.
    pub fn record_trust_held(
        &self,
        pins: &HeldPins,
        vp: &VerifiedPlugin,
        spec: &PluginSpec,
        now: &str,
    ) -> Result<TrustRecord, TrustError> {
        let python = self.checked_for_trust(vp)?;
        pins.store.record_with_key_held(&pins.lock, |key| {
            self.trust_record(vp, spec, python, key, now)
        })
    }

    /// The checks of `vp` before its trust is recorded: its tree, and for a managed Python
    /// environment the full check, which is returned.
    fn checked_for_trust(&self, vp: &VerifiedPlugin) -> Result<Option<&ManagedEnv>, TrustError> {
        verify_tree_as(&vp.root, &vp.tree, vp.exec)?;
        let python = self.python.get(&vp.name);
        if let Some(env) = python {
            env.verify_full()?;
        }
        Ok(python)
    }

    /// The trust record of `vp` under the store key `key`.
    fn trust_record(
        &self,
        vp: &VerifiedPlugin,
        spec: &PluginSpec,
        python: Option<&ManagedEnv>,
        key: &TrustKey,
        now: &str,
    ) -> Result<TrustRecord, TrustError> {
        let hash = hash_for(vp, spec, &self.external, python, key)?;
        Ok(TrustRecord {
            hash: hash.to_string(),
            name: vp.name.clone(),
            version: vp.version.clone(),
            source: vp.source.clone(),
            key_fingerprint: vp.key_fingerprint.clone(),
            manifest_digest: vp.manifest_digest.clone(),
            key_id: vp.key_id.clone(),
            trust_key_id: Some(key.id().to_owned()),
            declaration: DeclSummary::of(&spec.declaration),
            recorded_at: now.to_owned(),
        })
    }
}

impl SpawnGate for TrustGate {
    fn check(&self, spec: &PluginSpec) -> Result<Launch, PluginError> {
        let name = &spec.name;
        let vp = self
            .plugins
            .get(name)
            .ok_or_else(|| self.untrusted(name, name.clone()))?;
        if spec.cwd != vp.root {
            return Err(PluginError::HashMismatch(messages::mismatch_cwd(name)));
        }
        // Spawning recomputes the tree hash: a cached tree is untrusted input (E8, P10). The same
        // pass keeps every file's bytes, and the private copy the plugin runs from is written
        // from them, so nothing read after the comparison reaches the spawn.
        // A directory used in place is resolved from the project root through handles, and the
        // snapshot walks the tree from the last one. A refused resolve is a refused tree.
        let opened = match vp.in_place.as_ref().map(crate::sync::InPlace::open) {
            None => None,
            // The walk names the tree it opened: it must be the verified root, so the tree read is
            // the one the trust answer names.
            Some(Ok((path, dir))) if path == vp.root => Some(dir),
            Some(Ok(_)) => return Err(PluginError::HashMismatch(messages::mismatch_cwd(name))),
            Some(Err(why)) => {
                return Err(PluginError::HashMismatch(messages::mismatch_tree_refused(
                    name, &why,
                )));
            }
        };
        #[cfg(feature = "test-support")]
        if opened.is_some()
            && let Some(hook) = &self.resolve_hook
        {
            hook(&vp.root);
        }
        let snapshot = match tree_snapshot(&vp.root, opened.as_ref(), vp.exec) {
            Ok(snapshot) if snapshot.hash == vp.tree => snapshot,
            Ok(snapshot) => {
                return Err(PluginError::HashMismatch(messages::mismatch_tree_changed(
                    name,
                    &snapshot.hash.to_string(),
                    &vp.tree.to_string(),
                )));
            }
            Err(e) => {
                return Err(PluginError::HashMismatch(messages::mismatch_tree_refused(
                    name,
                    &e.unescaped(),
                )));
            }
        };
        // The Y5 trade-off: metadata only here, content hashes in `plugins status` and `doctor`.
        if let Some(env) = self.python.get(name)
            && let Err(e) = env.check_quick()
        {
            return Err(PluginError::HashMismatch(messages::name_with(
                name,
                &e.unescaped(),
            )));
        }
        let (hash, state) = self.spawn_state(vp, spec)?;
        match state {
            TrustState::Trusted | TrustState::TrustedByEnv => self.launch(vp, spec, &snapshot),
            TrustState::Revoked | TrustState::Untrusted { .. } => {
                Err(self.untrusted(name, messages::name_with(name, &hash.to_string())))
            }
        }
    }
}

impl TrustGate {
    /// The trust hash and state of a spawn of `spec`, with each failure of [`TrustGate::state`]
    /// as the refusal a spawn reports. A pinned plugin whose launch hashes to another value than
    /// its pin is refused with `plugin-launch-changed`, whatever state the trust store gives
    /// that hash: the state is read with the hash, and a new hash that is trusted too is still
    /// refused.
    fn spawn_state(
        &self,
        vp: &VerifiedPlugin,
        spec: &PluginSpec,
    ) -> Result<(Digest, TrustState), PluginError> {
        let name = &spec.name;
        let (hash, state) = match self.state(vp, spec) {
            Ok(x) => x,
            // Raw payloads: `PluginError`'s `Display` escapes the whole message once.
            Err(TrustError::Program(m)) => {
                return Err(PluginError::Usage(messages::spawn_program_refused(
                    name,
                    &m.render(Path::new(".")),
                )));
            }
            Err(TrustError::Environment(m)) => {
                return Err(PluginError::Usage(messages::spawn_environment_refused(
                    name, &m,
                )));
            }
            Err(TrustError::TreeUnresolved(kind)) => {
                return Err(PluginError::SpawnFailed(messages::name_with(
                    name,
                    &messages::tree_unresolved(kind),
                )));
            }
            Err(TrustError::KeyMissing { .. }) => {
                return Err(PluginError::TrustKeyMissing(name.clone()));
            }
            Err(TrustError::KeyMismatch) => {
                return Err(PluginError::TrustKeyMismatch(name.clone()));
            }
            Err(TrustError::KeyUnusable { file, why }) => {
                return Err(PluginError::TrustKeyUnusable(messages::spawn_key_unusable(
                    name, &file, &why,
                )));
            }
            Err(_) => return Err(self.untrusted(name, name.clone())),
        };
        if self.expected.get(name).is_some_and(|pin| *pin != hash) {
            return Err(PluginError::LaunchChanged(name.clone()));
        }
        Ok((hash, state))
    }
}

impl TrustGate {
    /// Write the private copy of the tree from the bytes the hash pass read, and launch from it:
    /// a program in the tree runs from the copy, and the copy is the working directory. A
    /// program outside the tree keeps its path.
    fn launch(
        &self,
        vp: &VerifiedPlugin,
        spec: &PluginSpec,
        snapshot: &Snapshot,
    ) -> Result<Launch, PluginError> {
        let failed = |f: CopyFailure| {
            let cause = match f.cause {
                Cause::Refused(why) => why.as_static().to_owned(),
                Cause::Io(kind) => kind.to_string(),
                Cause::NoHome => TrustPhrase::RunDirNoHome.as_static().to_owned(),
                Cause::NotUtf8Env(var) => messages::run_dir_env_not_utf8(var),
            };
            PluginError::SpawnFailed(messages::name_with(
                &spec.name,
                &messages::trust_io(f.what.as_static(), &cause),
            ))
        };
        let run_dir = self.run_dir.as_ref().map_err(|&cause| {
            failed(CopyFailure {
                what: TrustPhrase::RunDir,
                cause,
            })
        })?;
        let copy = RunCopy::make(run_dir, &snapshot.files, &snapshot.executable).map_err(failed)?;
        let program = match spec.program.strip_prefix(&vp.root) {
            Ok(rel) => copy.tree().join(rel),
            Err(_) => spec.program.clone(),
        };
        Ok(Launch::from_copy(program, copy))
    }
}

#[cfg(test)]
mod data_key_tests {
    use super::*;

    fn open(dir: &Path) -> cap_std::fs::Dir {
        cap_std::fs::Dir::open_ambient_dir(dir, cap_std::ambient_authority()).unwrap()
    }

    /// The store hash of a directory read in place names its canonical location, never the
    /// lock's digest, and differs from the env hash. The env hash is pinned against an
    /// independent value by the CLI test of `SLOPVAC_TRUST` (`in_place_trust.rs`).
    #[test]
    fn an_in_place_key_hashes_the_location_for_the_store_and_the_path_text_for_the_env() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("plugins/acme");
        fs::create_dir_all(&dir).unwrap();
        let opened = open(&dir);
        let key = DataKey::InPlace {
            rel: "plugins/acme",
            dir: &dir,
            opened: &opened,
        };
        let location = fs::canonicalize(&dir)
            .unwrap()
            .into_os_string()
            .into_string()
            .unwrap();

        assert_eq!(
            key.store_hash("acme").unwrap(),
            data_trust_hash_in_place("acme", &location)
        );
        assert_ne!(key.store_hash("acme").unwrap(), key.env_hash("acme"));
    }

    /// A path that no longer names the directory that the walk opened, as after a segment is
    /// swapped between the walk and the resolution, gives no location: the plugin is untrusted.
    #[test]
    fn a_location_that_names_another_directory_than_the_handle_gives_no_hash() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("acme");
        let other = tmp.path().join("other");
        fs::create_dir(&dir).unwrap();
        fs::create_dir(&other).unwrap();
        let opened = open(&other);
        let key = DataKey::InPlace {
            rel: "acme",
            dir: &dir,
            opened: &opened,
        };

        assert!(
            matches!(key.store_hash("acme"), Err(TrustError::TreeUnresolved(_))),
            "{:?}",
            key.store_hash("acme")
        );
    }
}

#[cfg(test)]
mod launch_tests {
    use super::*;
    use crate::protocol::FeatureSet;

    /// The copy a spawn runs from holds the bytes that the hash pass kept, never what the store
    /// holds when the copy is written (threat model P10). This holds for every file of the tree, not
    /// only the program.
    #[test]
    fn the_copy_holds_the_snapshot_bytes_not_the_store_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("store");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("plugin.py"), b"store bytes").unwrap();
        fs::create_dir(root.join("lib")).unwrap();
        fs::write(root.join("data.txt"), b"store data").unwrap();
        fs::write(root.join("lib").join("helper.py"), b"store helper").unwrap();
        let vp = VerifiedPlugin {
            exec: crate::extract::ExecSource::Listed,
            name: "fake".into(),
            version: None,
            source: "test".into(),
            tree: crate::extract::tree_hash_as(&root, crate::extract::ExecSource::Listed).unwrap(),
            root: root.clone(),
            manifest_digest: None,
            key_fingerprint: None,
            key_id: None,
            manifest: Vec::new(),
            runtime: Ok(None),
            in_place: None,
        };
        let spec = PluginSpec {
            name: "fake".into(),
            program: root.join("plugin.py"),
            args: Vec::new(),
            cwd: root,
            declaration: PluginDeclaration {
                network: false,
                hooks: Vec::new(),
                features: FeatureSet::default(),
            },
            path_env: "/usr/bin:/bin".into(),
            env: Vec::new(),
        };
        let store = TrustStore::open(tmp.path().join("state"));
        let gate =
            TrustGate::new(store, vec![], vec![vp.clone()]).with_run_dir(tmp.path().join("runs"));
        let snapshot = Snapshot {
            hash: vp.tree.clone(),
            files: BTreeMap::from([
                ("plugin.py".to_owned(), b"snapshot bytes".to_vec()),
                ("data.txt".to_owned(), b"snapshot data".to_vec()),
                ("lib/helper.py".to_owned(), b"snapshot helper".to_vec()),
            ]),
            executable: std::collections::HashSet::new(),
        };
        let launch = gate.launch(&vp, &spec, &snapshot).unwrap();
        assert_eq!(
            fs::read(launch.cwd().join("plugin.py")).unwrap(),
            b"snapshot bytes"
        );
        // Every other file of the tree, nested ones too, comes from the snapshot as well.
        for (rel, want) in [
            ("data.txt", &b"snapshot data"[..]),
            ("lib/helper.py", &b"snapshot helper"[..]),
        ] {
            assert_eq!(fs::read(launch.cwd().join(rel)).unwrap(), want, "{rel}");
        }
    }

    /// The `PATH` the host spawns a code plugin with on this platform passes the trust gate's
    /// environment check, so the gate records the baseline the spawn uses
    /// (plugin-protocol.md, section 11.1).
    #[test]
    fn the_platform_path_passes_the_environment_check() {
        let spec = PluginSpec {
            name: "fake".into(),
            program: PathBuf::new(),
            args: Vec::new(),
            cwd: PathBuf::new(),
            declaration: PluginDeclaration {
                network: false,
                hooks: Vec::new(),
                features: FeatureSet::default(),
            },
            path_env: crate::host::plugin_path_env(),
            env: Vec::new(),
        };
        assert!(check_environment(&spec).is_ok(), "{}", spec.path_env);
    }

    /// A missing home directory, which the per-user cache directory needs, is reported as its own
    /// cause and names no path.
    #[test]
    fn a_missing_home_directory_is_reported_as_its_own_cause() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("store");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("plugin.py"), b"pass").unwrap();
        let vp = VerifiedPlugin {
            exec: crate::extract::ExecSource::Listed,
            name: "fake".into(),
            version: None,
            source: "test".into(),
            tree: crate::extract::tree_hash_as(&root, crate::extract::ExecSource::Listed).unwrap(),
            root: root.clone(),
            manifest_digest: None,
            key_fingerprint: None,
            key_id: None,
            manifest: Vec::new(),
            runtime: Ok(None),
            in_place: None,
        };
        let spec = PluginSpec {
            name: "fake".into(),
            program: root.join("plugin.py"),
            args: Vec::new(),
            cwd: root,
            declaration: PluginDeclaration {
                network: false,
                hooks: Vec::new(),
                features: FeatureSet::default(),
            },
            path_env: "/usr/bin:/bin".into(),
            env: Vec::new(),
        };
        let store = TrustStore::open(tmp.path().join("state"));
        let mut gate = TrustGate::new(store, vec![], vec![vp.clone()]);
        gate.run_dir = absolute_run_dir(Err(cache_dir_cause(&slopvac_fs::Error::NoHomeDir)));
        let refused = gate
            .launch(
                &vp,
                &spec,
                &Snapshot {
                    hash: vp.tree.clone(),
                    files: BTreeMap::new(),
                    executable: std::collections::HashSet::new(),
                },
            )
            .unwrap_err();
        assert_eq!(
            refused.to_string(),
            "plugin failed to start: fake (preparing the plugin run directory: the home directory is not known)"
        );
    }

    #[test]
    fn debug_of_a_damaged_store_names_no_absolute_path() {
        let e = TrustError::Corrupt {
            path: PathBuf::from("/home/alice/.local/state/slopvac/trust.json").into(),
            why: "w".to_owned(),
            not_json: false,
        };
        let chain = format!("{:?}", Some(&e));
        assert!(chain.contains("<external>/trust.json"), "{chain}");
        assert!(!chain.contains("alice"), "{chain}");
    }

    #[test]
    fn a_program_outside_the_tree_shows_as_external_in_the_reported_refusal() {
        let root = Path::new("/project");
        let e = program_id(root, Path::new("/home/someone/prog"), &HashSet::new()).unwrap_err();
        let reported = crate::cause::store(root, &e).unwrap();
        assert_eq!(
            reported.to_string(),
            "program refused: `<external>/prog` lies outside the verified tree \
             and is not on the external allowlist"
        );
    }
}
