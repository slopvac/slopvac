//! draw.io extraction: plain XML, compressed pages, `.drawio.svg` and `.drawio.png`.
//!
//! A plain page keeps exact spans, so a label without entities or HTML is
//! fixable. A compressed page, an SVG `content` attribute and a PNG chunk hold
//! the XML in another encoding. A fragment from them reports the span of the
//! whole container and carries the converted text, so it is not fixable.
//!
//! Every XML parse refuses a DTD, so the parser declares and expands no entity and reads
//! no external DTD. A DOCTYPE without an internal subset, with an external identifier or
//! none, declares nothing. The reader blanks it before the parse (`prolog.rs`) and never
//! fetches it, so it reads an SVG export that starts with the SVG 1.1 DOCTYPE draw.io
//! writes. A file, page or `content` attribute whose DOCTYPE has an internal subset is
//! [`ExtractionStatus::Malformed`] (`invalid XML`).
//!
//! A `.drawio.png` goes through the PNG chunk walker first (`png.rs`). The walker checks
//! the whole chunk stream, then the `mxfile` chunk is inflated when it is compressed and
//! percent-decoded. A valid PNG with no `mxfile` chunk, or with the source of another
//! format, is [`ExtractionStatus::NoSource`]. A PNG that breaks its format, or a chunk that
//! does not decode, is [`ExtractionStatus::Malformed`]. A PNG cap or the inflation cap is
//! [`ExtractionStatus::BudgetExhausted`]. The PNG text chunk and the compressed pages
//! inside it share one 32 MiB inflation budget.

use std::borrow::Cow;
use std::io::Read;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use flate2::read::DeflateDecoder;
use roxmltree::{Document, Node, ParsingOptions};

use crate::messages::DiagramPhrase;
use crate::png;
use crate::prolog;
use crate::sink::{
    CAP_INFLATED_BYTES, CAP_XML_ATTRIBUTES, CAP_XML_NODES, MAX_INFLATED, Origin, Sink, clip,
};
use crate::{BudgetHit, Extraction, ExtractionStatus, Format, Fragment, Role};

const MAX_NODES: u32 = 1_000_000;
/// Most attributes on one XML element. roxmltree checks duplicate attributes in
/// quadratic time, so a streaming scan counts them before the parse.
const MAX_ATTRIBUTES: usize = 1_024;

/// Limits shared by every page and every nested document of one file, so a file
/// of many small pages cannot add up to more than one large page.
struct Budget {
    /// Inflated bytes left.
    inflated: u64,
    /// XML nodes left.
    nodes: u32,
}

impl Budget {
    fn new() -> Self {
        Budget {
            inflated: MAX_INFLATED,
            nodes: MAX_NODES,
        }
    }
}

/// Why a read stopped. The fragments read before it stay in the output.
type Failure = ExtractionStatus;

pub(crate) fn extract_xml(src: &str, base: usize) -> Extraction {
    extract_xml_with(src, base, &mut Budget::new())
}

fn extract_xml_with(src: &str, base: usize, budget: &mut Budget) -> Extraction {
    let mut out = Sink::default();
    let result = document(src, &Origin::Direct(base), budget, &mut out);
    done(out, result)
}

pub(crate) fn extract_svg(src: &str, base: usize) -> Extraction {
    extract_svg_with(src, base, &mut Budget::new())
}

fn extract_svg_with(src: &str, base: usize, budget: &mut Budget) -> Extraction {
    let xml = Xml::new(src);
    let doc = match parse(&xml, budget) {
        Ok(doc) => doc,
        Err(status) => return Extraction::failed(status),
    };
    let root = doc.root_element();
    let Some(attr) = root.attribute_node("content") else {
        return Extraction::failed(ExtractionStatus::Malformed(
            DiagramPhrase::NoDiagramSource.as_static(),
        ));
    };
    let range = attr.range_value();
    let whole = Origin::Whole(base + range.start..base + range.end);
    let mut out = Sink::default();
    let result = document(attr.value(), &whole, budget, &mut out);
    done(out, result)
}

pub(crate) fn extract_png(bytes: &[u8], base: usize) -> Extraction {
    extract_png_with(bytes, base, &mut Budget::new())
}

fn extract_png_with(bytes: &[u8], base: usize, budget: &mut Budget) -> Extraction {
    let source = match png::walk(bytes) {
        Ok(Some(source)) if source.format == Format::DrawioPng => source,
        Ok(_) => return Extraction::failed(ExtractionStatus::NoSource),
        Err(status) => return Extraction::failed(status),
    };
    let text = match source.text(&mut budget.inflated) {
        Ok(text) => text,
        Err(error) => return Extraction::failed(error.into()),
    };
    let Some(xml) = percent_decode(text.as_bytes()) else {
        return Extraction::failed(ExtractionStatus::Malformed(
            DiagramPhrase::InvalidPercentEncoding.as_static(),
        ));
    };
    let whole = Origin::Whole(base + source.span.start..base + source.span.end);
    let mut out = Sink::default();
    let result = document(&xml, &whole, budget, &mut out);
    done(out, result)
}

/// Build the extraction. A failure keeps the fragments read so far.
fn done(out: Sink, result: Result<(), Failure>) -> Extraction {
    let (fragments, hit) = out.finish();
    Extraction {
        diagram: Some("drawio".to_string()),
        fragments,
        status: result.err().unwrap_or_else(|| crate::sink::status(hit)),
    }
}

/// XML text ready to parse: the source with a DOCTYPE that has no internal subset
/// blanked to spaces, so byte offsets match the source.
struct Xml<'a>(Cow<'a, str>);

impl<'a> Xml<'a> {
    fn new(src: &'a str) -> Self {
        Xml(prolog::blank_doctype(src))
    }
}

