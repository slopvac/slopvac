//! Deliver a lint report: `--format` picks the renderer, `--out` the destination
//! (compat rows `opt:lint:--format`, `opt:lint:--out`, `behavior:report-out-open`).

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use clap::{ArgMatches, parser::ValueSource};
use slopvac_fs::WriteOptions;
use slopvac_messages::Catalog as _;
use slopvac_report::{Format, HumanStyle, RenderOptions, render_human};

use crate::cli_messages::IoMessage;
use crate::engine::RunOutcome;
use crate::env::Env;
use crate::errors::{Cause, CliError};
use crate::guarded_write::write_out;

/// Shows a written report to the user.
pub trait Opener {
    /// Open `path` with the platform's default application.
    ///
    /// # Errors
    /// When no opener exists or it cannot start.
    fn open(&self, path: &Path) -> std::io::Result<()>;
}

/// The platform opener, started directly with no shell: `open` on macOS, `xdg-open` on Linux.
/// The program is looked up on `PATH`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemOpener;

impl Opener for SystemOpener {
    fn open(&self, path: &Path) -> std::io::Result<()> {
        let program = if cfg!(target_os = "macos") {
            "open"
        } else if cfg!(target_os = "linux") {
            "xdg-open"
        } else {
            return Err(std::io::Error::other(IoMessage::OpenNoOpener.text()));
        };
        let status = Command::new(program)
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(std::io::Error::other(
                IoMessage::OpenExited {
                    program: program.to_owned(),
                    status: status.to_string(),
                }
                .text(),
            ))
        }
    }
}

/// Whether the shorthand flag `name` is on the command line. A command that does not declare it
/// has none.
fn shorthand_given(m: &ArgMatches, name: &str) -> bool {
    m.try_get_one::<bool>(name).ok().flatten().copied() == Some(true)
}

/// The format the arguments of a `lint` run name, or `None` when they name none.
///
/// # Panics
/// When the clap tree offers a format that `slopvac-report` does not know.
#[must_use]
pub fn explicit_format(m: &ArgMatches) -> Option<Format> {
    if let Some(format) = crate::cli::lint_shorthands().find(|name| shorthand_given(m, name)) {
        return Format::from_name(format);
    }
    if m.value_source("format") != Some(ValueSource::CommandLine) {
        return None;
    }
    let name = m.get_one::<String>("format")?;
    Some(Format::from_name(name).expect("every --format value has a renderer"))
}

/// The option of a `lint` run that names its format, as the user wrote it: `--sarif` for a
/// shorthand, `--format sarif` otherwise. `None` when the arguments name none.
#[must_use]
pub fn format_flag(m: &ArgMatches) -> Option<String> {
    if let Some(name) = crate::cli::lint_shorthands().find(|name| shorthand_given(m, name)) {
        return Some(format!("--{name}"));
    }
    explicit_format(m).map(|format| {
        IoMessage::FormatOption {
            format: format.name().to_owned(),
        }
        .text()
    })
}

/// The format a `lint` run uses. The first rule that applies decides:
///
/// 1. the format the arguments name ([`explicit_format`]): `--format` or a shorthand;
/// 2. `html` with `--out` or `--open`, as in 2.x;
/// 3. `pretty` when standard output is a terminal, and `text` otherwise.
///
/// Colour does not take part: `--color always` on a pipe still gets `text`.
#[must_use]
pub fn resolve_format(m: &ArgMatches, env: &dyn Env) -> Format {
    if let Some(format) = explicit_format(m) {
        format
    } else if m.get_one::<PathBuf>("out").is_some() || m.get_flag("open") {
        Format::Html
    } else if env.stdout_is_terminal() {
        Format::Pretty
    } else {
        Format::Text
    }
}

/// The `--format` value of a command other than `lint`, which declares its own default.
#[must_use]
pub fn format_value(m: &ArgMatches) -> Option<&str> {
    if let Some(name) = crate::cli::INSPECT_SHORTHANDS
        .into_iter()
        .find(|name| shorthand_given(m, name))
    {
        return Some(name);
    }
    m.get_one::<String>("format").map(String::as_str)
}

