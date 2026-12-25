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
    /// The value of a variable as a `Result`, the way [`std::env::var`] gives it: a value that
    /// is not Unicode is [`std::env::VarError::NotUnicode`], not unset. The per-user directory
    /// functions of `slopvac-fs` take this lookup, so that a non-UTF-8 value fails with an
    /// error that names the variable and never falls back to another directory.
    ///
    /// # Errors
    /// `NotPresent` when the variable is unset, `NotUnicode` when its value is not UTF-8.
    fn lookup(&self, name: &str) -> Result<String, std::env::VarError> {
        self.var_os(name)
            .ok_or(std::env::VarError::NotPresent)?
            .into_string()
            .map_err(std::env::VarError::NotUnicode)
    }
    /// Whether standard output is a terminal.
    fn stdout_is_terminal(&self) -> bool;
    /// The width in columns that output laid out for a terminal fits: `COLUMNS` when it is a
    /// positive whole number, else 80. The real environment asks the terminal on standard
    /// output for its size before it falls back to 80.
    fn terminal_width(&self) -> u16 {
        columns(self).unwrap_or(slopvac_report::DEFAULT_WIDTH)
    }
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
    /// The monotonic clock that the extraction deadline of a binary container reads: the
    /// system clock, unless a test supplies one.
    fn clock(&self) -> &'static dyn slopvac_extract::Clock {
        &slopvac_extract::SystemClock
    }
}

/// The per-user directory `kind` as every command resolves it: the variables of `env`, and the
/// account home of [`Env::home_dir`] when `HOME` is unset or empty. Reads no file and opens no
/// connection.
///
/// # Errors
/// As [`slopvac_fs::resolve_dir_with`]: a variable that is not Unicode, or no home at all.
pub fn user_dir(
    env: &dyn Env,
    kind: slopvac_fs::DirKind,
) -> slopvac_fs::Result<slopvac_fs::ResolvedDir> {
    let lookup = |name: &str| env.lookup(name);
    let home = || env.home_dir();
    slopvac_fs::resolve_dir_with(kind, &lookup, &home)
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

    fn terminal_width(&self) -> u16 {
        columns(self)
            .or_else(stdout_columns)
            .unwrap_or(slopvac_report::DEFAULT_WIDTH)
    }
}

/// `COLUMNS`, when it is a whole number from 1 to 65535.
fn columns(env: &(impl Env + ?Sized)) -> Option<u16> {
    env.var("COLUMNS")?
        .trim()
        .parse::<u16>()
        .ok()
        .filter(|width| *width > 0)
}

/// The width of the terminal on standard output, when it is one and reports a width.
#[cfg(unix)]
fn stdout_columns() -> Option<u16> {
    let stdout = std::io::stdout();
    if !stdout.is_terminal() {
        return None;
    }
    let size = rustix::termios::tcgetwinsize(&stdout).ok()?;
    Some(size.ws_col).filter(|width| *width > 0)
}

/// Only Unix builds can ask the terminal for its size.
#[cfg(not(unix))]
fn stdout_columns() -> Option<u16> {
    None
}

/// A fixed environment for tests.
#[derive(Debug, Clone, Default)]
pub struct MapEnv {
    /// Variables to expose.
    pub vars: HashMap<String, String>,
    /// What `stdout_is_terminal` reports.
    pub terminal: bool,
    /// What `clock` returns; `None` is the system clock.
    pub clock: Option<&'static dyn slopvac_extract::Clock>,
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
            clock: None,
        }
    }

    /// The same environment with `clock` as its clock.
    #[must_use]
    pub fn with_clock(mut self, clock: &'static dyn slopvac_extract::Clock) -> Self {
        self.clock = Some(clock);
        self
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

    fn clock(&self) -> &'static dyn slopvac_extract::Clock {
        self.clock.unwrap_or(&slopvac_extract::SystemClock)
    }
}

#[cfg(test)]
mod tests {
    use super::{Env, MapEnv};

    #[rstest::rstest]
    #[case::unset(&[], 80)]
    #[case::set(&[("COLUMNS", "132")], 132)]
    #[case::padded(&[("COLUMNS", " 100 ")], 100)]
    #[case::zero(&[("COLUMNS", "0")], 80)]
    #[case::negative(&[("COLUMNS", "-5")], 80)]
    #[case::not_a_number(&[("COLUMNS", "wide")], 80)]
    #[case::too_large(&[("COLUMNS", "70000")], 80)]
    fn the_width_is_columns_or_80(#[case] vars: &[(&str, &str)], #[case] want: u16) {
        assert_eq!(MapEnv::new(vars, true).terminal_width(), want);
        assert_eq!(MapEnv::new(vars, false).terminal_width(), want);
    }

    /// An environment whose one variable holds bytes that are not UTF-8.
    #[cfg(unix)]
    struct NotUtf8;

    #[cfg(unix)]
    impl Env for NotUtf8 {
        fn var(&self, _: &str) -> Option<String> {
            None
        }

        fn var_os(&self, name: &str) -> Option<std::ffi::OsString> {
            use std::os::unix::ffi::OsStringExt as _;
            (name == "BAD").then(|| std::ffi::OsString::from_vec(vec![b'/', 0xff]))
        }

        fn stdout_is_terminal(&self) -> bool {
            false
        }
    }

    /// A value that is not UTF-8 is `NotUnicode`, not unset, so a directory function fails
    /// instead of falling back.
    #[cfg(unix)]
    #[test]
    fn lookup_tells_a_non_utf8_value_from_an_unset_one() {
        assert!(matches!(
            NotUtf8.lookup("BAD"),
            Err(std::env::VarError::NotUnicode(_))
        ));
        assert_eq!(NotUtf8.lookup("OTHER"), Err(std::env::VarError::NotPresent));
        assert_eq!(
            MapEnv::new(&[("A", "x")], false).lookup("A"),
            Ok("x".to_owned())
        );
    }
}
