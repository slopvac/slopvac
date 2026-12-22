//! A private `HOME` and XDG tree for one `slopvac` run.
//!
//! `slopvac migrate` records its backups under the cache directory, and other commands read the
//! state, config and data directories. A test that inherits the runner's variables shares that
//! state with every other test. [`TestHome`] gives each test its own tree, removed on drop, so
//! one test's records can never reach another.

use std::path::{Path, PathBuf};

pub(crate) struct TestHome(tempfile::TempDir);

impl TestHome {
    /// # Errors
    ///
    /// Returns the error from creating the temporary directory.
    pub(crate) fn new() -> std::io::Result<Self> {
        tempfile::tempdir().map(Self)
    }

    pub(crate) fn path(&self) -> &Path {
        self.0.path()
    }

    /// Every variable that locates a directory the binary may write: `HOME`, the four XDG
    /// roots and `SLOPVAC_CACHE_DIR`, which takes precedence over `XDG_CACHE_HOME`.
    pub(crate) fn vars(&self) -> [(&'static str, PathBuf); 6] {
        let root = self.path();
        [
            ("HOME", root.to_path_buf()),
            ("SLOPVAC_CACHE_DIR", root.join("cache")),
            ("XDG_CACHE_HOME", root.join("cache")),
            ("XDG_CONFIG_HOME", root.join("config")),
            ("XDG_DATA_HOME", root.join("data")),
            ("XDG_STATE_HOME", root.join("state")),
        ]
    }

    /// `cmd` with those variables set.
    #[allow(dead_code, reason = "a test binary may run only assert_cmd commands")]
    pub(crate) fn snapbox(&self, mut cmd: snapbox::cmd::Command) -> snapbox::cmd::Command {
        for (name, value) in self.vars() {
            cmd = cmd.env(name, value);
        }
        cmd
    }
}
