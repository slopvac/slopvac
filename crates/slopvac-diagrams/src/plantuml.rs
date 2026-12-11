//! `PlantUML` extraction, line by line.
//!
//! Handles `@startuml` diagrams: sequence, class, state, activity, and the
//! component family. Other `@start` types (mindmap, gantt and so on) are
//! unsupported. Usecase shorthand such as `(Login)` and `:Actor:` is not read.
//!
//! A PNG that `PlantUML` wrote goes through the PNG chunk walker first (`png.rs`), which
//! finds the `plantuml` chunk in `tEXt`, `zTXt` or `iTXt`. Its text is the raw source, not
//! `PlantUML`'s text encoding: the source lines, then a trailer that names the version.
//! The text is cut after the last `@end` line outside a `/' … '/` comment, so the trailer
//! is never read, and the rest is read as a `.puml` file is. Markers match ASCII
//! case-insensitively, in a PNG and in a `.puml` file. Every fragment reports the span of the
//! whole chunk data and carries its text, so it is not fixable. A text with no `@start`
//! line, or no `@end` line after it, is [`ExtractionStatus::Malformed`]. A valid PNG with
//! no `plantuml` chunk, or with the source of another format, is
//! [`ExtractionStatus::NoSource`]. A compressed chunk inflates against the 32 MiB
//! `png-inflated` cap.

use std::ops::Range;

use crate::messages::DiagramPhrase;
use crate::png;
use crate::sink::{Gather, MAX_INFLATED, Origin, Sink, clip};
use crate::{Extraction, ExtractionStatus, Format, Fragment, Role, line_iter, line_iter_from};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Sequence,
    Class,
    State,
    Activity,
    Component,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Sequence => "sequence",
            Kind::Class => "class",
            Kind::State => "state",
            Kind::Activity => "activity",
            Kind::Component => "component",
        }
    }
}

#[derive(PartialEq, Eq)]
enum Block {
    None,
    Comment,
    Note,
    Legend,
    Title,
    Header,
    Footer,
    Members(String),
    Action,
}

impl Block {
    /// The role and logical name of a block whose lines form one label.
    fn label(&self) -> Option<(Role, &'static str)> {
        match self {
            Block::Note => Some((Role::Note, "note")),
            Block::Legend => Some((Role::Text, "legend")),
            Block::Title | Block::Header | Block::Footer => Some((Role::Title, "title")),
            Block::Action => Some((Role::Node, "action")),
            Block::None | Block::Comment | Block::Members(_) => None,
        }
    }
}

struct Out<'a> {
    kind: Kind,
    frags: Sink,
    /// Where the source sits in the host file.
    origin: Origin,
    /// Work done, summed over the diagram: one per line read plus the bytes each label scan examines.
    work: usize,
    /// The lines of the open multi-line block.
    gather: Gather<'a>,
}

/// The trimmed, unquoted part of `s[range.0..range.1]`, or `None` when nothing is left.
fn kept(s: &str, range: (usize, usize)) -> Option<(usize, usize)> {
    let t = &s[range.0..range.1];
    let lead = t.len() - t.trim_start().len();
    let mut a = range.0 + lead;
    let mut b = a + t.trim().len();
    if b - a >= 2 && s[a..b].starts_with('"') && s[a..b].ends_with('"') {
        a += 1;
        b -= 1;
    }
    (a < b).then_some((a, b))
}

impl<'a> Out<'a> {
    fn push(&mut self, off: usize, s: &str, range: (usize, usize), role: Role, id: &str) {
        if self.frags.is_full() {
            return;
        }
        let Some((a, b)) = kept(s, range) else {
            return;
        };
        let (span, text) = match &self.origin {
            Origin::Direct(_) => (off + a..off + b, None),
            Origin::Whole(whole) => (whole.clone(), Some(s[a..b].to_owned())),
        };
        self.emit(span, text, role, id, false);
    }

    /// Emit one fragment. `joined` marks a gathered multi-line block.
    fn emit(
        &mut self,
        span: Range<usize>,
        text: Option<String>,
        role: Role,
        id: &str,
        joined: bool,
    ) {
        self.frags.push(Fragment {
            span,
            text,
            role,
            joined,
            logical: format!(
                "plantuml.{}/{}[{}]",
                self.kind.name(),
                role.as_str(),
                clip(id)
            ),
        });
    }

    /// Add the kept part of `s[range.0..range.1]` to the open block. `off` is where `s` starts.
    fn gather(&mut self, off: usize, s: &'a str, range: (usize, usize)) {
        if let Some((a, b)) = kept(s, range) {
            self.gather.add(off + a..off + b, &s[a..b]);
        }
    }

    /// Close the open block: emit what it gathered as one fragment.
    fn end_block(&mut self, block: &mut Block) {
        let label = block.label();
        *block = Block::None;
        let (Some((role, id)), Some(gathered)) = (label, self.gather.take()) else {
            return;
        };
        if self.frags.is_full() {
            return;
        }
        let joined = gathered.several();
        let kept = match &self.origin {
            Origin::Direct(_) => gathered.direct(),
            Origin::Whole(whole) => gathered.whole(whole.clone()),
        };
        match kept {
            Some((span, text)) => self.emit(span, text, role, id, joined),
            None => self.frags.exhaust_retained(),
        }
    }
}