/// Where a `lint` report goes: the environment, for the terminal and its width, and the
/// colour setting the run resolved.
#[derive(Clone, Copy)]
pub struct Console<'a> {
    /// The process environment.
    pub env: &'a dyn Env,
    /// Colour output is on.
    pub color: bool,
}

impl Console<'_> {
    /// The human style for a report written to standard output.
    fn stdout_style(&self, verbose: bool) -> HumanStyle {
        HumanStyle::default()
            .with_verbose(verbose)
            .with_color(self.color)
            .with_terminal(self.env.stdout_is_terminal())
            .with_width(self.env.terminal_width())
    }
}

/// Render the outcome and send it to standard output or the `--out` file.
///
/// With `--out` the file gets the report and standard output gets one
/// `report: <path>` line. `--open` shows the written report; without `--out` it writes the
/// HTML page to a temporary file first, as 2.x did.
///
/// On standard output a styled format ([`Format::is_styled`]) follows the console: its
/// colour, whether it is a terminal and its width. It is written through
/// [`anstream::AutoStream`] with the resolved colour choice, never its own detection. A file
/// is not a terminal and gets no colour. Every other format writes its bytes as rendered.
///
/// # Errors
/// `render-failed` when a format cannot render, `output-failed` when writing fails, `usage`
/// when `--open` is combined with a format other than `html`.
pub fn deliver(
    m: &ArgMatches,
    outcome: &RunOutcome,
    console: Console<'_>,
    out: &mut dyn std::io::Write,
    err_out: &mut dyn std::io::Write,
) -> Result<(), CliError> {
    deliver_with(
        m,
        outcome,
        console,
        out,
        err_out,
        &SystemOpener,
        std::env::var_os("CI").is_some(),
    )
}

/// [`deliver`] with the opener and the CI switch supplied.
///
/// # Errors
/// As [`deliver`].
pub fn deliver_with(
    m: &ArgMatches,
    outcome: &RunOutcome,
    console: Console<'_>,
    out: &mut dyn std::io::Write,
    err_out: &mut dyn std::io::Write,
    opener: &dyn Opener,
    ci: bool,
) -> Result<(), CliError> {
    let open = m.get_flag("open");
    let format = resolve_format(m, console.env);
    if open && format != Format::Html {
        return Err(IoMessage::usage(&IoMessage::OpenNeedsHtml {
            flag: format_flag(m).unwrap_or_default(),
        }));
    }
    let failed = |err: std::io::Error| {
        IoMessage::output_failed(&IoMessage::ReportWriteFailed {
            kind: err.kind().to_string(),
        })
    };
    let user_named = m.get_one::<PathBuf>("out").is_some();
    let target = match m.get_one::<PathBuf>("out") {
        Some(path) => Some(path.clone()),
        None if open => Some(temp_report().map_err(failed)?),
        None => None,
    };
    let verbose = m.get_flag("verbose");
    // A file is not a terminal: it gets no colour and no padding.
    let style = match target {
        Some(_) => HumanStyle::default().with_verbose(verbose),
        None => console.stdout_style(verbose),
    };
    let rendered = render_human(
        format,
        &outcome.report,
        &outcome.sources,
        &RenderOptions::default(),
        style,
    )
    .map_err(|err| {
        IoMessage::render_failed(err.to_string()).with_cause(Cause::Render { code: err.code() })
    })?;
    let Some(path) = target else {
        let bytes = if format.is_styled() {
            styled(&rendered, console.color).map_err(failed)?
        } else {
            rendered.into_bytes()
        };
        out.write_all(&bytes).map_err(failed)?;
        return out.flush().map_err(failed);
    };
    let (shown, path) = if user_named {
        let written = write_out(
            &path,
            rendered.as_bytes(),
            WriteOptions::new().forced_mode(0o600),
        )
        .map_err(|err| {
            IoMessage::output_failed(&IoMessage::ReportWriteFailed { kind: err.reason })
        })?;
        (written.shown, written.resolved)
    } else {
        write_file(&path, &rendered).map_err(failed)?;
        (path.clone(), path)
    };
    let line = IoMessage::OutputReportPath { path: shown };
    writeln!(out, "{}", line.text()).map_err(failed)?;
    out.flush().map_err(failed)?;
    if open && let Err(err) = show(&path, opener, ci, err_out) {
        // The report is written and the run's outcome stays as it is. Standard error is the
        // only place for the warning, so the failure goes to the debug log with its kind and
        // OS code, never its message.
        tracing::debug!(
            kind = %err.kind(),
            os_code = ?err.raw_os_error(),
            "the warning for --open could not be written"
        );
    }
    Ok(())
}

