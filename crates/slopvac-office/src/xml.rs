//! The hardened XML reader: one pass over a `quick-xml` event stream that bounds the part
//! and builds a small tree.
//!
//! A tree builder that sizes its storage from raw counts of `<` or `=` reserves memory that
//! a part full of CDATA never uses (threat model C6). This reader reserves nothing up front.
//! Each element, text run and attribute is charged against [`Limits::xml_nodes`] before it
//! is stored, and every other store is bounded by a limit too: open elements by
//! [`Limits::xml_depth`], namespace bindings by [`Limits::xml_namespaces`], and the
//! attributes of one element by [`Limits::xml_attributes`], which are counted in a first
//! pass that stores nothing. Text and attribute values borrow from the part unless an
//! entity, a character reference or a line end has to be replaced, so they never take more
//! bytes than the part holds. One well-formed document type declaration in the prolog,
//! after any XML declaration and before the root element, is skipped when it has no
//! internal subset, and its external DTD is never read. Every other document type
//! declaration is refused, so no entity is ever defined or expanded (threat model C7, see
//! the `doctype` module).
//!
//! Each charge comes before any allocation its node causes. The tokenizer copies the name
//! of every open element, so the depth and node limits are checked before it reads a start
//! tag. Line ends, references and attribute values are normalized only after their node is
//! charged.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::ops::Range;

use quick_xml::Reader;
use quick_xml::XmlVersion;
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::attributes::{Attribute as RawAttribute, Attributes};
use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::name::{PrefixDeclaration, QName};

use crate::error::{Budget, Check, ReadError, Result};
use crate::limits::Limits;

mod doctype;

/// The namespace that the `xml` prefix is bound to in every part, for example in
/// `xml:space`.
pub const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";

/// The namespace that the `xmlns` prefix stands for. No declaration may name it.
const XMLNS_NAMESPACE: &str = "http://www.w3.org/2000/xmlns/";

/// The index of [`XML_NAMESPACE`] in the namespace table of every document.
const XML_INDEX: u32 = 0;
/// The UTF-8 byte order mark, which may open a part.
const BOM: &str = "\u{FEFF}";
/// The markup that opens a CDATA section.
const CDATA_OPEN: &str = "<![CDATA[";
/// The markup that closes a CDATA section.
const CDATA_CLOSE: &str = "]]>";

/// A refusal for a part that does not parse.
const fn syntax() -> ReadError {
    ReadError::malformed(Check::XmlSyntax)
}

/// A refusal for a document type declaration that is not skipped.
const fn dtd() -> ReadError {
    ReadError::malformed(Check::XmlDtd)
}

/// The keyword that opens a document type declaration.
const DOCTYPE: &str = "<!DOCTYPE";

#[cfg(test)]
thread_local! {
    /// The bytes of names and namespace names that the duplicate checks have read, for
    /// the tests that bound their work.
    static WORK: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Count `bytes` read by a duplicate check. A no-op outside tests.
#[cfg_attr(
    not(test),
    expect(
        clippy::missing_const_for_fn,
        reason = "the test build updates a thread-local counter"
    )
)]
fn work(bytes: usize) {
    #[cfg(test)]
    WORK.with(|w| {
        w.set(
            w.get()
                .saturating_add(u64::try_from(bytes).unwrap_or(u64::MAX)),
        );
    });
    #[cfg(not(test))]
    let _ = bytes;
}

/// A parsed XML part.
///
/// The nodes are stored in document order. Names and values borrow from the part where
/// they can. Comments and processing instructions are not kept, and the whitespace
/// outside the root element is dropped.
pub struct Document<'a> {
    nodes: Vec<NodeData<'a>>,
    attributes: Vec<AttributeData<'a>>,
    namespaces: Vec<Cow<'a, str>>,
}

impl fmt::Debug for Document<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Document")
            .field("nodes", &self.nodes.len())
            .field("attributes", &self.attributes.len())
            .field("namespaces", &self.namespaces.len())
            .finish()
    }
}

