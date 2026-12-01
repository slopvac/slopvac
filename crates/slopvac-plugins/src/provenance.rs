//! The lock provenance floor (plugins.md, section 7; threat model, section 5.3).
//!
//! A signature binds an artifact to a registry host and namespace, not to a plugin id. A lock
//! edit could therefore point an id that was locked from a signed OCI source at an unsigned git,
//! archive or path source, and `plugins trust` would record the hash of a tree that no publisher
//! signed. The floor closes that path on this machine: once `plugins sync` has verified the
//! signature of an id in a project, or `plugins update` has moved it to a version whose
//! signature it verified, the per-user record keeps the id's source kind, registry host,
//! namespace and signing key. `plugins sync` and `plugins trust` then refuse a lock entry for
//! that id that records no signature, has a source of another kind, or names another registry
//! host or namespace, unless the user passes `--allow-provenance-downgrade`.
//!
//! The record is one private file in the per-user state directory, next to the trust store,
//! keyed by the canonical project root and the plugin id. It records no trust. A machine or a
//! clone that never synced the id has no floor, and a process of the same user can edit the
//! record (threat model, R6).

use std::fs::{DirBuilder, File, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use cap_std::fs::Dir;
use serde::{Deserialize, Serialize};
use slopvac_fs::{InputKind, WriteOptions};
use thiserror::Error;

use crate::lock::{LockedPack, PackId, SourceKind};
use crate::messages::provenance::{self as messages, ProvenancePhrase};
use crate::oci::Reference;

/// The file name of the record in the state directory.
pub const FILE_NAME: &str = "provenance.json";
/// The guard lock beside the record.
const LOCK_NAME: &str = "provenance.lock";
/// The largest record the reader accepts.
const MAX_BYTES: u64 = 1 << 20;
/// The version this build reads and writes.
const SCHEMA_VERSION: u32 = 1;
/// The source kind that a floor records. Only an OCI source carries a signature.
const OCI: &str = "oci";

/// Errors of the provenance floor.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ProvenanceError {
    /// A lock entry no longer meets the floor that a verified signature set for its id.
    #[error("{}", messages::downgrade(.id.as_str(), .origin, .change))]
    Downgrade {
        /// The plugin id.
        id: PackId,
        /// The registry host and namespace of the floor, as `<registry>/<namespace>`.
        origin: String,
        /// How the lock entry changed, as a sentence from the catalog.
        change: String,
    },
    /// The record is unreadable or invalid. It is never treated as empty. The text names the
    /// file as `<external>/<file name>`, because the record is outside every project.
    #[error("{}", messages::damaged(&slopvac_fs::display_external(.path), .why))]
    Damaged {
        /// The file.
        path: PathBuf,
        /// What is wrong, as a fixed phrase that quotes nothing from the file.
        why: &'static str,
    },
    /// A file system operation failed.
    #[error("{}", messages::io(.what, &.source.to_string()))]
    Io {
        /// The operation, as a fixed phrase.
        what: &'static str,
        /// The cause, whose text names no path.
        #[source]
        source: io::Error,
    },
}

/// The floor of one plugin id in one project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Floor {
    /// The canonical path of the project root.
    pub project: String,
    /// The plugin id.
    pub id: String,
    /// The source kind of the verified entry: always `oci`.
    pub source_kind: String,
    /// The registry host of the verified entry.
    pub registry: String,
    /// The namespace of the verified entry.
    pub namespace: String,
    /// The key id of the signature that verified.
    pub key_id: String,
}

impl Floor {
    /// The registry host and namespace, as the refusal shows them.
    fn origin(&self) -> String {
        format!("{}/{}", self.registry, self.namespace)
    }
}

/// The file as it is stored.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordFile {
    schema_version: u32,
    #[serde(default)]
    floors: Vec<Floor>,
}

impl Default for RecordFile {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            floors: Vec::new(),
        }
    }
}

/// The registry host and namespace of an OCI source.
fn oci_origin(text: &str) -> Result<(String, String), crate::oci::OciError> {
    let reference = Reference::parse(text.strip_prefix("oci://").unwrap_or(text))?;
    let namespace = reference.repository.split('/').next().unwrap_or_default();
    Ok((reference.registry.clone(), namespace.to_owned()))
}

