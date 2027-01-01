//! Deliver a lint report: `--format` picks the renderer, `--out` the destination
//! (compat rows `opt:lint:--format`, `opt:lint:--out`, `behavior:report-out-open`).

use slopvac_fs::fork_fence::FencedCommand as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use clap::{ArgMatches, parser::ValueSource};
use slopvac_fs::WriteOptions;
use slopvac_report::{Format, HumanStyle, RenderOptions, render_human};

use crate::cli_messages::IoMessage;
use crate::engine::RunOutcome;
use crate::env::Env;
use crate::errors::CliError;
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
            .status_fenced()?;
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

/// A reporter hook that `--format plugin:<plugin>:<hook>` selects (plugin-protocol.md, section
/// 5.2). The hook must be one that `[hooks] reporters` lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginFormat {
    /// The plugin id.
    pub plugin: String,
    /// The plugin-local hook id.
    pub hook: String,
}

impl PluginFormat {
    /// The prefix of the plugin form of `--format`.
    const PREFIX: &'static str = "plugin:";

    /// The reporter that `value` selects, or `None` when it is not `plugin:<plugin>:<hook>`
    /// with two non-empty parts, no further colon and no whitespace or control character. Whether
    /// the hook exists is for the route table to decide.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        let (plugin, hook) = value.strip_prefix(Self::PREFIX)?.split_once(':')?;
        let plain = |part: &str| {
            !part.is_empty()
                && !part.contains(':')
                && !part.contains(|c: char| c.is_control() || c.is_whitespace())
        };
        (plain(plugin) && plain(hook)).then(|| Self {
            plugin: plugin.to_owned(),
            hook: hook.to_owned(),
        })
    }

    /// `<plugin>:<hook>`, the key of the hook in `[hooks]`.
    #[must_use]
    pub fn key(&self) -> String {
        format!("{}:{}", self.plugin, self.hook)
    }
}

/// The reporter hook that the arguments of a `lint` run select with `--format plugin:...`, or
/// `None` for a built-in format or none.
#[must_use]
pub fn plugin_format(m: &ArgMatches) -> Option<PluginFormat> {
    if m.value_source("format") != Some(ValueSource::CommandLine) {
        return None;
    }
    PluginFormat::parse(m.get_one::<String>("format")?)
}

/// The format the arguments of a `lint` run name, or `None` when they name none, or name a
/// reporter ([`plugin_format`]).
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
    if PluginFormat::parse(name).is_some() {
        return None;
    }
    Some(Format::from_name(name).expect("every --format value has a renderer"))
}

/// The format option as the user wrote it, escaped for a message: the text may hold terminal
/// controls, which a diagnostic must not pass to the terminal.
#[must_use]
pub fn flag_for_message(m: &ArgMatches) -> String {
    slopvac_sanitize::line(&format_flag(m).unwrap_or_default())
}