/// One stored node.
enum NodeData<'a> {
    Element(ElementData<'a>),
    Text(TextData<'a>),
}

/// A stored element.
struct ElementData<'a> {
    /// The local part of the name.
    local: &'a str,
    /// The index of the namespace in [`Document::namespaces`].
    namespace: Option<u32>,
    /// The attributes, as a range of [`Document::attributes`].
    attributes: Range<u32>,
    /// The index past the last descendant in [`Document::nodes`].
    end: u32,
    /// The bytes of the start tag in the part.
    span: Range<usize>,
}

/// A stored text run.
struct TextData<'a> {
    text: Cow<'a, str>,
    span: Range<usize>,
}

/// A stored attribute.
struct AttributeData<'a> {
    local: &'a str,
    namespace: Option<u32>,
    value: Cow<'a, str>,
}

/// The element a document without one would show. Parsing refuses such a part, so no
/// caller sees it.
static NO_ELEMENT: ElementData<'static> = ElementData {
    local: "",
    namespace: None,
    attributes: 0..0,
    end: 0,
    span: 0..0,
};

impl<'a> Document<'a> {
    /// The root element.
    #[must_use]
    pub fn root(&self) -> Element<'_> {
        let data = match self.nodes.first() {
            Some(NodeData::Element(data)) => data,
            _ => &NO_ELEMENT,
        };
        Element {
            doc: self,
            index: 0,
            data,
        }
    }

    /// Every element and text run, in document order.
    pub fn nodes(&self) -> impl Iterator<Item = Node<'_>> + '_ {
        let doc: &Document<'_> = self;
        (0..self.nodes.len()).filter_map(move |index| doc.node_at(index))
    }

    /// The node at `index` of the node table.
    fn node_at<'d>(&'d self, index: usize) -> Option<Node<'d>>
    where
        'a: 'd,
    {
        let doc: &'d Document<'d> = self;
        match doc.nodes.get(index)? {
            NodeData::Element(data) => Some(Node::Element(Element {
                doc,
                index: u32::try_from(index).ok()?,
                data,
            })),
            NodeData::Text(data) => Some(Node::Text(Text { data })),
        }
    }

    /// The namespace name at `index` of the namespace table.
    fn namespace(&self, index: Option<u32>) -> Option<&str> {
        let index = usize::try_from(index?).ok()?;
        self.namespaces.get(index).map(AsRef::as_ref)
    }
}

/// A node of a [`Document`]: an element or a text run.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub enum Node<'d> {
    /// An element.
    Element(Element<'d>),
    /// A text run.
    Text(Text<'d>),
}

/// An element of a [`Document`].
#[derive(Clone, Copy)]
pub struct Element<'d> {
    doc: &'d Document<'d>,
    index: u32,
    data: &'d ElementData<'d>,
}

impl fmt::Debug for Element<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Element")
            .field("namespace", &self.namespace())
            .field("local_name", &self.local_name())
            .finish_non_exhaustive()
    }
}

impl<'d> Element<'d> {
    /// The namespace name, after the prefix or the default namespace is resolved. `None`
    /// when the element is in no namespace.
    #[must_use]
    pub fn namespace(&self) -> Option<&'d str> {
        self.doc.namespace(self.data.namespace)
    }

    /// The local part of the name, without its prefix.
    #[must_use]
    pub const fn local_name(&self) -> &'d str {
        self.data.local
    }

    /// Whether the element has the namespace `namespace` and the local name `local`.
    #[must_use]
    pub fn has_name(&self, namespace: Option<&str>, local: &str) -> bool {
        self.local_name() == local && self.namespace() == namespace
    }

    /// The bytes of the start tag in the part, as offsets into the bytes that
    /// [`parse_xml`] read.
    #[must_use]
    pub fn span(&self) -> Range<usize> {
        self.data.span.clone()
    }

    /// The attributes, in the order of the start tag. Namespace declarations are not
    /// attributes.
    pub fn attributes(&self) -> impl Iterator<Item = Attribute<'d>> + 'd {
        let doc = self.doc;
        let range = self.data.attributes.clone();
        range.filter_map(move |index| {
            let data = doc.attributes.get(usize::try_from(index).ok()?)?;
            Some(Attribute { doc, data })
        })
    }

    /// The value of the attribute with the namespace `namespace` and the local name
    /// `local`. An attribute without a prefix is in no namespace.
    #[must_use]
    pub fn attribute(&self, namespace: Option<&str>, local: &str) -> Option<&'d str> {
        self.attributes()
            .find(|attribute| attribute.has_name(namespace, local))
            .map(|attribute| attribute.value())
    }

    /// The child elements and text runs, in document order.
    #[must_use]
    pub const fn children(&self) -> Children<'d> {
        Children {
            doc: self.doc,
            next: self.index.saturating_add(1),
            end: self.data.end,
        }
    }

    /// Every element and text run inside the element, in document order.
    pub fn descendants(&self) -> impl Iterator<Item = Node<'d>> + 'd {
        let doc = self.doc;
        let first = usize::try_from(self.index.saturating_add(1)).unwrap_or(usize::MAX);
        let end = usize::try_from(self.data.end).unwrap_or(0);
        (first..end).filter_map(move |index| doc.node_at(index))
    }
}