/// The change of `pack` that breaks `floor`, or `None` when the entry meets it.
fn change(floor: &Floor, pack: &LockedPack) -> Option<String> {
    let kind = pack.source.kind();
    let SourceKind::Oci(text) = kind else {
        return Some(messages::kind_changed(kind.name()));
    };
    if pack.signature.is_none() {
        return Some(ProvenancePhrase::SignatureDropped.as_static().to_owned());
    }
    match oci_origin(text) {
        Ok((registry, namespace)) if registry == floor.registry && namespace == floor.namespace => {
            None
        }
        Ok((registry, namespace)) => {
            Some(messages::origin_changed(&format!("{registry}/{namespace}")))
        }
        // A source that does not parse cannot be shown to meet the floor, so it fails closed.
        Err(_) => Some(messages::origin_changed(&crate::oci::redact_url(text))),
    }
}

/// The floor that `pack` sets in `project`: a signed OCI entry whose source parses. Sync and
/// update verified the signature of every entry they pass here, so its source parsed there.
fn floor_of(project: &str, pack: &LockedPack) -> Option<Floor> {
    let signature = pack.signature.as_ref()?;
    let SourceKind::Oci(text) = pack.source.kind() else {
        return None;
    };
    let Ok((registry, namespace)) = oci_origin(text) else {
        return None;
    };
    Some(Floor {
        project: project.to_owned(),
        id: pack.id.as_str().to_owned(),
        source_kind: OCI.to_owned(),
        registry,
        namespace,
        key_id: signature.key_id.as_str().to_owned(),
    })
}

/// The canonical project root, as the record keys it. A root that does not resolve, or is not
/// UTF-8, fails closed.
fn project_key(project_root: &Path) -> Result<String, ProvenanceError> {
    let io = |source| ProvenanceError::Io {
        what: ProvenancePhrase::Project.as_static(),
        source,
    };
    std::fs::canonicalize(project_root)
        .map_err(io)?
        .into_os_string()
        .into_string()
        .map_err(|_| io(io::Error::from(io::ErrorKind::InvalidData)))
}

/// The per-user provenance record.
#[derive(Debug, Clone)]
pub struct ProvenanceStore {
    dir: PathBuf,
}

impl ProvenanceStore {
    /// The record in `dir`, the user's state directory. Nothing is created until a write.
    #[must_use]
    pub fn open(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    fn path(&self) -> PathBuf {
        self.dir.join(FILE_NAME)
    }

    fn damaged(&self, why: ProvenancePhrase) -> ProvenanceError {
        ProvenanceError::Damaged {
            path: self.path(),
            why: why.as_static(),
        }
    }

    /// Parse the bytes of the record.
    fn parse(&self, raw: &[u8]) -> Result<RecordFile, ProvenanceError> {
        let file: RecordFile =
            serde_json::from_slice(raw).map_err(|_| self.damaged(ProvenancePhrase::Invalid))?;
        if file.schema_version != SCHEMA_VERSION {
            return Err(self.damaged(ProvenancePhrase::Schema));
        }
        Ok(file)
    }

    /// The outcome of a read: the bytes, `None` for a missing file, or the failure.
    fn classify(
        &self,
        read: slopvac_fs::Result<Vec<u8>>,
    ) -> Result<Option<Vec<u8>>, ProvenanceError> {
        match read {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) => match e.input_kind() {
                Some(InputKind::NotFound) => Ok(None),
                Some(InputKind::TooLarge) => Err(self.damaged(ProvenancePhrase::OverCap)),
                Some(InputKind::Symlink | InputKind::NotRegular | InputKind::MultiplyLinked) => {
                    Err(self.damaged(ProvenancePhrase::NotRegular))
                }
                _ => Err(ProvenanceError::Io {
                    what: ProvenancePhrase::Read.as_static(),
                    source: io::Error::other(e.to_string()),
                }),
            },
        }
    }

    /// The record, or an empty one when no file exists. Creates nothing and takes no lock.
    fn read(&self) -> Result<RecordFile, ProvenanceError> {
        let opts = slopvac_fs::ReadOptions::new().reject_multiply_linked(true);
        let read = slopvac_fs::read_capped_regular(&self.path(), MAX_BYTES, opts);
        match self.classify(read)? {
            Some(bytes) => self.parse(&bytes),
            None => Ok(RecordFile::default()),
        }
    }

    /// Every floor of every project, in the order the record holds them.
    ///
    /// # Errors
    /// [`ProvenanceError::Damaged`] for a damaged record, and [`ProvenanceError::Io`] when it
    /// cannot be read.
    pub fn floors(&self) -> Result<Vec<Floor>, ProvenanceError> {
        Ok(self.read()?.floors)
    }

