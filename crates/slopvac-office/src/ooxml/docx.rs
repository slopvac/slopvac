//! The docx extractor, which also reads docm, dotx and dotm.
//!
//! It reads the one `w:body` of the main part, then the footnotes, endnotes, comments,
//! headers and footers that the main part relates, in that order, each group in the order
//! of its relationships. Each header and footer reference of the main part must name a
//! relationship of its own type with a target inside the package. The text boxes of a part
//! follow the paragraph that anchors them. Each paragraph with text is one segment, and
//! its span covers its text, tabs and breaks.
//!
//! The text is the accepted view of the tracked changes: `w:del`, `w:delText`, `w:moveFrom`
//! and `w:instrText` are left out, while `w:ins`, `w:moveTo` and field results are read. A
//! paragraph whose mark is deleted or moved away joins the next paragraph, and a deleted
//! table row is left out. In `mc:AlternateContent` only the first `mc:Choice` is read, so
//! text that the `mc:Fallback` repeats appears once.
//!
//! A locator is `<part>#w:p[@w14:paraId=<id>]` when the paragraph stores an id of eight
//! hex digits that no earlier segment of the part used, and `<part>#w:p[<n>]` otherwise,
//! where `n` counts every `w:p` of the part in document order from 1.

use std::collections::HashSet;

use slopvac_extract::{BinaryFormat, DeclineReason, Failure};

use super::opc::{Opc, Part, Relationships, Target, broken, elements};
use crate::extract::Output;
use crate::limits::Limits;
use crate::xml::{Document, Element, Node, parse_xml};

/// The `WordprocessingML` namespace.
const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
/// The Word 2010 namespace that holds `w14:paraId`.
const W14: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
/// The markup compatibility namespace.
const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
/// The prefix of every transitional relationship type.
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
/// The relationships namespace, which holds `r:id`.
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
/// The main document relationship of a Strict package, which this reader declines.
const STRICT_DOCUMENT: &str =
    "http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument";

/// The content types of `WordprocessingML` parts that hold no prose: styles, settings,
/// numbering, fonts and comment metadata without text.
const QUIET: &[&str] = &[
    "application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.webSettings+xml",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.fontTable+xml",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.commentsExtended+xml",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.commentsIds+xml",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.commentsExtensible+xml",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.people+xml",
    "application/vnd.ms-word.stylesWithEffects+xml",
    "application/vnd.ms-word.vbaData+xml",
    "application/vnd.ms-word.keyMapCustomizations+xml",
];

/// A part the main part relates, in reading order: relationship type, content type, root
/// element and role.
const RELATED: &[(&str, &str, &str, &str)] = &[
    ("footnotes", "footnotes", "footnotes", "footnote"),
    ("endnotes", "endnotes", "endnotes", "endnote"),
    ("comments", "comments", "comments", "comment"),
    ("header", "header", "hdr", "header"),
    ("footer", "footer", "ftr", "footer"),
];

/// The content type of the `WordprocessingML` part `kind`.
fn part_type(kind: &str) -> String {
    format!("application/vnd.openxmlformats-officedocument.wordprocessingml.{kind}+xml")
}

#[cfg(test)]
thread_local! {
    /// The paragraph id probes and comparisons made so far, for the tests that bound them.
    static WORK: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Count one paragraph id probe or comparison. A no-op outside tests.
#[cfg_attr(
    not(test),
    expect(
        clippy::missing_const_for_fn,
        reason = "the test build updates a thread-local counter"
    )
)]
fn work() {
    #[cfg(test)]
    WORK.with(|w| w.set(w.get().saturating_add(1)));
}

/// A paragraph id that a locator of the part used. Each comparison of two ids counts as
/// [`work`].
#[derive(Debug)]
struct ParaId(String);

impl PartialEq for ParaId {
    fn eq(&self, other: &Self) -> bool {
        work();
        self.0 == other.0
    }
}

impl Eq for ParaId {}