/// Parse XML against the shared node budget, after the pre-scan.
fn parse<'a>(xml: &'a Xml<'_>, budget: &mut Budget) -> Result<Document<'a>, Failure> {
    prescan(&xml.0, budget.nodes)?;
    #[cfg(test)]
    limit_tests::DOM_PARSES.with(|n| n.set(n.get() + 1));
    let doc = Document::parse_with_options(
        &xml.0,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: budget.nodes,
            ..ParsingOptions::default()
        },
    )
    .map_err(|e| match e {
        roxmltree::Error::NodesLimitReached => {
            ExtractionStatus::BudgetExhausted(BudgetHit::new(CAP_XML_NODES, u64::from(MAX_NODES)))
        }
        _ => ExtractionStatus::Malformed(DiagramPhrase::InvalidXml.as_static()),
    })?;
    let used = u32::try_from(doc.descendants().count()).unwrap_or(u32::MAX);
    budget.nodes = budget.nodes.saturating_sub(used);
    Ok(doc)
}

/// Stream the document before the DOM parse. Refuse an element with more than
/// [`MAX_ATTRIBUTES`] attributes, more elements than the `nodes` left, or any
/// syntax error, so roxmltree only ever sees tags the scan read whole. quick-xml
/// keeps the name of each open tag; the element count bounds that stack.
fn prescan(xml: &str, nodes: u32) -> Result<(), Failure> {
    let malformed = || ExtractionStatus::Malformed(DiagramPhrase::InvalidXml.as_static());
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut elements: u64 = 0;
    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e)) => {
                elements += 1;
                if elements > u64::from(nodes) {
                    return Err(ExtractionStatus::BudgetExhausted(BudgetHit::new(
                        CAP_XML_NODES,
                        u64::from(MAX_NODES),
                    )));
                }
                let mut count = 0;
                for attribute in e.attributes().with_checks(false) {
                    attribute.map_err(|_| malformed())?;
                    count += 1;
                    if count > MAX_ATTRIBUTES {
                        return Err(ExtractionStatus::BudgetExhausted(BudgetHit::new(
                            CAP_XML_ATTRIBUTES,
                            MAX_ATTRIBUTES as u64,
                        )));
                    }
                }
            }
            Ok(quick_xml::events::Event::Eof) => return Ok(()),
            // A DOCTYPE that blanking left is forbidden: roxmltree refuses it.
            Err(_) | Ok(quick_xml::events::Event::DocType(_)) => return Err(malformed()),
            Ok(_) => {}
        }
    }
}

/// Walk one XML document. A page that fails stops the walk, and earlier pages stay in `out`.
fn document(
    src: &str,
    origin: &Origin,
    budget: &mut Budget,
    out: &mut Sink,
) -> Result<(), Failure> {
    let xml = Xml::new(src);
    let doc = parse(&xml, budget)?;
    let root = doc.root_element();
    match root.tag_name().name() {
        "mxfile" => {
            let has_content = root.children().any(|n| {
                n.is_element() || (n.is_text() && n.text().is_some_and(|t| !t.trim().is_empty()))
            });
            if has_content && !root.children().any(|n| n.has_tag_name("diagram")) {
                return Err(ExtractionStatus::Malformed(
                    DiagramPhrase::NoDiagramPages.as_static(),
                ));
            }
            for diagram in root.children().filter(|n| n.has_tag_name("diagram")) {
                if out.is_full() {
                    break;
                }
                let page = diagram.attribute("name").unwrap_or("page");
                if let Some(model) = diagram.children().find(|n| n.has_tag_name("mxGraphModel")) {
                    cells(model, page, origin, out);
                } else if diagram.children().any(|n| n.is_element() || n.is_pi()) {
                    // Only comments and whitespace may surround a compressed payload.
                    return Err(ExtractionStatus::Malformed(
                        DiagramPhrase::UnrecognisedPage.as_static(),
                    ));
                } else if let Some((payload, range)) = payload_of(diagram) {
                    let whole = match origin {
                        Origin::Direct(base) => Origin::Whole(base + range.start..base + range.end),
                        Origin::Whole(_) => origin.clone(),
                    };
                    let xml = inflate_page(&payload, budget)?;
                    inflated_model(&xml, page, &whole, budget, out)?;
                }
            }
            Ok(())
        }
        "mxGraphModel" => {
            cells(root, "page", origin, out);
            Ok(())
        }
        _ => Err(ExtractionStatus::Unsupported(
            DiagramPhrase::NotDrawio.as_static(),
        )),
    }
}

/// The compressed payload of a `<diagram>` and the source range of its text, or `None` when
/// the page holds no text besides whitespace. Comments are not text: a comment beside the
/// payload, or inside it, neither hides the page nor splits it.
fn payload_of(diagram: Node<'_, '_>) -> Option<(String, std::ops::Range<usize>)> {
    let mut texts = diagram.children().filter(Node::is_text).peekable();
    let start = texts.peek()?.range().start;
    let mut end = start;
    let mut payload = String::new();
    for node in texts {
        payload.push_str(node.text().unwrap_or(""));
        end = node.range().end;
    }
    (!payload.trim().is_empty()).then_some((payload, start..end))
}

/// Walk an inflated page. Its root must be the graph model: a page does not nest another file.
fn inflated_model(
    xml: &str,
    page: &str,
    origin: &Origin,
    budget: &mut Budget,
    out: &mut Sink,
) -> Result<(), Failure> {
    let xml = Xml::new(xml);
    let doc = parse(&xml, budget)?;
    let root = doc.root_element();
    if !root.has_tag_name("mxGraphModel") {
        return Err(ExtractionStatus::Malformed(
            DiagramPhrase::NotGraphModel.as_static(),
        ));
    }
    cells(root, page, origin, out);
    Ok(())
}

