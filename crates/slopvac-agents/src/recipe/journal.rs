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
//! # Where the journal may live
//!
//! The state directory must resolve, links followed, to a directory outside the checkout: a
//! The state directory must resolve, links followed, to a directory outside the checkout: a
//! journal inside the checkout would prove nothing. The test compares device and inode of the
//! state directory and each directory above it with the root, so it needs no path text, and it
//! runs on the nearest existing directory before any state directory is created. The state
//! directory must belong to the user, and neither group nor others may write it.
//! `setup-journal` in it is created with mode 0700 and opened without following a
//! link; it must belong to the user and give group and others no access. The lock and the
//! journal are opened through that one directory handle, without following a link, and each
//! must be a regular file of the user that group and others cannot write. Any other state is
//! `recipe-journal-invalid`, and nothing is read or written.
//!
//! # Lock and sync points
//!
//! `--apply` and `--remove` take an exclusive `flock` on `<key>.lock` beside the journal before
//! they read it, and hold it until the last update. Each update rewrites the whole file through
//! [`slopvac_fs::write_atomic`], which syncs the file and its directory before the next step.

use std::fs::File;
use std::path::Path;

use cap_std::ambient_authority;
use cap_std::fs::Dir;
use serde::{Deserialize, Serialize};

use crate::error::AgentsError;
use crate::messages::{AgentsMessage, AgentsPhrase};
use slopvac_fs::owned::{NodeKind, Target};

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

    /// Whether the written form of the journal holds a value granted to a plugin of this
    /// process.
    pub(crate) fn discloses_granted(&self) -> bool {
        serde_json::to_string_pretty(self).map_or(true, |text| {
            slopvac_plugins::granted::name_in(&text).is_some()
        })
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

fn invalid(name: &str, reason: AgentsPhrase) -> AgentsError {
    AgentsError::coded(&AgentsMessage::RecipeJournalInvalid {
        path: format!("{DIR}/{name}"),
        reason: reason.as_static().to_owned(),
    })
}

/// The refusal of the journal directory for `reason`.
fn invalid_dir(reason: AgentsPhrase) -> AgentsError {
    AgentsError::coded(&AgentsMessage::RecipeJournalInvalid {
        path: DIR.to_owned(),
        reason: reason.as_static().to_owned(),
    })
}

/// The refusal for an error of a no-follow open that checks ownership: a link, a file of another
/// user or with a wider mode, or another OS error.
fn refused_open(e: std::io::Error, at: &Dir, name: &str) -> AgentsError {
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        return invalid_dir(AgentsPhrase::RecipeJournalWhyNotPrivate);
    }
    match slopvac_fs::owned::node_at(at, name.as_ref()) {
        Ok(Some(node)) if node.kind == NodeKind::Symlink => {
            invalid_dir(AgentsPhrase::RecipeJournalWhyLink)
        }
        Ok(Some(node)) if node.kind != NodeKind::File && node.kind != NodeKind::Dir => {
            invalid_dir(AgentsPhrase::RecipeJournalWhyNotRegular)
        }
        _ => AgentsError::io(DIR, e),
    }
}