impl std::hash::Hash for ParaId {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

/// Read a docx package of `format` into `out`.
pub(crate) fn read(
    format: BinaryFormat,
    bytes: &[u8],
    limits: &Limits,
    out: &mut Output,
) -> Result<(), Failure> {
    let main_type = format.main_content_type().ok_or(Failure::Malformed)?;
    let mut opc = Opc::open(bytes, limits)?;
    let office_document = format!("{REL}officeDocument");
    let root = opc.relationships("", &[&office_document, STRICT_DOCUMENT])?;
    let Some(main) = root.of(&office_document).next() else {
        if root.of(STRICT_DOCUMENT).next().is_some() {
            return Err(Failure::Declined(DeclineReason::VariantUnsupported));
        }
        return Err(broken().into());
    };
    let Target::Internal(main) = root.target(main) else {
        return Err(broken().into());
    };
    let part = opc.part(&main, main_type)?;
    let kinds: Vec<String> = RELATED
        .iter()
        .map(|(kind, ..)| format!("{REL}{kind}"))
        .collect();
    let kinds: Vec<&str> = kinds.iter().map(String::as_str).collect();
    let rels = opc.relationships(&main, &kinds)?;
    let doc = parse_part(&part, "document", limits)?;
    check_references(&doc, &rels)?;
    walk(&part, &doc, body(&doc)?, "body", out)?;
    let mut done = HashSet::from([main.to_ascii_lowercase()]);
    for ((_, content_type, root, role), kind) in RELATED.iter().zip(&kinds) {
        for rel in rels.of(kind) {
            // An external target is never followed, and an unsafe one is malformed,
            // because the type is one this reader reads.
            let name = match rels.target(rel) {
                Target::Internal(name) => name,
                Target::External => continue,
                Target::Unsafe => return Err(broken().into()),
            };
            // The content type is checked for every relationship, also one whose target
            // an earlier relationship read, so a part cannot be read under one type and
            // named under another.
            let expected = part_type(content_type);
            if !opc
                .content_type(&name)
                .is_some_and(|t| t.eq_ignore_ascii_case(&expected))
            {
                return Err(broken().into());
            }
            if !done.insert(name.to_ascii_lowercase()) {
                continue;
            }
            let part = opc.part(&name, &expected)?;
            let doc = parse_part(&part, root, limits)?;
            walk(&part, &doc, doc.root(), role, out)?;
        }
    }
    for entry in opc.unread(QUIET) {
        out.skip(entry)?;
    }
    Ok(())
}

/// Parse `part` and check that its root is `w:<root>`.
fn parse_part<'p>(part: &'p Part, root: &str, limits: &Limits) -> Result<Document<'p>, Failure> {
    let doc = parse_xml(&part.bytes, limits)?;
    if !doc.root().has_name(Some(W), root) {
        return Err(broken().into());
    }
    Ok(doc)
}

/// Give the paragraphs of `container`, an element of `doc`, the parsed `part`, to `out`.
fn walk(
    part: &Part,
    doc: &Document<'_>,
    container: Element<'_>,
    role: &'static str,
    out: &mut Output,
) -> Result<(), Failure> {
    Output::check_part(&part.name)?;
    let mut walk = Walk {
        part,
        out,
        paragraphs: paragraph_starts(doc),
        ids: HashSet::new(),
    };
    walk.block(container, role)
}

/// The one `w:body` of the main part `doc`. None, or more than one, is malformed.
fn body<'d>(doc: &'d Document<'_>) -> Result<Element<'d>, Failure> {
    let mut bodies = elements(doc.root()).filter(|e| e.has_name(Some(W), "body"));
    match (bodies.next(), bodies.next()) {
        (Some(body), None) => Ok(body),
        _ => Err(broken().into()),
    }
}

/// Check that each header and footer reference of the main part `doc` names, by its
/// `r:id`, a relationship of its own type whose target is inside the package. The id and
/// type are checked for every reference, the target once for each relationship. A
/// dangling or mistyped reference would drop the prose of a header or footer without a
/// word, so it is malformed (threat model C11).
fn check_references(doc: &Document<'_>, rels: &Relationships) -> Result<(), Failure> {
    let mut resolved = HashSet::new();
    for node in doc.nodes() {
        let Node::Element(e) = node else {
            continue;
        };
        let kind = if e.has_name(Some(W), "headerReference") {
            "header"
        } else if e.has_name(Some(W), "footerReference") {
            "footer"
        } else {
            continue;
        };
        let id = e.attribute(Some(R), "id").ok_or_else(broken)?;
        let rel = rels
            .by_id(id)
            .filter(|rel| rel.kind.strip_prefix(REL) == Some(kind))
            .ok_or_else(broken)?;
        if resolved.insert(id) && !matches!(rels.target(rel), Target::Internal(_)) {
            return Err(broken().into());
        }
    }
    Ok(())
}

