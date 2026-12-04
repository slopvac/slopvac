//! The Open Packaging Conventions layer that every Office Open XML extractor shares.
//!
//! [`Opc`] reads `[Content_Types].xml` and relationship parts, resolves relationship
//! targets, and reads the parts a format names, checking each one's content type. Its rules
//! follow threat model rows C2 and C11:
//!
//! - An external relationship (`TargetMode="External"`) is never resolved or fetched. Its
//!   target stays inert text.
//! - An internal target resolves against the directory of its source part. A target with a
//!   scheme, a query, a fragment, a backslash, an empty segment, a control character, or a
//!   `..` that climbs above the package root is unsafe. On a relationship of a type the
//!   format reads, that is `extract-malformed` ([`Check::Package`]). On any other type it
//!   is skipped, because nothing follows it.
//! - No entry is opened as an archive or an object. After a format has read its parts,
//!   [`Opc::unread`] names every other entry that may hold prose, so each one becomes an
//!   `unsupported` entry. An entry whose content type the format lists as free of prose
//!   stays quiet.

use std::collections::{HashMap, HashSet};

use slopvac_extract::{ByteSpan, DeclineReason, Failure};

use crate::error::{Check, ReadError, Result};
use crate::extract::Output;
use crate::limits::Limits;
use crate::package::Package;
use crate::xml::{Element, Node, parse_xml};

/// The namespace of `[Content_Types].xml`.
const TYPES_NS: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
/// The namespace of a relationships part.
const RELS_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
/// The prefix of every transitional relationship type.
pub(crate) const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
/// The main document relationship of a Strict package, which the readers decline.
const STRICT_DOCUMENT: &str =
    "http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument";
/// The content type of a relationships part.
const RELS_TYPE: &str = "application/vnd.openxmlformats-package.relationships+xml";

/// The content types that hold no prose in any Office Open XML format: package parts,
/// document properties, custom XML properties, themes, fonts and the macro project. The
/// generic `application/xml` type is not one of them.
pub(crate) const QUIET_TYPES: &[&str] = &[
    RELS_TYPE,
    "application/vnd.openxmlformats-package.core-properties+xml",
    "application/vnd.openxmlformats-package.digital-signature-origin",
    "application/vnd.openxmlformats-package.digital-signature-xmlsignature+xml",
    "application/vnd.openxmlformats-officedocument.extended-properties+xml",
    "application/vnd.openxmlformats-officedocument.custom-properties+xml",
    "application/vnd.openxmlformats-officedocument.customXmlProperties+xml",
    "application/vnd.openxmlformats-officedocument.theme+xml",
    "application/vnd.openxmlformats-officedocument.obfuscatedFont",
    "application/vnd.ms-office.vbaProject",
    "application/vnd.ms-office.vbaProjectSignature",
];

/// A refusal for a package that breaks a packaging rule.
pub(crate) const fn broken() -> ReadError {
    ReadError::malformed(Check::Package)
}

/// Where a relationship points.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Target {
    /// A part of the package, as its entry name: no leading `/`.
    Internal(String),
    /// A target outside the package, which is never followed.
    External,
    /// An internal target that does not resolve to a part name.
    Unsafe,
}

/// One relationship of a source part, of a type the format reads.
#[derive(Debug, Clone)]
pub(crate) struct Relationship {
    /// The relationship type URI.
    pub(crate) kind: String,
    /// The target as the relationships part states it, not yet resolved.
    target: String,
    /// Whether the target is outside the package (`TargetMode="External"`).
    external: bool,
}

/// The relationships of one source part whose types a format reads, in document order.
/// A target resolves only when it is asked for, one at a time.
#[derive(Debug, Clone, Default)]
pub(crate) struct Relationships {
    /// The directory of the source part, against which internal targets resolve.
    dir: String,
    list: Vec<Relationship>,
    /// The index in `list` of each relationship id.
    ids: HashMap<String, usize>,
}

impl Relationships {
    /// The relationships of type `kind`, in document order.
    pub(crate) fn of<'r>(&'r self, kind: &'r str) -> impl Iterator<Item = &'r Relationship> {
        self.list.iter().filter(move |r| r.kind == kind)
    }

    /// The relationship whose id is `id`.
    pub(crate) fn by_id(&self, id: &str) -> Option<&Relationship> {
        self.ids.get(id).and_then(|&n| self.list.get(n))
    }

    /// Where `rel` points.
    pub(crate) fn target(&self, rel: &Relationship) -> Target {
        if rel.external {
            Target::External
        } else {
            resolved();
            resolve(&self.dir, &rel.target).map_or(Target::Unsafe, Target::Internal)
        }
    }
}

