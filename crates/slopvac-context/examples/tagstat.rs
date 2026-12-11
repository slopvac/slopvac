//! Corpus check: share of prose sentences that carry each built-in tag kind.
//!
//! Usage: `cargo run -p slopvac-context --example tagstat -- <files...>`
#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "example binary: it prints its report and its failure to the terminal"
)]
#![allow(
    clippy::allow_attributes_without_reason,
    reason = "TEMPORARY: burn-down in slopvac-8l4.3.50"
)]
#![allow(clippy::cast_precision_loss)]

use std::collections::BTreeMap;
use std::io::Write;
use std::process::ExitCode;

use slopvac_context::{BlockKind, DocumentView, PlainDocument, builtin_registry};
use slopvac_model::NoticeData;

fn main() -> ExitCode {
    run(
        std::env::args().skip(1),
        &mut std::io::stdout(),
        &mut std::io::stderr(),
    )
}

/// Run the check on the files `args` name, writing the report to `out` and a failure to `err`.
/// A document past a budget is a refusal and exits 2, as a lint run does; any other error
/// exits 1.
fn run(
    args: impl IntoIterator<Item = String>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> ExitCode {
    let (line, code) = match stats(args, out) {
        Ok(()) => return ExitCode::SUCCESS,
        Err(Failure::Tagging(e)) => refusal(&e),
        Err(Failure::Write(e)) => (format!("tagstat: cannot write the report: {e}"), 1),
    };
    // A failure to say so on stderr leaves nothing more to report.
    let _ = writeln!(err, "{line}");
    ExitCode::from(code)
}

/// The line the example prints for `error` and the exit code it ends with.
fn refusal(error: &slopvac_context::Error) -> (String, u8) {
    if error.budget().is_some() {
        // `Error::code` answers the narrower `context-*-limit` codes. The binary reports a
        // budget refusal under the code of its notice data, so this does too.
        let code = NoticeData::context_budget_exceeded("", 0, "").code();
        (format!("error[{code}]: {error}"), 2)
    } else {
        (format!("error[{}]: {error}", error.code()), 1)
    }
}

/// Why the check stopped.
enum Failure {
    /// A tagger refused or failed on a document.
    Tagging(slopvac_context::Error),
    /// The report could not be written, as when its pipe is closed.
    Write(std::io::Error),
}

impl From<slopvac_context::Error> for Failure {
    fn from(e: slopvac_context::Error) -> Self {
        Self::Tagging(e)
    }
}

impl From<std::io::Error> for Failure {
    fn from(e: std::io::Error) -> Self {
        Self::Write(e)
    }
}

fn stats(args: impl IntoIterator<Item = String>, out: &mut dyn Write) -> Result<(), Failure> {
    let reg = builtin_registry()?;
    let mut total = 0usize;
    let mut per_kind: BTreeMap<String, usize> = BTreeMap::new();
    for path in args {
        let Ok(src) = std::fs::read_to_string(&path) else {
            continue;
        };
        let doc = PlainDocument::from_markdown(&path, &src);
        // A document past the sentence limit is refused here, as it is in a lint run.
        let idx = reg.tag_document(&doc)?;
        for b in doc.blocks() {
            if matches!(b.kind, BlockKind::Heading | BlockKind::CodeBlock) {
                continue;
            }
            for s in doc.sentences(&b)? {
                total += 1;
                for k in idx.kinds_at(&s.span) {
                    *per_kind.entry(k.to_string()).or_default() += 1;
                }
            }
        }
    }
    writeln!(out, "sentences: {total}")?;
    for (k, n) in per_kind {
        writeln!(
            out,
            "{k}: {n} ({:.1}%)",
            100.0 * n as f64 / total.max(1) as f64
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::process::ExitCode;

    use slopvac_context::Error;

    use super::{refusal, run};

    #[test]
    fn a_budget_refusal_prints_its_code_and_exits_2() {
        let error = Error::SentenceLimit { limit: 7 };
        let (line, code) = refusal(&error);
        assert_eq!(line, format!("error[context-budget-exceeded]: {error}"));
        assert_eq!(code, 2);
    }

    #[test]
    fn any_other_error_exits_1() {
        let error = Error::Parse("bad".to_owned());
        let (line, code) = refusal(&error);
        assert_eq!(line, format!("error[{}]: {error}", error.code()));
        assert_eq!(code, 1);
    }

    fn run_on(text: &str) -> (ExitCode, String, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.md");
        std::fs::write(&path, text).unwrap();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run([path.display().to_string()], &mut out, &mut err);
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    #[test]
    fn an_over_budget_document_prints_the_coded_refusal_to_stderr_and_exits_2() {
        let text = "Go. ".repeat(300_000);
        let limit = text.len() / 8 + 65_536;
        let (code, out, err) = run_on(&text);
        assert_eq!(code, ExitCode::from(2));
        assert_eq!(out, "");
        assert_eq!(
            err,
            format!("error[context-budget-exceeded]: the text has more than {limit} sentences\n")
        );
    }

    #[test]
    fn a_document_within_budget_reports_to_stdout_and_exits_0() {
        let (code, out, err) = run_on("The cache holds 10 entries.\n");
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(out.starts_with("sentences: 1"), "{out}");
        assert_eq!(err, "");
    }

    /// A writer whose every write fails, as a closed pipe does.
    struct Closed;

    impl std::io::Write for Closed {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_report_that_cannot_be_written_exits_1_and_says_so_on_stderr() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.md");
        std::fs::write(&path, "The cache holds 10 entries.\n").unwrap();
        let mut err = Vec::new();
        let code = run([path.display().to_string()], &mut Closed, &mut err);
        assert_eq!(code, ExitCode::from(1));
        let err = String::from_utf8(err).unwrap();
        assert!(
            err.starts_with("tagstat: cannot write the report: "),
            "{err}"
        );
        assert_eq!(err.lines().count(), 1, "{err}");
    }
}
