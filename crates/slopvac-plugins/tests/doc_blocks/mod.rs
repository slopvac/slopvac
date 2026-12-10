//! The reader of marked blocks in a contract document, shared by the drift test of
//! plugin-protocol.md section 10 in `slopvac-plugins` and the table tests of policies.md
//! section 3.5 in `slopvac`.
//!
//! One pass reads the section that a [`Section`] names. It finds each block between a whole-line
//! begin marker and its end marker, `<!-- PREFIX:NAME begin -->` and `<!-- PREFIX:NAME end -->`,
//! and the table rows of the section outside every block. `pulldown-cmark` reads the block
//! structure, so a heading-shaped, marker or row line inside a code block, or inside an HTML
//! block after its first line, counts for nothing, and only a top-level heading opens or ends a
//! section. Any other line that holds the marker prefix is an error, so no reader can take a
//! loose marker differently.
#![allow(
    dead_code,
    unreachable_pub,
    missing_docs,
    reason = "shared by test binaries that each use part of it"
)]

/// The section of a document that holds the blocks.
#[derive(Debug, Clone, Copy)]
pub struct Section {
    /// The level of the heading that opens the section.
    pub level: usize,
    /// The exact inline text of that heading.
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

/// How `CommonMark` reads one source line, for the scanners below.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Line {
    /// The first line of a heading at the top level of the document: its level, and its title
    /// as [`heading_title`] reads it, or `None` when the title spans more than one source line,
    /// so the heading ends a section but opens none.
    Heading(usize, Option<String>),
    /// A line of a fenced or indented code block, or a line of an HTML block after its first,
    /// such as the rest of a multi-line comment. It holds no heading, marker or row.
    Hidden,
    /// Any other line. A marker, which is a one-line HTML block, or a table row sits here, and
    /// so does a heading inside a container such as a block quote or a list item.
    Open,
}

/// Each line of `doc`, without its line break, with how `CommonMark` reads it. `CommonMark` ends a
/// line at LF, CRLF or a bare CR, so every break becomes one LF before the parser reads the
/// text, and the parser's offsets, the line index and the split see the same lines. Line `n`
/// here is line `n` of `doc`.
/// `pulldown-cmark` decides the block structure: a line is a heading, code or HTML where its
/// offset events say so, and every other line is open. Only a heading with no open tag around
/// it counts, so a heading in a block quote, a list item or any other container never opens or
/// ends a section.
fn lines(doc: &str) -> Vec<(String, Line)> {
    use frontmatter_spans::LineIndex;
    use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

    let doc = doc.replace("\r\n", "\n").replace('\r', "\n");
    let index = LineIndex::new(&doc);
    let line_of = |offset: usize| index.line_col(offset).line - 1;
    let chunks: Vec<&str> = doc.split_inclusive('\n').collect();
    let mut kinds = vec![Line::Open; chunks.len()];
    // The first and last line, level and inline text of the open heading. An ATX heading takes
    // one line, and a setext heading takes its title lines and its underline.
    let mut heading: Option<(usize, usize, usize, String)> = None;
    // The tags open around the current event. A container holds a heading only through its
    // start and end tags, and no leaf block holds one.
    let mut depth = 0_usize;
    for (event, range) in Parser::new_ext(&doc, Options::ENABLE_TABLES).into_offset_iter() {
        let first = line_of(range.start);
        let last = line_of(range.end.saturating_sub(1).max(range.start));
        let top_level = depth == 0;
        match &event {
            Event::Start(_) => depth += 1,
            Event::End(_) => depth = depth.saturating_sub(1),
            _ => {}
        }
        let hidden = match event {
            Event::Start(Tag::Heading { level, .. }) if top_level => {
                heading = Some((first, last, level as usize, String::new()));
                None
            }
            Event::Text(text) | Event::Code(text) => {
                if let Some((_, _, _, title)) = heading.as_mut() {
                    title.push_str(&text);
                }
                None
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some((line, end, level, title)) = heading.take()
                    && let Some(kind) = kinds.get_mut(line)
                {
                    let raw = chunks
                        .get(line)
                        .copied()
                        .filter(|_| line == end)
                        .map(content);
                    let title = (end <= line + 1).then(|| heading_title(&title, raw));
                    *kind = Line::Heading(level, title);
                }
                None
            }
            Event::Start(Tag::CodeBlock(_)) => Some(first..=last),
            Event::Start(Tag::HtmlBlock) => Some(first + 1..=last),
            _ => None,
        };
        if let Some(kinds) = hidden.and_then(|lines| kinds.get_mut(lines)) {
            kinds.fill(Line::Hidden);
        }
    }
    chunks
        .into_iter()
        .map(|chunk| content(chunk).to_owned())
        .zip(kinds)
        .collect()
}