fn first_word_lower(t: &str) -> String {
    t.split(|c: char| c.is_whitespace() || c == '(' || c == ':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// What the detection pass skips because it is not a structural statement.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Skip {
    None,
    Comment,
    Note,
    Legend,
    Text,
    Body,
    Action,
}

/// Advance the skip state over one line. Return whether the line is inside a skipped region.
fn skipped(skip: &mut Skip, l: &str) -> bool {
    let lower = l.to_ascii_lowercase();
    let ends = match *skip {
        Skip::None => return false,
        Skip::Comment => l.ends_with("'/"),
        Skip::Note => lower == "end note" || lower == "endnote",
        Skip::Legend => lower == "end legend" || lower == "endlegend",
        Skip::Text => lower.starts_with("end"),
        Skip::Body => l.starts_with('}'),
        Skip::Action => l.contains(';'),
    };
    if ends {
        *skip = Skip::None;
    }
    true
}

fn detect<'a>(lines: impl Iterator<Item = &'a str>) -> Kind {
    let mut state = false;
    let mut class = false;
    let mut activity = false;
    let mut component = false;
    let mut skip = Skip::None;
    for l in lines {
        if skipped(&mut skip, l) {
            continue;
        }
        if l.starts_with("/'") {
            if !l.ends_with("'/") {
                skip = Skip::Comment;
            }
            continue;
        }
        if l.starts_with('\'') || l.starts_with('!') {
            continue;
        }
        if l.starts_with(':') {
            activity = true;
            if !l.contains(';') {
                skip = Skip::Action;
            }
            continue;
        }
        let w = first_word_lower(l);
        let rest = l[w.len().min(l.len())..].trim();
        match w.as_str() {
            "title" | "header" | "footer" | "caption" => {
                if rest.is_empty() {
                    skip = Skip::Text;
                }
                continue;
            }
            "legend" => {
                skip = Skip::Legend;
                continue;
            }
            "note" | "rnote" | "hnote" | "floating" => {
                if colon_outside_quotes(l).is_none() && !l.contains('"') {
                    skip = Skip::Note;
                }
                continue;
            }
            _ => {}
        }
        match w.as_str() {
            "participant" | "autonumber" | "activate" | "deactivate" | "alt" | "loop" | "opt"
            | "par" | "critical" | "group" | "ref" | "return" => return Kind::Sequence,
            "state" => state = true,
            "class" | "interface" | "abstract" | "enum" | "annotation" => class = true,
            "component" | "usecase" | "rectangle" | "node" | "cloud" | "folder" | "frame"
            | "artifact" | "storage" | "card" | "agent" | "package" => component = true,
            "start" | "stop" | "fork" | "while" | "repeat" | "if" | "partition" => activity = true,
            _ => {}
        }
        if BODY_DECLS.contains(&w.as_str()) && l.ends_with('{') {
            skip = Skip::Body;
        }
        let head = colon_outside_quotes(l).map_or(l, |k| &l[..k]);
        if head.contains("[*]") {
            state = true;
        }
    }
    if state {
        Kind::State
    } else if class {
        Kind::Class
    } else if activity {
        Kind::Activity
    } else if component {
        Kind::Component
    } else {
        Kind::Sequence
    }
}

fn colon_outside_quotes(t: &str) -> Option<usize> {
    let mut quoted = false;
    for (i, c) in t.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ':' if !quoted => return Some(i),
            _ => {}
        }
    }
    None
}

fn is_arrow(s: &str) -> bool {
    s.contains("--") || s.contains("->") || s.contains("<-") || s.contains("..") || s.contains("-(")
}

const DECLARATIONS: &[&str] = &[
    "participant",
    "actor",
    "boundary",
    "control",
    "entity",
    "database",
    "collections",
    "queue",
    "component",
    "interface",
    "usecase",
    "rectangle",
    "node",
    "cloud",
    "folder",
    "frame",
    "package",
    "artifact",
    "storage",
    "card",
    "agent",
    "class",
    "abstract",
    "enum",
    "object",
    "state",
    "annotation",
    "label",
    "person",
    "port",
    "portin",
    "portout",
    "stack",
    "file",
];
const CONTAINERS: &[&str] = &[
    "package",
    "rectangle",
    "node",
    "cloud",
    "folder",
    "frame",
    "partition",
    "namespace",
];
const BODY_DECLS: &[&str] = &[
    "class",
    "abstract",
    "enum",
    "interface",
    "object",
    "annotation",
];
const SKIPPED: &[&str] = &[
    "skinparam",
    "hide",
    "show",
    "left",
    "right",
    "top",
    "bottom",
    "scale",
    "autonumber",
    "activate",
    "deactivate",
    "set",
    "end",
    "endif",
    "endwhile",
    "start",
    "stop",
    "fork",
    "detach",
    "kill",
    "split",
    "repeat",
    "else",
    "!",
    "end note",
    "newpage",
    "mainframe",
    "title",
    "header",
    "footer",
    "caption",
    "legend",
    "note",
    "rnote",
    "hnote",
    "floating",
];

