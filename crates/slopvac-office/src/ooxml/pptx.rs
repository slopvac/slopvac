//! The pptx extractor, which also reads pptm, ppsx, ppsm, potx and potm.
//!
//! The main part, `ppt/presentation.xml` in practice, lists the slides in `p:sldIdLst`.
//! The slides are read in the order of that list, not of the relationships or file names,
//! and a hidden slide (`show="0"`) is read like any other. A slide relationship that the
//! list does not name is left unread, so it is reported as unsupported.
//!
//! Each slide gives its shapes, then its notes slide, then its comments. The shapes are
//! the `p:sp` of the shape tree in document order, the shapes inside `p:grpSp` at their
//! place, and the cells of a table in `p:graphicFrame`, row by row. In
//! `mc:AlternateContent` only the first `mc:Choice` is read, so text that the
//! `mc:Fallback` repeats appears once. Each `a:p` with text is one segment. The shapes of
//! a notes slide that hold the slide image, slide number, date, header or footer are left
//! out. Comments are the legacy `p:cm` of ECMA-376 part 1, section 19.4, one segment each,
//! and the modern comments of MS-PPTX, namespace
//! `http://schemas.microsoft.com/office/powerpoint/2018/8/main`, with each reply after
//! its comment.
//!
//! After the slides come the slide masters, slide layouts, notes masters and handout
//! masters, each read once, in part-name order. They are reached through relationships
//! only: the presentation relates its slide, notes and handout masters, a slide relates its
//! layout, a layout its master, and a slide master its layouts. A master or layout gives
//! the shapes that are not placeholders (no `p:nvPr/p:ph`), with groups and tables read
//! as on a slide. A placeholder holds prompt text such as "Click to edit Master title
//! style" or the formatting that slides inherit, so it is left out. A master or layout
//! that no relationship reaches is reported as unsupported (threat model C11).
//!
//! A locator is `<part>#<path>`: `p:sp[@id=<id>]/a:p[<k>]` for a shape,
//! `p:graphicFrame[@id=<id>]/a:tbl/a:tr[<r>]/a:tc[<c>]/a:p[<k>]` for a table cell,
//! `p:cm[@idx=<idx>]` for a legacy comment, and `p188:cm[@id=<id>]/a:p[<k>]` with
//! `p188:reply[@id=<id>]` for a modern comment and its replies. The id is the shape,
//! comment or reply id when it is a plain decimal number that no earlier locator of the
//! part used. Otherwise the element is named by position, `p:sp[<n>]`, where `n` counts
//! every element of that name in the part in document order from 1.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;

use slopvac_extract::{BinaryFormat, Failure};

use super::drawingml::{self, A};
use super::ids::IdSet;
use super::opc::{Opc, REL, Relationships, broken, named};
use crate::extract::Output;
use crate::limits::Limits;
use crate::part::Part;
use crate::xml::{Document, Element, Node, elements, parse_xml};

/// The `PresentationML` namespace.
const P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
/// The namespace of modern comments, `p188` in MS-PPTX.
const P188: &str = "http://schemas.microsoft.com/office/powerpoint/2018/8/main";
/// The markup compatibility namespace.
const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
/// The relationships namespace, which holds `r:id`.
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
/// The relationship type of a modern comments part (MS-PPTX).
const MODERN_COMMENTS_REL: &str =
    "http://schemas.microsoft.com/office/2018/10/relationships/comments";
/// The content type of a modern comments part (MS-PPTX).
const MODERN_COMMENTS_TYPE: &str = "application/vnd.ms-powerpoint.comments+xml";

