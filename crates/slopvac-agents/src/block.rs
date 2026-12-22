//! Managed steering blocks.

use std::path::Path;

use slopvac_parse::{IndentedCode, marker_lines};

use crate::error::AgentsError;
use crate::fsx::Project;
use crate::messages::AgentsPhrase;

/// Opening marker of the managed block.
pub const BEGIN: &str = "<!-- slopvac:begin -->";
/// Closing marker of the managed block.
pub const END: &str = "<!-- slopvac:end -->";

/// State of a managed block or file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Not installed.
    Missing,
    /// Installed and equal to what setup would write.
    Current,
    /// Installed but different.
    Stale,
    /// Present but not safe for setup to touch.
    Malformed,
    /// Not wanted and not installed.
    Disabled,
}

impl State {
    /// The word printed by `setup --check`.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Missing => AgentsPhrase::StateMissing,
            Self::Current => AgentsPhrase::StateCurrent,
            Self::Stale => AgentsPhrase::StateStale,
            Self::Malformed => AgentsPhrase::StateMalformed,
            Self::Disabled => AgentsPhrase::StateDisabled,
        }
        .as_static()
    }
}

fn read_utf8(project: &Project, rel: &Path) -> Result<Option<(Vec<u8>, String)>, AgentsError> {
    let Some(bytes) = project.read(rel)? else {
        return Ok(None);
    };
    let text =
        String::from_utf8(bytes.clone()).map_err(|_| AgentsError::NotUtf8(rel.to_path_buf()))?;
    Ok(Some((bytes, text)))
}

/// Byte range of the managed section, ignoring markers inside code blocks. Migrate
/// finds markers with the same scanner.
fn section(text: &str, shown: &str) -> Result<Option<(usize, usize)>, AgentsError> {
    match marker_lines(text, &[BEGIN, END], IndentedCode::CountFirstLine).as_slice() {
        [] => Ok(None),
        [begin, end] if begin.marker == BEGIN && end.marker == END => {
            Ok(Some((begin.start, end.end)))
        }
        _ => Err(AgentsError::MalformedMarkers(shown.into())),
    }
}

/// Line inspections and code-block range visits made by marker scans in this process.
/// Read the difference around setup calls in an otherwise idle test process.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[must_use]
pub fn marker_scan_steps() -> usize {
    slopvac_parse::marker_work()
}

/// The line terminator that ends `text`, if it ends with one. The separator before
/// a new block copies it, so a lone CR after LF lines cannot merge into a CRLF.
fn last_terminator(text: &str) -> Option<&'static str> {
    if text.ends_with("\r\n") {
        Some("\r\n")
    } else if text.ends_with('\n') {
        Some("\n")
    } else if text.ends_with('\r') {
        Some("\r")
    } else {
        None
    }
}

fn newline(text: &str) -> &'static str {
    if text.contains("\r\n") {
        "\r\n"
    } else if text.contains('\n') {
        "\n"
    } else if text.contains('\r') {
        "\r"
    } else {
        "\n"
    }
}

fn native(value: &str, nl: &str) -> String {
    value
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', nl)
}

/// State of the managed block in `rel` against `block`.
#[must_use]
pub fn block_state(project: &Project, rel: &Path, block: &str) -> State {
    let text = match read_utf8(project, rel) {
        Ok(Some((_, text))) => text,
        Ok(None) => return State::Missing,
        Err(_) => return State::Malformed,
    };
    text_state(&text, block)
}

/// State of the managed block in `text` against `block`.
pub(crate) fn text_state(text: &str, block: &str) -> State {
    match section(text, "") {
        Err(_) => State::Malformed,
        Ok(None) => {
            // A block appended after an unterminated code fence would be hidden by it.
            let nl = newline(text);
            let sep = last_terminator(text).unwrap_or(nl);
            let appended = format!("{text}{sep}{}", native(block.trim_end(), nl));
            match section(&appended, "") {
                Ok(Some(_)) => State::Missing,
                _ => State::Malformed,
            }
        }
        Ok(Some((s, e))) => {
            if native(text[s..e].trim(), "\n") == block.trim() {
                State::Current
            } else {
                State::Stale
            }
        }
    }
}

/// Whether `rel` holds a managed block, or a file setup cannot read or parse (which may
/// hide one). A readable file with no markers holds none, even when an unclosed code
/// fence makes it unsafe to append to.
#[must_use]
pub(crate) fn may_hold_block(project: &Project, rel: &Path) -> bool {
    match read_utf8(project, rel) {
        Ok(None) => false,
        Ok(Some((_, text))) => !matches!(section(&text, ""), Ok(None)),
        Err(_) => true,
    }
}

/// Length of the line terminator that ends `s`, or 0.
fn trailing_term(s: &str) -> usize {
    if s.ends_with("\r\n") {
        2
    } else {
        usize::from(s.ends_with(['\n', '\r']))
    }
}