pub(crate) fn extract(src: &str, base: usize) -> Extraction {
    extract_counted(src, &Origin::Direct(base)).0
}

pub(crate) fn extract_png(bytes: &[u8], base: usize) -> Extraction {
    let source = match png::walk(bytes) {
        Ok(Some(source)) if source.format == Format::PlantUmlPng => source,
        Ok(_) => return Extraction::failed(ExtractionStatus::NoSource),
        Err(status) => return Extraction::failed(status),
    };
    let whole = Origin::Whole(base + source.span.start..base + source.span.end);
    let mut inflated_left = MAX_INFLATED;
    let text = match source.text(&mut inflated_left) {
        Ok(text) => text,
        Err(error) => return Extraction::failed(error.into()),
    };
    match without_trailer(&text) {
        Ok(src) => extract_counted(src, &whole).0,
        Err(phrase) => Extraction::failed(ExtractionStatus::Malformed(phrase.as_static())),
    }
}

/// The text of a `PlantUML` PNG chunk up to the end of its last `@end` line after its first
/// `@start` line, which drops the trailer `PlantUML` writes after the source. It walks the
/// lines that `blocks` reads and classifies them with [`Markers`], in one pass that keeps no
/// per-line state.
fn without_trailer(text: &str) -> Result<&str, DiagramPhrase> {
    let mut markers = Markers::default();
    let mut started = false;
    let mut cut = None;
    for line in line_iter(text) {
        match markers.classify(line.text.trim()) {
            Marker::Start { .. } => started = true,
            Marker::End { .. } if started => cut = Some(line.start + line.text.len()),
            _ => {}
        }
    }
    if !started {
        return Err(DiagramPhrase::PlantUmlPngNoStart);
    }
    let end = cut.ok_or(DiagramPhrase::PlantUmlPngNoEnd)?;
    Ok(&text[..end])
}

/// What one trimmed line is to the block structure of a source.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Marker {
    /// A line of a `/' … '/` comment, which starts and ends nothing.
    Comment,
    /// An `@start` line. `uml` tells whether its type is `uml`.
    Start { uml: bool },
    /// An `@end` line. `uml` tells whether it is exactly `@enduml`.
    End { uml: bool },
    /// Any other line.
    Other,
}

/// Classifies the lines of a source in order. Markers match ASCII case-insensitively, and a
/// marker inside a `/' … '/` comment is a comment line.
///
/// The casing rule is one rule for every marker: `@start`, the type after it, and `@end`.
/// `PlantUML` itself has not held one rule over time. In `StartUtils.java` of release
/// 1.2026.10 a line opens a block only when it matches `@start` in lower case, and closes it
/// only on a lower-case `@end`. The same file before commit `ac1aa86f10` (March 2026) read
/// `@start` and the diagram type case-insensitively (`DiagramType.check` passes
/// `ignoreCase = true`), and `@end` in lower case only. Reading every marker
/// case-insensitively takes a file the same way whichever release draws it, and `@StartUML`
/// and `@startUML` open a block alike. `blocks` and the PNG trailer cut
/// both use it, so they agree on where a diagram starts and ends.
#[derive(Default)]
struct Markers {
    in_comment: bool,
}

impl Markers {
    /// Classify the next line, trimmed.
    fn classify(&mut self, t: &str) -> Marker {
        let was_comment = self.in_comment;
        if self.in_comment {
            self.in_comment = !t.ends_with("'/");
        } else if t.starts_with("/'") && !t.ends_with("'/") {
            self.in_comment = true;
        }
        if was_comment || self.in_comment || t.starts_with("/'") {
            Marker::Comment
        } else if starts_with_ignore_case(t, "@start") {
            Marker::Start {
                uml: starts_with_ignore_case(t, "@startuml"),
            }
        } else if starts_with_ignore_case(t, "@end") {
            Marker::End {
                uml: t.eq_ignore_ascii_case("@enduml"),
            }
        } else {
            Marker::Other
        }
    }
}

fn starts_with_ignore_case(t: &str, prefix: &str) -> bool {
    t.as_bytes()
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix.as_bytes()))
}

/// The diagram bodies of a source, and whether blocks of other types were left out.
///
/// Each body is the range of the source holding the starts of its lines, so the table
/// grows with the number of blocks, never with the number of lines.
struct Blocks {
    bodies: Vec<Range<usize>>,
    /// The start of the one `@startuml` line inside a body: the marker after lines that had
    /// no marker before them, which is not a body line.
    opener: Option<usize>,
    /// A block of an unsupported `@start` type was skipped.
    skipped: bool,
}

