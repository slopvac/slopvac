//! The setup journal (hook wiring design, section 6.4): the per-user record of what a plugin
//! recipe wrote in one checkout, which alone proves that setup owns a file.
//!
//! # Format
//!
//! The journal of a checkout is `<state_dir>/setup-journal/<key>.json`, where `state_dir` is
//! the directory of the trust store. `key` is the lowercase hex SHA-256 of the text
//! `<device>:<inode>:<canonical path>` of the project root directory. The file is one JSON
//! object:
//!
//! - `schema_version`: `1`;
//! - `root`: the `device`, `inode` and canonical `path` of the root. A journal whose three
//!   values differ from the open root is not read, so a copied, cloned or moved checkout owns
//!   nothing;
//! - `entries`: one object per path, each with `plugin`, `harness`, `trust_hash`, `path`,
//!   `action` (`create`, `replace`, `merge`, `remove` or `unmerge`), `state` (`pending`,
//!   `done` or `abandoned`), `before` (absent as `null`, or a file identity), `staged` (the
//!   temporary file's `name` with its identity, `null` for a `remove`), `created_file`
//!   (whether setup created the file), `created_dirs` (each directory setup created, with
//!   `path`, `device` and `inode`, parents first) and `prior` (for a pending change of an
//!   owned file, the `action`, `staged` identity and `created_file` of the `done` entry it
//!   replaces, else `null`). A file identity holds `device`, `inode`, `length` and `sha256`.
//!   A `done` entry owns the file whose identity is its `staged` identity, because a rename
//!   keeps the staged file's inode.
//!
//! # Lock and sync points
//!
//! `--apply` and `--remove` take an exclusive `flock` on `<key>.lock` beside the journal before
//! they read it, and hold it until the last update. Each update rewrites the whole file through
//! [`slopvac_fs::write_atomic`], which syncs the file and its directory before the next step.

use std::fs::File;
use std::path::{Path, PathBuf};

use cap_std::ambient_authority;
use cap_std::fs::Dir;
use serde::{Deserialize, Serialize};

use crate::error::AgentsError;
use crate::messages::AgentsMessage;

/// The journal format version.
const VERSION: u32 = 1;

/// The directory under the state directory that holds the journals.
const DIR: &str = "setup-journal";

/// The identity of a project root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RootId {
    pub(crate) device: u64,
    pub(crate) inode: u64,
    pub(crate) path: String,
}

impl RootId {
    /// The journal key of the root.
    fn key(&self) -> String {
        let text = format!("{}:{}:{}", self.device, self.inode, self.path);
        slopvac_plugins::extract::TreeHash::of_bytes(text.as_bytes())
            .hex()
            .to_owned()
    }
}

/// The identity of a file: device, inode, length and SHA-256.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FileId {
    pub(crate) device: u64,
    pub(crate) inode: u64,
    pub(crate) length: u64,
    pub(crate) sha256: String,
}

impl FileId {
    /// An identity that no file has, for an entry that is not a regular file.
    pub(crate) fn unknown() -> Self {
        Self {
            device: 0,
            inode: 0,
            length: 0,
            sha256: String::new(),
        }
    }

    /// The identity of a file read as `node` with `bytes`.
    pub(crate) fn of(node: &slopvac_fs::owned::Node, bytes: &[u8]) -> Self {
        Self {
            device: node.device,
            inode: node.inode,
            length: node.len,
            sha256: slopvac_plugins::extract::TreeHash::of_bytes(bytes)
                .hex()
                .to_owned(),
        }
    }
}

/// A staged temporary file: its name and its identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StagedId {
    pub(crate) name: String,
    #[serde(flatten)]
    pub(crate) id: FileId,
}

/// A directory that setup created.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DirId {
    pub(crate) path: String,
    pub(crate) device: u64,
    pub(crate) inode: u64,
}

/// What an entry did, or does while it is pending.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Action {
    Create,
    Replace,
    Merge,
    Remove,
    Unmerge,
}

/// Where an entry stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum State {
    Pending,
    Done,
    Abandoned,
}

/// The `done` entry that a pending change of an owned file replaces, kept so that a change that
/// did not commit leaves the ownership as it was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Prior {
    pub(crate) action: Action,
    pub(crate) staged: StagedId,
    pub(crate) created_file: bool,
}

/// One journal entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Entry {
    pub(crate) plugin: String,
    pub(crate) harness: String,
    pub(crate) trust_hash: String,
    pub(crate) path: String,
    pub(crate) action: Action,
    pub(crate) state: State,
    pub(crate) before: Option<FileId>,
    pub(crate) staged: Option<StagedId>,
    pub(crate) created_file: bool,
    pub(crate) created_dirs: Vec<DirId>,
    pub(crate) prior: Option<Prior>,
}

impl Entry {
    /// Whether the entry belongs to `plugin` and `harness`.
    pub(crate) fn of(&self, plugin: &str, harness: &str) -> bool {
        self.plugin == plugin && self.harness == harness
    }

    /// The identity of the file a `done` entry owns.
    pub(crate) fn owned(&self) -> Option<&FileId> {
        match self.state {
            State::Done => self.staged.as_ref().map(|s| &s.id),
            State::Pending | State::Abandoned => None,
        }
    }

    /// Put back the `done` entry that this pending change replaced. `false` when there was none,
    /// so the caller drops the entry.
    pub(crate) fn restore_prior(&mut self) -> bool {
        let Some(prior) = self.prior.take() else {
            return false;
        };
        self.action = prior.action;
        self.staged = Some(prior.staged);
        self.created_file = prior.created_file;
        self.before = None;
        self.state = State::Done;
        true
    }
}

/// The journal of one checkout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Journal {
    schema_version: u32,
    root: RootId,
    pub(crate) entries: Vec<Entry>,
}