/// `rendered` the way the console takes it: passed through [`anstream::AutoStream`] with the
/// colour choice the run resolved, never the stream's own detection. With colour off it
/// strips any escape sequence, so none reaches the output.
///
/// The stream wraps a buffer, not `out`, because `AutoStream` takes a trait object only when
/// it is `'static`, and `out` may borrow. The explicit choice still strips stray escapes when
/// colour is off. A buffer is never a console, so nothing is adapted for a native Windows
/// console, which 3.0 does not support (docs/engineering.md).
fn styled(rendered: &str, color: bool) -> std::io::Result<Vec<u8>> {
    let choice = if color {
        anstream::ColorChoice::Always
    } else {
        anstream::ColorChoice::Never
    };
    let mut stream = anstream::AutoStream::new(Vec::new(), choice);
    stream.write_all(rendered.as_bytes())?;
    Ok(stream.into_inner())
}

/// Open the report unless CI is on. A refusal or a failure is a warning: the report is
/// already written, so the run's outcome does not change.
///
/// # Errors
/// When the warning cannot be written to `err_out`. The caller decides what that means.
fn show(
    path: &Path,
    opener: &dyn Opener,
    ci: bool,
    err_out: &mut dyn std::io::Write,
) -> std::io::Result<()> {
    if ci {
        writeln!(err_out, "{}", IoMessage::OpenSkippedCi.text())
    } else if let Err(err) = opener.open(&absolute(path)) {
        let warning = IoMessage::OpenFailed {
            detail: err.to_string(),
        };
        writeln!(err_out, "{}", warning.text())
    } else {
        Ok(())
    }
}

/// The path to hand the opener. It is absolute, so a name that starts with `-` cannot be read
/// as an option by `open` or `xdg-open`.
fn absolute(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| {
        std::env::current_dir().map_or_else(|_| path.to_path_buf(), |cwd| cwd.join(path))
    })
}

/// An empty file the HTML page can be written over, kept after the process exits.
fn temp_report() -> std::io::Result<PathBuf> {
    let file = tempfile::Builder::new()
        .prefix("slopvac-report-")
        .suffix(".html")
        .tempfile()?;
    let (_, path) = file.keep().map_err(|err| err.error)?;
    Ok(path)
}

