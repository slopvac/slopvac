//! The hardened XML reader: a counting pre-scan, then `roxmltree` without a DTD.
//!
//! `roxmltree` reserves memory from raw counts of `<` and `=` in its input and checks
//! attribute names in quadratic time, so the pre-scan bounds the part before `roxmltree`
//! sees it (threat model C6). It counts and never collects: its memory does not grow with
//! the number of attributes or declarations.

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use roxmltree::{Document, ParsingOptions};

use crate::error::{Budget, Check, ReadError, Result};
use crate::limits::Limits;

/// A refusal for a part that does not parse.
const fn syntax() -> ReadError {
    ReadError::malformed(Check::XmlSyntax)
}

/// Parse one XML part under `limits`.
///
/// The part must be UTF-8, at most [`Limits::xml_bytes`] long, nest at most
/// [`Limits::xml_depth`] levels, carry at most [`Limits::xml_attributes`] attributes on any
/// element, declare at most [`Limits::xml_namespaces`] namespaces, have no document type
/// declaration, and hold at most [`Limits::xml_nodes`] nodes.
pub fn parse_xml<'a>(bytes: &'a [u8], limits: &Limits) -> Result<Document<'a>> {
    prescan(bytes, limits)?;
    let text = std::str::from_utf8(bytes).map_err(|_| syntax())?;
    let options = ParsingOptions {
        allow_dtd: false,
        nodes_limit: limits.xml_nodes,
        ..ParsingOptions::default()
    };
    Document::parse_with_options(text, options).map_err(|e| match e {
        roxmltree::Error::NodesLimitReached => {
            ReadError::budget(Budget::XmlNodes, u64::from(limits.xml_nodes))
        }
        roxmltree::Error::DtdDetected => ReadError::malformed(Check::XmlDtd),
        _ => syntax(),
    })
}

/// Check the size, depth, attribute and namespace limits of one XML part, and refuse a
/// document type declaration, without building a tree.
pub fn prescan(bytes: &[u8], limits: &Limits) -> Result<()> {
    let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    if len > limits.xml_bytes {
        return Err(ReadError::budget(Budget::XmlBytes, limits.xml_bytes));
    }
    let mut reader = Reader::from_reader(bytes);
    let mut depth: u32 = 0;
    let mut namespaces: u32 = 0;
    loop {
        match reader.read_event().map_err(|_| syntax())? {
            Event::Start(element) => {
                depth = deeper(depth, limits)?;
                namespaces = attributes(&element, namespaces, limits)?;
            }
            Event::Empty(element) => {
                deeper(depth, limits)?;
                namespaces = attributes(&element, namespaces, limits)?;
            }
            Event::End(_) => depth = depth.saturating_sub(1),
            Event::DocType(_) => return Err(ReadError::malformed(Check::XmlDtd)),
            Event::Eof => return Ok(()),
            _ => {}
        }
    }
}

/// The depth inside a new element, or a refusal past the depth limit.
const fn deeper(depth: u32, limits: &Limits) -> Result<u32> {
    let inner = depth.saturating_add(1);
    if inner > limits.xml_depth {
        return Err(ReadError::budget(Budget::XmlDepth, limits.xml_depth as u64));
    }
    Ok(inner)
}

/// Count the attributes of `element` and the namespaces it declares. Returns the part's
/// namespace count so far. The iterator runs without its duplicate check, which keeps a
/// list of every name; `roxmltree` still refuses a duplicate.
fn attributes(element: &BytesStart<'_>, namespaces: u32, limits: &Limits) -> Result<u32> {
    let mut count: u32 = 0;
    let mut namespaces = namespaces;
    for attribute in element.attributes().with_checks(false) {
        let attribute = attribute.map_err(|_| syntax())?;
        count = count.saturating_add(1);
        if count > limits.xml_attributes {
            return Err(ReadError::budget(
                Budget::XmlAttributes,
                u64::from(limits.xml_attributes),
            ));
        }
        let key = attribute.key.as_ref();
        if key == "xmlns" || key.starts_with("xmlns:") {
            namespaces = namespaces.saturating_add(1);
            if namespaces > limits.xml_namespaces {
                return Err(ReadError::budget(
                    Budget::XmlNamespaces,
                    u64::from(limits.xml_namespaces),
                ));
            }
        }
    }
    Ok(namespaces)
}
