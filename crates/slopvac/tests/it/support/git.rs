//! A throwaway git repository for the installed-binary tests of the changed-line scope.
//!
//! Git reads no user or system config: the helper's own git commands get an empty global
//! config file and `GIT_CONFIG_NOSYSTEM`. The engine removes every `GIT_*` variable before
//! it runs git, so the slopvac child gets a `HOME` and XDG directories inside the temporary
//! directory instead, which hold no git config either.
#![allow(
    dead_code,
    unreachable_pub,
    reason = "shared test support: not every test binary that declares `mod support;` uses git"
)]

use slopvac_fs::fork_fence::FencedCommand as _;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;

/// Clear each of `names` that starts with `GIT_` from the environment of `command`.
///
/// A hook that runs the tests sets repository selectors (`GIT_DIR`, `GIT_INDEX_FILE`): none
/// may reach the fixture, or it would act on the real repository.
pub fn remove_git_variables(
    command: &mut Command,
    names: impl IntoIterator<Item = std::ffi::OsString>,
) {
    for name in names {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
}

/// A git work tree in a temporary directory with no `slopvac.toml` above it.
pub struct Repo {
    /// Removed with the repository.
    _dir: TempDir,
    /// Canonical path of the work tree.
    root: PathBuf,
    /// The empty global git config.
    config: PathBuf,
}

impl Repo {
    /// A new repository with an identity and no signing, or `None` when git is missing.
    pub fn new() -> Option<Self> {
        Command::new("git").arg("--version").output_fenced().ok()?;
        let dir = tempfile::tempdir_in(super::neutral_dir()).expect("tempdir");
        let base = fs::canonicalize(dir.path()).expect("canonical tempdir");
        let root = base.join("repo");
        fs::create_dir(&root).expect("create the work tree");
        for name in ["home", "cache", "config", "data", "state"] {
            fs::create_dir(base.join(name)).expect("create a private directory");
        }
        let config = base.join("gitconfig");
        fs::write(&config, "").expect("write the empty git config");
        let repo = Self {
            _dir: dir,
            root,
            config,
        };
        repo.git(&["init", "-q"]);
        for (key, value) in [
            ("user.email", "test@example.com"),
            ("user.name", "Slopvac Tests"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
            ("core.symlinks", "true"),
        ] {
            repo.git(&["config", key, value]);
        }
        Some(repo)
    }

    /// Run git in the work tree and return its trimmed standard output.
    pub fn git<S: AsRef<OsStr>>(&self, args: &[S]) -> String {
        let mut command = Command::new("git");
        remove_git_variables(&mut command, std::env::vars_os().map(|(name, _)| name));
        let output = command
            .args(args)
            .current_dir(&self.root)
            .env("GIT_CONFIG_GLOBAL", &self.config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("HOME", self.private("home"))
            .output_fenced()
            .expect("run git");
        assert!(
            output.status.success(),
            "git failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout)
            .expect("git output is UTF-8")
            .trim()
            .to_owned()
    }

    /// The canonical work tree.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `name` in the work tree.
    pub fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    /// Write `content` to `name` in the work tree, creating its directories.
    pub fn write(&self, name: &str, content: impl AsRef<[u8]>) {
        let path = self.path(name);
        fs::create_dir_all(path.parent().expect("a parent")).expect("create directories");
        fs::write(path, content).expect("write the file");
    }

    /// Stage everything, commit it and return the commit id.
    pub fn commit(&self, message: &str) -> String {
        self.git(&["add", "--all"]);
        self.git(&["commit", "-qm", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// The installed `slopvac`, run in the work tree with the private directories.
    pub fn slopvac(&self) -> assert_cmd::Command {
        let mut cmd = assert_cmd::Command::cargo_bin("slopvac").expect("binary builds");
        cmd.current_dir(&self.root)
            .env("NO_COLOR", "1")
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("GIT_CONFIG_GLOBAL", &self.config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("HOME", self.private("home"))
            .env("XDG_CACHE_HOME", self.private("cache"))
            .env("XDG_CONFIG_HOME", self.private("config"))
            .env("XDG_DATA_HOME", self.private("data"))
            .env("XDG_STATE_HOME", self.private("state"));
        for var in ["SLOPVAC_OFFLINE", "SLOPVAC_LOG", "FORCE_COLOR"] {
            cmd.env_remove(var);
        }
        cmd
    }

    /// A private directory next to the work tree.
    fn private(&self, name: &str) -> PathBuf {
        self.root
            .parent()
            .expect("the work tree has a parent")
            .join(name)
    }
}