/// Replace the `--open` temp report atomically: write a temp file beside it, then rename over
/// it. A path the user names goes through `crate::guarded_write` instead.
fn write_file(path: &Path, text: &str) -> std::io::Result<()> {
    let dir = match path.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(parent) => {
            std::fs::create_dir_all(parent)?;
            parent
        }
        None => Path::new("."),
    };
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(text.as_bytes())?;
    file.persist(path).map_err(|err| err.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A standard error that refuses every write, as a full disk or a closed pipe does.
    struct Refusing;

    impl std::io::Write for Refusing {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::from_raw_os_error(28))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    struct NeverOpens;

    impl Opener for NeverOpens {
        fn open(&self, _: &Path) -> std::io::Result<()> {
            Err(std::io::Error::other("no opener"))
        }
    }

    /// A warning that cannot be written is reported to the caller, with the OS code, instead
    /// of dropped.
    #[rstest::rstest]
    #[case::ci_skip(true)]
    #[case::open_failed(false)]
    fn a_warning_that_cannot_be_written_is_returned(#[case] ci: bool) {
        let err = show(Path::new("report.html"), &NeverOpens, ci, &mut Refusing)
            .expect_err("the write is refused");
        assert_eq!(err.raw_os_error(), Some(28));
    }

    /// A warning that is written leaves nothing to report.
    #[test]
    fn a_warning_that_is_written_is_ok() {
        let mut sink = Vec::new();
        show(Path::new("report.html"), &NeverOpens, true, &mut sink).expect("written");
        assert_eq!(sink, b"not opening the report: CI is set.\n");
    }

    /// What a `tracing` subscriber writes, kept for the test to read.
    #[derive(Clone, Default)]
    struct Captured(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for Captured {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("lock").extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Captured {
        type Writer = Self;

        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    /// When standard error refuses the `--open` warning, delivery still succeeds with the report
    /// written, and the failure goes to the debug log with its OS code.
    #[test]
    fn a_refused_open_warning_is_logged_and_delivery_succeeds() {
        let dir = tempfile::tempdir().expect("tempdir");
        let report = dir.path().join("r.html");
        let matches = crate::cli::command()
            .try_get_matches_from([
                std::ffi::OsStr::new("slopvac"),
                "lint".as_ref(),
                "--format".as_ref(),
                "html".as_ref(),
                "--open".as_ref(),
                "--out".as_ref(),
                report.as_os_str(),
            ])
            .expect("arguments parse");
        let (_, lint) = matches.subcommand().expect("lint");
        let log = Captured::default();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_ansi(false)
            .with_writer(log.clone())
            .finish();
        let mut out = Vec::new();
        let result = tracing::subscriber::with_default(subscriber, || {
            deliver_with(
                lint,
                &RunOutcome::default(),
                Console {
                    env: &crate::env::SystemEnv,
                    color: false,
                },
                &mut out,
                &mut Refusing,
                &NeverOpens,
                true,
            )
        });
        assert!(result.is_ok(), "{result:?}");
        assert!(report.is_file());
        let logged = String::from_utf8(log.0.lock().expect("lock").clone()).expect("UTF-8");
        assert!(
            logged.contains("the warning for --open could not be written"),
            "{logged}"
        );
        assert!(logged.contains("os_code=Some(28)"), "{logged}");
    }

    /// A renderer that refuses keeps its safe catalog code as the cause of `render-failed`.
    #[test]
    fn a_render_failure_keeps_the_renderer_code_as_its_cause() {
        use std::error::Error as _;
        let schemas = concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/v3");
        let mut base: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(format!(
                "{schemas}/conformance/lint-report/valid/multi-document.json"
            ))
            .expect("fixture"),
        )
        .expect("fixture JSON");
        let mut doc = base["documents"][0].clone();
        doc["path"] = serde_json::json!("t.txt");
        doc["findings"] = serde_json::json!([{
            "rule_id": "core:test.rule", "plugin": "core", "category": "orwell",
            "severity": "warning", "message": "msg", "line": 1, "column": 1,
            "contexts": ["prose"], "ai_signal": "none", "matched_text": "x",
            "provenance": {"plugin": "core", "version": "3.0.0"},
            "span": {"start": 0, "end": 1}, "end_line": 1, "end_column": 2,
        }]);
        doc["unchecked"] = serde_json::json!([]);
        doc["gate"] = serde_json::json!({"passed": true, "reasons": []});
        base["documents"] = serde_json::json!([doc]);
        let outcome = RunOutcome {
            report: serde_json::from_value(base).expect("report"),
            ..RunOutcome::default()
        };
        let matches = crate::cli::command()
            .try_get_matches_from(["slopvac", "lint", "--format", "sarif"])
            .expect("arguments parse");
        let (_, lint) = matches.subcommand().expect("lint");
        let err = deliver_with(
            lint,
            &outcome,
            Console {
                env: &crate::env::SystemEnv,
                color: false,
            },
            &mut Vec::new(),
            &mut Vec::new(),
            &NeverOpens,
            true,
        )
        .expect_err("SARIF needs the source text");
        assert!(err.to_string().contains("render-failed"), "{err}");
        let cause = err.source().expect("a render cause");
        assert_eq!(cause.to_string(), "render-missing-source");
    }
}