/// The child elements of `element`, without its text runs.
pub(crate) fn elements(element: Element<'_>) -> impl Iterator<Item = Element<'_>> {
    element.children().filter_map(|node| match node {
        Node::Element(e) => Some(e),
        Node::Text(_) => None,
    })
}

/// The children of an element, from [`Element::children`].
#[derive(Debug, Clone)]
pub struct Children<'d> {
    doc: &'d Document<'d>,
    next: u32,
    end: u32,
}

impl<'d> Iterator for Children<'d> {
    type Item = Node<'d>;

    fn next(&mut self) -> Option<Node<'d>> {
        if self.next >= self.end {
            return None;
        }
        let node = self.doc.node_at(usize::try_from(self.next).ok()?)?;
        self.next = match node {
            Node::Element(element) => element.data.end,
            Node::Text(_) => self.next.saturating_add(1),
        };
        Some(node)
    }
}

/// A text run of a [`Document`]: one stretch of character data, one character or entity
/// reference, or the content of one CDATA section. Adjacent runs are not joined, so each
/// keeps the exact bytes it came from.
#[derive(Clone, Copy)]
pub struct Text<'d> {
    data: &'d TextData<'d>,
}

impl fmt::Debug for Text<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Text")
            .field("span", &self.data.span)
            .finish_non_exhaustive()
    }
}

impl<'d> Text<'d> {
    /// The text, with references replaced and line ends normalized to `\n`.
    #[must_use]
    pub fn text(&self) -> &'d str {
        &self.data.text
    }

    /// The bytes the run came from, as offsets into the bytes that [`parse_xml`] read. For
    /// a CDATA section the span covers its content, without the markup around it.
    #[must_use]
    pub fn span(&self) -> Range<usize> {
        self.data.span.clone()
    }
}

/// An attribute of an [`Element`].
#[derive(Clone, Copy)]
pub struct Attribute<'d> {
    doc: &'d Document<'d>,
    data: &'d AttributeData<'d>,
}

impl fmt::Debug for Attribute<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Attribute")
            .field("namespace", &self.namespace())
            .field("local_name", &self.local_name())
            .finish_non_exhaustive()
    }
}

impl<'d> Attribute<'d> {
    /// The namespace name of the prefix. `None` for an attribute without a prefix.
    #[must_use]
    pub fn namespace(&self) -> Option<&'d str> {
        self.doc.namespace(self.data.namespace)
    }

    /// The local part of the name, without its prefix.
    #[must_use]
    pub const fn local_name(&self) -> &'d str {
        self.data.local
    }

    /// Whether the attribute has the namespace `namespace` and the local name `local`.
    #[must_use]
    pub fn has_name(&self, namespace: Option<&str>, local: &str) -> bool {
        self.local_name() == local && self.namespace() == namespace
    }

    /// The value, with references replaced and whitespace normalized as XML 1.0 requires.
    #[must_use]
    pub fn value(&self) -> &'d str {
        &self.data.value
    }
}