impl Blocks {
    /// The lines of `body`, each trimmed, with the host-file offset of its first byte.
    fn lines<'a>(
        &self,
        src: &'a str,
        base: usize,
        body: &Range<usize>,
    ) -> impl Iterator<Item = (usize, &'a str)> + use<'a> {
        let (end, opener) = (body.end, self.opener);
        line_iter_from(src, body.start)
            .take_while(move |l| l.start < end)
            .filter(move |l| Some(l.start) != opener)
            .map(move |l| {
                let lead = l.text.len() - l.text.trim_start().len();
                (base + l.start + lead, l.text.trim())
            })
    }
}

/// Split the source into diagram bodies, one per `@startuml` to `@enduml` block.
///
/// A body without markers is read as one block. Lines before the first `@startuml` stay in
/// the first block. Lines between blocks are ignored. A terminator must be `@enduml`, and an
/// opened block must close, so a truncated or mismatched diagram is
/// reported instead of read as far as it went. A block of another type (`@startmindmap`
/// and so on) runs to its own `@end` marker and is skipped, so it does not hide the
/// supported blocks around it. [`Markers`] finds the markers: ASCII case-insensitively, and
/// a marker inside a `/' … '/` comment starts nothing.
fn blocks(src: &str) -> Result<Blocks, ExtractionStatus> {
    let mut done = Vec::new();
    // The start of the open body. Its end is the start of the line that closes it.
    let mut current = Some(0);
    let mut opener = None;
    let mut explicit = false;
    let mut skipped = false;
    let mut markers = Markers::default();
    let mut iter = line_iter(src);
    while let Some(source_line) = iter.next() {
        let marker = markers.classify(source_line.text.trim());
        if marker == Marker::Comment {
            continue;
        }
        let opens = matches!(marker, Marker::Start { .. });
        if marker == (Marker::Start { uml: false }) {
            if explicit && current.is_some() {
                return Err(ExtractionStatus::Malformed(
                    DiagramPhrase::MissingEnduml.as_static(),
                ));
            }
            explicit = true;
            skipped = true;
            current = None;
            continue;
        }
        let Some(start) = current else {
            if opens {
                current = Some(iter.next_start());
            }
            continue;
        };
        if opens && !explicit {
            explicit = true;
            opener = Some(source_line.start);
            continue;
        }
        if opens {
            return Err(ExtractionStatus::Malformed(
                DiagramPhrase::MissingEnduml.as_static(),
            ));
        }
        if let Marker::End { uml } = marker {
            if !uml {
                return Err(ExtractionStatus::Malformed(
                    DiagramPhrase::MismatchedTerminator.as_static(),
                ));
            }
            done.push(start..source_line.start);
            current = None;
        }
    }
    if explicit && current.is_some() {
        return Err(ExtractionStatus::Malformed(
            DiagramPhrase::MissingEnduml.as_static(),
        ));
    }
    done.extend(current.map(|start| start..src.len()));
    #[cfg(feature = "test-counters")]
    crate::note_line_table::<Range<usize>>(done.capacity());
    Ok(Blocks {
        bodies: done,
        opener,
        skipped,
    })
}

/// Extract and also return the work done: one per line read, one per body detected, and the
/// bytes label scans examine.
fn extract_counted(src: &str, origin: &Origin) -> (Extraction, usize) {
    let base = match origin {
        Origin::Direct(base) => *base,
        Origin::Whole(_) => 0,
    };
    let blocks = match blocks(src) {
        Ok(found) => found,
        Err(status) => return (Extraction::failed(status), 0),
    };
    if blocks.bodies.is_empty() {
        return (Extraction::failed(unsupported()), 0);
    }
    let mut out = Out {
        kind: Kind::Sequence,
        frags: Sink::default(),
        origin: origin.clone(),
        work: 0,
        gather: Gather::default(),
    };
    let mut first = None;
    for body in &blocks.bodies {
        if out.frags.is_full() {
            break;
        }
        out.work += 1;
        out.kind = detect(blocks.lines(src, base, body).map(|(_, t)| t));
        first.get_or_insert(out.kind);
        let mut block = Block::None;
        for (at, t) in blocks.lines(src, base, body) {
            if out.frags.is_full() {
                break;
            }
            line(&mut out, &mut block, at, t);
        }
        // A block left open at the end of the body still reports what it gathered.
        out.end_block(&mut block);
    }
    let work = out.work;
    let (fragments, hit) = out.frags.finish();
    let status = match hit {
        Some(_) => crate::sink::status(hit),
        None if blocks.skipped => unsupported(),
        None => ExtractionStatus::Ok,
    };
    (
        Extraction {
            diagram: first.map(|kind| format!("plantuml.{}", kind.name())),
            fragments,
            status,
        },
        work,
    )
}

fn unsupported() -> ExtractionStatus {
    ExtractionStatus::Unsupported(DiagramPhrase::PlantUmlUnsupported.as_static())
}

fn lower_eq(t: &str, a: &str, b: &str) -> bool {
    t.eq_ignore_ascii_case(a) || t.eq_ignore_ascii_case(b)
}