#[cfg(test)]
thread_local! {
    /// The internal targets resolved so far, for the tests that bound that work.
    pub(crate) static RESOLVED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Count one resolved target. A no-op outside tests.
#[cfg_attr(
    not(test),
    expect(
        clippy::missing_const_for_fn,
        reason = "the test build updates a thread-local counter"
    )
)]
fn resolved() {
    #[cfg(test)]
    RESOLVED.with(|r| r.set(r.get().saturating_add(1)));
}

/// One part a format read.
pub(crate) struct Part {
    /// The entry name as the container stores it.
    pub(crate) name: String,
    /// The part bytes.
    pub(crate) bytes: Vec<u8>,
    /// Where the entry data sits in the container.
    data: std::ops::Range<usize>,
    /// Whether the entry is stored, so part offsets map onto container offsets.
    stored: bool,
}

impl Part {
    /// The container span of the part bytes `range`: the same bytes for a stored entry,
    /// the whole compressed data for a deflated one (plugin-protocol.md section 5.5.3).
    pub(crate) fn span(&self, range: std::ops::Range<usize>) -> ByteSpan {
        let (start, end) = if self.stored {
            (
                self.data.start.saturating_add(range.start),
                self.data.start.saturating_add(range.end),
            )
        } else {
            (self.data.start, self.data.end)
        };
        let wide = |n: usize| u64::try_from(n).unwrap_or(u64::MAX);
        ByteSpan::new(wide(start), wide(end))
    }
}

/// An open Office Open XML package.
pub(crate) struct Opc<'a> {
    package: Package<'a>,
    limits: Limits,
    defaults: HashMap<String, String>,
    overrides: HashMap<String, String>,
    /// The index of each entry by its raw name, ASCII lower-cased: one copy of each name,
    /// which [`Limits::zip_directory_bytes`] and [`Limits::zip_entries`] bound. A lookup
    /// is one probe, so reading a part per slide costs no scan of the entries each.
    index: HashMap<Vec<u8>, usize>,
    /// The indices of the entries read so far.
    read: HashSet<usize>,
}

impl<'a> Opc<'a> {
    /// Open the package in `bytes` and read its content types.
    pub(crate) fn open(bytes: &'a [u8], limits: &Limits) -> Result<Self> {
        let package = Package::open(bytes, limits)?;
        let mut index = HashMap::with_capacity(package.len());
        for (i, raw) in package.names().enumerate() {
            // The package refuses two names that differ only in ASCII case.
            if index.insert(raw.to_ascii_lowercase(), i).is_some() {
                return Err(broken());
            }
        }
        let mut opc = Self {
            package,
            limits: *limits,
            defaults: HashMap::new(),
            overrides: HashMap::new(),
            index,
            read: HashSet::new(),
        };
        let types = opc.raw("[Content_Types].xml")?.ok_or_else(broken)?;
        let doc = parse_xml(&types, limits)?;
        let root = doc.root();
        if !root.has_name(Some(TYPES_NS), "Types") {
            return Err(broken());
        }
        for child in elements(root) {
            let content_type = child.attribute(None, "ContentType").ok_or_else(broken)?;
            // Two declarations for one extension or part name, compared ASCII
            // case-insensitively, are ambiguous.
            let (map, key) = if child.has_name(Some(TYPES_NS), "Default") {
                let extension = child.attribute(None, "Extension").ok_or_else(broken)?;
                (&mut opc.defaults, extension)
            } else if child.has_name(Some(TYPES_NS), "Override") {
                let name = child.attribute(None, "PartName").ok_or_else(broken)?;
                (&mut opc.overrides, name.strip_prefix('/').unwrap_or(name))
            } else {
                continue;
            };
            if map
                .insert(key.to_ascii_lowercase(), content_type.to_owned())
                .is_some()
            {
                return Err(broken());
            }
        }
        Ok(opc)
    }

    /// The content type of the part `name`: its override, else the default for its
    /// extension.
    pub(crate) fn content_type(&self, name: &str) -> Option<&str> {
        let lower = name.to_ascii_lowercase();
        if let Some(found) = self.overrides.get(&lower) {
            return Some(found);
        }
        let file = lower.rsplit('/').next().unwrap_or_default();
        let (_, extension) = file.rsplit_once('.')?;
        self.defaults.get(extension).map(String::as_str)
    }