/// Parse one XML part under `limits`.
///
/// The part must be UTF-8, at most [`Limits::xml_bytes`] long, nest at most
/// [`Limits::xml_depth`] levels, carry at most [`Limits::xml_attributes`] attributes on any
/// element, declare at most [`Limits::xml_namespaces`] namespaces, and hold at most
/// [`Limits::xml_nodes`] elements, text runs and attributes together. It must have exactly
/// one root element, close every element, declare every prefix it uses, and give no
/// attribute twice. It may have one well-formed document type declaration without an
/// internal subset, after any XML declaration and before the root element; the
/// declaration is skipped and its external DTD is never read. Every other document type
/// declaration is refused.
pub fn parse_xml<'a>(bytes: &'a [u8], limits: &Limits) -> Result<Document<'a>> {
    parse_xml_charged(bytes, limits, &mut 0)
}

/// Parse one XML part as [`parse_xml`] does, charging its nodes to `used`: the nodes
/// earlier parts of the same container stored. [`Limits::xml_nodes`] bounds `used`, so
/// the parts of one container share one node budget (threat model C5).
pub(crate) fn parse_xml_charged<'a>(
    bytes: &'a [u8],
    limits: &Limits,
    used: &mut u32,
) -> Result<Document<'a>> {
    let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    if len > limits.xml_bytes {
        return Err(ReadError::budget(Budget::XmlBytes, limits.xml_bytes));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| syntax())?;
    let (base, text) = match text.strip_prefix(BOM) {
        Some(rest) => (BOM.len(), rest),
        None => (0, text),
    };
    Builder::new(text, base, limits, used).run()
}

/// The previous binding of a prefix, restored when the element that declared it closes.
struct Undo<'a> {
    /// The depth of the declaring element, 0 for the root.
    depth: usize,
    /// The prefix, or `""` for the default namespace.
    prefix: &'a str,
    /// The namespace the prefix was bound to before the declaration, `None` when it was
    /// unbound.
    previous: Option<u32>,
}

/// The state of one parse.
struct Builder<'a, 'l> {
    text: &'a str,
    /// The bytes before `text` in the part: the byte order mark, if any.
    base: usize,
    limits: &'l Limits,
    doc: Document<'a>,
    /// The node indices of the open elements, outermost first.
    open: Vec<u32>,
    /// The namespace each bound prefix names now; `""` is the default namespace.
    scope: HashMap<&'a str, u32>,
    /// One entry per declaration in scope, innermost last.
    undo: Vec<Undo<'a>>,
    /// The namespace declarations seen so far.
    declared: u32,
    /// The elements, text runs and attributes stored so far, in this part and in the
    /// earlier parts of its container.
    used: &'l mut u32,
    /// Whether the root element has been seen.
    rooted: bool,
    /// Whether a document type declaration has been seen.
    doctype: bool,
    /// Each distinct namespace name declared so far, with its index in the namespace
    /// table. Equal names share an index, so the checks compare indices, not names.
    interned: HashMap<Cow<'a, str>, u32>,
    /// The prefixes the current element declares, for the duplicate declaration check.
    prefixes: HashSet<&'a str>,
    /// The namespace and local name of each attribute of the current element, for the
    /// duplicate attribute check.
    seen: HashSet<(Option<u32>, &'a str)>,
}

impl<'a, 'l> Builder<'a, 'l> {
    fn new(text: &'a str, base: usize, limits: &'l Limits, used: &'l mut u32) -> Self {
        Self {
            text,
            base,
            limits,
            doc: Document {
                nodes: Vec::new(),
                attributes: Vec::new(),
                namespaces: Vec::new(),
            },
            open: Vec::new(),
            scope: HashMap::new(),
            undo: Vec::new(),
            declared: 0,
            used,
            rooted: false,
            doctype: false,
            interned: HashMap::from([(Cow::Borrowed(XML_NAMESPACE), XML_INDEX)]),
            prefixes: HashSet::new(),
            seen: HashSet::new(),
        }
    }

