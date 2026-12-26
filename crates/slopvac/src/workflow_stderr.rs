//! Standard error under GitHub Actions (docs/contract/threat-model.md, TM-13).
//!
//! The runner reads a job log line that holds `::` or `##[` as a workflow command, and stderr
//! can echo text that a pull request controls, such as a file name or a rejected argument.
//! When `GITHUB_ACTIONS` is set, each line the binary writes to stderr goes through
//! [`slopvac_sanitize::workflow_data`] once before it is written. A line ends at LF. A CR
//! just before the LF belongs to the line ending and is dropped. Any other CR is escaped as
//! `%0D`. Bytes that are not UTF-8 are shown as U+FFFD. The Action passes this stderr through
//! as it is (`scripts/action_v3.py`). When the Action relays and escapes the stderr itself,
//! it sets [`RELAYED`], and the binary writes raw stderr, so no text is escaped twice.

use std::backtrace::{Backtrace, BacktraceStatus};
use std::fmt::Write as _;
use std::io::{self, Write};
use std::panic::Location;

use slopvac_plugins::granted::RedactingWriter;
use slopvac_sanitize::workflow_data;

use crate::cli_messages::IoMessage;
use crate::env::Env;

/// Set to a non-empty value by a caller that escapes the stderr of the binary itself. It
/// turns off only the stderr escape, and nothing else that depends on CI.
pub const RELAYED: &str = "SLOPVAC_STDERR_RELAYED";

/// Whether stderr is escaped: `GITHUB_ACTIONS` is set, to any value, and [`RELAYED`] has no
/// non-empty value.
#[must_use]
pub fn enabled(env: &dyn Env) -> bool {
    env.var_is_set("GITHUB_ACTIONS") && env.var(RELAYED).is_none_or(|v| v.is_empty())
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

/// The stderr writer under GitHub Actions over `inner`: redacted, escaped, then redacted again.
///
/// The first pass keeps a value out of the escaper. The second checks the bytes written:
/// escaping can form a registered value from text that held none, as `%` before text becomes
/// `%25` before it (config.md, section 1.3.1). A marker holds only `[`, `]`, `:` and a
/// variable name, which the escaper leaves as they are.
pub type Escaped<W> = RedactingWriter<LineEscaper<RedactingWriter<W>>>;

/// [`Escaped`] over `inner`.
pub const fn escaped<W: Write>(inner: W) -> Escaped<W> {
    RedactingWriter::new(LineEscaper::new(RedactingWriter::new(inner)))
}

/// The log writer for one event: stderr through [`escaped`]. The log layer writes each event
/// whole, so its lines end before the writer drops.
#[derive(Debug, Clone, Copy, Default)]
pub struct EscapedStderr;

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for EscapedStderr {
    type Writer = Escaped<io::Stderr>;

    fn make_writer(&'a self) -> Self::Writer {
        escaped(io::stderr())
    }
}

/// The text that the default panic hook writes: the thread, the location and the message,
/// then the backtrace when one was captured, or the note that names `RUST_BACKTRACE` when
/// capture is off.
#[must_use]
pub fn panic_report(
    thread: &str,
    location: Option<&Location<'_>>,
    message: &str,
    backtrace: &Backtrace,
) -> String {
    let mut out = match location {
        Some(at) => IoMessage::PanicAt {
            thread: thread.to_owned(),
            location: at.to_string(),
        },
        None => IoMessage::Panic {
            thread: thread.to_owned(),
        },
    }
    .text();
    out.push('\n');
    out.push_str(message);
    out.push('\n');
    match backtrace.status() {
        BacktraceStatus::Captured => {
            out.push_str(&IoMessage::PanicBacktrace.text());
            out.push('\n');
            let _ = write!(out, "{backtrace}");
        }
        BacktraceStatus::Disabled => {
            out.push_str(&IoMessage::PanicBacktraceNote.text());
            out.push('\n');
        }
        _ => {}
    }
    out
}

/// Report each panic with the diagnostics of the default hook, redacted, and under GitHub
/// Actions ([`enabled`]) also escaped: the default hook writes the message, which can hold a
/// path or a value granted to a plugin, straight to stderr.
pub fn install_redacting_panic_hook(env: &dyn Env) {
    install_panic_hook(enabled(env));
}

/// The panic hooks of the binary, which `main` installs first, in every mode: the redacting
/// hook of [`install_redacting_panic_hook`], and over it a hook that prints nothing for a panic
/// that a parser entry point catches and reports as an error. The libraries install no hook,
/// so the fuzz harness still sees every parser panic.
pub fn install_binary_panic_hooks(env: &dyn Env) {
    install_redacting_panic_hook(env);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if slopvac_parse::panic_is_contained()
            || frontmatter_spans::panic_is_contained()
            || slopvac_config::panic_is_contained()
            || slopvac_plugins::panic_is_contained()
            || crate::explain_label::panic_is_contained()
        {
            return;
        }
        previous(info);
    }));
}

/// Report each panic through a redactor of stderr, and through [`escaped`] when `escape`, with
/// the diagnostics of the default hook.
pub fn install_panic_hook(escape: bool) {
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let report = panic_report(
            thread.name().unwrap_or("<unnamed>"),
            info.location(),
            info.payload_as_str().unwrap_or("Box<dyn Any>"),
            &Backtrace::capture(),
        );
        let mut err: Box<dyn Write> = if escape {
            Box::new(escaped(io::stderr()))
        } else {
            Box::new(RedactingWriter::new(io::stderr()))
        };
        let _ = err.write_all(report.as_bytes());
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

    /// [`escaped`] checks the escaped bytes: a value that the escape of `%` forms is replaced.
    #[test]
    fn the_escaped_bytes_are_redacted() {
        slopvac_plugins::granted::register(&[(
            "UNITV".to_owned(),
            slopvac_plugins::EnvValue::from("%25zq-unit-grant-9".to_owned()),
        )]);
        let mut out = Vec::new();
        {
            let mut w = super::escaped(&mut out);
            w.write_all(b"a %zq-unit-grant-9 b\n")
                .unwrap_or_else(|e| panic!("{e}"));
        }
        assert_eq!(out.as_slice(), b"a [redacted:UNITV] b\n");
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

    #[test]
    fn a_relayed_stderr_stays_raw_under_github_actions() {
        let relayed = [("GITHUB_ACTIONS", "true"), (RELAYED, "1")];
        assert!(!enabled(&MapEnv::new(&relayed, false)));
        let empty = [("GITHUB_ACTIONS", "true"), (RELAYED, "")];
        assert!(enabled(&MapEnv::new(&empty, false)));
    }

    fn here() -> &'static std::panic::Location<'static> {
        std::panic::Location::caller()
    }

    #[test]
    fn a_panic_report_reads_as_the_default_hook_without_a_backtrace() {
        let at = here();
        let report = panic_report("main", Some(at), "boom", &Backtrace::disabled());
        assert_eq!(
            report,
            format!(
                "thread 'main' panicked at {at}:\nboom\nnote: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n"
            )
        );
    }

    #[test]
    fn a_panic_report_carries_a_captured_backtrace() {
        let report = panic_report("w", None, "boom", &Backtrace::force_capture());
        assert!(
            report.starts_with("thread 'w' panicked:\nboom\nstack backtrace:\n"),
            "{report}"
        );
        assert!(!report.contains("note: run with"), "{report}");
    }
}