fn cells(model: Node<'_, '_>, page: &str, origin: &Origin, out: &mut Sink) {
    for node in model.descendants().filter(Node::is_element) {
        if out.is_full() {
            return;
        }
        let name = node.tag_name().name();
        let (label_attr, cell) = match name {
            "mxCell" if !wrapped(node) => ("value", node),
            "object" | "UserObject" => match node.children().find(|n| n.has_tag_name("mxCell")) {
                Some(cell) => ("label", cell),
                None => continue,
            },
            _ => continue,
        };
        let Some(attr) = node.attribute_node(label_attr) else {
            continue;
        };
        let id = node.attribute("id").unwrap_or("?");
        let style = cell.attribute("style").unwrap_or("");
        let role = role_of(cell, style);
        let value = attr.value();
        let converted = if style_flag(style, "html") {
            html_to_text(value)
        } else {
            value.trim().to_string()
        };
        if converted.is_empty() {
            continue;
        }
        let (span, text) = match origin {
            Origin::Direct(base) => {
                let r = attr.range_value();
                let span = base + r.start..base + r.end;
                let raw = &model.document().input_text()[r];
                (span, (raw != converted).then_some(converted))
            }
            Origin::Whole(span) => (span.clone(), Some(converted)),
        };
        out.push(Fragment {
            span,
            text,
            role,
            logical: format!("drawio/{}/{}[{}]", clip(page), role.as_str(), clip(id)),
            joined: false,
        });
    }
}

fn wrapped(cell: Node<'_, '_>) -> bool {
    cell.parent_element()
        .is_some_and(|p| matches!(p.tag_name().name(), "object" | "UserObject"))
}

fn style_flag(style: &str, key: &str) -> bool {
    style
        .split(';')
        .any(|part| part.trim() == format!("{key}=1"))
}

fn role_of(cell: Node<'_, '_>, style: &str) -> Role {
    let first = style.split(';').next().unwrap_or("").trim();
    if cell.attribute("edge") == Some("1") || style.split(';').any(|p| p.trim() == "edgeLabel") {
        Role::Edge
    } else if first == "text" || style_flag(style, "shape=text") || style.contains("shape=text") {
        Role::Text
    } else if first == "swimlane" || style_flag(style, "container") || first == "group" {
        Role::Group
    } else {
        Role::Node
    }
}

fn html_to_text(html: &str) -> String {
    html_to_text_counted(html, &mut 0)
}

/// Convert HTML to text. `work` adds the bytes that each search examined.
fn html_to_text_counted(html: &str, work: &mut usize) -> String {
    let mut text = String::new();
    let mut rest = html;
    // No tag can close after the last `>`, so one reverse scan bounds every later search.
    let last_close = html.rfind('>');
    while let Some(open) = rest.find('<') {
        *work += open + 1;
        text.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let consumed = html.len() - rest.len() + open + 1;
        // A `<br>` tag is recognised by the function that finds breaks in a raw label, so the
        // converted text breaks where the raw label does. A `<br` opener with no usable end is
        // plain text there, so it is plain text here, and a nested tag is read on its own.
        match crate::signals::scan_br(&rest[open..]) {
            crate::signals::BrScan::Tag(len) => {
                *work += len;
                text.push('\n');
                rest = &rest[open + len..];
                continue;
            }
            crate::signals::BrScan::Rejected(read) => {
                *work += read;
                // A space, not `<`: a tag stripped after the opener can leave `>` right behind
                // `<br `, and the signal scanner would read that as a break. The word scan
                // treats `<` as a separator, so the words stay the same.
                text.push(' ');
                rest = after;
                continue;
            }
            crate::signals::BrScan::NotBr => {}
        }
        let starts_tag = after.starts_with(|c: char| c.is_ascii_alphabetic() || c == '/');
        let close = if starts_tag && last_close.is_some_and(|last| last >= consumed) {
            let found = after.find('>');
            *work += found.map_or(after.len(), |c| c + 1);
            found
        } else {
            None
        };
        if let Some(close) = close {
            let tag = after[..close].trim_start_matches('/').to_ascii_lowercase();
            let name: String = tag
                .chars()
                .take_while(char::is_ascii_alphanumeric)
                .collect();
            if after.starts_with('/') && matches!(name.as_str(), "p" | "div" | "li") {
                text.push('\n');
            }
            rest = &after[close + 1..];
        } else {
            text.push('<');
            rest = after;
        }
    }
    *work += rest.len();
    text.push_str(rest);
    let text = decode_entities(&text, work);
    // Trim each line and the whole text, building the result in place of a line table. The
    // result is a fresh copy of exactly the trimmed text, so a fragment keeps no capacity
    // that the retained-bytes cap does not charge.
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(line.trim());
    }
    out.trim().to_string()
}