    fn run(mut self) -> Result<Document<'a>> {
        let mut reader = Reader::from_str(self.text);
        let config = reader.config_mut();
        config.check_end_names = true;
        config.allow_unmatched_ends = false;
        config.allow_dangling_amp = false;
        config.expand_empty_elements = false;
        config.trim_text(false);
        let mut at = 0;
        loop {
            self.admit(at)?;
            let event = reader.read_event().map_err(|_| self.refusal(at))?;
            let end = usize::try_from(reader.buffer_position()).map_err(|_| syntax())?;
            let span = at..end;
            at = end;
            match event {
                Event::Start(element) => self.start(&element, span, false)?,
                Event::Empty(element) => self.start(&element, span, true)?,
                Event::End(_) => self.end()?,
                Event::Text(text) => self.text(span, true, || Ok(text.xml10_content()))?,
                Event::CData(cdata) => self.cdata(span, || Ok(cdata.xml10_content()))?,
                Event::GeneralRef(reference) => self.text(span, false, || resolve(&reference))?,
                Event::DocType(_) => self.doctype(span)?,
                // A declaration after a skipped DOCTYPE puts the DOCTYPE out of place.
                Event::Decl(_) if span.start != 0 && self.doctype => return Err(dtd()),
                Event::Decl(_) if span.start != 0 => return Err(syntax()),
                Event::Decl(_) | Event::Comment(_) | Event::PI(_) => {}
                Event::Eof => break,
            }
        }
        if !self.rooted || !self.open.is_empty() {
            return Err(syntax());
        }
        self.finish()
    }

    /// The refusal for markup at `at` that the tokenizer cannot read: a DTD refusal when it
    /// opens a document type declaration in any case, else a syntax refusal.
    fn refusal(&self, at: usize) -> ReadError {
        let keyword = self
            .text
            .get(at..)
            .and_then(|rest| rest.get(..DOCTYPE.len()));
        if keyword.is_some_and(|keyword| keyword.eq_ignore_ascii_case(DOCTYPE)) {
            dtd()
        } else {
            syntax()
        }
    }

    /// Skip the document type declaration whose markup spans `span`. Only the first one, in
    /// the prolog, without an internal subset and with every token valid XML is skipped.
    /// Anything else is refused as a DTD. Nothing is stored and nothing is read.
    fn doctype(&mut self, span: Range<usize>) -> Result<()> {
        let markup = self.text.get(span).ok_or_else(dtd)?;
        if self.rooted || self.doctype || !doctype::skippable(markup) {
            return Err(dtd());
        }
        self.doctype = true;
        Ok(())
    }