/// The content types of `PresentationML` parts that hold no prose.
const QUIET: &[&str] = &[
    // Presentation-wide settings: print and show options.
    "application/vnd.openxmlformats-officedocument.presentationml.presProps+xml",
    // The view state: zoom, scroll position and the outline pane layout.
    "application/vnd.openxmlformats-officedocument.presentationml.viewProps+xml",
    // Table style definitions: formatting, with no text.
    "application/vnd.openxmlformats-officedocument.presentationml.tableStyles+xml",
    // The legacy comment author list: names and initials, which the comments cite by id.
    "application/vnd.openxmlformats-officedocument.presentationml.commentAuthors+xml",
    // The modern comment author list: the same, with identity provider ids.
    "application/vnd.ms-powerpoint.authors+xml",
    // Binary printer settings.
    "application/vnd.openxmlformats-officedocument.presentationml.printerSettings",
];

/// The content type of the `PresentationML` part `kind`.
fn part_type(kind: &str) -> String {
    format!("application/vnd.openxmlformats-officedocument.presentationml.{kind}+xml")
}

/// Which kind of shape tree a part holds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tree {
    Slide,
    Notes,
    /// A master or layout, whose placeholders are left out.
    Master,
}

/// A part that holds the shapes behind the slides, notes or handouts.
#[derive(Clone, Copy)]
enum Master {
    Slide,
    Layout,
    Notes,
    Handout,
}

impl Master {
    /// The kinds of master that the presentation relates.
    const OF_PRESENTATION: &[Self] = &[Self::Slide, Self::Notes, Self::Handout];

    /// The part kind, as in the relationship type and the content type.
    const fn kind(self) -> &'static str {
        match self {
            Self::Slide => "slideMaster",
            Self::Layout => "slideLayout",
            Self::Notes => "notesMaster",
            Self::Handout => "handoutMaster",
        }
    }

    /// The local name of the root element of the part.
    const fn root(self) -> &'static str {
        match self {
            Self::Slide => "sldMaster",
            Self::Layout => "sldLayout",
            Self::Notes => "notesMaster",
            Self::Handout => "handoutMaster",
        }
    }

    /// The kinds of master that a part of this kind relates.
    const fn relates(self) -> &'static [Self] {
        match self {
            Self::Slide => &[Self::Layout],
            Self::Layout => &[Self::Slide],
            Self::Notes | Self::Handout => &[],
        }
    }

    /// The relationship type that names a part of this kind.
    fn rel(self) -> String {
        format!("{REL}{}", self.kind())
    }
}

/// The masters and layouts found so far, keyed by part name ASCII lower-cased, so that
/// each one is read once and in part-name order. Each name is stored once and shared with
/// the queue, and only a name the package holds is kept, so what is kept is bounded by the
/// ZIP directory.
#[derive(Default)]
struct Masters {
    found: BTreeMap<Rc<str>, Master>,
    /// The masters found whose own relationships are not followed yet.
    pending: Vec<(Rc<str>, Master)>,
}

impl Masters {
    /// The relationship types of the masters of `of`.
    fn kinds(of: &[Master]) -> Vec<String> {
        of.iter().map(|m| m.rel()).collect()
    }

    /// Add each master of a kind in `of` that `rels` relates. An external target is not
    /// followed, and an unsafe one, a missing one or one of another content type is
    /// malformed, as for a slide.
    fn add(&mut self, opc: &Opc<'_>, rels: &Relationships, of: &[Master]) -> Result<(), Failure> {
        for &master in of {
            let kind = master.rel();
            let content_type = part_type(master.kind());
            for rel in rels.of(&kind) {
                let Some(mut name) = named(opc, rels, rel, &content_type)? else {
                    continue;
                };
                if !opc.contains(&name) {
                    return Err(broken().into());
                }
                name.make_ascii_lowercase();
                if let Entry::Vacant(slot) = self.found.entry(Rc::from(name)) {
                    self.pending.push((Rc::clone(slot.key()), master));
                    slot.insert(master);
                }
            }
        }
        Ok(())
    }