fn decode_entities(s: &str, work: &mut usize) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        *work += amp + 1;
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let window = &after.as_bytes()[..after.len().min(9)];
        *work += window.len();
        let decoded = window.iter().position(|&b| b == b';').and_then(|n| {
            let ch = match &after[..n] {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => ' ',
                num => {
                    let code = num.strip_prefix('#')?;
                    let value = match code.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => code.parse().ok()?,
                    };
                    char::from_u32(value)?
                }
            };
            Some((ch, n))
        });
        if let Some((ch, n)) = decoded {
            out.push(ch);
            rest = &after[n + 1..];
        } else {
            out.push('&');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn inflate_page(payload: &str, budget: &mut Budget) -> Result<String, Failure> {
    let compact: String = payload.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = STANDARD_NO_PAD
        .decode(compact.trim_end_matches('='))
        .map_err(|_| ExtractionStatus::Malformed(DiagramPhrase::InvalidBase64.as_static()))?;
    let mut inflated = Vec::new();
    DeflateDecoder::new(bytes.as_slice())
        .take(budget.inflated + 1)
        .read_to_end(&mut inflated)
        .map_err(|_| ExtractionStatus::Malformed(DiagramPhrase::InvalidCompressed.as_static()))?;
    let size = inflated.len() as u64;
    if size > budget.inflated {
        return Err(ExtractionStatus::BudgetExhausted(BudgetHit::new(
            CAP_INFLATED_BYTES,
            MAX_INFLATED,
        )));
    }
    budget.inflated -= size;
    percent_decode(&inflated).ok_or(ExtractionStatus::Malformed(
        DiagramPhrase::InvalidPercentEncoding.as_static(),
    ))
}

fn percent_decode(bytes: &[u8]) -> Option<String> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use crate::{ExtractionStatus, Format, Role, extract, extract_bytes};

    const COMPRESSED: &str = "jU9bCgMhDDxN/tXcoPbx1UMIBlqIRqJb7O3r1oWWwkI/ApOZTJgB9KlfNJTbVSIx4AnQq0ibKHVPzODMPQIewTkzBtx5R7Vv1ZSglNs/BjcNj8ALTcZLKkq1Uhx8HpnmRW1P3i5UlhxpfWABD9sD0kZ9N4T9DjHAp+BYfvq/AA==";

    const PLAIN: &str = r#"<mxfile><diagram name="Main"><mxGraphModel><root>
<mxCell id="0"/><mxCell id="1" parent="0"/>
<mxCell id="a" value="API gateway" style="rounded=1;" vertex="1" parent="1"/>
<mxCell id="b" value="Reads &amp; writes" style="edgeStyle=orthogonalEdgeStyle;" edge="1" parent="1"/>
<mxCell id="c" value="&lt;b&gt;Legend&lt;/b&gt;&lt;br&gt;blue is new" style="text;html=1;" vertex="1" parent="1"/>
<mxCell id="d" value="Backend" style="swimlane;" vertex="1" parent="1"/>
<object label="Wrapped label" id="e"><mxCell style="rounded=0;" vertex="1" parent="1"/></object>
<mxCell id="f" value="" vertex="1" parent="1"/>
</root></mxGraphModel></diagram></mxfile>"#;

    fn found(src: &str) -> Vec<(Role, String, bool)> {
        extract(Format::Drawio, src, 0)
            .fragments
            .into_iter()
            .map(|f| {
                (
                    f.role,
                    f.text
                        .clone()
                        .unwrap_or_else(|| src[f.span.clone()].to_string()),
                    f.fixable(),
                )
            })
            .collect()
    }

    #[test]
    fn plain_xml_roles_text_and_fixability() {
        assert_eq!(
            found(PLAIN),
            [
                (Role::Node, "API gateway".to_string(), true),
                (Role::Edge, "Reads & writes".to_string(), false),
                (Role::Text, "Legend\nblue is new".to_string(), false),
                (Role::Group, "Backend".to_string(), true),
                (Role::Node, "Wrapped label".to_string(), true),
            ]
        );
    }

    #[test]
    fn plain_span_is_the_attribute_value_bytes() {
        let ex = extract(Format::Drawio, PLAIN, 7);
        let start = PLAIN.find("API gateway").unwrap() + 7;
        assert_eq!(ex.fragments[0].span, start..start + "API gateway".len());
        assert_eq!(ex.fragments[0].logical, "drawio/Main/node[a]");
    }

    #[test]
    fn compressed_page_reports_the_payload_span() {
        let src = format!("<mxfile><diagram name=\"Z\">{COMPRESSED}</diagram></mxfile>");
        let ex = extract(Format::Drawio, &src, 0);
        assert_eq!(ex.fragments.len(), 1);
        let f = &ex.fragments[0];
        assert_eq!(f.text.as_deref(), Some("Compressed node"));
        assert_eq!(&src[f.span.clone()], COMPRESSED);
        assert!(!f.fixable());
    }

    #[test]
    fn svg_content_attribute_is_decoded() {
        let inner = format!("<mxfile><diagram name=\"S\">{COMPRESSED}</diagram></mxfile>");
        let escaped = inner
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;");
        let svg =
            format!("<svg xmlns=\"http://www.w3.org/2000/svg\" content=\"{escaped}\"><g/></svg>");
        let ex = extract(Format::DrawioSvg, &svg, 0);
        assert_eq!(ex.fragments[0].text.as_deref(), Some("Compressed node"));
        assert_eq!(&svg[ex.fragments[0].span.clone()], escaped);
    }

    #[test]
    fn broken_input_reports_why_it_failed() {
        for (bad, want) in [
            ("<mxfile", ExtractionStatus::Malformed("invalid XML")),
            (
                "<svg/>",
                ExtractionStatus::Unsupported("not a draw.io document"),
            ),
            (
                "<mxfile><diagram>!!!notbase64</diagram></mxfile>",
                ExtractionStatus::Malformed("invalid base64 page"),
            ),
        ] {
            let ex = extract(Format::Drawio, bad, 0);
            assert_eq!(ex.status, want, "{bad}");
            assert!(ex.fragments.is_empty(), "{bad}");
        }
        assert_eq!(
            extract_bytes(Format::DrawioPng, b"not a png", 0).status,
            ExtractionStatus::Malformed("not a PNG file")
        );
    }

    #[test]
    fn a_file_with_no_labels_is_ok() {
        let ex = extract(Format::Drawio, "<mxfile><diagram name=\"A\"/></mxfile>", 0);
        assert_eq!(ex.status, ExtractionStatus::Ok);
        assert_eq!(ex.fragments, Vec::new());
    }

    #[test]
    fn a_drawio_svg_without_a_diagram_source_is_malformed() {
        let ex = extract(
            Format::DrawioSvg,
            "<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
            0,
        );
        assert_eq!(ex.status, ExtractionStatus::Malformed("no diagram source"));
    }

    #[test]
    fn a_bad_later_page_keeps_the_earlier_pages_fragments() {
        let src = "<mxfile><diagram name=\"One\"><mxGraphModel><root><mxCell id=\"a\" value=\"Kept\" vertex=\"1\"/></root></mxGraphModel></diagram>\
             <diagram name=\"Two\">!!!notbase64</diagram></mxfile>";
        let ex = extract(Format::Drawio, src, 0);
        assert_eq!(
            ex.status,
            ExtractionStatus::Malformed("invalid base64 page")
        );
        let logical: Vec<_> = ex.fragments.iter().map(|f| f.logical.as_str()).collect();
        assert_eq!(logical, ["drawio/One/node[a]"]);
    }

    #[test]
    fn external_entities_are_refused() {
        let xxe = "<!DOCTYPE x [<!ENTITY e SYSTEM \"file:///etc/passwd\">]><mxGraphModel><root><mxCell id=\"2\" value=\"&e;\" vertex=\"1\"/></root></mxGraphModel>";
        assert_eq!(
            extract(Format::Drawio, xxe, 0).status,
            ExtractionStatus::Malformed("invalid XML")
        );
    }

    /// One page whose only label is the internal entity `&e;`, declared as `Expanded`.
    const ENTITY_FILE: &str = "<!DOCTYPE mxfile [<!ENTITY e \"Expanded\">]><mxfile><diagram name=\"P\"><mxGraphModel><root><mxCell id=\"2\" value=\"&e;\" vertex=\"1\"/></root></mxGraphModel></diagram></mxfile>";
    /// The page of `ENTITY_FILE`, with an external identifier before the internal subset.
    const EXTERNAL_ENTITY_FILE: &str = "<!DOCTYPE mxfile SYSTEM \"mxfile.dtd\" [<!ENTITY e \"Expanded\">]><mxfile><diagram name=\"P\"><mxGraphModel><root><mxCell id=\"2\" value=\"&e;\" vertex=\"1\"/></root></mxGraphModel></diagram></mxfile>";
    /// A DOCTYPE that declares nothing, before a page whose one label is `Kept`.
    const DOCTYPE_FILE: &str = "<!DOCTYPE mxfile><mxfile><diagram name=\"P\"><mxGraphModel><root><mxCell id=\"2\" value=\"Kept\" vertex=\"1\"/></root></mxGraphModel></diagram></mxfile>";
    /// The page of `DOCTYPE_FILE` with no DOCTYPE.
    const KEPT_PAGE: &str = "<mxfile><diagram name=\"P\"><mxGraphModel><root><mxCell id=\"2\" value=\"Kept\" vertex=\"1\"/></root></mxGraphModel></diagram></mxfile>";
    /// The DOCTYPE that draw.io writes at the top of every SVG export.
    const SVG_DOCTYPE: &str = "<!DOCTYPE svg PUBLIC \"-//W3C//DTD SVG 1.1//EN\" \"http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd\">";
    /// The `content` attribute of an SVG export: the escaped page of `KEPT_PAGE`.
    const EXPORT_CONTENT: &str = "&lt;mxfile&gt;&lt;diagram name=&quot;P&quot;&gt;&lt;mxGraphModel&gt;&lt;root&gt;&lt;mxCell id=&quot;2&quot; value=&quot;Kept&quot; vertex=&quot;1&quot;/&gt;&lt;/root&gt;&lt;/mxGraphModel&gt;&lt;/diagram&gt;&lt;/mxfile&gt;";

    /// Assert that `ex` was refused as invalid XML and kept no fragment.
    fn refused(ex: &crate::Extraction, name: &str) {
        assert_eq!(
            ex.status,
            ExtractionStatus::Malformed("invalid XML"),
            "{name}"
        );
        assert_eq!(ex.fragments, [], "{name}");
    }

    /// Assert that `ex` holds the one label `Kept`. `src` is the text that `ex` came from.
    fn kept(ex: &crate::Extraction, src: &str, name: &str) {
        assert_eq!(ex.status, ExtractionStatus::Ok, "{name}");
        let labels: Vec<_> = ex
            .fragments
            .iter()
            .map(|f| {
                f.text
                    .clone()
                    .unwrap_or_else(|| src[f.span.clone()].to_string())
            })
            .collect();
        assert_eq!(labels, ["Kept"], "{name}");
    }

    /// Escape `inner` into the `content` attribute of an SVG export.
    fn svg_with_content(inner: &str) -> String {
        let escaped = inner
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;");
        format!("<svg xmlns=\"http://www.w3.org/2000/svg\" content=\"{escaped}\"/>")
    }

    /// An SVG export whose prolog holds `doctype` and whose one label is `label`.
    fn svg_export(doctype: &str, label: &str) -> String {
        let content = EXPORT_CONTENT.replace("Kept", label);
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{doctype}\n<svg xmlns=\"http://www.w3.org/2000/svg\" content=\"{content}\"/>"
        )
    }

    #[rstest]
    #[case::internal_subset(ENTITY_FILE)]
    #[case::external_id_and_internal_subset(EXTERNAL_ENTITY_FILE)]
    fn a_plain_file_with_an_internal_subset_is_refused(#[case] src: &str) {
        refused(&extract(Format::Drawio, src, 0), src);
    }

    /// The reader blanks the DOCTYPE before the parse, so the label keeps its exact span.
    #[test]
    fn a_plain_file_with_a_bare_doctype_is_read_with_exact_spans() {
        let ex = extract(Format::Drawio, DOCTYPE_FILE, 0);
        kept(&ex, DOCTYPE_FILE, "bare");
        let start = DOCTYPE_FILE.find("Kept").unwrap();
        assert_eq!(ex.fragments[0].span, start..start + "Kept".len());
        assert!(ex.fragments[0].fixable());
    }

    #[rstest]
    #[case::internal_subset(ENTITY_FILE)]
    #[case::external_id_and_internal_subset(EXTERNAL_ENTITY_FILE)]
    fn an_svg_content_attribute_with_an_internal_subset_is_refused(#[case] inner: &str) {
        refused(
            &extract(Format::DrawioSvg, &svg_with_content(inner), 0),
            inner,
        );
    }

    #[test]
    fn an_svg_content_attribute_with_a_bare_doctype_is_read() {
        let svg = svg_with_content(DOCTYPE_FILE);
        kept(&extract(Format::DrawioSvg, &svg, 0), &svg, "content");
    }

    /// draw.io writes the SVG 1.1 DOCTYPE at the top of every SVG export. It has only an
    /// external identifier, so the reader skips it and reads the export.
    #[test]
    fn an_svg_export_with_the_svg_doctype_is_read() {
        let svg = svg_export(SVG_DOCTYPE, "Kept");
        let ex = extract(Format::DrawioSvg, &svg, 5);
        kept(&ex, &svg, "export");
        let start = svg.find(EXPORT_CONTENT).unwrap() + 5;
        assert_eq!(ex.fragments[0].span, start..start + EXPORT_CONTENT.len());
    }

    #[rstest]
    #[case::internal_subset("<!DOCTYPE svg [<!ENTITY e \"Expanded\">]>")]
    #[case::external_id_and_internal_subset(
        "<!DOCTYPE svg PUBLIC \"-//W3C//DTD SVG 1.1//EN\" \"http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd\" [<!ENTITY e \"Expanded\">]>"
    )]
    fn an_svg_export_with_an_internal_subset_is_refused(#[case] doctype: &str) {
        refused(
            &extract(Format::DrawioSvg, &svg_export(doctype, "&e;"), 0),
            doctype,
        );
    }

    /// The external DTD exists and declares `e`, but the reader never opens it. It reads a
    /// literal label, and a reference to `e` stays undefined.
    #[test]
    fn an_external_dtd_is_never_read() {
        let dir = tempfile::TempDir::new().unwrap();
        let dtd = dir.path().join("mxfile.dtd");
        std::fs::write(&dtd, "<!ENTITY e \"Expanded\">").unwrap();
        let file_url = format!("file://{}", dtd.display());
        for system in [file_url.as_str(), "http://192.0.2.1/mxfile.dtd"] {
            let doctype = format!("<!DOCTYPE mxfile SYSTEM \"{system}\">");
            let literal = format!("{doctype}{KEPT_PAGE}");
            let entity = format!("{doctype}{}", KEPT_PAGE.replace("Kept", "&e;"));
            kept(&extract(Format::Drawio, &literal, 0), &literal, system);
            refused(&extract(Format::Drawio, &entity, 0), system);
        }
    }

    #[rstest]
    #[case::brackets_in_a_system_literal("<!DOCTYPE mxfile SYSTEM \"a[b>c]d.dtd\">")]
    #[case::brackets_in_a_single_quoted_literal(
        "<!DOCTYPE mxfile PUBLIC '-//X//DTD mxfile//EN' 'y]>[.dtd'>"
    )]
    #[case::space_before_the_close("<!DOCTYPE mxfile SYSTEM \"m.dtd\" >")]
    #[case::a_comment_first("<!-- <!DOCTYPE x [<!ENTITY e \"x\">]> --><!DOCTYPE mxfile>")]
    #[case::a_declaration_and_an_instruction_first(
        "<?xml version=\"1.0\"?>\n<?app a=\"[>\"?>\n<!DOCTYPE mxfile>\n"
    )]
    #[case::a_bom_first("\u{feff}<!DOCTYPE mxfile SYSTEM \"m.dtd\">")]
    #[case::a_bom_and_a_declaration_first(
        "\u{feff}<?xml version=\"1.0\"?>\n<!DOCTYPE mxfile PUBLIC \"-//X//DTD mxfile//EN\" \"m.dtd\">"
    )]
    #[case::name_characters_beyond_ascii("<!DOCTYPE _d\u{e9}j\u{e0}:mx-file.1\u{b7}>")]
    #[case::every_pubid_punctuation_character(
        "<!DOCTYPE mxfile PUBLIC \"a-'()+,./:=?;!*#@$_%\r\nZ9\" \"m.dtd\">"
    )]
    #[case::non_ascii_in_a_system_literal("<!DOCTYPE mxfile SYSTEM \"d\u{e9}j\u{e0}.dtd\">")]
    fn a_doctype_without_an_internal_subset_is_skipped(#[case] prolog: &str) {
        let src = format!("{prolog}{KEPT_PAGE}");
        kept(&extract(Format::Drawio, &src, 0), &src, prolog);
    }

    #[rstest]
    #[case::a_second_doctype("<!DOCTYPE mxfile><!DOCTYPE mxfile>", "")]
    #[case::a_second_doctype_with_a_subset(
        "<!DOCTYPE mxfile>\n<!DOCTYPE mxfile [<!ENTITY e \"Expanded\">]>",
        ""
    )]
    #[case::a_doctype_after_the_root("", "<!DOCTYPE mxfile>")]
    #[case::a_subset_after_a_quoted_close(
        "<!DOCTYPE mxfile SYSTEM \"]>\" [<!ENTITY e \"x\">]>",
        ""
    )]
    #[case::an_unclosed_literal("<!DOCTYPE mxfile SYSTEM \"m.dtd>", "")]
    #[case::no_space_after_the_keyword("<!DOCTYPEmxfile>", "")]
    #[case::a_keyword_without_a_literal("<!DOCTYPE mxfile SYSTEM>", "")]
    #[case::an_unknown_keyword("<!DOCTYPE mxfile LOCAL \"m.dtd\">", "")]
    #[case::a_name_that_starts_with_a_digit("<!DOCTYPE 1mxfile>", "")]
    #[case::a_name_that_starts_with_a_hyphen("<!DOCTYPE -mxfile SYSTEM \"m.dtd\">", "")]
    #[case::a_name_with_a_character_outside_name_chars("<!DOCTYPE mx%file>", "")]
    #[case::a_bracket_in_a_public_literal("<!DOCTYPE mxfile PUBLIC \"-//X[//EN\" \"m.dtd\">", "")]
    #[case::a_brace_in_a_public_literal("<!DOCTYPE mxfile PUBLIC '-//X{//EN' 'm.dtd'>", "")]
    #[case::a_tab_in_a_public_literal("<!DOCTYPE mxfile PUBLIC \"-//X\t//EN\" \"m.dtd\">", "")]
    #[case::a_non_ascii_public_literal("<!DOCTYPE mxfile PUBLIC \"-//X\u{e9}//EN\" \"m.dtd\">", "")]
    #[case::a_control_character_in_a_system_literal("<!DOCTYPE mxfile SYSTEM \"m\u{1}.dtd\">", "")]
    #[case::a_noncharacter_in_a_system_literal("<!DOCTYPE mxfile SYSTEM \"m\u{fffe}.dtd\">", "")]
    #[case::a_lowercase_doctype_keyword("<!doctype mxfile>", "")]
    #[case::a_mixed_case_public_keyword("<!DOCTYPE mxfile Public \"-//X//EN\" \"m.dtd\">", "")]
    #[case::a_lowercase_system_keyword("<!DOCTYPE mxfile system \"m.dtd\">", "")]
    fn a_doctype_the_prolog_scan_does_not_skip_is_refused(
        #[case] prolog: &str,
        #[case] epilogue: &str,
    ) {
        let src = format!("{prolog}{KEPT_PAGE}{epilogue}");
        refused(&extract(Format::Drawio, &src, 0), &src);
    }
}