    /// The document, with each namespace name moved into the table slot its index names.
    fn finish(mut self) -> Result<Document<'a>> {
        let mut table = vec![Cow::Borrowed(""); self.interned.len()];
        for (uri, index) in self.interned.drain() {
            let slot = usize::try_from(index).map_err(|_| syntax())?;
            *table.get_mut(slot).ok_or_else(syntax)? = uri;
        }
        self.doc.namespaces = table;
        Ok(self.doc)
    }

    /// Charge one element, text run or attribute against the node limit.
    fn charge(&mut self) -> Result<()> {
        if *self.used >= self.limits.xml_nodes {
            return Err(ReadError::budget(
                Budget::XmlNodes,
                u64::from(self.limits.xml_nodes),
            ));
        }
        *self.used += 1;
        Ok(())
    }

    /// A span of `text` as offsets into the part.
    const fn shift(&self, span: Range<usize>) -> Range<usize> {
        span.start + self.base..span.end + self.base
    }

    /// The index the next node takes.
    fn next_index(&self) -> Result<u32> {
        u32::try_from(self.doc.nodes.len()).map_err(|_| syntax())
    }

    /// Refuse a start tag at `at` that would pass the depth or node limit, before the
    /// tokenizer reads it. The tokenizer keeps a copy of the name of each open element, so
    /// this check comes before that copy.
    fn admit(&self, at: usize) -> Result<()> {
        let bytes = self.text.as_bytes();
        let start_tag =
            bytes.get(at) == Some(&b'<') && !matches!(bytes.get(at + 1), Some(b'/' | b'!' | b'?'));
        if !start_tag {
            return Ok(());
        }
        self.check_depth()?;
        if *self.used >= self.limits.xml_nodes {
            return Err(ReadError::budget(
                Budget::XmlNodes,
                u64::from(self.limits.xml_nodes),
            ));
        }
        Ok(())
    }

    /// Refuse an element below the deepest level [`Limits::xml_depth`] allows.
    fn check_depth(&self) -> Result<()> {
        if self.open.len() >= usize::try_from(self.limits.xml_depth).unwrap_or(usize::MAX) {
            return Err(ReadError::budget(
                Budget::XmlDepth,
                u64::from(self.limits.xml_depth),
            ));
        }
        Ok(())
    }

    /// Store a text run that spans `span` of the part, whose text `content` gives. Outside
    /// the root element only whitespace character data may appear, and it is dropped. The
    /// run is charged before `content` runs, as it may allocate.
    fn text(
        &mut self,
        span: Range<usize>,
        plain: bool,
        content: impl FnOnce() -> Result<Cow<'a, str>>,
    ) -> Result<()> {
        let raw = self.text.get(span.clone()).ok_or_else(syntax)?;
        if self.open.is_empty() {
            let blank = raw
                .bytes()
                .all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'));
            return if plain && blank {
                Ok(())
            } else {
                Err(syntax())
            };
        }
        if raw.is_empty() {
            return Ok(());
        }
        self.charge()?;
        let text = content()?;
        let span = self.shift(span);
        self.doc.nodes.push(NodeData::Text(TextData { text, span }));
        Ok(())
    }

    /// Store the content of a CDATA section, whose markup spans `span`.
    fn cdata(
        &mut self,
        span: Range<usize>,
        content: impl FnOnce() -> Result<Cow<'a, str>>,
    ) -> Result<()> {
        let raw = self.text.get(span.clone()).ok_or_else(syntax)?;
        if raw.len() < CDATA_OPEN.len() + CDATA_CLOSE.len()
            || !raw.starts_with(CDATA_OPEN)
            || !raw.ends_with(CDATA_CLOSE)
        {
            return Err(syntax());
        }
        let inner = span.start + CDATA_OPEN.len()..span.end - CDATA_CLOSE.len();
        self.text(inner, false, content)
    }

    /// Store an element, its namespace declarations and its attributes.
    fn start(&mut self, element: &BytesStart<'_>, span: Range<usize>, empty: bool) -> Result<()> {
        if self.open.is_empty() && self.rooted {
            return Err(syntax());
        }
        let depth = self.open.len();
        self.check_depth()?;
        // The element is charged before anything it causes is stored or normalized.
        self.charge()?;
        let text = self.text;
        let inner = text
            .get(span.clone())
            .and_then(|raw| raw.strip_prefix('<'))
            .and_then(|raw| raw.strip_suffix('>'))
            .and_then(|raw| {
                if empty {
                    raw.strip_suffix('/')
                } else {
                    Some(raw)
                }
            })
            .ok_or_else(syntax)?;
        let name_len = element.name().as_ref().len();
        let qname = inner.get(..name_len).ok_or_else(syntax)?;
        if qname != element.name().as_ref() {
            return Err(syntax());
        }
        // First pass: count the attributes, storing none, and bind the declarations.
        self.prefixes.clear();
        let mut count: u32 = 0;
        for attribute in Attributes::new(inner, name_len).with_checks(false) {
            let attribute = attribute.map_err(|_| syntax())?;
            count = count.saturating_add(1);
            if count > self.limits.xml_attributes {
                return Err(ReadError::budget(
                    Budget::XmlAttributes,
                    u64::from(self.limits.xml_attributes),
                ));
            }
            if let Some(declaration) = attribute.key.as_namespace_binding() {
                self.declare(declaration, &attribute, depth)?;
            }
        }
        let (local, prefix) = split(qname)?;
        let namespace = self.resolve(prefix, true)?;
        let index = self.next_index()?;
        let first = u32::try_from(self.doc.attributes.len()).map_err(|_| syntax())?;
        // Second pass: store the attributes that are not declarations.
        for attribute in Attributes::new(inner, name_len).with_checks(false) {
            let attribute = attribute.map_err(|_| syntax())?;
            if attribute.key.as_namespace_binding().is_some() {
                continue;
            }
            let (local, prefix) = split(attribute.key.into_inner())?;
            let namespace = self.resolve(prefix, false)?;
            self.charge()?;
            let value = value(&attribute)?;
            self.doc.attributes.push(AttributeData {
                local,
                namespace,
                value,
            });
        }
        let last = u32::try_from(self.doc.attributes.len()).map_err(|_| syntax())?;
        self.refuse_duplicates(first, last)?;
        self.rooted = true;
        let span = self.shift(span);
        self.doc.nodes.push(NodeData::Element(ElementData {
            local,
            namespace,
            attributes: first..last,
            end: index + 1,
            span,
        }));
        if empty {
            self.close(depth);
        } else {
            self.open.push(index);
        }
        Ok(())
    }

    /// Close the innermost open element.
    fn end(&mut self) -> Result<()> {
        let index = self.open.pop().ok_or_else(syntax)?;
        let end = self.next_index()?;
        let slot = usize::try_from(index).map_err(|_| syntax())?;
        if let Some(NodeData::Element(data)) = self.doc.nodes.get_mut(slot) {
            data.end = end;
        }
        self.close(self.open.len());
        Ok(())
    }

    /// Drop the namespace declarations of the element at `depth`, which closes.
    fn close(&mut self, depth: usize) {
        while let Some(undo) = self.undo.pop_if(|undo| undo.depth == depth) {
            match undo.previous {
                Some(previous) => self.scope.insert(undo.prefix, previous),
                None => self.scope.remove(undo.prefix),
            };
        }
    }

    /// Bind the namespace that `attribute` declares on the element at `depth`.
    fn declare(
        &mut self,
        declaration: PrefixDeclaration<'a>,
        attribute: &RawAttribute<'a>,
        depth: usize,
    ) -> Result<()> {
        self.declared = self.declared.saturating_add(1);
        if self.declared > self.limits.xml_namespaces {
            return Err(ReadError::budget(
                Budget::XmlNamespaces,
                u64::from(self.limits.xml_namespaces),
            ));
        }
        let uri = value(attribute)?;
        let prefix = declared_prefix(declaration, &uri)?;
        work(prefix.len());
        if !self.prefixes.insert(prefix) {
            return Err(syntax());
        }
        if prefix == "xml" {
            // The binding is fixed, so the declaration changes nothing.
            return Ok(());
        }
        let binding = if uri.is_empty() {
            None
        } else {
            Some(self.intern(uri)?)
        };
        let previous = match binding {
            Some(index) => self.scope.insert(prefix, index),
            None => self.scope.remove(prefix),
        };
        self.undo.push(Undo {
            depth,
            prefix,
            previous,
        });
        Ok(())
    }

    /// The namespace of a name with `prefix`. An element without a prefix takes the
    /// default namespace; an attribute without one has none.
    fn resolve(&self, prefix: Option<&str>, element: bool) -> Result<Option<u32>> {
        match prefix {
            None if element => Ok(self.scope.get("").copied()),
            None => Ok(None),
            Some("xml") => Ok(Some(XML_INDEX)),
            Some("" | "xmlns") => Err(syntax()),
            Some(prefix) => match self.scope.get(prefix) {
                Some(index) => Ok(Some(*index)),
                None => Err(syntax()),
            },
        }
    }

    /// The index of the namespace name `uri`, which a name with the same text shares.
    fn intern(&mut self, uri: Cow<'a, str>) -> Result<u32> {
        work(uri.len());
        if let Some(index) = self.interned.get(uri.as_ref()) {
            return Ok(*index);
        }
        let index = u32::try_from(self.interned.len()).map_err(|_| syntax())?;
        self.interned.insert(uri, index);
        Ok(index)
    }

    /// Refuse two attributes in `first..last` with the same namespace and local name.
    fn refuse_duplicates(&mut self, first: u32, last: u32) -> Result<()> {
        let first = usize::try_from(first).map_err(|_| syntax())?;
        let last = usize::try_from(last).map_err(|_| syntax())?;
        self.seen.clear();
        for data in self.doc.attributes.get(first..last).unwrap_or_default() {
            work(data.local.len());
            if !self.seen.insert((data.namespace, data.local)) {
                return Err(syntax());
            }
        }
        Ok(())
    }
}

