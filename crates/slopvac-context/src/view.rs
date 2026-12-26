//! Read-only view of a parsed document, as the taggers need it.
//!
//! These types are `slopvac-context`'s input contract. `slopvac-engine` implements them over
//! its prepared blocks and sentences.
//! Offsets are byte offsets into the original file bytes, as in
//! `docs/contract/positions.md`.

use std::ops::Range;

use slopvac_config::frontmatter::{self, Policy, extract, parse_block};
use slopvac_config::tree::Value;

use crate::Error;

/// The block has this kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[schemars(inline)]
pub enum BlockKind {
    /// A heading.
    Heading,
    /// A paragraph.
    Paragraph,
    /// A list item.
    ListItem,
    /// A table row.
    TableRow,
    /// A fenced or indented code block.
    CodeBlock,
    /// A block quote.
    Quote,
}

/// One block of prose with its structural context.
#[derive(Debug, Clone)]
pub struct BlockView<'a> {
    /// Block kind.
    pub kind: BlockKind,
    /// Byte span of the block text in the file.
    pub span: Range<usize>,
    /// Block text.
    pub text: &'a str,
    /// Enclosing heading texts, outermost first. A heading block includes itself.
    pub heading_path: Vec<&'a str>,
    /// Level (1 to 6) of a heading block; `None` for every other block.
    pub heading_level: Option<u8>,
    /// Title of the enclosing admonition, if any.
    pub admonition_title: Option<&'a str>,
}

/// A sentence inside a block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentenceView<'a> {
    /// Byte span in the file.
    pub span: Range<usize>,
    /// Sentence text.
    pub text: &'a str,
}

/// What taggers read from a document.
pub trait DocumentView {
    /// File path as given on the command line.
    fn path(&self) -> &str;
    /// Document title (front matter `title` or the first heading).
    fn title(&self) -> Option<&str>;
    /// Value of a top-level front matter key, as text.
    fn front_matter(&self, key: &str) -> Option<&str>;
    /// Value of a field in the document's versioned `slopvac:` front matter block
    /// (`docs/contract/config.md`, section 3), as text. A document with no valid block, and
    /// a host that does not read one, answer `None`.
    fn slopvac_block(&self, _key: &str) -> Option<&str> {
        None
    }
    /// Length in bytes of the original file, BOM and front matter included.
    fn source_len(&self) -> usize;
    /// Blocks in document order.
    fn blocks(&self) -> Vec<BlockView<'_>>;
    /// Sentences of one block.
    ///
    /// The default splits the block text and stops at [`sentence_budget`] of the document's
    /// length, so a document of very short sentences cannot make a tagger build a record for
    /// each.
    ///
    /// # Errors
    /// Returns [`Error::SentenceLimit`] when the block holds more sentences than that.
    fn sentences<'a>(&self, block: &BlockView<'a>) -> Result<Vec<SentenceView<'a>>, Error> {
        let limit = sentence_budget(self.source_len());
        split_sentences_within(block, limit).ok_or(Error::SentenceLimit { limit })
    }
    /// The byte span in the file of `range`, a range of byte offsets into `block.text`.
    ///
    /// The default reads the block text as a copy of its source, as [`split_sentences`] does,
    /// and answers `None` for a range past the end of the block. A host whose block text is a
    /// projection of the source, with markup removed, maps the range through it.
    fn text_span(&self, block: &BlockView<'_>, range: Range<usize>) -> Option<Range<usize>> {
        let start = block.span.start.checked_add(range.start)?;
        let end = block.span.start.checked_add(range.end)?;
        (range.start <= range.end && end <= block.span.end).then_some(start..end)
    }
}

/// Bytes of a document for each sentence it may hold. Prose holds one every few dozen bytes,
/// so one for every 8 sits far above what prose needs.
const BYTES_PER_SENTENCE: usize = 8;

/// Sentences allowed whatever the length of the document.
const SENTENCE_HEADROOM: usize = 65_536;

/// The sentences a document of `source_len` bytes may hold, and the most a split of its text
/// may build.
#[must_use]
pub fn sentence_budget(source_len: usize) -> usize {
    (source_len / BYTES_PER_SENTENCE).saturating_add(SENTENCE_HEADROOM)
}