/// The start offsets of every `w:p` of `doc`, in document order.
fn paragraph_starts(doc: &Document<'_>) -> Vec<usize> {
    doc.nodes()
        .filter_map(|node| match node {
            Node::Element(e) if e.has_name(Some(W), "p") => Some(e.span().start),
            _ => None,
        })
        .collect()
}

/// The text of a paragraph whose mark is deleted, carried into the next paragraph.
struct Carry {
    text: String,
    bytes: Option<std::ops::Range<usize>>,
}

impl Carry {
    /// Widen the source range of the text to cover the part bytes `span`.
    fn cover(&mut self, span: std::ops::Range<usize>) {
        self.bytes = Some(self.bytes.take().map_or(span.clone(), |b| {
            b.start.min(span.start)..b.end.max(span.end)
        }));
    }
}

/// The walk over one part.
struct Walk<'w> {
    part: &'w Part,
    out: &'w mut Output,
    paragraphs: Vec<usize>,
    /// The paragraph ids this part has used in a locator.
    ids: HashSet<ParaId>,
}

impl Walk<'_> {
    /// Claim the paragraph id `id` for a locator: true when no earlier segment of the part
    /// used it.
    fn claim(&mut self, id: &str) -> bool {
        work();
        self.ids.insert(ParaId(id.to_owned()))
    }

    /// Read the block content of `container`: paragraphs, tables and the elements that
    /// wrap them.
    fn block(&mut self, container: Element<'_>, role: &'static str) -> Result<(), Failure> {
        let mut carry: Option<(Carry, Element<'_>)> = None;
        for child in elements(container) {
            if child.has_name(Some(W), "p") {
                let held = carry.take().map(|(c, _)| c);
                carry = self.paragraph(child, role, held)?.map(|c| (c, child));
                continue;
            }
            if let Some((held, p)) = carry.take() {
                self.emit(p, role, held)?;
            }
            if skipped(child) || (child.has_name(Some(W), "tr") && row_deleted(child)) {
                continue;
            }
            if child.has_name(Some(MC), "AlternateContent") {
                if let Some(choice) = elements(child).find(|e| e.has_name(Some(MC), "Choice")) {
                    self.block(choice, role)?;
                }
                continue;
            }
            let inner = if child.has_name(Some(W), "tc") && role == "body" {
                "table-cell"
            } else {
                role
            };
            self.block(child, inner)?;
        }
        if let Some((held, p)) = carry {
            self.emit(p, role, held)?;
        }
        Ok(())
    }

    /// Read the paragraph `p`, starting from the text `held` that a deleted mark carried.
    /// Returns the text to carry on when the mark of `p` is deleted too.
    fn paragraph(
        &mut self,
        p: Element<'_>,
        role: &'static str,
        held: Option<Carry>,
    ) -> Result<Option<Carry>, Failure> {
        let mut text = held.unwrap_or(Carry {
            text: String::new(),
            bytes: None,
        });
        let mut boxes = Vec::new();
        self.inline(p, &mut text, &mut boxes)?;
        let carried = if mark_deleted(p) {
            Some(text)
        } else {
            let role = if role == "body" { body_role(p) } else { role };
            self.emit(p, role, text)?;
            None
        };
        for content in boxes {
            self.block(content, "text-box")?;
        }
        Ok(carried)
    }

    /// Append the accepted text inside `element` to `text`, and collect its text boxes.
    fn inline<'d>(
        &mut self,
        element: Element<'d>,
        text: &mut Carry,
        boxes: &mut Vec<Element<'d>>,
    ) -> Result<(), Failure> {
        for node in element.children() {
            let child = match node {
                Node::Element(child) => child,
                Node::Text(_) => continue,
            };
            if child.has_name(Some(MC), "AlternateContent") {
                if let Some(choice) = elements(child).find(|e| e.has_name(Some(MC), "Choice")) {
                    self.inline(choice, text, boxes)?;
                }
                continue;
            }
            if child.namespace() != Some(W) {
                self.inline(child, text, boxes)?;
                continue;
            }
            match child.local_name() {
                "t" => {
                    for node in child.children() {
                        if let Node::Text(run) = node {
                            self.out.room(text.text.len(), run.text().len())?;
                            text.text.push_str(run.text());
                            text.cover(run.span());
                        }
                    }
                }
                "tab" | "br" | "cr" => {
                    self.out.room(text.text.len(), 1)?;
                    text.text.push(if child.local_name() == "tab" {
                        '\t'
                    } else {
                        '\n'
                    });
                    text.cover(child.span());
                }
                "txbxContent" => boxes.push(child),
                "pPr" | "rPr" => {}
                _ if skipped(child) => {}
                _ => self.inline(child, text, boxes)?,
            }
        }
        Ok(())
    }

    /// Give the text of the paragraph `p` to the output as one segment, unless it is blank.
    fn emit(&mut self, p: Element<'_>, role: &'static str, text: Carry) -> Result<(), Failure> {
        if text.text.trim().is_empty() {
            return Ok(());
        }
        let id = p
            .attribute(Some(W14), "paraId")
            .filter(|id| id.len() == 8 && id.bytes().all(|b| b.is_ascii_hexdigit()));
        let suffix = if let Some(id) = id.filter(|id| self.claim(id)) {
            format!("#w:p[@w14:paraId={id}]")
        } else {
            let start = p.span().start;
            let n = self
                .paragraphs
                .partition_point(|s| *s < start)
                .saturating_add(1);
            format!("#w:p[{n}]")
        };
        let span = self.part.span(text.bytes.unwrap_or_else(|| p.span()));
        self.out
            .push(&self.part.name, &suffix, span, text.text, role)
    }
}