/// The local name and the prefix of a qualified name.
fn split(qname: &str) -> Result<(&str, Option<&str>)> {
    let (local, prefix) = QName(qname).decompose();
    let local = local.into_inner();
    if local.is_empty() || local.contains(':') {
        return Err(syntax());
    }
    Ok((local, prefix.map(quick_xml::name::Prefix::into_inner)))
}

/// The prefix that `declaration` binds to `uri`, `""` for the default namespace, after the
/// rules of XML namespaces 1.0: `xml` names only the XML namespace and no other prefix
/// names it, nothing names the xmlns namespace or declares `xmlns`, and only the default
/// namespace may be undeclared.
fn declared_prefix<'a>(declaration: PrefixDeclaration<'a>, uri: &str) -> Result<&'a str> {
    let prefix = match declaration {
        PrefixDeclaration::Default => "",
        PrefixDeclaration::Named("xml") if uri == XML_NAMESPACE => "xml",
        PrefixDeclaration::Named("" | "xml" | "xmlns") => return Err(syntax()),
        PrefixDeclaration::Named(_) if uri.is_empty() => return Err(syntax()),
        PrefixDeclaration::Named(prefix) => prefix,
    };
    if (prefix != "xml" && uri == XML_NAMESPACE) || uri == XMLNS_NAMESPACE {
        return Err(syntax());
    }
    Ok(prefix)
}

