//! The stderr mode of the installed-binary tests.
//!
//! These tests assert the terminal-mode stderr text, such as a visible `\u{1b}` escape. With
//! `GITHUB_ACTIONS` set, which CI does, the binary escapes each stderr line for the job log
//! instead, and doubles each backslash as the Action's relay does. So a test that asserts
//! the terminal-mode text removes [`TERMINAL_STDERR`] from its command.
//! `tests/workflow_stderr.rs` covers the escaped mode.

/// The variables that switch the binary's stderr out of terminal mode.
pub(crate) const TERMINAL_STDERR: [&str; 1] = ["GITHUB_ACTIONS"];