/// Consume `t` when a multi-line block is open. Return whether it did.
fn in_block<'a>(out: &mut Out<'a>, block: &mut Block, at: usize, t: &'a str) -> bool {
    match block {
        Block::Comment => {
            if t.ends_with("'/") {
                *block = Block::None;
            }
        }
        Block::Note => {
            if lower_eq(t, "end note", "endnote") {
                out.end_block(block);
            } else {
                out.gather(at, t, (0, t.len()));
            }
        }
        Block::Legend => {
            if lower_eq(t, "end legend", "endlegend") {
                out.end_block(block);
            } else {
                out.gather(at, t, (0, t.len()));
            }
        }
        Block::Title | Block::Header | Block::Footer => {
            if t.to_ascii_lowercase().starts_with("end") {
                out.end_block(block);
            } else {
                out.gather(at, t, (0, t.len()));
            }
        }
        Block::Members(name) => {
            if t.starts_with('}') {
                *block = Block::None;
            } else if !t.starts_with("--") && !t.starts_with("==") && !t.starts_with("..") {
                let name = name.clone();
                out.push(at, t, (0, t.len()), Role::Member, &name);
            }
        }
        Block::Action => {
            let end = t.find(';');
            out.gather(at, t, (0, end.unwrap_or(t.len())));
            if end.is_some() {
                out.end_block(block);
            }
        }
        Block::None => return false,
    }
    true
}

fn line<'a>(out: &mut Out<'a>, block: &mut Block, at: usize, t: &'a str) {
    out.work += 1;
    if t.is_empty() || in_block(out, block, at, t) {
        return;
    }
    if t.starts_with('\'') {
        return;
    }
    if t.starts_with("/'") {
        if !t.ends_with("'/") {
            *block = Block::Comment;
        }
        return;
    }
    if t.starts_with('!') {
        return;
    }
    if t.starts_with(':') && out.kind == Kind::Activity {
        if let Some(end) = t.find(';') {
            out.push(at, t, (1, end), Role::Node, "action");
        } else {
            out.gather(at, t, (1, t.len()));
            *block = Block::Action;
        }
        return;
    }
    let word = first_word_lower(t);
    let after = word.len().min(t.len());
    match word.as_str() {
        "title" | "header" | "footer" | "caption" => {
            let rest = t[after..].trim();
            if rest.is_empty() {
                *block = match word.as_str() {
                    "header" => Block::Header,
                    "footer" => Block::Footer,
                    _ => Block::Title,
                };
            } else {
                out.push(at, t, (after, t.len()), Role::Title, &word);
            }
            return;
        }
        "legend" => {
            *block = Block::Legend;
            return;
        }
        "note" | "rnote" | "hnote" | "floating" => {
            note(out, block, at, t);
            return;
        }
        "return" => {
            out.push(at, t, (after, t.len()), Role::Message, "return");
            return;
        }
        "alt" | "loop" | "opt" | "par" | "critical" | "group" | "break" | "else" | "also"
        | "ref"
            if out.kind == Kind::Sequence =>
        {
            out.push(at, t, (after, t.len()), Role::Group, &word);
            return;
        }
        "if" | "elseif" | "while" | "switch" | "case" | "else" | "repeat" | "endif" => {
            let cond = matches!(word.as_str(), "if" | "elseif" | "while" | "switch");
            parens(out, at, t, cond);
            return;
        }
        "partition" => {
            let rest = t[after..].trim_end_matches('{').trim_end();
            out.push(at, t, (after, after + rest.len()), Role::Group, "partition");
            return;
        }
        w if DECLARATIONS.contains(&w) => {
            declaration(out, block, at, t, w);
            return;
        }
        w if SKIPPED.contains(&w) => return,
        _ => {}
    }
    if t.len() >= 4 && t.starts_with("==") && t.ends_with("==") && out.kind == Kind::Sequence {
        out.push(at, t, (2, t.len() - 2), Role::Group, "separator");
        return;
    }
    let Some(k) = colon_outside_quotes(t) else {
        return;
    };
    if is_arrow(&t[..k]) {
        let role = if out.kind == Kind::Sequence {
            Role::Message
        } else {
            Role::Edge
        };
        out.push(at, t, (k + 1, t.len()), role, t[..k].trim());
    } else {
        let role = match out.kind {
            Kind::State => Role::Node,
            Kind::Class => Role::Member,
            _ => return,
        };
        out.push(at, t, (k + 1, t.len()), role, t[..k].trim());
    }
}

fn note(out: &mut Out<'_>, block: &mut Block, at: usize, t: &str) {
    if let Some(k) = colon_outside_quotes(t) {
        out.push(at, t, (k + 1, t.len()), Role::Note, "note");
    } else if let Some(a) = t.find('"') {
        if let Some(n) = t[a + 1..].rfind('"') {
            out.push(at, t, (a + 1, a + 1 + n), Role::Note, "note");
        }
    } else {
        *block = Block::Note;
    }
}