    /// The relationships of the part `source`, or of the package when `source` is empty,
    /// whose types are in `kinds`. Relationships of other types are checked for shape but
    /// not kept: every relationship needs a type, a target and an id that no other one of
    /// the part uses, and a `TargetMode` of `Internal` or `External` when it has one. A source with no relationships part has none. A source that is not a part
    /// name is malformed.
    pub(crate) fn relationships(&mut self, source: &str, kinds: &[&str]) -> Result<Relationships> {
        if !source.is_empty() && resolve("", source).as_deref() != Some(source) {
            return Err(broken());
        }
        let (dir, file) = source.rsplit_once('/').unwrap_or(("", source));
        let rels = if dir.is_empty() {
            format!("_rels/{file}.rels")
        } else {
            format!("{dir}/_rels/{file}.rels")
        };
        let mut out = Relationships {
            dir: dir.to_owned(),
            list: Vec::new(),
            ids: HashMap::new(),
        };
        let Some(bytes) = self.raw(&rels)? else {
            return Ok(out);
        };
        let doc = parse_xml(&bytes, &self.limits)?;
        let root = doc.root();
        if !root.has_name(Some(RELS_NS), "Relationships") {
            return Err(broken());
        }
        let mut ids = HashSet::new();
        for e in elements(root).filter(|e| e.has_name(Some(RELS_NS), "Relationship")) {
            let id = e.attribute(None, "Id").ok_or_else(broken)?;
            let kind = e.attribute(None, "Type").ok_or_else(broken)?;
            let target = e.attribute(None, "Target").ok_or_else(broken)?;
            let external = match e.attribute(None, "TargetMode") {
                None | Some("Internal") => false,
                Some("External") => true,
                Some(_) => return Err(broken()),
            };
            if !ids.insert(id) {
                return Err(broken());
            }
            if !kinds.contains(&kind) {
                continue;
            }
            out.ids.insert(id.to_owned(), out.list.len());
            out.list.push(Relationship {
                kind: kind.to_owned(),
                target: target.to_owned(),
                external,
            });
        }
        Ok(out)
    }

    /// Read the part `name`, which must exist and have the content type `content_type`,
    /// compared ASCII case-insensitively.
    pub(crate) fn part(&mut self, name: &str, content_type: &str) -> Result<Part> {
        let part = self.peek(name, content_type)?;
        self.mark(name);
        Ok(part)
    }

    /// Read the part `name` like [`Opc::part`], but leave it unread, so [`Opc::unread`]
    /// still reports it unless [`Opc::mark`] marks it read later. A reader that must look
    /// inside a part to decide whether it read all of it uses this.
    pub(crate) fn peek(&mut self, name: &str, content_type: &str) -> Result<Part> {
        let declared = self.content_type(name).ok_or_else(broken)?;
        if !declared.eq_ignore_ascii_case(content_type) {
            return Err(broken());
        }
        let at = self.entry(name).ok_or_else(broken)?;
        let stored = self.package.name(at).ok_or_else(broken)?;
        let (data, is_stored) = self.package.data_span(at).ok_or_else(broken)?;
        let bytes = self.package.read_at(at)?;
        Ok(Part {
            name: String::from_utf8_lossy(stored).into_owned(),
            bytes,
            data,
            stored: is_stored,
        })
    }

    /// Mark the entry `name` read, so [`Opc::unread`] does not report it.
    pub(crate) fn mark(&mut self, name: &str) {
        if let Some(at) = self.entry(name) {
            self.read.insert(at);
        }
    }

    /// Read the main part of the package: the target of its `officeDocument` relationship,
    /// which must have the content type `main_type`. Returns the part name with the part.
    /// A Strict package, which names its main part with the Strict relationship type, is
    /// declined as a variant these readers do not read.
    pub(crate) fn main_part(
        &mut self,
        main_type: &str,
    ) -> std::result::Result<(String, Part), Failure> {
        let office_document = format!("{REL}officeDocument");
        let root = self.relationships("", &[&office_document, STRICT_DOCUMENT])?;
        let Some(main) = root.of(&office_document).next() else {
            if root.of(STRICT_DOCUMENT).next().is_some() {
                return Err(Failure::Declined(DeclineReason::VariantUnsupported));
            }
            return Err(broken().into());
        };
        let Target::Internal(main) = root.target(main) else {
            return Err(broken().into());
        };
        let part = self.part(&main, main_type)?;
        Ok((main, part))
    }

