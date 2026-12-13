//! The result of linting one buffer, in the shape the LSP handlers use.

use std::fmt::Write as _;
use std::sync::Arc;

use slopvac_engine::extract_code;
use slopvac_messages::{Catalog, render};
use slopvac_model::{Edit, Finding, Notice, NoticeLevel, RuleId, Severity, Span};

use crate::binary_host::is_binary_host;
use crate::linter::{Check, Linter, Problem};
use crate::messages::LspMessage;

/// One diagnostic-worthy item: a finding, a check problem or a failure notice.
#[derive(Debug, Clone)]
pub(crate) struct Item {
    /// Byte range; `None` for a whole-document item, which sits at `line`.
    pub(crate) span: Option<Span>,
    /// Zero-based line of a whole-document item.
    pub(crate) line: usize,
    pub(crate) severity: Severity,
    pub(crate) code: String,
    pub(crate) message: String,
    /// Edits of the finding's fix, in buffer offsets.
    pub(crate) fix: Option<Vec<Edit>>,
    /// The rule an allow directive can name.
    pub(crate) rule: Option<RuleId>,
    /// Markdown for hover.
    pub(crate) hover: String,
}

/// Items for one version of one buffer.
#[derive(Debug)]
pub(crate) struct Analysis {
    /// The generation of the document text that was linted.
    pub(crate) generation: u64,
    /// The config epoch the lint began under (see the server's `epoch`).
    pub(crate) epoch: u64,
    /// The client's version of that text.
    pub(crate) version: i32,
    pub(crate) items: Vec<Item>,
}

/// A replacement as one line of escaped Markdown for the hover. A plugin's term can hold line
/// breaks and Markdown. The sanitizer escapes the markup and every control character but the
/// newline and the tab, and each newline then shows as `\u{a}`, the form the sanitizer gives the
/// other control characters. So no blank line can end the paragraph, and no markup forms. The
/// fix's edit keeps the text as it is.
fn preview(text: &str) -> String {
    slopvac_sanitize::markdown(text).replace('\n', r"\\u\{a\}")
}

/// The diagnostic severity of a notice level.
const fn severity_of(level: NoticeLevel) -> Severity {
    match level {
        NoticeLevel::Info => Severity::Suggestion,
        NoticeLevel::Warning => Severity::Warning,
    }
}

impl Item {
    fn from_finding(f: &Finding) -> Self {
        // The message can carry text that a plugin supplies, such as a term's canonical
        // spelling, so the hover escapes it and it reads as literal text. The diagnostic
        // message and the fix keep it as it is.
        let mut hover = render(&LspMessage::HoverFinding {
            rule: f.rule_id().to_string(),
            severity: format!("{:?}", f.severity()),
            category: f.category().to_string(),
            message: slopvac_sanitize::markdown(f.message().as_str()),
        });
        if !f.matched_text().is_empty() {
            let matched = render(&LspMessage::HoverMatched {
                text: slopvac_sanitize::line(f.matched_text()).replace('`', "'"),
            });
            let _ = write!(hover, "\n\n{matched}");
        }
        if let Some(fix) = f.fix() {
            let texts: Vec<String> = fix
                .edits()
                .iter()
                .map(|e| format!("\"{}\"", preview(&e.text)))
                .collect();
            let fix = render(&LspMessage::HoverFix {
                replacements: texts.join(", "),
            });
            let _ = write!(hover, "\n\n{fix}");
        }
        Self {
            span: f.extent().map(|e| e.span),
            line: f.start().line() - 1,
            severity: f.severity(),
            code: f.rule_id().to_string(),
            message: f.message().to_string(),
            fix: f.fix().map(|fix| fix.edits().to_vec()),
            rule: Some(f.rule_id().clone()),
            hover,
        }
    }

    fn from_problem(p: Problem) -> Self {
        let hover = render(&LspMessage::HoverProblem {
            code: p.code.clone(),
            message: slopvac_sanitize::markdown(&p.message),
        });
        Self {
            span: Some(p.span),
            line: 0,
            severity: p.severity,
            code: p.code,
            message: p.message,
            fix: None,
            rule: None,
            hover,
        }
    }

    /// A part of the check did not run, such as a skipped rule kind or a missing RST
    /// converter. The buffer must not look fully checked.
    fn from_notice(n: &Notice) -> Self {
        let message = render(&LspMessage::Unchecked {
            message: n.message.to_string(),
        });
        // The diagnostic keeps the text; the hover renders Markdown, so it escapes it.
        let hover = render(&LspMessage::Unchecked {
            message: slopvac_sanitize::markdown(&n.message.to_string()),
        });
        Self {
            span: None,
            line: 0,
            severity: severity_of(n.level),
            code: n.code.to_string(),
            hover,
            message,
            fix: None,
            rule: None,
        }
    }

    /// A root notice that is published: only `extract-unsupported` (unsupported content in
    /// a supported input). Any other root notice is not published, and `None` says so. The
    /// notice has no position, so the item sits at the document start. It shows the notice
    /// message as is, with the notice code, at the severity of the notice level.
    fn from_root_notice(n: &Notice) -> Option<Self> {
        if n.code.as_str() != extract_code::UNSUPPORTED {
            return None;
        }
        let message = n.message.to_string();
        Some(Self {
            span: None,
            line: 0,
            severity: severity_of(n.level),
            code: n.code.to_string(),
            hover: message.clone(),
            message,
            fix: None,
            rule: None,
        })
    }

    /// The check could not finish. An unlinted buffer must not look clean (exit 2 semantics).
    fn incomplete(reason: &str) -> Self {
        let notice = LspMessage::LintIncomplete {
            reason: reason.to_owned(),
        };
        let message = render(&notice);
        Self {
            span: None,
            line: 0,
            severity: Severity::Warning,
            code: notice.code().to_owned(),
            hover: message.clone(),
            message,
            fix: None,
            rule: None,
        }
    }
}

/// Lint `text` and run the extra checks.
pub(crate) fn analyze(
    linter: &dyn Linter,
    checks: &[Arc<dyn Check>],
    path: &str,
    generation: u64,
    epoch: u64,
    version: i32,
    text: &str,
) -> Analysis {
    let mut items: Vec<Item> = match linter.lint(path, text) {
        Ok(linted) => linted
            .findings
            .into_iter()
            .map(|f| Item::from_finding(&f))
            .chain(linted.unchecked.into_iter().map(|n| Item::from_notice(&n)))
            .chain(linted.notices.iter().filter_map(Item::from_root_notice))
            .collect(),
        Err(e) => vec![Item::incomplete(&e.0)],
    };
    // A binary container is not text: its checks would read bytes as prose.
    for check in checks.iter().filter(|_| !is_binary_host(path)) {
        items.extend(check.check(path, text).into_iter().map(Item::from_problem));
    }
    Analysis {
        generation,
        epoch,
        version,
        items,
    }
}

/// The result for a document whose path is not text: the buffer is not linted, and it must
/// not look clean.
pub(crate) fn unreadable_path(generation: u64, epoch: u64, version: i32) -> Analysis {
    Analysis {
        generation,
        epoch,
        version,
        items: vec![Item::incomplete(&render(&LspMessage::PathNotUtf8))],
    }
}
