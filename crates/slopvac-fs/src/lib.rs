//! Filesystem and path primitives that every crate shares: normalise, display, redact, locate,
//! find a program in trusted `PATH` directories, read within a cap, write atomically, and start
//! a child process behind the fork fence that keeps it from an executable file being written.
//!
//! The crate is a leaf. It knows no slopvac domain types and depends only on the standard
//! library, `cap-std`, `cap-fs-ext`, `etcetera`, `rustix` and `thiserror`. It targets Unix; 3.0
//! has no Windows support.
//!
//! Its one `unsafe` module reads a macOS access control list through the open descriptor; see
//! [`acl`].
//!
//! # Threat model
//!
//! Repository content is hostile. The confined readers and writers refuse symlinks, special
//! files and escapes that the content of the tree can plant. A concurrent local writer is
//! actor T6 of the threat model, only partly in scope: a same-user process that can write to
//! the directories involved while an operation runs can swap the destination or its parent, or
//! replace a temporary name. A staged file is compared with its name before it replaces the
//! destination, and a mismatch fails the write. That narrows the window but does not close it
//! (residual risk R6).
//!
//! # Directories are UTF-8 only
//!
//! The per-user directory functions reject an environment variable that is not valid UTF-8 with
//! an error. Their rules follow the XDG base directory specification, but they are not an
//! equivalent of `etcetera`.

pub mod acl;
mod dirs;
mod error;
#[cfg(any(test, feature = "test-support"))]
pub mod fault;
pub mod fork_fence;
mod io;
pub mod owned;
mod path;
mod read;
mod trusted_path;
mod walk;

pub use dirs::{
    CACHE_DIR_VAR, DirKind, HomeFallback, Lookup, ResolvedDir, cache_dir, cache_dir_with,
    config_dir, config_dir_with, data_dir, data_dir_with, home_dir, resolve_dir_with, state_dir,
    state_dir_with,
};
pub use error::{Error, InputKind, Op, Reason, Result};
pub use io::{
    FileIdentity, MAX_DOCUMENT_BYTES, WriteOptions, is_symlink_loop, read_capped, read_text_capped,
    same_file, stat_following_in, sync_dir_at, write_atomic, write_atomic_if, write_atomic_with,
};
pub use path::{
    EXTERNAL, MAX_LINKS, Stepwise, display_external, display_physical, display_under_root,
    lexical_normalize, resolve_physical, resolve_stepwise, resolve_stepwise_existing,
};
pub use read::{
    ReadOptions, read_capped_regular, read_capped_regular_in, read_capped_regular_in_with,
    read_capped_regular_nofollow_to_string, read_capped_regular_to_string,
    read_capped_regular_to_string_in, read_regular_prefix,
};
pub use trusted_path::{DirRefusal, find_trusted, find_trusted_outside, trusted_dir};
pub use walk::{ProseKind, VCS_DIRS, walk_admits};
