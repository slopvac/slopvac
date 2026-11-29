//! The reader of marked blocks in a contract document, shared by the drift test of
//! plugin-protocol.md section 10 in `slopvac-plugins` and the table tests of policies.md
//! section 3.5 in `slopvac`.
//!
//! One pass reads the section that a [`Section`] names. It finds each block between a whole-line
//! begin marker and its end marker, `<!-- PREFIX:NAME begin -->` and `<!-- PREFIX:NAME end -->`,
//! and the table rows of the section outside every block. Code fences hide everything inside
//! them. Any other line that holds the marker prefix is an error, so no reader can take a loose
//! marker differently.
#![allow(
    dead_code,
    unreachable_pub,
    missing_docs,
    reason = "shared by test binaries that each use part of it"
)]

/// The section of a document that holds the blocks.
#[derive(Debug, Clone, Copy)]
pub struct Section {
    /// The level of the ATX heading that opens the section.
    pub level: usize,
    /// The exact title of that heading.
    pub title: &'static str,
    /// The marker prefix, such as `generated`.
    pub prefix: &'static str,
    /// How the section is named in an error.
    pub label: &'static str,
    /// The indents a marker and its rows may carry: none, and two spaces for a table inside a
    /// list item.
    pub indents: &'static [&'static str],
}

/// What one pass over the document finds: each block with its text, and the table rows of the
/// section outside every block.
#[derive(Debug, Default)]
pub struct Scan {
    pub blocks: Vec<(String, String)>,
    pub stray: Vec<String>,
}

/// The opening run of a fenced code block: its character and length (`CommonMark`).
fn fence_open(line: &str) -> Option<(char, usize)> {
    let text = line.trim_start_matches(' ');
    if line.len() - text.len() > 3 {
        return None;
    }
    let ch = text.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let run = text.chars().take_while(|&c| c == ch).count();
    // A backtick fence cannot hold a backtick in its info string.
    (run >= 3 && !(ch == '`' && text[run..].contains('`'))).then_some((ch, run))
}

/// Whether `line` closes a fence opened with `ch` and `run`: a run at least as long, then
/// nothing but white space.
fn fence_close(line: &str, ch: char, run: usize) -> bool {
    let text = line.trim_start_matches(' ');
    let found = text.chars().take_while(|&c| c == ch).count();
    line.len() - text.len() <= 3 && found >= run && text[found..].trim().is_empty()
}

/// The name and edge of a whole-line marker with `prefix`: `true` for begin.
fn marker<'a>(line: &'a str, prefix: &str) -> Option<(&'a str, bool)> {
    let rest = line
        .strip_prefix("<!-- ")?
        .strip_prefix(prefix)?
        .strip_prefix(':')?;
    let (name, begin) = rest
        .strip_suffix(" begin -->")
        .map(|name| (name, true))
        .or_else(|| rest.strip_suffix(" end -->").map(|name| (name, false)))?;
    let valid = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    valid.then_some((name, begin))
}

/// The level and title of an ATX heading: up to three spaces of indent, one to six `#`, then
/// a space or tab, or the end of the line (`CommonMark`). A closing run of `#` is not part
/// of the title.
fn atx_heading(line: &str) -> Option<(usize, &str)> {
    let text = line.trim_start_matches(' ');
    if line.len() - text.len() > 3 {
        return None;
    }
    let level = text.chars().take_while(|&c| c == '#').count();
    let rest = &text[level..];
    if !(1..=6).contains(&level) || !(rest.is_empty() || rest.starts_with([' ', '\t'])) {
        return None;
    }
    let title = rest.trim();
    let closed = title.trim_end_matches('#');
    let title =
        if closed.len() < title.len() && (closed.is_empty() || closed.ends_with([' ', '\t'])) {
            closed.trim_end()
        } else {
            title
        };
    Some((level, title))
}

/// Read the blocks and the stray rows of `section` in `doc`.
pub fn scan(doc: &str, section: &Section) -> Result<Scan, String> {
    let loose = format!("<!-- {}:", section.prefix);
    let mut out = Scan::default();
    let mut fence: Option<(char, usize)> = None;
    let mut open: Option<(String, String)> = None;
    let mut inside = false;
    let mut heading = false;
    for line in doc.lines() {
        // A fence decides only which marker and heading lines count. Inside a block, the
        // raw text between the markers is kept, fences included.
        let mut counts = fence.is_none();
        if let Some((ch, run)) = fence {
            if fence_close(line, ch, run) {
                fence = None;
            }
        } else if let Some(found) = fence_open(line) {
            fence = Some(found);
            counts = false;
        }
        if !counts {
            if let Some((_, text)) = open.as_mut() {
                text.push_str(line);
                text.push('\n');
            }
            continue;
        }
        // A heading at the section's level or above ends the section, and only the exact
        // title at that level opens it.
        if let Some((level, title)) = atx_heading(line)
            && level <= section.level
        {
            inside = level == section.level && title == section.title;
            heading |= inside;
        }
        if line.contains(&loose) {
            match (marker(line, section.prefix), open.take()) {
                (Some((name, true)), None) if inside => {
                    open = Some((name.to_owned(), String::new()));
                }
                (Some((name, true)), None) => {
                    return Err(format!("block `{name}` is outside {}", section.label));
                }
                (Some((name, false)), Some((begun, text))) if name == begun => {
                    out.blocks.push((begun, text));
                }
                _ => return Err(format!("loose or unbalanced marker line: {line:?}")),
            }
        } else if let Some((_, text)) = open.as_mut() {
            text.push_str(line);
            text.push('\n');
        } else if inside && line.trim_start().starts_with('|') {
            out.stray.push(line.to_owned());
        }
    }
    match open {
        Some((name, _)) => Err(format!("block `{name}` is never closed")),
        None if !heading => Err(format!(
            "the `{} {}` heading is missing",
            "#".repeat(section.level),
            section.title
        )),
        None => Ok(out),
    }
}

/// The text of the one block `name` in `section`. A missing or repeated block means the
/// document drifted.
pub fn block_in(doc: &str, section: &Section, name: &str) -> Result<String, String> {
    let mut found = scan(doc, section)?
        .blocks
        .into_iter()
        .filter(|(block, _)| block == name);
    match (found.next(), found.next()) {
        (Some((_, text)), None) => Ok(text),
        (first, second) => Err(format!(
            "`{name}` needs exactly one block, found {}",
            usize::from(first.is_some()) + usize::from(second.is_some())
        )),
    }
}

/// The code in the first cell of each row of the one table in block `name`, after its header
/// and separator rows.
pub fn codes_in(doc: &str, section: &Section, name: &str) -> Result<Vec<String>, String> {
    // STUB(slopvac-8l4.2.65): the red tests run against no rows; the reader replaces it.
    let _ = (doc, section, name);
    Ok(Vec::new())
}