#[cfg(test)]
mod limit_tests {
    use std::fmt::Write as _;
    use std::io::Write as _;

    use base64::engine::general_purpose::STANDARD;
    use flate2::Compression;
    use flate2::write::DeflateEncoder;
    use rstest::rstest;

    use super::*;

    thread_local! {
        /// DOM parses started on this thread, so a test can show the pre-scan stopped first.
        pub(super) static DOM_PARSES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    fn dom_parses() -> u32 {
        DOM_PARSES.with(std::cell::Cell::get)
    }

    /// Deflate and base64 `xml` the way draw.io stores a compressed page.
    fn compressed_page(xml: &str) -> String {
        let encoded: String = xml
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() {
                    char::from(b).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect();
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(encoded.as_bytes()).unwrap();
        STANDARD.encode(enc.finish().unwrap())
    }

    fn model(cells: usize) -> String {
        let mut body = String::new();
        for i in 0..cells {
            write!(body, "<mxCell id=\"c{i}\" value=\"L{i}\" vertex=\"1\"/>").unwrap();
        }
        format!("<mxGraphModel><root>{body}</root></mxGraphModel>")
    }

    fn file(pages: &[String]) -> String {
        let mut body = String::new();
        for (i, p) in pages.iter().enumerate() {
            write!(body, "<diagram name=\"P{i}\">{p}</diagram>").unwrap();
        }
        format!("<mxfile>{body}</mxfile>")
    }

    /// A graph model whose one cell, labelled `Wide`, carries `attributes` attributes.
    fn wide_model(attributes: usize) -> String {
        let mut extra = String::new();
        for i in 3..attributes {
            write!(extra, " a{i}=\"\"").unwrap();
        }
        format!(
            "<mxGraphModel><root><mxCell id=\"w\" value=\"Wide\" vertex=\"1\"{extra}/></root></mxGraphModel>"
        )
    }

    fn too_many_attributes() -> ExtractionStatus {
        ExtractionStatus::BudgetExhausted(BudgetHit::new("xml-attributes", 1024))
    }

    /// A DOCTYPE with an internal subset stays invalid XML, whatever follows it.
    #[test]
    fn a_forbidden_doctype_beats_the_attribute_bound() {
        let src = format!(
            "<!DOCTYPE mxfile [<!ENTITY e \"x\">]>{}",
            file(&[wide_model(1025)])
        );
        let ex = extract_xml(&src, 0);
        assert_eq!(ex.status, ExtractionStatus::Malformed("invalid XML"));
        assert_eq!(ex.fragments, []);
    }

    #[rstest]
    #[case::plain(false)]
    #[case::compressed(true)]
    fn an_element_with_more_than_1024_attributes_is_refused(#[case] compressed: bool) {
        let page = |n| {
            let model = wide_model(n);
            file(&[if compressed {
                compressed_page(&model)
            } else {
                model
            }])
        };
        let ex = extract_xml(&page(1025), 0);
        assert_eq!(ex.status, too_many_attributes());
        assert_eq!(ex.fragments, []);
        let ex = extract_xml(&page(1024), 0);
        assert_eq!(ex.status, ExtractionStatus::Ok);
        assert_eq!(ex.fragments.len(), 1);
    }

    #[test]
    fn an_unfinished_start_tag_never_reaches_the_dom_parser() {
        let mut src = String::from("<mxfile");
        for i in 0..1_100 {
            write!(src, " xmlns:n{i}=\"u{i}\"").unwrap();
        }
        let before = dom_parses();
        let ex = extract_xml(&src, 0);
        assert_eq!(ex.status, ExtractionStatus::Malformed("invalid XML"));
        assert_eq!(dom_parses(), before);
    }

    #[test]
    fn nesting_past_the_node_budget_stops_in_the_scan() {
        let src = format!("{}{}", "<a>".repeat(100), "</a>".repeat(100));
        let mut budget = Budget {
            inflated: MAX_INFLATED,
            nodes: 50,
        };
        let before = dom_parses();
        let ex = extract_xml_with(&src, 0, &mut budget);
        assert_eq!(
            ex.status,
            ExtractionStatus::BudgetExhausted(BudgetHit::new("xml-nodes", 1_000_000))
        );
        assert_eq!(dom_parses(), before);
    }

    #[test]
    fn a_malformed_attribute_after_1024_valid_ones_is_malformed() {
        let model = wide_model(1024).replace("/></root>", " bad/></root>");
        let ex = extract_xml(&file(&[model]), 0);
        assert_eq!(ex.status, ExtractionStatus::Malformed("invalid XML"));
    }

    #[rstest]
    #[case::internal_subset("<!DOCTYPE m [<!ENTITY e \"Expanded\">]>")]
    #[case::external_id_and_internal_subset(
        "<!DOCTYPE m SYSTEM \"m.dtd\" [<!ENTITY e \"Expanded\">]>"
    )]
    fn a_compressed_page_with_an_internal_subset_is_refused(#[case] doctype: &str) {
        let page = format!("{doctype}{}", model(1)).replace("L0", "&e;");
        let ex = extract_xml(&file(&[compressed_page(&page)]), 0);
        assert_eq!(ex.status, ExtractionStatus::Malformed("invalid XML"));
        assert_eq!(ex.fragments, []);
    }