fn declaration(out: &mut Out<'_>, block: &mut Block, at: usize, t: &str, word: &str) {
    let name = t[word.len()..].split_whitespace().next().unwrap_or("");
    // Clip once, so a long name is not copied into every member of its body.
    let name = clip(name).into_owned();
    let role = if CONTAINERS.contains(&word) {
        Role::Group
    } else {
        Role::Node
    };
    if let Some(a) = t.find('"') {
        if let Some(n) = t[a + 1..].find('"') {
            out.push(at, t, (a + 1, a + 1 + n), role, &name);
        }
    } else if let (Some(a), Some(n)) = (t.find('['), t.find(']'))
        && a < n
    {
        out.push(at, t, (a + 1, n), role, &name);
    }
    if BODY_DECLS.contains(&word) && t.ends_with('{') {
        *block = Block::Members(name);
    }
}

fn parens(out: &mut Out<'_>, at: usize, t: &str, cond: bool) {
    let mut rest = 0;
    let mut first = cond;
    while !out.frags.is_full()
        && let Some(a) = t[rest..].find('(')
    {
        let open = rest + a;
        let Some(n) = t[open..].find(')') else { break };
        out.work += a + n + 1;
        let role = if first { Role::Node } else { Role::Edge };
        out.push(at, t, (open + 1, open + n), role, "branch");
        first = false;
        rest = open + n + 1;
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::{extract_counted, without_trailer};
    use crate::sink::Origin;
    use crate::{ExtractionStatus, Format, MAX_FRAGMENTS, Role, extract};

    /// The cut ends right after the last `@end` line, before its line end, for each line end
    /// the block splitter reads: LF, CRLF and a lone CR.
    #[rstest]
    #[case::lf("\n")]
    #[case::crlf("\r\n")]
    #[case::cr("\r")]
    fn the_trailer_cut_ends_where_the_last_end_line_ends(#[case] end: &str) {
        let source = ["@startuml", "A -> B : kept", "@enduml"].join(end);
        let value = [source.as_str(), "", "@startuml", "A -> B : trailer", ""].join(end);
        assert_eq!(without_trailer(&value), Ok(source.as_str()));
    }

    #[test]
    fn reading_stops_at_the_fragment_cap_instead_of_scanning_the_tail() {
        let doc = |n: usize| format!("@startuml\n{}@enduml\n", "A -> B : m\n".repeat(n));
        let head = doc(MAX_FRAGMENTS + 1);
        let full = doc(MAX_FRAGMENTS + 1 + 50_000);
        assert_eq!(
            extract_counted(&full, &Origin::Direct(0)).1,
            extract_counted(&head, &Origin::Direct(0)).1
        );
    }

    #[test]
    fn blocks_after_the_fragment_cap_are_not_detected() {
        let full = "A -> B : m\n".repeat(MAX_FRAGMENTS + 1);
        let doc = |extra: usize| {
            format!(
                "@startuml\n{full}@enduml\n{}",
                "@startuml\nA -> B : x\n@enduml\n".repeat(extra)
            )
        };
        assert_eq!(
            extract_counted(&doc(50), &Origin::Direct(0)).1,
            extract_counted(&doc(1), &Origin::Direct(0)).1
        );
    }

    #[test]
    fn parenthesised_labels_on_one_line_stop_at_the_fragment_cap() {
        let doc = |n: usize| format!("@startuml\nif {}\n@enduml\n", "(x) ".repeat(n));
        let head = doc(MAX_FRAGMENTS + 1);
        let full = doc(MAX_FRAGMENTS + 1 + 50_000);
        assert_eq!(
            extract_counted(&full, &Origin::Direct(0)).1,
            extract_counted(&head, &Origin::Direct(0)).1
        );
    }

    #[test]
    fn an_opened_diagram_without_an_end_marker_is_malformed() {
        let ex = extract(Format::PlantUml, "@startuml\nA -> B : hi\n", 0);
        assert_eq!(ex.status, ExtractionStatus::Malformed("missing @enduml"));
        assert_eq!(ex.fragments, Vec::new());
    }

    fn labels(src: &str) -> Vec<(Role, String)> {
        extract(Format::PlantUml, src, 0)
            .fragments
            .iter()
            .map(|f| {
                let text = f.text.clone();
                (
                    f.role,
                    text.unwrap_or_else(|| src[f.span.clone()].to_string()),
                )
            })
            .collect()
    }

    fn r(role: Role, s: &str) -> (Role, String) {
        (role, s.to_string())
    }

    #[test]
    fn sequence_diagram() {
        let src = "@startuml\ntitle Checkout\nparticipant \"Payment service\" as P\nA -> P : charge card\nnote right of P : retries twice\nalt card declined\n  P --> A : error\nend\n@enduml\n";
        assert_eq!(
            labels(src),
            [
                r(Role::Title, "Checkout"),
                r(Role::Node, "Payment service"),
                r(Role::Message, "charge card"),
                r(Role::Note, "retries twice"),
                r(Role::Group, "card declined"),
                r(Role::Message, "error"),
            ]
        );
    }

    #[test]
    fn multi_line_note_legend_and_title() {
        let src = "@startuml\nparticipant A\nnote over A\n  first\n  second\nend note\nlegend\n  Blue means new\nendlegend\ntitle\n  Big title\nend title\n@enduml\n";
        assert_eq!(
            labels(src),
            [
                r(Role::Note, "first\nsecond"),
                r(Role::Text, "Blue means new"),
                r(Role::Title, "Big title"),
            ]
        );
    }

    #[test]
    fn class_diagram_members_and_relations() {
        let src = "@startuml\nclass Order {\n  +id: int\n  --\n  +total()\n}\nOrder \"1\" --> \"*\" Line : contains\nOrder : +extra\n@enduml\n";
        assert_eq!(
            labels(src),
            [
                r(Role::Member, "+id: int"),
                r(Role::Member, "+total()"),
                r(Role::Edge, "contains"),
                r(Role::Member, "+extra"),
            ]
        );
    }

    #[test]
    fn state_diagram() {
        let src = "@startuml\n[*] --> Idle\nIdle : waits for a job\nIdle --> Busy : job arrives\nstate \"Long name\" as L\n@enduml\n";
        assert_eq!(
            labels(src),
            [
                r(Role::Node, "waits for a job"),
                r(Role::Edge, "job arrives"),
                r(Role::Node, "Long name"),
            ]
        );
    }

    #[test]
    fn activity_diagram() {
        let src = "@startuml\nstart\n:Read the input;\nif (valid?) then (yes)\n  :Process\n  and store;\nelse (no)\n  :Reject;\nendif\npartition \"Back end\" {\n}\nstop\n@enduml\n";
        assert_eq!(
            labels(src),
            [
                r(Role::Node, "Read the input"),
                r(Role::Node, "valid?"),
                r(Role::Edge, "yes"),
                r(Role::Node, "Process\nand store"),
                r(Role::Edge, "no"),
                r(Role::Node, "Reject"),
                r(Role::Group, "Back end"),
            ]
        );
    }

    #[test]
    fn component_declarations() {
        let src = "@startuml\ncomponent [Web app] as W\npackage \"Back end\" {\n  database \"Main store\" as DB\n}\nW --> DB : reads\n@enduml\n";
        assert_eq!(
            labels(src),
            [
                r(Role::Node, "Web app"),
                r(Role::Group, "Back end"),
                r(Role::Node, "Main store"),
                r(Role::Edge, "reads"),
            ]
        );
    }

    #[test]
    fn comments_and_directives_are_skipped() {
        let src = "@startuml\n' note : no\n/' block\nnote : no '/\nskinparam x y\n!include foo : bar\nA -> B : yes\n@enduml\n";
        assert_eq!(labels(src), [r(Role::Message, "yes")]);
    }

    /// `@start`, its type and `@end` read the same in any ASCII case, for `uml` and for the
    /// types that are skipped.
    #[rstest::rstest]
    #[case::mixed("@StartUML\nA -> B : hi\n@EndUML\n")]
    #[case::upper("@STARTUML\nA -> B : hi\n@ENDUML\n")]
    #[case::start_only("@StartUml\nA -> B : hi\n@enduml\n")]
    #[case::end_only("@startuml\nA -> B : hi\n@EndUml\n")]
    #[case::indented("  @STARTUML\nA -> B : hi\n  @ENDUML\n")]
    fn a_marker_reads_the_same_in_any_case(#[case] src: &str) {
        let ex = extract(Format::PlantUml, src, 0);
        assert_eq!(ex.status, ExtractionStatus::Ok);
        assert_eq!(labels(src), [r(Role::Message, "hi")]);
    }

    #[rstest::rstest]
    #[case::unsupported_type(
        "@StartMindmap\n* root\n@EndMindmap\n",
        ExtractionStatus::Unsupported("unsupported PlantUML diagram type")
    )]
    #[case::unclosed(
        "@StartUML\nA -> B : hi\n",
        ExtractionStatus::Malformed("missing @enduml")
    )]
    #[case::second_start(
        "@StartUML\nA -> B : hi\n@STARTUML\n@enduml\n",
        ExtractionStatus::Malformed("missing @enduml")
    )]
    #[case::mismatched_end(
        "@STARTUML\nA -> B : hi\n@EndMindmap\n",
        ExtractionStatus::Malformed("mismatched terminator")
    )]
    fn a_marker_in_any_case_gets_the_same_verdict_as_in_lower_case(
        #[case] src: &str,
        #[case] status: ExtractionStatus,
    ) {
        assert_eq!(extract(Format::PlantUml, src, 0).status, status);
    }

    #[test]
    fn other_diagram_types_are_unsupported() {
        let ex = extract(Format::PlantUml, "@startmindmap\n* root\n@endmindmap\n", 0);
        assert_eq!(ex.diagram, None);
        assert_eq!(
            ex.status,
            ExtractionStatus::Unsupported("unsupported PlantUML diagram type")
        );
    }

    #[test]
    fn fence_body_without_markers_still_extracts_with_base() {
        let src = "A -> B : hi\n";
        let ex = extract(Format::PlantUml, src, 50);
        assert_eq!(ex.fragments[0].span, 50 + 9..50 + 11);
    }

    /// The span, converted text and logical name of each fragment of `src` read at `origin`.
    fn blocks_of(
        src: &str,
        origin: &Origin,
    ) -> Vec<(std::ops::Range<usize>, Option<String>, String)> {
        extract_counted(src, origin)
            .0
            .fragments
            .into_iter()
            .map(|f| (f.span, f.text, f.logical))
            .collect()
    }

    /// The range of `part` in `src`, which holds it once.
    fn at(src: &str, part: &str) -> std::ops::Range<usize> {
        let start = src.find(part).expect("the test source holds the part");
        start..start + part.len()
    }

    // A block over several lines is one fragment from the first kept byte to the last. The
    // indent and terminators between its lines are not label text, so it carries its trimmed
    // lines joined by newlines. A block of one line keeps its exact span and no text.
    #[rstest]
    #[case::note(
        "@startuml\nparticipant A\nnote over A\n  keys rotate\n  every night\nend note\n@enduml\n",
        "plantuml.sequence/note[note]"
    )]
    #[case::legend(
        "@startuml\nA -> B\nlegend\n  keys rotate\n  every night\nendlegend\n@enduml\n",
        "plantuml.sequence/text[legend]"
    )]
    #[case::title(
        "@startuml\nA -> B\ntitle\n  keys rotate\n  every night\nend title\n@enduml\n",
        "plantuml.sequence/title[title]"
    )]
    #[case::footer(
        "@startuml\nA -> B\nfooter\n  keys rotate\n  every night\nend footer\n@enduml\n",
        "plantuml.sequence/title[title]"
    )]
    #[case::action(
        "@startuml\nstart\n:keys rotate\n  every night;\nstop\n@enduml\n",
        "plantuml.activity/node[action]"
    )]
    #[case::unterminated_note(
        "@startuml\nparticipant A\nnote over A\n  keys rotate\n\n  every night\n@enduml\n",
        "plantuml.sequence/note[note]"
    )]
    fn a_block_over_several_lines_is_one_fragment(#[case] src: &str, #[case] logical: &str) {
        let span = at(src, "keys").start..at(src, "night").end;
        assert_eq!(
            blocks_of(src, &Origin::Direct(0)),
            [(
                span,
                Some("keys rotate\nevery night".to_owned()),
                logical.to_owned()
            )]
        );
    }

    #[test]
    fn a_block_of_one_line_keeps_its_exact_span() {
        let src = "@startuml\nparticipant A\nnote over A\n  keys rotate\nend note\n@enduml\n";
        assert_eq!(
            blocks_of(src, &Origin::Direct(0)),
            [(
                at(src, "keys rotate"),
                None,
                "plantuml.sequence/note[note]".to_owned()
            )]
        );
    }
}