impl Journal {
    fn empty(root: &RootId) -> Self {
        Self {
            schema_version: VERSION,
            root: root.clone(),
            entries: Vec::new(),
        }
    }

    /// The index of the entry of `path`.
    pub(crate) fn find(&self, path: &str) -> Option<usize> {
        self.entries.iter().position(|e| e.path == path)
    }
}

/// The held lock of a journal and where the journal is written.
pub(crate) struct Held {
    /// Holds the `flock` until it is dropped.
    _lock: File,
    dir: Dir,
    name: String,
}

fn invalid(name: &str, reason: impl Into<String>) -> AgentsError {
    AgentsError::coded(&AgentsMessage::RecipeJournalInvalid {
        path: format!("{DIR}/{name}"),
        reason: reason.into(),
    })
}

/// Take the lock of the journal of `root` under `state_dir` and read the journal. A second
/// holder is `recipe-journal-busy`. A journal of another root is not read: the caller gets an
/// empty one.
pub(crate) fn open(state_dir: &Path, root: &RootId) -> Result<(Held, Journal), AgentsError> {
    let dir_path: PathBuf = state_dir.join(DIR);
    let io = |e: std::io::Error| AgentsError::io(DIR, e);
    std::fs::create_dir_all(&dir_path).map_err(io)?;
    let key = root.key();
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir_path.join(format!("{key}.lock")))
        .map_err(io)?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            return Err(AgentsError::coded(&AgentsMessage::RecipeJournalBusy));
        }
        Err(std::fs::TryLockError::Error(e)) => return Err(io(e)),
    }
    let dir = Dir::open_ambient_dir(&dir_path, ambient_authority()).map_err(io)?;
    let name = format!("{key}.json");
    let journal = match slopvac_fs::owned::read_target(&dir, name.as_ref()).map_err(io)? {
        slopvac_fs::owned::Target::Absent => Journal::empty(root),
        slopvac_fs::owned::Target::Other(_) => return Err(invalid(&name, "not a regular file")),
        slopvac_fs::owned::Target::File { bytes, .. } => {
            let read: Journal =
                serde_json::from_slice(&bytes).map_err(|e| invalid(&name, e.to_string()))?;
            if read.schema_version != VERSION {
                return Err(invalid(&name, "unknown schema_version"));
            }
            if read.root == *root {
                read
            } else {
                Journal::empty(root)
            }
        }
    };
    Ok((
        Held {
            _lock: lock,
            dir,
            name,
        },
        journal,
    ))
}

impl Held {
    /// Write `journal` in place of the journal file, synced before this returns.
    pub(crate) fn save(&self, journal: &Journal) -> Result<(), AgentsError> {
        let bytes =
            serde_json::to_vec_pretty(journal).map_err(|e| invalid(&self.name, e.to_string()))?;
        slopvac_fs::write_atomic(
            &self.dir,
            Path::new(&self.name),
            &bytes,
            slopvac_fs::WriteOptions::new(),
        )
        .map_err(|e| AgentsError::io(DIR, crate::fsx::read_failure(&e)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(inode: u64) -> RootId {
        RootId {
            device: 1,
            inode,
            path: "/p".into(),
        }
    }

    fn entry() -> Entry {
        Entry {
            plugin: "acme".into(),
            harness: "zed".into(),
            trust_hash: "sha256:00".into(),
            path: "f.md".into(),
            action: Action::Create,
            state: State::Done,
            before: None,
            staged: Some(StagedId {
                name: ".f.md.slopvac-0".into(),
                id: FileId {
                    device: 1,
                    inode: 2,
                    length: 3,
                    sha256: "ab".into(),
                },
            }),
            created_file: true,
            created_dirs: Vec::new(),
            prior: None,
        }
    }

    #[test]
    fn a_saved_journal_reads_back_and_a_second_lock_is_busy() {
        let state = tempfile::tempdir().unwrap();
        let (held, mut journal) = open(state.path(), &root(7)).unwrap();
        assert_eq!(journal.entries, Vec::new());
        journal.entries.push(entry());
        held.save(&journal).unwrap();
        let busy = open(state.path(), &root(7)).err().unwrap();
        assert_eq!(busy.code(), "recipe-journal-busy");
        drop(held);
        let (_held, read) = open(state.path(), &root(7)).unwrap();
        assert_eq!(read, journal);
    }

    #[test]
    fn a_journal_of_another_root_is_not_read() {
        let state = tempfile::tempdir().unwrap();
        let (held, mut journal) = open(state.path(), &root(7)).unwrap();
        journal.entries.push(entry());
        held.save(&journal).unwrap();
        drop(held);
        // Same key file, another root identity inside: rewrite it under the key of root 7.
        let key = root(7).key();
        let file = state.path().join(DIR).join(format!("{key}.json"));
        let text = std::fs::read_to_string(&file)
            .unwrap()
            .replace("\"inode\": 7", "\"inode\": 8");
        std::fs::write(&file, text).unwrap();
        let (_held, read) = open(state.path(), &root(7)).unwrap();
        assert_eq!(read.entries, Vec::new());
    }

    #[test]
    fn the_key_is_a_sha256_of_the_root_identity() {
        let key = root(7).key();
        assert_eq!(key.len(), 64);
        assert_ne!(key, root(8).key());
    }

    #[test]
    fn restoring_a_prior_puts_the_done_entry_back() {
        let mut e = entry();
        let done = e.clone();
        e.prior = Some(Prior {
            action: e.action,
            staged: e.staged.clone().unwrap(),
            created_file: true,
        });
        e.state = State::Pending;
        e.action = Action::Replace;
        assert!(e.restore_prior());
        assert_eq!(e, done);
        assert!(!e.restore_prior());
    }
}