    #[test]
    fn a_compressed_page_with_an_external_doctype_is_read() {
        let page = format!("<!DOCTYPE mxGraphModel SYSTEM \"m.dtd\">{}", model(1));
        let ex = extract_xml(&file(&[compressed_page(&page)]), 0);
        assert_eq!(ex.status, ExtractionStatus::Ok);
        let texts: Vec<_> = ex.fragments.iter().map(|f| f.text.as_deref()).collect();
        assert_eq!(texts, [Some("L0")]);
    }

    #[test]
    fn inflation_budget_is_shared_across_pages() {
        let page = compressed_page(&model(50));
        let src = file(&[page.clone(), page]);
        let one_page_inflated = model(50).len() as u64 * 3;
        let mut roomy = Budget {
            inflated: one_page_inflated * 2 + 1024,
            nodes: MAX_NODES,
        };
        assert_eq!(extract_xml_with(&src, 0, &mut roomy).fragments.len(), 100);
        let mut tight = Budget {
            inflated: one_page_inflated + 64,
            nodes: MAX_NODES,
        };
        let ex = extract_xml_with(&src, 0, &mut tight);
        assert_eq!(
            ex.status,
            ExtractionStatus::BudgetExhausted(BudgetHit::new("inflated-bytes", MAX_INFLATED))
        );
        // The first page of 50 cells fits the budget and stays.
        assert_eq!(ex.fragments.len(), 50);
    }