/// A source chunk without its line feed.
fn content(chunk: &str) -> &str {
    chunk.strip_suffix('\n').unwrap_or(chunk)
}

/// Whether `line`, without the trailing `blanks`, ends in a run of `#` that a blank precedes.
fn closing_run(line: &str, blanks: [char; 2]) -> bool {
    let line = line.trim_end_matches(blanks);
    let text = line.trim_end_matches('#');
    text.len() < line.len() && text.ends_with(blanks)
}

/// The title of a heading from the inline `text` the parser read, and the source line `atx` of
/// an ATX heading. The title loses the ASCII spaces and tabs around it, and no other white
/// space. `CommonMark` ends an ATX heading at a closing run of `#` that a space or a tab
/// precedes; the pinned `pulldown-cmark` drops that run only when a space precedes it and no tab
/// follows it, so the title loses a run that the parser keeps.
fn heading_title(text: &str, atx: Option<&str>) -> String {
    let title = text.trim_matches([' ', '\t']);
    let kept =
        atx.is_some_and(|line| closing_run(line, [' ', '\t']) && !closing_run(line, [' '; 2]));
    if kept {
        title.trim_end_matches('#').trim_end_matches([' ', '\t'])
    } else {
        title
    }
    .to_owned()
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

/// Read the blocks and the stray rows of `section` in `doc`.
pub fn scan(doc: &str, section: &Section) -> Result<Scan, String> {
    let loose = format!("<!-- {}:", section.prefix);
    let mut out = Scan::default();
    let mut open: Option<Block> = None;
    let mut inside = false;
    let mut heading = false;
    for (line, kind) in lines(doc) {
        let line = line.as_str();
        // Code and the rest of an HTML block decide nothing. Inside a block, the raw text
        // between the markers is kept, fences included.
        if kind == Line::Hidden {
            if let Some(block) = open.as_mut() {
                block.text.push_str(line);
                block.text.push('\n');
            }
            continue;
        }
        // A top-level heading at the section's level or above ends the section, and only the
        // exact title at that level opens it.
        if let Line::Heading(level, title) = &kind
            && *level <= section.level
        {
            inside = *level == section.level && title.as_deref() == Some(section.title);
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

/// The raw text of `section` in `doc`, without its heading line: every line up to the next
/// heading at its level or above, code, HTML and markers included, for a reader that parses
/// it. A heading-shaped line in code or HTML, or a heading inside a block quote or a list item,
/// does not end the section. `None` when the heading is missing.
pub fn section_text(doc: &str, section: &Section) -> Option<String> {
    let mut text = None::<String>;
    for (line, kind) in lines(doc) {
        match (kind, text.as_mut()) {
            (Line::Heading(level, _), Some(_)) if level <= section.level => break,
            (Line::Heading(level, title), None) => {
                if level == section.level && title.as_deref() == Some(section.title) {
                    text = Some(String::new());
                }
            }
            (_, Some(found)) => {
                found.push_str(&line);
                found.push('\n');
            }
            (_, None) => {}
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