    /// Follow the relationships of every master found to the masters they relate, then
    /// read each one in part-name order. A master that relates no kind of master, a notes
    /// or handout master, has its relationships left unread.
    fn read(mut self, opc: &mut Opc<'_>, limits: &Limits, out: &mut Output) -> Result<(), Failure> {
        while let Some((name, master)) = self.pending.pop() {
            if master.relates().is_empty() {
                continue;
            }
            let kinds = Self::kinds(master.relates());
            let kinds: Vec<&str> = kinds.iter().map(String::as_str).collect();
            let rels = opc.relationships(&name, &kinds)?;
            self.add(opc, &rels, master.relates())?;
        }
        for (name, master) in self.found {
            let part = opc.part(&name, &part_type(master.kind()))?;
            let doc = parse_xml(&part.bytes, limits)?;
            walk_tree(&part, &doc, master.root(), Tree::Master, out)?;
        }
        Ok(())
    }
}

/// A part that a slide relates, in reading order.
#[derive(Clone, Copy)]
enum Related {
    Notes,
    Legacy,
    Modern,
}

/// Read a presentation package of `format` into `out`.
pub(crate) fn read(
    format: BinaryFormat,
    bytes: &[u8],
    limits: &Limits,
    out: &mut Output,
) -> Result<(), Failure> {
    let main_type = format.main_content_type().ok_or(Failure::Malformed)?;
    let mut opc = Opc::open(bytes, limits)?;
    let (main, part) = opc.main_part(main_type)?;
    let slide_kind = format!("{REL}slide");
    let mut main_kinds = Masters::kinds(Master::OF_PRESENTATION);
    main_kinds.push(slide_kind.clone());
    let main_kinds: Vec<&str> = main_kinds.iter().map(String::as_str).collect();
    let rels = opc.relationships(&main, &main_kinds)?;
    let doc = parse_xml(&part.bytes, limits)?;
    if !doc.root().has_name(Some(P), "presentation") {
        return Err(broken().into());
    }
    let slide_type = part_type("slide");
    check_slides(&opc, &rels, &slide_kind, &slide_type)?;
    let related = [
        (
            format!("{REL}notesSlide"),
            part_type("notesSlide"),
            Related::Notes,
        ),
        (
            format!("{REL}comments"),
            part_type("comments"),
            Related::Legacy,
        ),
        (
            MODERN_COMMENTS_REL.to_owned(),
            MODERN_COMMENTS_TYPE.to_owned(),
            Related::Modern,
        ),
    ];
    let layout_kind = Master::Layout.rel();
    let kinds: Vec<&str> = related
        .iter()
        .map(|(kind, ..)| kind.as_str())
        .chain([layout_kind.as_str()])
        .collect();
    let mut masters = Masters::default();
    masters.add(&opc, &rels, Master::OF_PRESENTATION)?;
    let mut done = HashSet::from([main.to_ascii_lowercase()]);
    let list = elements(doc.root()).find(|e| e.has_name(Some(P), "sldIdLst"));
    for id in list.into_iter().flat_map(elements) {
        if !id.has_name(Some(P), "sldId") {
            continue;
        }
        let rid = id.attribute(Some(R), "id").ok_or_else(broken)?;
        let rel = rels
            .by_id(rid)
            .filter(|rel| rel.kind == slide_kind)
            .ok_or_else(broken)?;
        let name = named(&opc, &rels, rel, &slide_type)?.ok_or_else(broken)?;
        if !done.insert(name.to_ascii_lowercase()) {
            continue;
        }
        let slide = opc.part(&name, &slide_type)?;
        let slide_doc = parse_xml(&slide.bytes, limits)?;
        walk_tree(&slide, &slide_doc, "sld", Tree::Slide, out)?;
        let slide_rels = opc.relationships(&name, &kinds)?;
        masters.add(&opc, &slide_rels, &[Master::Layout])?;
        for (kind, content_type, what) in &related {
            for rel in slide_rels.of(kind) {
                let Some(target) = named(&opc, &slide_rels, rel, content_type)? else {
                    continue;
                };
                if !done.insert(target.to_ascii_lowercase()) {
                    continue;
                }
                let part = opc.part(&target, content_type)?;
                let doc = parse_xml(&part.bytes, limits)?;
                match what {
                    Related::Notes => walk_tree(&part, &doc, "notes", Tree::Notes, out)?,
                    Related::Legacy => walk_comments(&part, &doc, out, false)?,
                    Related::Modern => walk_comments(&part, &doc, out, true)?,
                }
            }
        }
    }
    masters.read(&mut opc, limits, out)?;
    opc.unread(QUIET, out)
}