    #[test]
    fn a_page_that_inflates_past_the_budget_is_refused() {
        let blank = " ".repeat(200_000);
        let xml = format!("{}{blank}", model(1));
        let src = file(&[compressed_page(&xml)]);
        let mut budget = Budget {
            inflated: 100_000,
            nodes: MAX_NODES,
        };
        assert_eq!(
            extract_xml_with(&src, 0, &mut budget).status,
            ExtractionStatus::BudgetExhausted(BudgetHit::new("inflated-bytes", MAX_INFLATED))
        );
    }

    #[test]
    fn node_budget_is_shared_across_pages() {
        let page = compressed_page(&model(30));
        let src = file(&[page.clone(), page]);
        let mut roomy = Budget {
            inflated: MAX_INFLATED,
            nodes: 500,
        };
        assert_eq!(extract_xml_with(&src, 0, &mut roomy).fragments.len(), 60);
        let mut tight = Budget {
            inflated: MAX_INFLATED,
            nodes: 50,
        };
        let ex = extract_xml_with(&src, 0, &mut tight);
        assert_eq!(
            ex.status,
            ExtractionStatus::BudgetExhausted(BudgetHit::new("xml-nodes", 1_000_000))
        );
        // The outer file takes 6 nodes and the first page 34, within 50. The second page does not fit.
        assert_eq!(ex.fragments.len(), 30);
    }