/// Split a block into sentences at `.`, `!` or `?` followed by whitespace.
#[must_use]
pub fn split_sentences<'a>(block: &BlockView<'a>) -> Vec<SentenceView<'a>> {
    split_sentences_within(block, usize::MAX).unwrap_or_default()
}

/// Split a block as [`split_sentences`] does, but stop as soon as more than `max` sentences
/// are found, so the result never holds more than `max`. Returns `None` in that case.
#[must_use]
pub fn split_sentences_within<'a>(
    block: &BlockView<'a>,
    max: usize,
) -> Option<Vec<SentenceView<'a>>> {
    let text = block.text;
    let mut out = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if matches!(bytes[i], b'.' | b'!' | b'?') {
            let mut j = i + 1;
            while j < bytes.len() && matches!(bytes[j], b'"' | b'\'' | b')' | b'*' | b'_') {
                j += 1;
            }
            let at_end = j >= bytes.len();
            let spaced = !at_end && bytes[j].is_ascii_whitespace();
            let digit_dot = bytes[i] == b'.'
                && i > 0
                && bytes[i - 1].is_ascii_digit()
                && !at_end
                && bytes[j].is_ascii_digit();
            if (at_end || spaced) && !digit_dot {
                push(&mut out, block, start, j, max)?;
                start = j;
            }
            i = j;
        } else {
            i += 1;
        }
    }
    push(&mut out, block, start, text.len(), max)?;
    Some(out)
}

/// Add the sentence in `a..b` of the block, unless it is empty. `None` when `out` already
/// holds `max` sentences.
fn push<'a>(
    out: &mut Vec<SentenceView<'a>>,
    block: &BlockView<'a>,
    a: usize,
    b: usize,
    max: usize,
) -> Option<()> {
    let raw = block.text.get(a..b).unwrap_or_default();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Some(());
    }
    if out.len() >= max {
        return None;
    }
    let lead = raw.len() - raw.trim_start().len();
    let s = block.span.start + a + lead;
    crate::work::sentence(1);
    out.push(SentenceView {
        span: s..s + trimmed.len(),
        text: trimmed,
    });
    Some(())
}

/// Plain in-memory document for tests and tools.
#[derive(Debug, Default, Clone)]
pub struct PlainDocument {
    /// File path.
    pub path: String,
    /// Document title.
    pub title: Option<String>,
    /// Front matter pairs.
    pub front_matter: Vec<(String, String)>,
    /// String fields of the valid `slopvac:` block.
    pub block: Vec<(String, String)>,
    /// Length in bytes of the source text.
    pub source_len: usize,
    /// Owned blocks.
    pub blocks: Vec<OwnedBlock>,
}

/// Owned counterpart of [`BlockView`].
#[derive(Debug, Clone)]
pub struct OwnedBlock {
    /// Block kind.
    pub kind: BlockKind,
    /// Byte span in the file.
    pub span: Range<usize>,
    /// Text.
    pub text: String,
    /// Heading path.
    pub heading_path: Vec<String>,
    /// Heading level for heading blocks.
    pub heading_level: Option<u8>,
    /// Admonition title.
    pub admonition_title: Option<String>,
}

impl PlainDocument {
    /// Read the front matter of `src` with the config crate's reader, so every format and
    /// boundary it supports works here: YAML, TOML and JSON, a byte order mark, CRLF and a
    /// `...` closer. Fills the top-level scalar fields and the string fields of the
    /// `slopvac:` block as that reader validates them; a block that fails validation
    /// contributes nothing. Returns the byte offset where the front matter ends.
    fn read_front_matter(&mut self, src: &str) -> usize {
        let Some(block) = extract(src) else {
            return 0;
        };
        if let Ok(root) = parse_block(src, &block)
            && let Value::Table(entries) = root.value
        {
            self.front_matter = entries
                .into_iter()
                .filter_map(|e| scalar_text(e.node.value).map(|text| (e.key, text)))
                .collect();
        }
        let read = frontmatter::read(src, &self.path, &Policy::core());
        self.block = read
            .settings
            .into_iter()
            .filter_map(|s| match (s.path.as_slice(), s.value.as_str()) {
                ([key], Some(value)) => Some((key.clone(), value.to_owned())),
                _ => None,
            })
            .collect();
        block.outer.end
    }
}