/// Require every slide relationship of `rels` to name an existing internal part of the
/// slide type, whether or not the slide list names it. The part is not read here, and an
/// external target is malformed: a slide is never outside the package.
fn check_slides(
    opc: &Opc<'_>,
    rels: &Relationships,
    slide_kind: &str,
    slide_type: &str,
) -> Result<(), Failure> {
    for rel in rels.of(slide_kind) {
        match named(opc, rels, rel, slide_type)? {
            Some(name) if opc.contains(&name) => {}
            _ => return Err(broken().into()),
        }
    }
    Ok(())
}

/// The positions of the elements that a locator may name by position, in document order.
#[derive(Default)]
struct Starts {
    shapes: Vec<usize>,
    frames: Vec<usize>,
    comments: Vec<usize>,
    replies: Vec<usize>,
}

impl Starts {
    fn of(doc: &Document<'_>) -> Self {
        let mut starts = Self::default();
        for node in doc.nodes() {
            let Node::Element(e) = node else {
                continue;
            };
            let list = if e.has_name(Some(P), "sp") {
                &mut starts.shapes
            } else if e.has_name(Some(P), "graphicFrame") {
                &mut starts.frames
            } else if e.has_name(Some(P), "cm") || e.has_name(Some(P188), "cm") {
                &mut starts.comments
            } else if e.has_name(Some(P188), "reply") {
                &mut starts.replies
            } else {
                continue;
            };
            list.push(e.span().start);
        }
        starts
    }

    /// The positions of the elements of `kind`.
    fn list(&self, kind: Kind) -> &[usize] {
        match kind {
            Kind::Shape => &self.shapes,
            Kind::Frame => &self.frames,
            Kind::Comment => &self.comments,
            Kind::Reply => &self.replies,
        }
    }
}

/// The kinds of element that a locator step names.
#[derive(Clone, Copy)]
enum Kind {
    Shape,
    Frame,
    Comment,
    Reply,
}

/// The locator step of one element, built when the first segment under the element is
/// emitted. An element with no text so claims no id, and leaves it to a later element.
struct Step<'e> {
    kind: Kind,
    tag: &'static str,
    key: &'static str,
    element: Element<'e>,
    built: Option<String>,
}

impl<'e> Step<'e> {
    const fn new(kind: Kind, tag: &'static str, key: &'static str, element: Element<'e>) -> Self {
        Self {
            kind,
            tag,
            key,
            element,
            built: None,
        }
    }

    /// The step, claiming its id in `ids` the first time.
    fn get(&mut self, ids: &mut IdSet, starts: &Starts) -> &str {
        let (kind, tag, key, e) = (self.kind, self.tag, self.key, self.element);
        self.built
            .get_or_insert_with(|| Walk::step(ids, kind, starts.list(kind), tag, key, e))
    }
}

/// The walk over one part.
struct Walk<'w> {
    part: &'w Part,
    out: &'w mut Output,
    starts: Starts,
    /// The ids this part has used in a locator.
    ids: IdSet,
}

/// `value` when it is a plain decimal number.
fn decimal(value: Option<&str>) -> Option<&str> {
    value.filter(|v| (1..=10).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_digit()))
}

impl<'w> Walk<'w> {
    fn new(part: &'w Part, doc: &Document<'_>, out: &'w mut Output) -> Result<Self, Failure> {
        Output::check_part(&part.name)?;
        Ok(Self {
            part,
            out,
            starts: Starts::of(doc),
            ids: IdSet::default(),
        })
    }

