//! Environment access behind a trait, so tests need no process-wide mutation.

use std::collections::HashMap;
use std::io::IsTerminal;

/// Read-only view of the process environment and terminal state.
pub trait Env {
    /// The value of a variable, or `None` when unset or not Unicode.
    fn var(&self, name: &str) -> Option<String>;
    /// The value of a variable as the operating system holds it, so a value of invalid UTF-8
    /// shows. `None` when unset.
    fn var_os(&self, name: &str) -> Option<std::ffi::OsString> {
        self.var(name).map(Into::into)
    }
    /// Whether standard output is a terminal.
    fn stdout_is_terminal(&self) -> bool;
    /// Whether a variable is set, to any value. A value that is not Unicode counts as set,
    /// which [`Env::var`] cannot show.
    fn var_is_set(&self, name: &str) -> bool {
        self.var(name).is_some()
    }
    /// The home directory of the account, which the per-user directories fall back to when
    /// `HOME` is unset or empty. `None` when it is not known.
    fn home_dir(&self) -> Option<std::path::PathBuf> {
        std::env::home_dir()
    }
}

/// The real process environment.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemEnv;

impl Env for SystemEnv {
    fn var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }

    fn var_os(&self, name: &str) -> Option<std::ffi::OsString> {
        std::env::var_os(name)
    }

    fn var_is_set(&self, name: &str) -> bool {
        std::env::var_os(name).is_some()
    }

    fn stdout_is_terminal(&self) -> bool {
        std::io::stdout().is_terminal()
    }
}

/// A fixed environment for tests.
#[derive(Debug, Clone, Default)]
pub struct MapEnv {
    /// Variables to expose.
    pub vars: HashMap<String, String>,
    /// What `stdout_is_terminal` reports.
    pub terminal: bool,
}

impl MapEnv {
    /// Build an environment from name and value pairs.
    #[must_use]
    pub fn new(vars: &[(&str, &str)], terminal: bool) -> Self {
        Self {
            vars: vars
                .iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect(),
            terminal,
        }
    }
}

impl Env for MapEnv {
    fn var(&self, name: &str) -> Option<String> {
        self.vars.get(name).cloned()
    }

    fn stdout_is_terminal(&self) -> bool {
        self.terminal
    }

    /// A fixed environment knows no account, so only its own `HOME` names a home directory.
    fn home_dir(&self) -> Option<std::path::PathBuf> {
        None
    }
}