    #[test]
    fn a_compressed_page_cannot_nest_another_file() {
        let inner = file(&[compressed_page(&model(1))]);
        let src = file(&[compressed_page(&inner)]);
        assert_eq!(
            extract_xml(&src, 0).status,
            ExtractionStatus::Malformed("page is not a graph model")
        );
    }

    #[test]
    fn stripping_a_tag_inside_a_rejected_br_opener_leaves_no_break() {
        // The inner `<b>` is stripped, which would join `<br ` and `>` into a tag the
        // signal scanner reads as a break, so the raw and converted labels would disagree.
        let text = html_to_text(r#"two<br <b class="x_y">>three"#);
        let breaks: Vec<usize> = text
            .char_indices()
            .filter(|&(at, _)| crate::signals::br_tag_len(&text[at..]).is_some())
            .map(|(at, _)| at)
            .collect();
        assert_eq!(breaks, Vec::<usize>::new(), "converted text: {text:?}");
    }

    #[test]
    fn unmatched_markup_openers_examine_a_linear_number_of_bytes() {
        for unit in ["<1 ", "<a ", "&x", "&amp", "</", "<a>&"] {
            let html = unit.repeat(20_000);
            let mut work = 0;
            let _ = html_to_text_counted(&html, &mut work);
            assert!(
                work <= 16 * html.len(),
                "{unit:?}: examined {work} bytes of {}",
                html.len()
            );
        }
    }

    #[test]
    fn malformed_and_over_limit_br_openers_examine_a_bounded_number_of_bytes() {
        let long = format!("<br title=\"{}\">", "x".repeat(2_000));
        for unit in [
            "<br ",
            "<br <br>",
            "<br/",
            "<br a=\"",
            "<br \"<br \"",
            long.as_str(),
        ] {
            let html = unit.repeat(500);
            let mut work = 0;
            let _ = html_to_text_counted(&html, &mut work);
            // Each opener reads at most MAX_BR_TAG bytes, plus the bytes the text scans cost.
            assert!(
                work <= 1_000 * 1_100 + 16 * html.len(),
                "{:?}: examined {work} bytes of {}",
                &unit[..unit.len().min(12)],
                html.len()
            );
        }
        // Failed probes are charged: one opener that reads to the end costs its bytes.
        let unclosed = format!("<br {}", "x".repeat(500));
        let mut work = 0;
        let _ = html_to_text_counted(&unclosed, &mut work);
        // The initial `<` search and the tail charge sum to the input length; the probe adds
        // exactly the bytes `scan_br` read, so dropping that charge fails here.
        let crate::signals::BrScan::Rejected(read) = crate::signals::scan_br(&unclosed) else {
            panic!("an unclosed `<br` opener is rejected");
        };
        assert_eq!(read, unclosed.len());
        assert_eq!(work, unclosed.len() + read, "failed probe charge");
    }

    #[test]
    fn unmatched_openers_keep_their_text_and_entities_decode() {
        let lt = "<1 ".repeat(1_000);
        assert_eq!(html_to_text(&lt), lt.trim());
        let tags = "<a ".repeat(1_000);
        assert_eq!(html_to_text(&tags), tags.trim());
        let amp = "&x".repeat(1_000);
        assert_eq!(html_to_text(&amp), amp);
        assert_eq!(
            html_to_text("a &amp; b &#65; &bogus; c"),
            "a & b A &bogus; c"
        );
    }
}