/// The option of a `lint` run that names its format, as the user wrote it: `--sarif` for a
/// shorthand, `--format sarif` otherwise. `None` when the arguments name none.
#[must_use]
pub fn format_flag(m: &ArgMatches) -> Option<String> {
    if let Some(name) = crate::cli::lint_shorthands().find(|name| shorthand_given(m, name)) {
        return Some(format!("--{name}"));
    }
    let name = match (plugin_format(m), explicit_format(m)) {
        (Some(plugin), _) => format!("plugin:{}", plugin.key()),
        (None, Some(format)) => format.name().to_owned(),
        (None, None) => return None,
    };
    Some(IoMessage::FormatOption { format: name }.text())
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
    if plugin_format(m).is_some() {
        return deliver_plugin(m, outcome, out, err_out);
    }
    let format = resolve_format(m, console.env);
    if open && format != Format::Html {
        return Err(IoMessage::usage(&IoMessage::OpenNeedsHtml {
            flag: flag_for_message(m),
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
    .map_err(|err| IoMessage::render_error(&err))?;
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

/// Refuse `--open` with a plugin format, before the run lints anything, so a refused command
/// writes no input, which `--fix` would otherwise do.
///
/// # Errors
/// `usage` when `--open` is given with `--format plugin:<plugin>:<hook>`.
pub fn refuse_open_with_plugin(m: &ArgMatches) -> Result<(), CliError> {
    if m.get_flag("open") && plugin_format(m).is_some() {
        return Err(IoMessage::usage(&IoMessage::OpenNeedsHtml {
            flag: flag_for_message(m),
        }));
    }
    Ok(())
}

/// Write each warning notice of a report that no reporter renders to `err_out` as a `warning:`
/// line. A warning with the code of one of the run's errors is the report's copy of that
/// error, which `err_out` already holds, so it is not written again. A failed write does not
/// change the run's outcome: it goes to the debug log with its kind and OS code, never the
/// notice's text.
fn write_unrendered_warnings(outcome: &RunOutcome, err_out: &mut dyn std::io::Write) {
    for notice in &outcome.report.notices {
        let repeats_error = outcome
            .incomplete
            .iter()
            .any(|err| err.code == notice.code.as_str());
        if notice.level != slopvac_model::NoticeLevel::Warning || repeats_error {
            continue;
        }
        let line = IoMessage::NoticeWarning {
            text: crate::rule_catalog::notice_line_text(notice),
        };
        if let Err(err) = writeln!(err_out, "{}", line.text()) {
            tracing::debug!(
                kind = %err.kind(),
                os_code = ?err.raw_os_error(),
                "a warning notice could not be written"
            );
        }
    }
}

/// Deliver the report through the reporter hook that `--format plugin:<plugin>:<hook>` named.
///
/// The reporter gets the schema-3 report that `--format json` writes. Its `output` goes to
/// standard output through [`slopvac_sanitize::terminal`], so a control character, a backslash
/// and a workflow-command introducer are escaped. `--out` is the only raw path: the file gets
/// the bytes of `output`, and standard output gets the `report: <path>` line. A run with no
/// reporter, which stopped before it linted, renders nothing: [`write_unrendered_warnings`]
/// writes the warnings of its report to `err_out`. [`refuse_open_with_plugin`] has already
/// refused `--open`, before the run began.
///
/// # Errors
/// The plugin's own code (`plugin-timeout`, `plugin-exited`, `plugin-output-invalid`) when the
/// reporter fails, the failure that the shutdown of the reporter's plugin finds after it
/// rendered, such as `plugin-protocol-violation` for a breach of the whole-run budget, and
/// `output-failed` or `render-failed` when the report cannot be written. A failure leaves
/// standard output empty and writes no file. Every shutdown failure but the last goes to
/// `err_out`.
fn deliver_plugin(
    m: &ArgMatches,
    outcome: &RunOutcome,
    out: &mut dyn std::io::Write,
    err_out: &mut dyn std::io::Write,
) -> Result<(), CliError> {
    let Some(reporter) = &outcome.reporter else {
        tracing::debug!("no reporter ran: the run stopped before it linted");
        write_unrendered_warnings(outcome, err_out);
        return Ok(());
    };
    let failed = |err: std::io::Error| {
        IoMessage::output_failed(&IoMessage::ReportWriteFailed {
            kind: err.kind().to_string(),
        })
    };
    let json = render_human(
        Format::Json,
        &outcome.report,
        &outcome.sources,
        &RenderOptions::default(),
        HumanStyle::default(),
    )
    .map_err(|err| IoMessage::render_error(&err))?;
    let report: serde_json::Value =
        serde_json::from_str(&json).map_err(|err| IoMessage::render_failed(err.to_string()))?;
    let rendered = reporter.render(&report)?;
    // The reporter's plugin shuts down before its output goes anywhere: a failure that its
    // final drain finds, such as a breach of the whole-run budget, withholds the output, so a
    // run that exits 2 never publishes a report that says it passed (lint-report.md).
    let mut failures = reporter.finish();
    if let Some(last) = failures.pop() {
        for err in failures {
            let _ = writeln!(err_out, "{err}");
        }
        return Err(last);
    }
    match m.get_one::<PathBuf>("out") {
        Some(path) => {
            let written = write_out(
                path,
                rendered.as_bytes(),
                WriteOptions::new().forced_mode(0o600),
            )
            .map_err(|err| {
                IoMessage::output_failed(&IoMessage::ReportWriteFailed { kind: err.reason })
            })?;
            let line = IoMessage::OutputReportPath {
                path: written.shown,
            };
            writeln!(out, "{}", line.text()).map_err(failed)?;
        }
        None => out
            .write_all(slopvac_sanitize::terminal(&rendered).as_bytes())
            .map_err(failed)?,
    }
    out.flush().map_err(failed)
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
    // A report file is host output too: the values granted to plugins are redacted.
    file.write_all(&slopvac_plugins::granted::redact(text.as_bytes()))?;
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

    /// When standard error refuses a warning notice of a run that no reporter rendered, the
    /// delivery still succeeds, and the failure goes to the debug log with its OS code and
    /// without the notice's text.
    #[test]
    fn a_refused_notice_warning_is_logged_without_its_text() {
        let data = slopvac_model::PluginEnvNestedIgnoredNoticeData::new("sub/x.toml", ["acme"]);
        let mut outcome = RunOutcome::default();
        outcome
            .report
            .notices
            .push(crate::rule_catalog::env_nested_notice(&data));
        let log = Captured::default();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_ansi(false)
            .with_writer(log.clone())
            .finish();
        let mut out = Vec::new();
        let result = tracing::subscriber::with_default(subscriber, || {
            deliver_plugin(&lint_matches(&[]), &outcome, &mut out, &mut Refusing)
        });
        assert!(result.is_ok(), "{result:?}");
        let logged = String::from_utf8(log.0.lock().expect("lock").clone()).expect("UTF-8");
        assert!(
            logged.contains("a warning notice could not be written"),
            "{logged}"
        );
        assert!(logged.contains("os_code=Some(28)"), "{logged}");
        assert!(!logged.contains("sub/x.toml"), "{logged}");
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

    /// A reporter plugin in process: it answers each render with `output`, or with the code of
    /// `failure`, and keeps the report it received. At shutdown its final output charges
    /// `drained` bytes of standard output to the run's budget `budget`.
    struct Canned {
        output: &'static str,
        failure: Option<&'static str>,
        seen: std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
        drained: Option<(std::sync::Arc<slopvac_plugins::RunBudget>, u64)>,
    }

    impl crate::plugin_host::Hosted for Canned {
        fn offers(&self, _: slopvac_plugins::HookKind, _: &str) -> bool {
            true
        }

        fn binary_extract(
            &self,
            _: &str,
            _: slopvac_extract::BinaryFormat,
            _: &[u8],
        ) -> Result<slopvac_extract::Reply, &'static str> {
            Err("plugin-hook-missing")
        }

        fn tag(
            &self,
            _: &str,
            _: slopvac_plugins::hooks::Document,
            _: usize,
        ) -> Result<Option<Vec<slopvac_plugins::hooks::Tag>>, &'static str> {
            Err("plugin-hook-missing")
        }

        fn extract_text(
            &self,
            _: &str,
            _: slopvac_plugins::hooks::Document,
        ) -> Result<Vec<slopvac_plugins::hooks::Segment>, &'static str> {
            Err("plugin-hook-missing")
        }

        fn score(
            &self,
            _: &str,
            _: slopvac_plugins::hooks::FindingsDocument,
        ) -> Result<Option<f64>, &'static str> {
            Err("plugin-hook-missing")
        }

        fn render(
            &self,
            _: &str,
            report: &serde_json::Value,
            _: &serde_json::Value,
        ) -> Result<String, &'static str> {
            self.seen.lock().expect("lock").push(report.clone());
            self.failure.map_or_else(|| Ok(self.output.to_owned()), Err)
        }

        fn fix(
            &self,
            _: &str,
            _: slopvac_plugins::hooks::FindingsDocument,
        ) -> Result<Vec<slopvac_plugins::hooks::FixEdit>, &'static str> {
            Err("plugin-hook-missing")
        }

        fn shutdown(self: Box<Self>) -> Option<String> {
            if let Some((budget, n)) = &self.drained {
                // Within this plugin's own caps: only the run's shared budget can refuse it.
                let _ = budget.charge_stdout(*n);
            }
            None
        }
    }

    type Seen = std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>;

    /// An outcome whose reporter answers `output`, or fails with `failure`.
    fn outcome_with(output: &'static str, failure: Option<&'static str>) -> (RunOutcome, Seen) {
        outcome_draining(output, failure, None)
    }

    /// [`outcome_with`] whose reporter draws on the run's budget `drained.0` and charges it
    /// `drained.1` bytes at shutdown.
    fn outcome_draining(
        output: &'static str,
        failure: Option<&'static str>,
        drained: Option<(std::sync::Arc<slopvac_plugins::RunBudget>, u64)>,
    ) -> (RunOutcome, Seen) {
        let seen = Seen::default();
        let kept = std::sync::Arc::clone(&seen);
        let budget = drained.as_ref().map(|(b, _)| std::sync::Arc::clone(b));
        let host = crate::plugin_host::PluginHost::new(
            vec![(slopvac_plugins::HookKind::Reporter, "html".to_owned())],
            Box::new(move || {
                Ok(Box::new(Canned {
                    output,
                    failure,
                    seen: std::sync::Arc::clone(&kept),
                    drained: drained.clone(),
                }))
            }),
        );
        let mut reporter = crate::plugin_host::Reporter::new(
            std::sync::Arc::new(host),
            "acme",
            "html",
            serde_json::Value::Object(serde_json::Map::new()),
        );
        if let Some(budget) = budget {
            reporter = reporter.with_budget(budget);
        }
        let outcome = RunOutcome {
            reporter: Some(reporter),
            ..RunOutcome::default()
        };
        (outcome, seen)
    }

    fn lint_matches(args: &[&str]) -> ArgMatches {
        let mut words = vec!["slopvac", "lint", "--format", "plugin:acme:html"];
        words.extend_from_slice(args);
        let matches = crate::cli::command()
            .try_get_matches_from(words)
            .expect("arguments parse");
        matches.subcommand().expect("lint").1.clone()
    }

    fn deliver_plugin_to(m: &ArgMatches, outcome: &RunOutcome) -> (Result<(), CliError>, Vec<u8>) {
        let mut out = Vec::new();
        assert!(plugin_format(m).is_some(), "a plugin format");
        let result = deliver_plugin(m, outcome, &mut out, &mut Vec::new());
        (result, out)
    }

    /// The reporter renders a report that says the run passed, then its final drain crosses the
    /// run's shared standard output cap, though not its own. The delivery fails with the breach
    /// and publishes nothing: standard output stays empty and `--out` writes no file, so a run
    /// that exits 2 never reports `summary.passed: true` (lint-report.md).
    #[test]
    fn a_breach_by_the_reporter_s_final_drain_withholds_its_output() {
        let passed = r#"{"summary":{"passed":true}}"#;
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("r.out");
        for args in [
            vec![],
            vec![
                "--out".to_owned(),
                target.to_str().expect("utf-8").to_owned(),
            ],
        ] {
            let budget = std::sync::Arc::new(slopvac_plugins::RunBudget::new(
                slopvac_plugins::BudgetCaps {
                    stdout_bytes: 100,
                    ..slopvac_plugins::BudgetCaps::default()
                },
            ));
            let (outcome, _) = outcome_draining(passed, None, Some((budget, 101)));
            let args: Vec<&str> = args.iter().map(String::as_str).collect();

            let (result, out) = deliver_plugin_to(&lint_matches(&args), &outcome);

            assert_eq!(
                result.expect_err("the breach fails it").code,
                "plugin-protocol-violation"
            );
            assert_eq!(out, Vec::<u8>::new());
            assert!(!target.exists(), "no file");
        }
    }

    /// The control: a final drain within the shared cap delivers the output.
    #[test]
    fn a_final_drain_within_the_run_budget_delivers_the_output() {
        let budget = std::sync::Arc::new(slopvac_plugins::RunBudget::new(
            slopvac_plugins::BudgetCaps {
                stdout_bytes: 100,
                ..slopvac_plugins::BudgetCaps::default()
            },
        ));
        let (outcome, _) = outcome_draining("ok", None, Some((budget, 100)));

        let (result, out) = deliver_plugin_to(&lint_matches(&[]), &outcome);

        assert!(result.is_ok(), "{result:?}");
        assert_eq!(out, b"ok");
    }

    #[rstest::rstest]
    #[case::plain("plugin:acme:html", Some(("acme", "html")))]
    #[case::hyphens("plugin:my-plugin:to-html", Some(("my-plugin", "to-html")))]
    #[case::no_hook("plugin:acme", None)]
    #[case::empty_hook("plugin:acme:", None)]
    #[case::empty_plugin("plugin::html", None)]
    #[case::extra_part("plugin:acme:html:extra", None)]
    #[case::no_prefix("acme:html", None)]
    #[case::built_in("html", None)]
    #[case::space("plugin:acme:ht ml", None)]
    #[case::control("plugin:acme:ht\u{1b}ml", None)]
    fn the_plugin_form_needs_two_plain_parts(
        #[case] value: &str,
        #[case] want: Option<(&str, &str)>,
    ) {
        let parsed = PluginFormat::parse(value);

        let parsed = parsed
            .as_ref()
            .map(|p| (p.plugin.as_str(), p.hook.as_str()));
        assert_eq!(parsed, want);
    }

    #[rstest::rstest]
    #[case::built_in(&["--format", "sarif"], true)]
    #[case::plugin(&["--format", "plugin:acme:html"], true)]
    #[case::malformed(&["--format", "plugin:acme"], false)]
    #[case::unknown(&["--format", "nope"], false)]
    fn the_parser_takes_a_built_in_name_or_the_plugin_form(
        #[case] args: &[&str],
        #[case] accepted: bool,
    ) {
        let mut argv = vec!["slopvac", "lint"];
        argv.extend_from_slice(args);

        let parsed = crate::cli::command().try_get_matches_from(argv);

        assert_eq!(parsed.is_ok(), accepted);
        if let Err(err) = parsed {
            assert_eq!(err.kind(), clap::error::ErrorKind::InvalidValue);
        }
    }

    #[test]
    fn a_plugin_format_is_no_built_in_format() {
        let m = lint_matches(&[]);

        assert_eq!(explicit_format(&m), None);
        assert_eq!(
            plugin_format(&m).map(|p| p.key()),
            Some("acme:html".to_owned())
        );
        assert_eq!(
            format_flag(&m).as_deref(),
            Some("--format plugin:acme:html")
        );
    }

    #[test]
    fn standard_output_gets_the_escaped_output() {
        let raw = "a\u{1b}[31m\tb\\c\n::x\n##[group]";
        let (outcome, _) = outcome_with(raw, None);

        let (result, out) = deliver_plugin_to(&lint_matches(&[]), &outcome);

        assert!(result.is_ok(), "{result:?}");
        assert_eq!(
            String::from_utf8(out).expect("utf-8"),
            slopvac_sanitize::terminal(raw)
        );
        assert!(!slopvac_sanitize::terminal(raw).contains('\u{1b}'));
    }

    #[test]
    fn out_gets_the_raw_bytes_and_standard_output_the_path_line() {
        let raw = "a\u{1b}[31m\r\nb\\c ##[x\n";
        let (outcome, _) = outcome_with(raw, None);
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("r.out");
        let m = lint_matches(&["--out", target.to_str().expect("utf-8")]);

        let (result, out) = deliver_plugin_to(&m, &outcome);

        assert!(result.is_ok(), "{result:?}");
        assert_eq!(std::fs::read(&target).expect("written"), raw.as_bytes());
        assert!(!out.contains(&0x1b));
        assert!(
            String::from_utf8(out)
                .expect("utf-8")
                .starts_with("report: ")
        );
    }

    #[test]
    fn a_failed_reporter_keeps_its_code_and_writes_nothing() {
        let (outcome, _) = outcome_with("unused", Some("plugin-exited"));
        let dir = tempfile::tempdir().expect("tempdir");
        let fresh = dir.path().join("fresh.out");
        let old = dir.path().join("old.out");
        std::fs::write(&old, b"previous\n").expect("write");

        for (target, existed) in [(&fresh, false), (&old, true)] {
            let m = lint_matches(&["--out", target.to_str().expect("utf-8")]);

            let (result, out) = deliver_plugin_to(&m, &outcome);

            assert_eq!(result.expect_err("fails").code, "plugin-exited");
            assert_eq!(out, Vec::<u8>::new());
            assert_eq!(target.exists(), existed);
        }
        assert_eq!(std::fs::read(&old).expect("kept"), b"previous\n");
        let (result, out) = deliver_plugin_to(&lint_matches(&[]), &outcome);
        assert_eq!(result.expect_err("fails").code, "plugin-exited");
        assert_eq!(out, Vec::<u8>::new());
    }

    #[test]
    fn open_with_a_plugin_format_is_refused_at_command_entry() {
        let refused = refuse_open_with_plugin(&lint_matches(&["--open"]));

        assert_eq!(refused.expect_err("refused").code, "usage");
        assert!(refuse_open_with_plugin(&lint_matches(&[])).is_ok());
    }

    #[test]
    fn a_run_with_no_reporter_renders_nothing() {
        let (result, out) = deliver_plugin_to(&lint_matches(&[]), &RunOutcome::default());

        assert!(result.is_ok());
        assert_eq!(out, Vec::<u8>::new());
    }

    /// The reporter gets the report that `--format json` writes, its path labels included. A
    /// nested config that extends a sibling in the same repository gives the `config_sources`
    /// label `../shared/base.toml`, which the `path` rule of a hook request never allows
    /// (plugin-protocol.md, section 8.1). The reporter receives that label unchanged.
    #[test]
    fn the_reporter_gets_the_report_that_format_json_writes() {
        let outer = tempfile::tempdir().expect("tempdir");
        let outer = outer.path().canonicalize().expect("canonical");
        let (proj, shared) = (outer.join("proj"), outer.join("shared"));
        for dir in [&outer.join(".git"), &proj, &shared] {
            std::fs::create_dir(dir).expect("dir");
        }
        std::fs::write(shared.join("base.toml"), "schema_version = 3\n").expect("base");
        std::fs::write(
            proj.join("slopvac.toml"),
            "schema_version = 3\nextends = [\"../shared/base.toml\"]\n",
        )
        .expect("config");
        let config =
            slopvac_config::load(&proj.join("slopvac.toml"), crate::lint_settings::presets())
                .expect("loads");
        let mut settings = slopvac_engine::Settings::new(
            slopvac_model::NonEmptyString::new("normal").expect("profile"),
            slopvac_model::GenreResult {
                id: slopvac_model::GenreRef::new("reference").expect("genre"),
                source: slopvac_model::GenreSource::Default,
                reasons: Vec::new(),
            },
        );
        settings.config_sources =
            crate::lint_settings::config_sources(&crate::lint_settings::config_files(&config));
        let engine = slopvac_engine::Engine::new(Vec::new(), settings).expect("engine");
        let document = engine
            .lint(&slopvac_engine::Input::new(
                "a.md",
                "The cat sat on the mat.\n",
            ))
            .expect("lints");
        let (mut outcome, seen) = outcome_with("ok", None);
        outcome.report.documents.push(document);
        let json = render_human(
            Format::Json,
            &outcome.report,
            &outcome.sources,
            &RenderOptions::default(),
            HumanStyle::default(),
        )
        .expect("renders");

        let (result, _) = deliver_plugin_to(&lint_matches(&[]), &outcome);

        assert!(result.is_ok());
        let sent = seen.lock().expect("lock").clone();
        let want: serde_json::Value = serde_json::from_str(&json).expect("JSON");
        assert_eq!(sent, [want]);
        let files: Vec<&str> = sent[0]["documents"][0]["config_sources"]
            .as_array()
            .expect("config sources")
            .iter()
            .filter_map(|s| s["file"].as_str())
            .collect();
        assert_eq!(files, ["../shared/base.toml", "slopvac.toml"]);
    }
}