    /// The locator step for `e`: `<tag>[@<key>=<id>]` when its attribute `key` is a plain
    /// decimal that no earlier step of the part used, else `<tag>[<n>]` by position among
    /// the `starts` of the part.
    fn step(
        ids: &mut IdSet,
        kind: Kind,
        starts: &[usize],
        tag: &str,
        key: &str,
        e: Element<'_>,
    ) -> String {
        // A shape or frame takes its id only from its `p:cNvPr`, never from an `id`
        // attribute on the element itself; a comment uses its own attribute `key`.
        let raw = match kind {
            Kind::Shape | Kind::Frame => cnvpr_id(e),
            Kind::Comment | Kind::Reply => e.attribute(None, key),
        };
        let id = decimal(raw);
        if let Some(id) = id.filter(|id| ids.claim(&format!("{tag}:{id}"))) {
            format!("{tag}[@{key}={id}]")
        } else {
            let at = e.span().start;
            let n = starts.partition_point(|s| *s < at).saturating_add(1);
            format!("{tag}[{n}]")
        }
    }

    /// Give the paragraphs of the text body `body` to the output, under the locator path
    /// of `steps` joined by `/`, then `rest`.
    fn body(
        &mut self,
        steps: &mut [&mut Step<'_>],
        rest: &str,
        body: Element<'_>,
        role: &str,
    ) -> Result<(), Failure> {
        for (k, p) in drawingml::paragraphs(body).enumerate() {
            if let Some(text) = drawingml::text(p, self.out)? {
                let mut path = String::new();
                for (i, step) in steps.iter_mut().enumerate() {
                    if i > 0 {
                        path.push('/');
                    }
                    path.push_str(step.get(&mut self.ids, &self.starts));
                }
                let suffix = format!("#{path}{rest}/a:p[{}]", k.saturating_add(1));
                let span = self.part.span(text.bytes);
                self.out
                    .push(&self.part.name, &suffix, span, text.text, role)?;
            }
        }
        Ok(())
    }

    /// Read the shapes inside `container`: a shape tree, a group, or a `mc:Choice`.
    fn tree(&mut self, container: Element<'_>, tree: Tree) -> Result<(), Failure> {
        for child in elements(container) {
            if child.has_name(Some(P), "sp") {
                self.shape(child, tree)?;
            } else if child.has_name(Some(P), "grpSp") {
                self.tree(child, tree)?;
            } else if child.has_name(Some(P), "graphicFrame") {
                self.frame(child, tree)?;
            } else if child.has_name(Some(MC), "AlternateContent")
                && let Some(choice) = elements(child).find(|e| e.has_name(Some(MC), "Choice"))
            {
                self.tree(choice, tree)?;
            }
        }
        Ok(())
    }

    fn shape(&mut self, sp: Element<'_>, tree: Tree) -> Result<(), Failure> {
        let Some(body) = elements(sp).find(|e| e.has_name(Some(P), "txBody")) else {
            return Ok(());
        };
        let placeholder = elements(sp)
            .find(|e| e.has_name(Some(P), "nvSpPr"))
            .and_then(|nv| elements(nv).find(|e| e.has_name(Some(P), "nvPr")))
            .and_then(|nv| elements(nv).find(|e| e.has_name(Some(P), "ph")))
            .map(|ph| ph.attribute(None, "type").unwrap_or("obj"));
        let role = match (tree, placeholder) {
            (Tree::Master, Some(_))
            | (Tree::Notes, Some("sldImg" | "sldNum" | "dt" | "hdr" | "ftr")) => return Ok(()),
            (Tree::Notes, _) => "notes",
            (Tree::Slide, Some("title" | "ctrTitle")) => "heading",
            (Tree::Slide, _) | (Tree::Master, None) => "body",
        };
        let mut step = Step::new(Kind::Shape, "p:sp", "id", sp);
        self.body(&mut [&mut step], "", body, role)
    }

    fn frame(&mut self, frame: Element<'_>, tree: Tree) -> Result<(), Failure> {
        let table = ["graphic", "graphicData", "tbl"]
            .iter()
            .try_fold(frame, |at, name| {
                elements(at).find(|e| e.has_name(Some(A), name))
            });
        let Some(table) = table else {
            return Ok(());
        };
        let role = if tree == Tree::Notes {
            "notes"
        } else {
            "table-cell"
        };
        let mut frame = Step::new(Kind::Frame, "p:graphicFrame", "id", frame);
        let rows = elements(table).filter(|e| e.has_name(Some(A), "tr"));
        for (r, row) in rows.enumerate() {
            let cells = elements(row).filter(|e| e.has_name(Some(A), "tc"));
            for (c, cell) in cells.enumerate() {
                if let Some(body) = elements(cell).find(|e| e.has_name(Some(A), "txBody")) {
                    let rest = format!(
                        "/a:tbl/a:tr[{}]/a:tc[{}]",
                        r.saturating_add(1),
                        c.saturating_add(1)
                    );
                    self.body(&mut [&mut frame], &rest, body, role)?;
                }
            }
        }
        Ok(())
    }

    /// Read a legacy comment list: one segment per `p:cm`.
    fn legacy(&mut self, list: Element<'_>) -> Result<(), Failure> {
        for cm in elements(list).filter(|e| e.has_name(Some(P), "cm")) {
            let Some(text) = elements(cm).find(|e| e.has_name(Some(P), "text")) else {
                continue;
            };
            let mut value = String::new();
            let mut bytes: Option<std::ops::Range<usize>> = None;
            for node in text.children() {
                if let Node::Text(run) = node {
                    self.out.room(value.len(), run.text().len())?;
                    value.push_str(run.text());
                    let span = run.span();
                    bytes = Some(bytes.take().map_or(span.clone(), |b| {
                        b.start.min(span.start)..b.end.max(span.end)
                    }));
                }
            }
            let Some(bytes) = bytes.filter(|_| !value.trim().is_empty()) else {
                continue;
            };
            let step = Self::step(
                &mut self.ids,
                Kind::Comment,
                self.starts.list(Kind::Comment),
                "p:cm",
                "idx",
                cm,
            );
            let span = self.part.span(bytes);
            self.out
                .push(&self.part.name, &format!("#{step}"), span, value, "comment")?;
        }
        Ok(())
    }

    /// Read a modern comment list: each comment, then its replies.
    fn modern(&mut self, list: Element<'_>) -> Result<(), Failure> {
        for cm in elements(list).filter(|e| e.has_name(Some(P188), "cm")) {
            let mut comment = Step::new(Kind::Comment, "p188:cm", "id", cm);
            if let Some(body) = elements(cm).find(|e| e.has_name(Some(P188), "txBody")) {
                self.body(&mut [&mut comment], "", body, "comment")?;
            }
            let replies = elements(cm).find(|e| e.has_name(Some(P188), "replyLst"));
            for reply in replies
                .into_iter()
                .flat_map(elements)
                .filter(|e| e.has_name(Some(P188), "reply"))
            {
                let mut step = Step::new(Kind::Reply, "p188:reply", "id", reply);
                if let Some(body) = elements(reply).find(|e| e.has_name(Some(P188), "txBody")) {
                    self.body(&mut [&mut comment, &mut step], "", body, "comment")?;
                }
            }
        }
        Ok(())
    }
}

/// The `id` of the `p:cNvPr` inside the non-visual properties of the shape or frame `e`.
fn cnvpr_id(e: Element<'_>) -> Option<&str> {
    elements(e)
        .find(|c| c.has_name(Some(P), "nvSpPr") || c.has_name(Some(P), "nvGraphicFramePr"))
        .and_then(|nv| elements(nv).find(|c| c.has_name(Some(P), "cNvPr")))
        .and_then(|c| c.attribute(None, "id"))
}

/// Read the shape tree of a slide, notes slide, master or layout `doc`, whose root is
/// `p:<root>`.
fn walk_tree(
    part: &Part,
    doc: &Document<'_>,
    root: &str,
    tree: Tree,
    out: &mut Output,
) -> Result<(), Failure> {
    if !doc.root().has_name(Some(P), root) {
        return Err(broken().into());
    }
    let shapes = elements(doc.root())
        .find(|e| e.has_name(Some(P), "cSld"))
        .and_then(|c| elements(c).find(|e| e.has_name(Some(P), "spTree")))
        .ok_or_else(broken)?;
    Walk::new(part, doc, out)?.tree(shapes, tree)
}

/// Read a comment list `doc`, legacy or modern.
fn walk_comments(
    part: &Part,
    doc: &Document<'_>,
    out: &mut Output,
    modern: bool,
) -> Result<(), Failure> {
    let namespace = if modern { P188 } else { P };
    if !doc.root().has_name(Some(namespace), "cmLst") {
        return Err(broken().into());
    }
    let mut walk = Walk::new(part, doc, out)?;
    if modern {
        walk.modern(doc.root())
    } else {
        walk.legacy(doc.root())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

    use std::fmt::Write as _;
    use std::io::{Cursor, Write as _};

    use slopvac_extract::{BinaryFormat, BudgetName, Extraction, Failure};
    use zip::CompressionMethod;
    use zip::write::{SimpleFileOptions, ZipWriter};

    use super::{P, part_type};
    use crate::extract::{OutputLimits, run};
    use crate::limits::Limits;
    use crate::ooxml::ids::WORK;
    use crate::package::LOOKUPS;

    /// A pptx with `slides` slides whose shape trees each hold `shapes`, stored
    /// uncompressed.
    fn deck(slides: u32, shapes: &str) -> Vec<u8> {
        let main = BinaryFormat::Pptx.main_content_type().expect("a main type");
        let slide = part_type("slide");
        let r = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let (mut overrides, mut slide_rels, mut list) =
            (String::new(), String::new(), String::new());
        let mut entries = Vec::new();
        for n in 1..=slides {
            write!(
                overrides,
                r#"<Override PartName="/ppt/slides/slide{n}.xml" ContentType="{slide}"/>"#
            )
            .expect("write to a String");
            write!(
                slide_rels,
                r#"<Relationship Id="s{n}" Type="{r}/slide" Target="slides/slide{n}.xml"/>"#
            )
            .expect("write to a String");
            write!(list, r#"<p:sldId id="{}" r:id="s{n}"/>"#, 255 + n).expect("write to a String");
            entries.push((
                format!("ppt/slides/slide{n}.xml"),
                format!(
                    r#"<p:sld xmlns:p="{P}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree>{shapes}</p:spTree></p:cSld></p:sld>"#
                ),
            ));
        }
        let rels = |inner: &str| {
            format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{inner}</Relationships>"#
            )
        };
        let head = [
            (
                "[Content_Types].xml".to_owned(),
                format!(
                    r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Override PartName="/ppt/presentation.xml" ContentType="{main}"/>{overrides}</Types>"#
                ),
            ),
            (
                "_rels/.rels".to_owned(),
                rels(&format!(
                    r#"<Relationship Id="r" Type="{r}/officeDocument" Target="ppt/presentation.xml"/>"#
                )),
            ),
            (
                "ppt/_rels/presentation.xml.rels".to_owned(),
                rels(&slide_rels),
            ),
            (
                "ppt/presentation.xml".to_owned(),
                format!(
                    r#"<p:presentation xmlns:p="{P}" xmlns:r="{r}"><p:sldIdLst>{list}</p:sldIdLst></p:presentation>"#
                ),
            ),
        ];
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in head.into_iter().chain(entries) {
            writer.start_file(name, options).expect("start entry");
            writer.write_all(data.as_bytes()).expect("write entry");
        }
        writer.finish().expect("finish").into_inner()
    }

    /// `n` shapes that each hold the text `x`, with the shape id `id(i)`.
    fn shapes(n: u32, id: fn(u32) -> u32) -> String {
        let mut out = String::new();
        for i in 0..n {
            write!(
                out,
                r#"<p:sp><p:nvSpPr><p:cNvPr id="{}" name="S"/></p:nvSpPr><p:txBody><a:p><a:r><a:t>x</a:t></a:r></a:p></p:txBody></p:sp>"#,
                id(i)
            )
            .expect("write to a String");
        }
        out
    }

    fn with(segments: u64, text_bytes: u64, shapes: &str) -> Result<Extraction, Failure> {
        let budget = OutputLimits {
            segments,
            text_bytes,
        };
        run(
            BinaryFormat::Pptx,
            &deck(1, shapes),
            &Limits::default(),
            budget,
        )
    }

    /// The id probes and comparisons that reading `n` shapes whose ids come from `id` took.
    fn work(n: u32, id: fn(u32) -> u32) -> u64 {
        WORK.with(|w| w.set(0));
        let extraction = with(u64::MAX, u64::MAX, &shapes(n, id)).expect("a read result");
        assert_eq!(extraction.segments.len(), n as usize);
        WORK.with(std::cell::Cell::get)
    }

    /// Each id is one set probe, however many shapes repeat it, so the work doubles with the
    /// shapes. A scan of the earlier ids would make about n²/2 comparisons, which quadruple.
    #[test]
    fn shape_id_work_grows_linearly() {
        for id in [|_| 4, |i| i] {
            let small = work(2_000, id);
            let large = work(4_000, id);
            assert!(small <= 3 * 2_000, "work {small} for 2,000 shapes");
            assert!(
                large <= 3 * small,
                "work {large} for 4,000 shapes after {small} for 2,000"
            );
        }
    }

    /// The entry lookups that reading a deck of `n` slides took.
    fn lookups(n: u32) -> u64 {
        let bytes = deck(n, &shapes(1, |_| 4));
        LOOKUPS.with(|l| l.set(0));
        let extraction = run(
            BinaryFormat::Pptx,
            &bytes,
            &Limits::default(),
            OutputLimits::CONTRACT,
        )
        .expect("a read result");
        assert_eq!(extraction.segments.len(), n as usize);
        LOOKUPS.with(std::cell::Cell::get)
    }

    /// Each part lookup is one index probe, so the lookups double with the slides. A scan
    /// of the entries for each lookup would make about n² comparisons, which quadruple.
    #[test]
    fn entry_lookup_work_grows_linearly_with_the_slides() {
        let small = lookups(500);
        let large = lookups(1_000);
        assert!(small <= 8 * 500, "{small} lookups for 500 slides");
        assert!(
            large <= 3 * small,
            "{large} lookups for 1,000 slides after {small} for 500"
        );
    }

    #[test]
    fn the_segment_budget_counts_every_segment() {
        assert_eq!(
            with(2, 100, &shapes(2, |i| i)).map(|e| e.segments.len()),
            Ok(2)
        );
        assert_eq!(
            with(2, 100, &shapes(3, |i| i)).map(|e| e.segments.len()),
            Err(Failure::Budget {
                budget: BudgetName::Segments,
                limit: 2,
            })
        );
    }

    #[test]
    fn the_text_budget_counts_the_bytes_of_all_segments() {
        assert_eq!(
            with(10, 3, &shapes(3, |i| i)).map(|e| e.segments.len()),
            Ok(3)
        );
        assert_eq!(
            with(10, 3, &shapes(4, |i| i)).map(|e| e.segments.len()),
            Err(Failure::Budget {
                budget: BudgetName::Text,
                limit: 3,
            })
        );
    }
}