/// The normalized value of an attribute, which must hold only XML characters.
fn value<'a>(attribute: &RawAttribute<'a>) -> Result<Cow<'a, str>> {
    let value = attribute
        .normalized_value(XmlVersion::Implicit1_0)
        .map_err(|_| syntax())?;
    if !value.chars().all(is_xml_char) {
        return Err(syntax());
    }
    Ok(value)
}

/// Whether `ch` is an XML 1.0 `Char`: tab, line feed, carriage return, and U+0020 on,
/// without the surrogates, U+FFFE and U+FFFF.
const fn is_xml_char(ch: char) -> bool {
    matches!(ch, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..)
}

/// The text a character or predefined entity reference stands for. No document type
/// declaration the reader admits declares an entity, so no other entity exists. A
/// character reference must name an XML character.
fn resolve<'a>(reference: &BytesRef<'a>) -> Result<Cow<'a, str>> {
    if let Some(ch) = reference.resolve_char_ref().map_err(|_| syntax())? {
        if !is_xml_char(ch) {
            return Err(syntax());
        }
        return Ok(Cow::Owned(ch.to_string()));
    }
    resolve_predefined_entity(reference)
        .map(Cow::Borrowed)
        .ok_or_else(syntax)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parse `text` and return the work its duplicate checks did.
    fn work_of(text: &str) -> u64 {
        WORK.with(|w| w.set(0));
        let parsed = parse_xml(text.as_bytes(), &Limits::default());
        assert!(parsed.is_ok(), "the part parses: {:?}", parsed.err());
        WORK.with(std::cell::Cell::get)
    }

    /// Two namespace names of 32 KiB that differ only in their last byte, each bound once,
    /// and 2,000 elements that use both. Comparing the names, not their ids, reads them
    /// again for every element.
    #[test]
    fn attribute_checks_do_not_reread_long_namespace_names() {
        let base = "u".repeat(32 * 1024);
        let mut text = format!(r#"<r xmlns:p="{base}1" xmlns:q="{base}2">"#);
        for _ in 0..2_000 {
            text.push_str(r#"<e p:a="" q:a="" p:b="" q:b=""/>"#);
        }
        text.push_str("</r>");
        let work = work_of(&text);
        let bound = 2 * text.len() as u64;
        assert!(
            work <= bound,
            "work {work} for a part of {} bytes",
            text.len()
        );
    }

    /// One element with 1,000 namespace declarations whose prefixes are 64 bytes long.
    /// A scan of the earlier declarations for each one is quadratic.
    #[test]
    fn declaration_checks_are_linear() {
        let mut text = String::from("<r");
        for i in 0..1_000 {
            let prefix = "p".repeat(60);
            text.push_str(&[" xmlns:", &prefix, &format!("{i:04}=\"u:{i}\"")].concat());
        }
        text.push_str("/>");
        let work = work_of(&text);
        let bound = 2 * text.len() as u64;
        assert!(
            work <= bound,
            "work {work} for a part of {} bytes",
            text.len()
        );
    }
}