    /// Report every entry not read so far that may hold prose to `out`, in container
    /// order: each entry that is not a directory and whose content type is neither in
    /// [`QUIET_TYPES`], nor in `quiet`, nor an image. A part of the generic
    /// `application/xml` type is named, because nothing in its type says it holds no prose.
    /// Each entry is charged as it is reported, and its content type is not copied to
    /// compare it, so a long `Default` type that many entries share costs no copy each.
    pub(crate) fn unread(
        &self,
        quiet: &[&str],
        out: &mut Output,
    ) -> std::result::Result<(), Failure> {
        for (i, raw) in self.package.names().enumerate() {
            if raw.ends_with(b"/") || self.read.contains(&i) {
                continue;
            }
            let name = String::from_utf8_lossy(raw);
            let content_type = self.content_type(&name);
            let silent = content_type.is_some_and(|t| {
                t.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("image/"))
                    || QUIET_TYPES
                        .iter()
                        .chain(quiet)
                        .any(|q| q.eq_ignore_ascii_case(t))
            });
            if !silent {
                out.skip(&name, content_type)?;
            }
        }
        Ok(())
    }

    /// Whether the package has an entry `name`, compared ASCII case-insensitively. The entry
    /// is not read.
    pub(crate) fn contains(&self, name: &str) -> bool {
        self.entry(name).is_some()
    }

    /// The index of the entry `name`, compared ASCII case-insensitively as part names are:
    /// one probe of the name index.
    fn entry(&self, name: &str) -> Option<usize> {
        crate::package::looked();
        self.index
            .get(name.as_bytes().to_ascii_lowercase().as_slice())
            .copied()
    }

    /// Read the entry `name` under the package limits and mark it read.
    fn raw(&mut self, name: &str) -> Result<Option<Vec<u8>>> {
        let Some(at) = self.entry(name) else {
            return Ok(None);
        };
        self.read.insert(at);
        self.package.read_at(at).map(Some)
    }
}

/// The child elements of `element`.
pub(crate) fn elements(element: Element<'_>) -> impl Iterator<Item = Element<'_>> {
    element.children().filter_map(|node| match node {
        Node::Element(e) => Some(e),
        Node::Text(_) => None,
    })
}

/// The part name that `rel` of `rels` names, checked to have the content type `expected`.
/// An external target is never followed (`None`), and an unsafe one is malformed, because
/// the type is one the reader reads. The content type is checked for every relationship,
/// also one whose target an earlier relationship read, so a part cannot be read under one
/// type and named under another.
pub(crate) fn named(
    opc: &Opc<'_>,
    rels: &Relationships,
    rel: &Relationship,
    expected: &str,
) -> std::result::Result<Option<String>, Failure> {
    let name = match rels.target(rel) {
        Target::Internal(name) => name,
        Target::External => return Ok(None),
        Target::Unsafe => return Err(broken().into()),
    };
    if !opc
        .content_type(&name)
        .is_some_and(|t| t.eq_ignore_ascii_case(expected))
    {
        return Err(broken().into());
    }
    Ok(Some(name))
}

/// The part name that the relative reference `target` names from the directory `dir`, or
/// `None` when it is unsafe.
fn resolve(dir: &str, target: &str) -> Option<String> {
    let bad = |c: char| {
        matches!(c, '\\' | '?' | '#' | '\u{0}'..='\u{1F}' | '\u{7F}'..='\u{9F}')
            || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
    };
    let scheme = target
        .split_once(':')
        .is_some_and(|(head, _)| !head.contains('/'));
    if target.is_empty() || scheme || target.chars().any(bad) {
        return None;
    }
    let (mut parts, rest): (Vec<&str>, &str) = match target.strip_prefix('/') {
        Some(rest) => (Vec::new(), rest),
        None => (dir.split('/').filter(|s| !s.is_empty()).collect(), target),
    };
    for segment in rest.split('/') {
        match segment {
            "" => return None,
            "." => {}
            ".." => {
                parts.pop()?;
            }
            name => parts.push(name),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::resolve;

    #[test]
    fn targets_resolve_against_the_source_directory() {
        assert_eq!(
            resolve("word", "header1.xml").as_deref(),
            Some("word/header1.xml")
        );
        assert_eq!(
            resolve("word", "./a/../b.xml").as_deref(),
            Some("word/b.xml")
        );
        assert_eq!(
            resolve("word", "../customXml/item1.xml").as_deref(),
            Some("customXml/item1.xml")
        );
        assert_eq!(
            resolve("word", "/word/x.xml").as_deref(),
            Some("word/x.xml")
        );
        assert_eq!(
            resolve("", "word/document.xml").as_deref(),
            Some("word/document.xml")
        );
    }

    #[test]
    fn unsafe_targets_do_not_resolve() {
        for target in [
            "../../x.xml",
            "file:///etc/passwd",
            "http://example.com/x",
            "a\\b.xml",
            "a//b.xml",
            "x.xml#frag",
            "x.xml?q",
            "",
            "..",
        ] {
            assert_eq!(resolve("word", target), None, "{target}");
        }
    }
}