#[cfg(test)]
mod line_terminator_tests {
    use crate::{Format, Role, extract};

    #[test]
    fn lone_cr_and_crlf_keep_original_offsets() {
        let src = "@startuml\rA -> B : one\r\nB -> A : two\n@enduml\r";
        let ex = extract(Format::PlantUml, src, 0);
        let got: Vec<_> = ex
            .fragments
            .iter()
            .map(|f| (f.role, &src[f.span.clone()]))
            .collect();
        assert_eq!(got, [(Role::Message, "one"), (Role::Message, "two")]);
    }
}

#[cfg(test)]
mod robustness_tests {
    use crate::{Format, Role, extract};

    #[test]
    fn short_equals_runs_do_not_panic() {
        for line in ["==", "===", "= =", "====", "==x", "=", "== =="] {
            let src = format!("@startuml\nparticipant A\n{line}\n@enduml\n");
            let _ = extract(Format::PlantUml, &src, 0);
        }
    }

    #[test]
    fn four_equals_is_an_empty_separator_and_yields_no_fragment() {
        let src = "@startuml\nparticipant A\n====\n@enduml\n";
        assert_eq!(extract(Format::PlantUml, src, 0).fragments, Vec::new());
    }

    #[test]
    fn keywords_in_comments_notes_and_message_text_do_not_pick_the_type() {
        for src in [
            "@startuml\n' participant A\ncomponent [W] as W\nW --> W : x\n@enduml\n",
            "@startuml\n/' participant A\nalt x '/\ncomponent [W] as W\n@enduml\n",
            "@startuml\ncomponent [W] as W\nnote over W\n  participant B\nend note\n@enduml\n",
            "@startuml\ncomponent [W] as W\nlegend\n  activate me\nendlegend\n@enduml\n",
            "@startuml\ncomponent [W] as W\nW --> W : go [*]\n@enduml\n",
        ] {
            let ex = extract(Format::PlantUml, src, 0);
            assert_eq!(ex.diagram.as_deref(), Some("plantuml.component"), "{src}");
        }
    }

    #[test]
    fn real_structure_still_picks_the_type() {
        let ex = extract(
            Format::PlantUml,
            "@startuml\n[*] --> Idle\nIdle --> Busy : x\n@enduml\n",
            0,
        );
        assert_eq!(ex.diagram.as_deref(), Some("plantuml.state"));
        let ex = extract(
            Format::PlantUml,
            "@startuml\nparticipant A\nA -> B : hi\n@enduml\n",
            0,
        );
        assert_eq!(ex.fragments[0].role, Role::Message);
    }
}