/// Length of the line terminator that starts `s`, or 0.
fn leading_term(s: &str) -> usize {
    if s.starts_with("\r\n") {
        2
    } else {
        usize::from(s.starts_with(['\n', '\r']))
    }
}

/// Whether `s` ends with an empty line: two terminators in a row.
fn ends_with_blank_line(s: &str) -> bool {
    let first = trailing_term(s);
    first > 0 && trailing_term(&s[..s.len() - first]) > 0
}

/// Insert or replace the managed block.
///
/// Every byte outside the block survives. A new block goes at the end of the file
/// after exactly one inserted line terminator, so `remove_block` can take that one
/// terminator back out and restore the original bytes.
pub fn update_block(
    project: &Project,
    rel: &Path,
    block: &str,
    preamble: &str,
) -> Result<bool, AgentsError> {
    let existing = read_utf8(project, rel)?;
    let (before, text) = match &existing {
        Some((b, t)) => (Some(b.as_slice()), t.as_str()),
        None => (None, ""),
    };
    let updated = merged(text, block, preamble, rel)?;
    project.write_atomic(rel, before, updated.as_bytes())
}

/// `text` with the managed block inserted or replaced by `block`, as [`update_block`] writes it.
pub(crate) fn merged(
    text: &str,
    block: &str,
    preamble: &str,
    rel: &Path,
) -> Result<String, AgentsError> {
    let nl = newline(text);
    let body = format!("{}{nl}", native(block.trim_end_matches(['\r', '\n']), nl));
    let updated = if let Some((s, e)) = section(text, &rel.display().to_string())? {
        format!("{}{body}{}", &text[..s], &text[e..])
    } else if text.is_empty() && !preamble.is_empty() {
        let head = native(preamble.trim_end_matches(['\r', '\n']), nl);
        format!("{head}{nl}{nl}{body}")
    } else if text.is_empty() {
        body
    } else {
        let sep = last_terminator(text).unwrap_or(nl);
        format!("{text}{sep}{body}")
    };
    // An unterminated code fence swallows the appended block, so the next run would append
    // another. Refuse instead of writing a block that cannot be found again.
    if section(&updated, &rel.display().to_string())?.is_none() {
        return Err(AgentsError::UnclosedFence(rel.to_path_buf()));
    }
    Ok(updated)
}

/// Fail now if `update_block` would fail on a refused file, so a caller can check every
/// target before it writes any. Reads only.
pub(crate) fn preflight(project: &Project, rel: &Path, block: &str) -> Result<(), AgentsError> {
    let Some((_, text)) = read_utf8(project, rel)? else {
        return Ok(());
    };
    if section(&text, &rel.display().to_string())?.is_some() {
        return Ok(());
    }
    let nl = newline(&text);
    let sep = last_terminator(&text).unwrap_or(nl);
    let appended = format!("{text}{sep}{}", native(block.trim_end(), nl));
    if section(&appended, &rel.display().to_string())?.is_none() {
        return Err(AgentsError::UnclosedFence(rel.to_path_buf()));
    }
    Ok(())
}

/// Remove only the managed block.
///
/// A block at the end of the file also takes back the one line terminator that
/// `update_block` inserted before it. A block in the middle leaves the text around
/// it as it was, except that two blank lines in a row collapse to one.
pub fn remove_block(project: &Project, rel: &Path) -> Result<bool, AgentsError> {
    match removal(project, rel)? {
        Some((bytes, updated)) => project.write_atomic(rel, Some(&bytes), updated.as_bytes()),
        None => Ok(false),
    }
}

/// Fail now if `remove_block` would fail on a refused file, so a caller can check every
/// target before it writes any. Reads only.
pub(crate) fn preflight_removal(project: &Project, rel: &Path) -> Result<(), AgentsError> {
    removal(project, rel).map(|_| ())
}

/// The original bytes and the text without the block, or `None` when there is no block.
fn removal(project: &Project, rel: &Path) -> Result<Option<(Vec<u8>, String)>, AgentsError> {
    let Some((bytes, text)) = read_utf8(project, rel)? else {
        return Ok(None);
    };
    Ok(unmerged(&text, rel)?.map(|updated| (bytes, updated)))
}

/// `text` without its managed block, as [`remove_block`] writes it, or `None` when it has none.
pub(crate) fn unmerged(text: &str, rel: &Path) -> Result<Option<String>, AgentsError> {
    let Some((s, e)) = section(text, &rel.display().to_string())? else {
        return Ok(None);
    };
    let (left, right) = (&text[..s], &text[e..]);
    let updated = if right.is_empty() {
        left[..left.len() - trailing_term(left)].to_owned()
    } else if left.is_empty() || ends_with_blank_line(left) {
        format!("{left}{}", &right[leading_term(right)..])
    } else {
        format!("{left}{right}")
    };
    Ok(Some(updated))
}

/// Whether `content` holds exactly one managed block, so a merge of it can be found again.
pub(crate) fn holds_one_block(content: &str) -> bool {
    matches!(section(content, ""), Ok(Some(_)))
}
