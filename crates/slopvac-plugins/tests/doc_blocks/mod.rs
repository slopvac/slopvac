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

/// One block: its name, the indent of its markers and the raw text between them.
#[derive(Debug)]
pub struct Block {
    pub name: String,
    pub indent: &'static str,
    pub text: String,
}

/// What one pass over the document finds: each block with its text, and the table rows of the
/// section outside every block.
#[derive(Debug, Default)]
pub struct Scan {
    pub blocks: Vec<Block>,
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
    let mut open: Option<Block> = None;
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
            if let Some(block) = open.as_mut() {
                block.text.push_str(line);
                block.text.push('\n');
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
            // A marker is the whole line after one of the section's indents.
            let found = section.indents.iter().find_map(|&indent| {
                line.strip_prefix(indent)
                    .and_then(|rest| marker(rest, section.prefix))
                    .map(|(name, begin)| (indent, name, begin))
            });
            match (found, open.take()) {
                (Some((indent, name, true)), None) if inside => {
                    open = Some(Block {
                        name: name.to_owned(),
                        indent,
                        text: String::new(),
                    });
                }
                (Some((_, name, true)), None) => {
                    return Err(format!("block `{name}` is outside {}", section.label));
                }
                (Some((indent, name, false)), Some(block))
                    if name == block.name && indent == block.indent =>
                {
                    out.blocks.push(block);
                }
                _ => return Err(format!("loose or unbalanced marker line: {line:?}")),
            }
        } else if let Some(block) = open.as_mut() {
            block.text.push_str(line);
            block.text.push('\n');
        } else if inside && line.trim_start().starts_with('|') {
            out.stray.push(line.to_owned());
        }
    }
    match open {
        Some(block) => Err(format!("block `{}` is never closed", block.name)),
        None if !heading => Err(format!(
            "the `{} {}` heading is missing",
            "#".repeat(section.level),
            section.title
        )),
        None => Ok(out),
    }
}

/// The raw text of `section` in `doc`, without its heading: every line up to the next heading
/// at its level or above, fences and markers included, for a reader that parses it. A heading
/// inside a fence does not end the section. `None` when the heading is missing.
pub fn section_text(doc: &str, section: &Section) -> Option<String> {
    let mut text = None::<String>;
    let mut fence: Option<(char, usize)> = None;
    for line in doc.lines() {
        let heading = if let Some((ch, run)) = fence {
            if fence_close(line, ch, run) {
                fence = None;
            }
            None
        } else {
            fence = fence_open(line);
            atx_heading(line).filter(|&(level, _)| level <= section.level)
        };
        match (heading, text.as_mut()) {
            (Some(_), Some(_)) => break,
            (Some((level, title)), None) => {
                if level == section.level && title == section.title {
                    text = Some(String::new());
                }
            }
            (None, Some(found)) => {
                found.push_str(line);
                found.push('\n');
            }
            (None, None) => {}
        }
    }
    text
}

/// The text of the one block `name` in `section`. A missing or repeated block means the
/// document drifted.
pub fn block_in(doc: &str, section: &Section, name: &str) -> Result<String, String> {
    one_block(doc, section, name).map(|block| block.text)
}

fn one_block(doc: &str, section: &Section, name: &str) -> Result<Block, String> {
    let mut found = scan(doc, section)?
        .blocks
        .into_iter()
        .filter(|block| block.name == name);
    match (found.next(), found.next()) {
        (Some(block), None) => Ok(block),
        (first, second) => Err(format!(
            "`{name}` needs exactly one block, found {}",
            usize::from(first.is_some()) + usize::from(second.is_some())
        )),
    }
}

/// The first cell of a table row, trimmed.
fn first_cell(row: &str) -> &str {
    row.strip_prefix('|')
        .and_then(|rest| rest.split('|').next())
        .unwrap_or_default()
        .trim()
}

/// The code in the first cell of each row of the one table in block `name`, after its header
/// and separator rows. Every line of the block is a row at the indent of its markers, so a
/// fence, a blank line or a row at another indent is refused.
pub fn codes_in(doc: &str, section: &Section, name: &str) -> Result<Vec<String>, String> {
    let block = one_block(doc, section, name)?;
    let mut rows = Vec::new();
    for line in block.text.lines() {
        match line.strip_prefix(block.indent) {
            Some(row) if row.starts_with('|') => rows.push(row),
            _ => {
                return Err(format!(
                    "block `{name}` holds a line that is not a table row at its indent: {line:?}"
                ));
            }
        }
    }
    let [header, separator, body @ ..] = rows.as_slice() else {
        return Err(format!("block `{name}` holds no code rows"));
    };
    let separator_cell = first_cell(separator);
    if first_cell(header) != "Code"
        || separator_cell.is_empty()
        || !separator_cell.chars().all(|c| c == '-' || c == ':')
    {
        return Err(format!(
            "block `{name}` does not start with a `Code` header and its separator"
        ));
    }
    if body.is_empty() {
        return Err(format!("block `{name}` holds no code rows"));
    }
    body.iter()
        .map(|row| {
            first_cell(row)
                .strip_prefix('`')
                .and_then(|cell| cell.strip_suffix('`'))
                .filter(|code| !code.is_empty() && !code.contains('`'))
                .map(str::to_owned)
                .ok_or_else(|| format!("row {row:?} does not start with a code in backticks"))
        })
        .collect()
}
