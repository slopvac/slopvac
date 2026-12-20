//! The private copy of the body that `gh` reads in an unattended run.
//!
//! The file the user named is an output, and anyone who can write there can replace it after the
//! slot of the rate limit is taken. `gh` reads this copy instead: a file that only this run
//! creates, owner-only, in a directory of its own under the per-user cache, removed on drop.

use std::fs::{DirBuilder, OpenOptions};
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use slopvac_messages::Catalog as _;

use super::messages::{ReportError, ReportPhrase, phrase};
use crate::env::Env;
use crate::errors::CliError;

/// A body file that only this run can write, removed with its directory when dropped.
pub(super) struct PrivateBody {
    _dir: tempfile::TempDir,
    path: PathBuf,
}

impl PrivateBody {
    /// Write `body` to a new file in a new directory under the cache directory of `env`.
    ///
    /// # Errors
    /// `report-body-file` when the cache directory is unknown or a file cannot be made there.
    pub(super) fn create(env: &dyn Env, body: &str) -> Result<Self, CliError> {
        let fail = |why: ReportPhrase, e: &dyn std::fmt::Display| {
            tracing::debug!(error = %e, "the private body file cannot be made");
            CliError::from(ReportError::BodyFile {
                reason: phrase(why),
            })
        };
        let lookup = |name: &str| env.lookup(name);
        let base =
            slopvac_fs::cache_dir_with(&lookup, &std::env::home_dir).map_err(|e| match e {
                // The variable is named, so the user can fix it; its value never is.
                slopvac_fs::Error::NotUtf8Env { .. } => {
                    tracing::debug!(error = %e, "the private body file cannot be made");
                    let error = ReportError::BodyFile {
                        reason: crate::cli_messages::IoMessage::dir_failed(&e),
                    };
                    CliError::escaping(error.code(), &slopvac_messages::render(&error))
                }
                _ => fail(ReportPhrase::BodyFileCreate, &e),
            })?;
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&base)
            .map_err(|e| fail(ReportPhrase::BodyFileCreate, &e))?;
        let dir = tempfile::Builder::new()
            .prefix("report-")
            .tempdir_in(&base)
            .map_err(|e| fail(ReportPhrase::BodyFileCreate, &e))?;
        // The directory is owner-only whatever the umask and the `tempfile` version.
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))
            .map_err(|e| fail(ReportPhrase::BodyFileCreate, &e))?;
        let path = dir.path().join("body.md");
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|e| fail(ReportPhrase::BodyFileCreate, &e))?;
        file.write_all(body.as_bytes())
            .map_err(|e| fail(ReportPhrase::BodyFileWrite, &e))?;
        Ok(Self { _dir: dir, path })
    }

    /// The path `gh` is given.
    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}