/// A front matter scalar as text. A table, an array and `null` have none.
fn scalar_text(value: Value) -> Option<String> {
    match value {
        Value::Str(s) | Value::Datetime(s) => Some(s),
        Value::Bool(b) => Some(b.to_string()),
        Value::Int(i) => Some(i.to_string()),
        Value::Float(f) => Some(f.to_string()),
        Value::Null | Value::Array(_) | Value::Table(_) => None,
    }
}

impl PlainDocument {
    /// Build a document from Markdown-ish text: ATX headings and blank-line
    /// separated paragraphs, `- ` list items. Enough for tests and `genre`.
    #[must_use]
    pub fn from_markdown(path: &str, src: &str) -> Self {
        let mut doc = PlainDocument {
            path: path.to_string(),
            source_len: src.len(),
            ..Default::default()
        };
        let mut heads: Vec<(usize, String)> = Vec::new();
        let mut para: Option<(usize, usize, BlockKind)> = None;
        let mut offset = 0;
        let mut fence = false;
        let front_end = doc.read_front_matter(src);
        let flush = |doc: &mut PlainDocument,
                     para: &mut Option<(usize, usize, BlockKind)>,
                     heads: &[(usize, String)]| {
            if let Some((a, b, kind)) = para.take() {
                doc.blocks.push(OwnedBlock {
                    kind,
                    span: a..b,
                    text: src[a..b].replace('\n', " "),
                    heading_path: heads.iter().map(|h| h.1.clone()).collect(),
                    heading_level: None,
                    admonition_title: None,
                });
            }
        };
        for line in src.split_inclusive('\n') {
            let start = offset;
            offset += line.len();
            if start < front_end {
                continue;
            }
            let content = line.trim_end_matches(['\n', '\r']);
            if content.trim_start().starts_with("```") {
                flush(&mut doc, &mut para, &heads);
                fence = !fence;
                continue;
            }
            if fence {
                continue;
            }
            if content.trim().is_empty() {
                flush(&mut doc, &mut para, &heads);
                continue;
            }
            let hashes = content.chars().take_while(|c| *c == '#').count();
            if (1..=6).contains(&hashes) && content[hashes..].starts_with([' ', '\t']) {
                flush(&mut doc, &mut para, &heads);
                let rest = &content[hashes..];
                let lead = rest.len() - rest.trim_start().len();
                let text = {
                    let t = rest.trim();
                    let open = t.trim_end_matches('#');
                    if open.len() < t.len() && open.ends_with([' ', '\t']) {
                        open.trim_end()
                    } else {
                        t
                    }
                    .to_string()
                };
                heads.retain(|h| h.0 < hashes);
                heads.push((hashes, text.clone()));
                if doc.title.is_none() {
                    doc.title = Some(text.clone());
                }
                let a = start + hashes + lead;
                doc.blocks.push(OwnedBlock {
                    kind: BlockKind::Heading,
                    span: a..a + text.len(),
                    text,
                    heading_path: heads.iter().map(|h| h.1.clone()).collect(),
                    heading_level: u8::try_from(hashes).ok(),
                    admonition_title: None,
                });
                continue;
            }
            if let Some(rest) = content.strip_prefix("- ") {
                flush(&mut doc, &mut para, &heads);
                let a = start + 2;
                para = Some((a, a + rest.len(), BlockKind::ListItem));
                continue;
            }
            let end = start + content.len();
            para = Some(match para {
                Some((a, _, kind)) => (a, end, kind),
                None => (start, end, BlockKind::Paragraph),
            });
        }
        flush(&mut doc, &mut para, &heads);
        doc
    }
}

impl DocumentView for PlainDocument {
    fn path(&self) -> &str {
        &self.path
    }
    fn title(&self) -> Option<&str> {
        self.front_matter("title").or(self.title.as_deref())
    }
    fn front_matter(&self, key: &str) -> Option<&str> {
        self.front_matter
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
    fn slopvac_block(&self, key: &str) -> Option<&str> {
        self.block
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
    fn source_len(&self) -> usize {
        self.source_len
    }
    fn blocks(&self) -> Vec<BlockView<'_>> {
        self.blocks
            .iter()
            .map(|b| BlockView {
                kind: b.kind,
                span: b.span.clone(),
                text: &b.text,
                heading_path: b.heading_path.iter().map(String::as_str).collect(),
                heading_level: b.heading_level,
                admonition_title: b.admonition_title.as_deref(),
            })
            .collect()
    }
}