    /// Check each of `packs`, the entries of the lock of the project at `project_root`, against
    /// the floors of that project. Reads the record only: it creates and writes nothing.
    ///
    /// # Errors
    /// [`ProvenanceError::Downgrade`] for the first entry, in the order of `packs`, that records
    /// no signature, has a source other than OCI, or names another registry host or namespace
    /// than its floor. [`ProvenanceError::Damaged`] or [`ProvenanceError::Io`] when the record
    /// cannot be used.
    pub fn check<'p>(
        &self,
        project_root: &Path,
        packs: impl IntoIterator<Item = &'p LockedPack>,
    ) -> Result<(), ProvenanceError> {
        let file = self.read()?;
        if file.floors.is_empty() {
            return Ok(());
        }
        let project = project_key(project_root)?;
        for pack in packs {
            let floor = file
                .floors
                .iter()
                .find(|f| f.project == project && f.id == pack.id.as_str());
            if let Some(floor) = floor
                && let Some(change) = change(floor, pack)
            {
                return Err(ProvenanceError::Downgrade {
                    id: pack.id.clone(),
                    origin: floor.origin(),
                    change,
                });
            }
        }
        Ok(())
    }

    /// Record the floor that each signed OCI entry of `packs` sets in the project at
    /// `project_root`, replacing the id's earlier floor. A caller passes only entries whose
    /// signature it verified. With `accept_downgrade`, the floor of an id whose entry is not a
    /// signed OCI entry is removed. Nothing is written when nothing changes.
    ///
    /// # Errors
    /// [`ProvenanceError::Damaged`] for a damaged record, which is left as it is, and
    /// [`ProvenanceError::Io`] when the record cannot be locked, read or written.
    pub fn record<'p>(
        &self,
        project_root: &Path,
        packs: impl IntoIterator<Item = &'p LockedPack>,
        accept_downgrade: bool,
    ) -> Result<(), ProvenanceError> {
        let project = project_key(project_root)?;
        let mut set = Vec::new();
        let mut cleared = Vec::new();
        for pack in packs {
            match floor_of(&project, pack) {
                Some(floor) => set.push(floor),
                None if accept_downgrade => cleared.push(pack.id.as_str().to_owned()),
                None => {}
            }
        }
        if set.is_empty() && cleared.is_empty() {
            return Ok(());
        }
        let (dir, _guard) = self.lock()?;
        let seen = self.classify(slopvac_fs::read_capped_regular_in(
            &dir,
            Path::new(FILE_NAME),
            MAX_BYTES,
        ))?;
        let mut file = match &seen {
            Some(bytes) => self.parse(bytes)?,
            None => RecordFile::default(),
        };
        let before = file.floors.clone();
        file.floors.retain(|f| {
            f.project != project || !(cleared.contains(&f.id) || set.iter().any(|s| s.id == f.id))
        });
        file.floors.extend(set);
        file.floors
            .sort_by(|a, b| (&a.project, &a.id).cmp(&(&b.project, &b.id)));
        if seen.is_some() && file.floors == before {
            return Ok(());
        }
        if seen.is_none() && file.floors.is_empty() {
            return Ok(());
        }
        let write = |source| ProvenanceError::Io {
            what: ProvenancePhrase::Write.as_static(),
            source,
        };
        let mut bytes = serde_json::to_vec_pretty(&file).map_err(|e| write(io::Error::other(e)))?;
        bytes.push(b'\n');
        if bytes.len() as u64 > MAX_BYTES {
            return Err(self.damaged(ProvenancePhrase::OverCap));
        }
        slopvac_fs::write_atomic(
            &dir,
            Path::new(FILE_NAME),
            &bytes,
            WriteOptions::new().forced_mode(0o600),
        )
        .map_err(|e| write(io::Error::other(e.to_string())))
    }

    /// Create the state directory, open it and take the exclusive guard lock, which is released
    /// when the returned file drops.
    fn lock(&self) -> Result<(Dir, File), ProvenanceError> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)
            .map_err(|source| ProvenanceError::Io {
                what: ProvenancePhrase::CreateDir.as_static(),
                source,
            })?;
        let lock_failed = |source| ProvenanceError::Io {
            what: ProvenancePhrase::Lock.as_static(),
            source,
        };
        let guard = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(self.dir.join(LOCK_NAME))
            .map_err(lock_failed)?;
        guard.lock().map_err(lock_failed)?;
        let dir =
            Dir::open_ambient_dir(&self.dir, cap_std::ambient_authority()).map_err(|source| {
                ProvenanceError::Io {
                    what: ProvenancePhrase::CreateDir.as_static(),
                    source,
                }
            })?;
        Ok((dir, guard))
    }
}