/// Whether the directory `path`, or a directory above it, is the root: compared by device and
/// inode, so no lossy path text takes part and a link or bind mount to the checkout counts.
fn under_root(path: &Path, root: &RootId) -> std::io::Result<bool> {
    use std::os::unix::fs::MetadataExt as _;
    for dir in path.ancestors().filter(|a| !a.as_os_str().is_empty()) {
        let meta = std::fs::metadata(dir)?;
        if (meta.dev(), meta.ino()) == (root.device, root.inode) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The nearest directory of `path` or above it that exists, resolved.
fn existing_ancestor(path: &Path) -> std::io::Result<std::path::PathBuf> {
    let path = std::path::absolute(path)?;
    for dir in path.ancestors() {
        match std::fs::canonicalize(dir) {
            Ok(found) => return Ok(found),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Err(std::io::ErrorKind::NotFound.into())
}

/// Open the journal directory under `state_dir`: private per-user state outside the checkout
/// of `root`. `state_dir` is created when absent, only after its nearest existing directory is
/// found outside the root. It must resolve to a directory outside the root that belongs to the
/// user and that neither group nor others can write; `setup-journal` in it must be a
/// directory, not a link, of the user with no access for group or others.
fn open_dir(state_dir: &Path, root: &RootId) -> Result<Dir, AgentsError> {
    use std::os::unix::fs::DirBuilderExt as _;
    let io = |e: std::io::Error| AgentsError::io(DIR, e);
    let in_checkout = || invalid_dir(AgentsPhrase::RecipeJournalWhyInCheckout);
    if under_root(&existing_ancestor(state_dir).map_err(io)?, root).map_err(io)? {
        return Err(in_checkout());
    }
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(state_dir)
        .map_err(io)?;
    let canonical = std::fs::canonicalize(state_dir).map_err(io)?;
    let state = Dir::open_ambient_dir(&canonical, ambient_authority()).map_err(io)?;
    if under_root(&canonical, root).map_err(io)? {
        return Err(in_checkout());
    }
    let node = slopvac_fs::owned::dir_node(&state).map_err(io)?;
    // Group write would let a member rename `setup-journal` away, so two opens could lock
    // two directories.
    if !node.owned_by_user() || node.mode & 0o022 != 0 {
        return Err(invalid_dir(AgentsPhrase::RecipeJournalWhyNotPrivate));
    }
    slopvac_fs::owned::open_private_dir(&state, DIR.as_ref())
        .map_err(|e| refused_open(e, &state, DIR))
}

/// Take the lock of the journal of `root` under `state_dir` and read the journal. The lock and
/// the journal are opened through one handle of the journal directory, which [`open_dir`]
/// checks. A second holder is `recipe-journal-busy`. A journal whose bytes hold a value granted
/// to a plugin of this process is refused, `recipe-path-refused`, before it is parsed. A
/// journal of another root is not read: the caller gets an empty one.
pub(crate) fn open(state_dir: &Path, root: &RootId) -> Result<(Held, Journal), AgentsError> {
    let io = |e: std::io::Error| AgentsError::io(DIR, e);
    let dir = open_dir(state_dir, root)?;
    let key = root.key();
    let lock_name = format!("{key}.lock");
    let lock = slopvac_fs::owned::open_lock_file(&dir, lock_name.as_ref())
        .map_err(|e| refused_open(e, &dir, &lock_name))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            return Err(AgentsError::coded(&AgentsMessage::RecipeJournalBusy));
        }
        Err(std::fs::TryLockError::Error(e)) => return Err(io(e)),
    }
    let name = format!("{key}.json");
    let journal = match slopvac_fs::owned::read_target(&dir, name.as_ref()).map_err(io)? {
        Target::Absent => Journal::empty(root),
        Target::Other(node) if node.kind == NodeKind::Symlink => {
            return Err(invalid(&name, AgentsPhrase::RecipeJournalWhyLink));
        }
        Target::Other(_) => {
            return Err(invalid(&name, AgentsPhrase::RecipeJournalWhyNotRegular));
        }
        Target::File { node, .. } if !node.owned_by_user() || node.mode & 0o022 != 0 => {
            return Err(invalid(&name, AgentsPhrase::RecipeJournalWhyNotPrivate));
        }
        Target::File { bytes, .. } => {
            // The bytes read, before parsing drops a member it does not know or a journal of
            // another root is replaced by an empty one: a journal that holds a value granted
            // to a plugin of this process is refused before any change (config.md, section
            // 1.3.1).
            if slopvac_plugins::granted::name_in_bytes(&bytes).is_some() {
                return Err(super::apply::refused(".", super::policy::Refusal::Granted));
            }
            let read: Journal = serde_json::from_slice(&bytes)
                .map_err(|_| invalid(&name, AgentsPhrase::RecipeJournalWhyMalformed))?;
            if read.schema_version != VERSION {
                return Err(invalid(&name, AgentsPhrase::RecipeJournalWhySchema));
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
    /// Write `journal` in place of the journal file, synced before this returns. A journal
    /// whose bytes hold a value granted to a plugin of this process is not written: the
    /// command refuses one before any change ([`Journal::discloses_granted`]), so this is the
    /// last check of the bytes that reach the disk.
    pub(crate) fn save(&self, journal: &Journal) -> Result<(), AgentsError> {
        let bytes = serde_json::to_vec_pretty(journal)
            .map_err(|_| invalid(&self.name, AgentsPhrase::RecipeJournalWhyMalformed))?;
        if slopvac_plugins::granted::name_in(&String::from_utf8_lossy(&bytes)).is_some() {
            return Err(invalid(&self.name, AgentsPhrase::RecipeWhyGranted));
        }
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

    fn code(r: Result<(Held, Journal), AgentsError>) -> String {
        r.err().map_or_default(|e| e.code().to_owned())
    }

    /// The identity of the directory `path` as a root.
    fn real_root(path: &Path) -> RootId {
        use std::os::unix::fs::MetadataExt as _;
        let meta = std::fs::metadata(path).unwrap();
        RootId {
            device: meta.dev(),
            inode: meta.ino(),
            path: std::fs::canonicalize(path)
                .unwrap()
                .to_string_lossy()
                .into_owned(),
        }
    }

    #[test]
    fn a_state_directory_inside_the_checkout_is_refused() {
        let scratch = tempfile::tempdir().unwrap();
        let checkout = std::fs::canonicalize(scratch.path()).unwrap();
        let root = real_root(&checkout);
        // Reached through a link from outside too: the check reads the resolved directory.
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(checkout.join("state")).unwrap();
        std::os::unix::fs::symlink(checkout.join("state"), outside.path().join("via")).unwrap();
        for state in [checkout.join("state"), outside.path().join("via")] {
            assert_eq!(code(open(&state, &root)), "recipe-journal-invalid");
        }
        assert!(!checkout.join("state").join(DIR).exists());
    }

    /// Review P1: a checkout whose name is not UTF-8. Its lossy path text differs from the
    /// resolved state path, so only the identity test finds the state directory inside it, and
    /// nothing is created there. A file system that refuses such a name, as APFS does with
    /// `EILSEQ`, can hold no such checkout, so the test skips there and says so.
    #[test]
    fn a_state_directory_inside_a_checkout_with_a_non_utf8_name_is_refused() {
        use std::os::unix::ffi::OsStrExt as _;
        let scratch = tempfile::tempdir().unwrap();
        let checkout = scratch
            .path()
            .join(std::ffi::OsStr::from_bytes(b"repo-\xFF"));
        match std::fs::create_dir(&checkout) {
            Ok(()) => {}
            Err(e) if e.raw_os_error() == Some(rustix::io::Errno::ILSEQ.raw_os_error()) => {
                eprintln!("skipped: this file system refuses a name that is not UTF-8 ({e})");
                return;
            }
            Err(e) => panic!("create the checkout: {e}"),
        }
        let root = real_root(&checkout);
        let state = checkout.join("state").join("slopvac");
        assert_eq!(code(open(&state, &root)), "recipe-journal-invalid");
        assert!(!checkout.join("state").exists());
    }

    /// Review P2: the state directory alone, with no journal directory, lock or journal in it.
    /// Group write refuses it, whatever the journal directory's own mode.
    #[test]
    fn a_state_directory_that_its_group_can_write_is_refused() {
        use std::os::unix::fs::PermissionsExt as _;
        let scratch = tempfile::tempdir().unwrap();
        let state = scratch.path().join("state");
        std::fs::create_dir(&state).unwrap();
        let mode = |m| std::fs::set_permissions(&state, std::fs::Permissions::from_mode(m));
        mode(0o770).unwrap();
        assert_eq!(code(open(&state, &root(7))), "recipe-journal-invalid");
        assert!(!state.join(DIR).exists());
        std::fs::create_dir(state.join(DIR)).unwrap();
        std::fs::set_permissions(state.join(DIR), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(code(open(&state, &root(7))), "recipe-journal-invalid");
        mode(0o755).unwrap();
        assert!(open(&state, &root(7)).is_ok());
    }

    #[test]
    fn a_journal_directory_that_is_a_link_or_not_private_is_refused() {
        use std::os::unix::fs::PermissionsExt as _;
        let state = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), state.path().join(DIR)).unwrap();
        assert_eq!(code(open(state.path(), &root(7))), "recipe-journal-invalid");
        assert_eq!(std::fs::read_dir(elsewhere.path()).unwrap().count(), 0);
        std::fs::remove_file(state.path().join(DIR)).unwrap();
        std::fs::create_dir(state.path().join(DIR)).unwrap();
        std::fs::set_permissions(
            state.path().join(DIR),
            std::fs::Permissions::from_mode(0o770),
        )
        .unwrap();
        assert_eq!(code(open(state.path(), &root(7))), "recipe-journal-invalid");
        std::fs::set_permissions(
            state.path().join(DIR),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        assert!(open(state.path(), &root(7)).is_ok());
    }

    #[test]
    fn a_lock_or_journal_that_is_a_link_or_writable_by_others_is_refused() {
        use std::os::unix::fs::PermissionsExt as _;
        let state = tempfile::tempdir().unwrap();
        let (held, journal) = open(state.path(), &root(7)).unwrap();
        held.save(&journal).unwrap();
        drop(held);
        let dir = state.path().join(DIR);
        let key = root(7).key();
        let elsewhere = tempfile::tempdir().unwrap();
        for file in [format!("{key}.lock"), format!("{key}.json")] {
            let path = dir.join(&file);
            let kept = dir.join("kept");
            std::fs::rename(&path, &kept).unwrap();
            std::os::unix::fs::symlink(elsewhere.path().join("x"), &path).unwrap();
            assert_eq!(code(open(state.path(), &root(7))), "recipe-journal-invalid");
            assert!(!elsewhere.path().join("x").exists(), "{file}");
            std::fs::remove_file(&path).unwrap();
            std::fs::rename(&kept, &path).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666)).unwrap();
            assert_eq!(code(open(state.path(), &root(7))), "recipe-journal-invalid");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
            assert!(open(state.path(), &root(7)).is_ok(), "{file}");
        }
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