/// Whether `element` is left out of the accepted view, with everything inside it.
fn skipped(element: Element<'_>) -> bool {
    (element.namespace() == Some(W)
        && matches!(
            element.local_name(),
            "del" | "delText" | "moveFrom" | "instrText" | "sectPr"
        ))
        || element.has_name(Some(MC), "Fallback")
}

/// The `w:pPr` of a paragraph, or the `w:trPr` of a row: the first child named `local`.
fn properties<'d>(element: Element<'d>, local: &str) -> Option<Element<'d>> {
    elements(element).find(|e| e.has_name(Some(W), local))
}

/// Whether the mark of the paragraph `p` is deleted or moved away.
fn mark_deleted(p: Element<'_>) -> bool {
    properties(p, "pPr")
        .and_then(|ppr| properties(ppr, "rPr"))
        .is_some_and(|rpr| {
            elements(rpr).any(|e| e.has_name(Some(W), "del") || e.has_name(Some(W), "moveFrom"))
        })
}

/// Whether the table row `tr` is deleted.
fn row_deleted(tr: Element<'_>) -> bool {
    properties(tr, "trPr").is_some_and(|trpr| elements(trpr).any(|e| e.has_name(Some(W), "del")))
}

/// The role of a body paragraph: a heading by its style, a list item by its numbering,
/// else body text.
fn body_role(p: Element<'_>) -> &'static str {
    let Some(ppr) = properties(p, "pPr") else {
        return "body";
    };
    let style = properties(ppr, "pStyle").and_then(|s| s.attribute(Some(W), "val"));
    if style.is_some_and(|s| {
        s.eq_ignore_ascii_case("title")
            || s.get(..7)
                .is_some_and(|head| head.eq_ignore_ascii_case("heading"))
    }) {
        "heading"
    } else if properties(ppr, "numPr").is_some() {
        "list-item"
    } else {
        "body"
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::expect_used,
        clippy::panic,
        reason = "test code: a panic is a failed test"
    )]

    use std::fmt::Write as _;
    use std::io::{Cursor, Write as _};

    use slopvac_extract::{BinaryFormat, Extraction, Reply};
    use zip::write::{SimpleFileOptions, ZipWriter};

    use super::{R, REL, W, W14, WORK};
    use crate::ooxml::opc::RESOLVED;

    /// A docx whose main part holds `body` and has the relationships `rels`, with the
    /// extra `entries`, each a name, a content type and its bytes.
    fn docx(body: &str, rels: &str, entries: &[(&str, &str, String)]) -> Vec<u8> {
        let main = BinaryFormat::Docx.main_content_type().expect("a main type");
        let mut types = format!(
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/word/document.xml" ContentType="{main}"/>"#
        );
        for (name, content_type, _) in entries {
            write!(
                types,
                r#"<Override PartName="/{name}" ContentType="{content_type}"/>"#
            )
            .expect("write to a String");
        }
        types.push_str("</Types>");
        let relationships = |inner: &str| {
            format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{inner}</Relationships>"#
            )
        };
        let mut all = vec![
            ("[Content_Types].xml".to_owned(), types),
            (
                "_rels/.rels".to_owned(),
                relationships(
                    r#"<Relationship Id="r" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>"#,
                ),
            ),
            (
                "word/_rels/document.xml.rels".to_owned(),
                relationships(rels),
            ),
            (
                "word/document.xml".to_owned(),
                format!(
                    r#"<w:document xmlns:w="{W}" xmlns:w14="{W14}" xmlns:r="{R}"><w:body>{body}</w:body></w:document>"#
                ),
            ),
        ];
        all.extend(
            entries
                .iter()
                .map(|(name, _, data)| ((*name).to_owned(), data.clone())),
        );
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in all {
            writer
                .start_file(name, SimpleFileOptions::default())
                .expect("start entry");
            writer.write_all(data.as_bytes()).expect("write entry");
        }
        writer.finish().expect("finish").into_inner()
    }

    /// Extract `bytes` as a docx, require a read result, and give it with the paragraph id
    /// work it took.
    fn counted(bytes: &[u8]) -> (Extraction, u64) {
        WORK.with(|w| w.set(0));
        let reply = crate::extract::extract(BinaryFormat::Docx, bytes);
        let work = WORK.with(std::cell::Cell::get);
        let Reply::Read(extraction) = reply else {
            panic!("expected a read result, got {reply:?}");
        };
        (extraction, work)
    }

    /// The paragraph id work for a body of `n` paragraphs with distinct ids.
    fn paragraph_id_work(n: u32) -> u64 {
        let mut body = String::new();
        for i in 0..n {
            write!(
                body,
                r#"<w:p w14:paraId="{i:08X}"><w:r><w:t>x</w:t></w:r></w:p>"#
            )
            .expect("write to a String");
        }
        let (extraction, work) = counted(&docx(&body, "", &[]));
        assert_eq!(extraction.segments.len(), n as usize);
        work
    }

    /// Each paragraph id is one set probe, with a comparison only when two hashes meet, so
    /// the work doubles with the paragraphs. A scan of the earlier ids makes about n²/2
    /// comparisons, which quadruple.
    #[test]
    fn paragraph_id_work_grows_linearly() {
        let small = paragraph_id_work(2_000);
        let large = paragraph_id_work(4_000);
        assert!(small <= 2 * 2_000, "work {small} for 2,000 paragraphs");
        assert!(
            large <= 3 * small,
            "work {large} for 4,000 paragraphs after {small} for 2,000"
        );
    }

    /// The targets resolved for a main part with `references` header references that
    /// all name one header relationship.
    fn header_resolutions(references: usize) -> u64 {
        let sect = r#"<w:headerReference w:type="default" r:id="h1"/>"#.repeat(references);
        let body = format!("<w:p><w:r><w:t>Body.</w:t></w:r></w:p><w:sectPr>{sect}</w:sectPr>");
        let rels = format!(r#"<Relationship Id="h1" Type="{REL}header" Target="header1.xml"/>"#);
        let header = (
            "word/header1.xml",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml",
            format!(r#"<w:hdr xmlns:w="{W}"><w:p><w:r><w:t>Header.</w:t></w:r></w:p></w:hdr>"#),
        );
        let bytes = docx(&body, &rels, &[header]);
        RESOLVED.with(|r| r.set(0));
        let (extraction, _) = counted(&bytes);
        let resolved = RESOLVED.with(std::cell::Cell::get);
        let texts: Vec<&str> = extraction
            .segments
            .iter()
            .map(|s| s.text.as_str())
            .collect();
        assert_eq!(texts, ["Body.", "Header."]);
        resolved
    }

    /// Each reference is checked for its id and type, but the target of its relationship
    /// is resolved once, however many references name it.
    #[test]
    fn header_references_resolve_their_relationship_once() {
        assert_eq!(header_resolutions(1_000), header_resolutions(1));
    }
}
