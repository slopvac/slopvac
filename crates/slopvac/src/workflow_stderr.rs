//! Standard error under GitHub Actions (docs/contract/threat-model.md, TM-13).
//!
//! The runner reads a job log line that holds `::` or `##[` as a workflow command, and stderr
//! can echo text that a pull request controls, such as a file name or a rejected argument.
//! When `GITHUB_ACTIONS` is set, each line the binary writes to stderr goes through
//! [`slopvac_sanitize::workflow_data`] once before it is written. A line ends at LF. A CR
//! just before the LF belongs to the line ending and is dropped. Any other CR is escaped as
//! `%0D`. Bytes that are not UTF-8 are shown as U+FFFD. The Action relays this stderr as it
//! is (`scripts/action_v3.py`), so the escaper has one implementation for the binary.

use std::io::{self, Write};

use slopvac_sanitize::workflow_data;

use crate::env::Env;

/// Whether stderr is escaped: `GITHUB_ACTIONS` is set, to any value.
#[must_use]
pub fn enabled(env: &dyn Env) -> bool {
    env.var_is_set("GITHUB_ACTIONS")
}

/// A writer that escapes each complete line for the job log before it reaches `inner`.
///
/// A line without its LF waits until the LF arrives, so a `::` split across two writes is
/// still escaped. [`LineEscaper::finish`], or dropping the escaper, writes the rest as a last
/// line.
#[derive(Debug)]
pub struct LineEscaper<W: Write> {
    inner: W,
    pending: Vec<u8>,
}

impl<W: Write> LineEscaper<W> {
    /// Escape the lines written to `inner`.
    pub const fn new(inner: W) -> Self {
        Self {
            inner,
            pending: Vec::new(),
        }
    }

    fn emit(&mut self, line: &[u8]) -> io::Result<()> {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let mut text = workflow_data(&String::from_utf8_lossy(line));
        text.push('\n');
        self.inner.write_all(text.as_bytes())
    }

    /// Write a pending line that has no LF yet, ended by one, and flush `inner`.
    ///
    /// # Errors
    ///
    /// The error of `inner`.
    pub fn finish(&mut self) -> io::Result<()> {
        if !self.pending.is_empty() {
            let rest = std::mem::take(&mut self.pending);
            self.emit(&rest)?;
        }
        self.inner.flush()
    }
}

impl<W: Write> Write for LineEscaper<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.pending.extend_from_slice(buf);
        while let Some(end) = self.pending.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=end).collect();
            self.emit(&line[..end])?;
        }
        Ok(buf.len())
    }

    /// Flush the complete lines. A line without its LF stays pending.
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl<W: Write> Drop for LineEscaper<W> {
    fn drop(&mut self) {
        // Nothing can report a failed write to stderr at this point.
        let _ = self.finish();
    }
}

/// The log writer for one event: stderr, escaped. The log layer writes each event whole,
/// so its lines end before the writer drops.
#[derive(Debug, Clone, Copy, Default)]
pub struct EscapedStderr;

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for EscapedStderr {
    type Writer = LineEscaper<io::Stderr>;

    fn make_writer(&'a self) -> Self::Writer {
        LineEscaper::new(io::stderr())
    }
}

/// Report a panic through the escaper: the default hook writes the panic message, which can
/// hold a path, straight to stderr.
pub fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let mut err = LineEscaper::new(io::stderr());
        let _ = writeln!(err, "{info}");
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env::MapEnv;

    fn escaped(writes: &[&[u8]]) -> String {
        let mut out = Vec::new();
        {
            let mut w = LineEscaper::new(&mut out);
            for chunk in writes {
                w.write_all(chunk).unwrap_or_else(|e| panic!("{e}"));
            }
        }
        String::from_utf8(out).unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn each_line_is_escaped_once_and_stays_a_line() {
        // The same text and result as the Action's own test of its relay.
        let hostile = "cannot read a.md\n::error::x %0A\n::set-output name=p::1\n##[group]g\u{7}\n";
        assert_eq!(
            escaped(&[hostile.as_bytes()]),
            "cannot read a.md\n%3A%3Aerror%3A%3Ax %250A\n%3A%3Aset-output name=p%3A%3A1\n\\u{23}#[group]g\\u{7}\n"
        );
    }

    #[test]
    fn crlf_is_one_line_ending_and_a_lone_cr_is_escaped() {
        assert_eq!(
            escaped(&["a\u{85}b\u{2028}c.md\r\nnext\rline\n".as_bytes()]),
            "a\\u{85}b\\u{2028}c.md\nnext%0Dline\n"
        );
    }

    #[test]
    fn a_command_split_across_writes_is_still_escaped() {
        assert_eq!(
            escaped(&[b"x :", b":error", b"::y\n"]),
            "x %3A%3Aerror%3A%3Ay\n"
        );
    }

    #[test]
    fn the_rest_without_a_newline_is_written_as_a_last_line() {
        assert_eq!(escaped(&[b"done %"]), "done %25\n");
        assert_eq!(escaped(&[]), "");
    }

    #[test]
    fn bytes_that_are_not_utf8_are_shown_not_dropped() {
        assert_eq!(escaped(&[b"bad \xff byte\n"]), "bad \u{fffd} byte\n");
    }

    #[test]
    fn only_github_actions_turns_it_on() {
        assert!(!enabled(&MapEnv::default()));
        assert!(enabled(&MapEnv::new(&[("GITHUB_ACTIONS", "true")], false)));
        assert!(!enabled(&MapEnv::new(&[("CI", "true")], false)));
    }
}
