//! A binary extractor plugin with two hooks: `office` reads the text runs of a `.docx` file
//! whose entries are stored, and `drawio` reads the labels of a draw.io diagram embedded in a
//! PNG `tEXt` chunk.
//!
//! It is small on purpose and reads no compressed entry: a deflated entry goes in the result's
//! `unsupported` list, and a deflated main part declines the document as a variant this
//! extractor does not handle. A real extractor uses a hardened ZIP and XML reader.
//!
//! Build with `cargo build -p slopvac-plugin --example binary_extractor`. The manifest entries
//! are `{ kind = "binary-extractor", id = "office", formats = ["docx"] }` and
//! `{ kind = "binary-extractor", id = "drawio", formats = ["drawio-png"] }`.

use slopvac_plugin::{
    BinaryDocument, BinaryError, BinaryOutcome, BinarySegment, BinaryUnsupported, Context, Plugin,
    SetupError, Span,
};

const CFB: &[u8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
const LOCAL: &[u8] = b"PK\x03\x04";
const CENTRAL: &[u8] = b"PK\x01\x02";
const END: &[u8] = b"PK\x05\x06";
const MAIN: &str = "word/document.xml";

/// One ZIP entry: its name, compression method and data range in the file.
struct Entry<'a> {
    name: &'a str,
    method: u16,
    data: std::ops::Range<usize>,
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<usize> {
    usize::try_from(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?)).ok()
}

/// Walk the local file headers up to the central directory.
fn entries(b: &[u8]) -> Result<Vec<Entry<'_>>, BinaryError> {
    if !b.windows(END.len()).any(|w| w == END) {
        return Err(BinaryError::Malformed);
    }
    let mut out = Vec::new();
    let mut at = 0;
    while b.get(at..at + 4) == Some(LOCAL) {
        let method = u16_at(b, at + 8).ok_or(BinaryError::Malformed)?;
        let size = u32_at(b, at + 18).ok_or(BinaryError::Malformed)?;
        let name_len = usize::from(u16_at(b, at + 26).ok_or(BinaryError::Malformed)?);
        let extra_len = usize::from(u16_at(b, at + 28).ok_or(BinaryError::Malformed)?);
        let name_at = at + 30;
        let data_at = name_at + name_len + extra_len;
        let name = b
            .get(name_at..name_at + name_len)
            .ok_or(BinaryError::Malformed)?;
        let name = std::str::from_utf8(name).map_err(|_| BinaryError::Malformed)?;
        let end = data_at
            .checked_add(size)
            .filter(|&e| e <= b.len())
            .ok_or(BinaryError::Malformed)?;
        out.push(Entry {
            name,
            method,
            data: data_at..end,
        });
        at = end;
    }
    if b.get(at..at + 4) != Some(CENTRAL) {
        return Err(BinaryError::Malformed);
    }
    Ok(out)
}

/// Replace the five predefined XML entities.
fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn office(doc: &BinaryDocument, _ctx: &Context) -> Result<BinaryOutcome, BinaryError> {
    let b = &doc.bytes;
    if b.starts_with(CFB) {
        return Err(BinaryError::Encrypted);
    }
    if !b.starts_with(LOCAL) {
        return Err(BinaryError::Malformed);
    }
    let entries = entries(b)?;
    let rels = entries.iter().find(|e| e.name == "_rels/.rels");
    // A Strict Open XML document names its parts in the purl.oclc.org namespaces.
    if rels.is_some_and(|e| {
        b[e.data.clone()]
            .windows(15)
            .any(|w| w == b"purl.oclc.org/o")
    }) {
        return Err(BinaryError::VariantUnsupported);
    }
    let mut unsupported = Vec::new();
    for e in &entries {
        let embedded = e.name.starts_with("word/embeddings/") || e.name.starts_with("word/media/");
        if embedded || (e.method != 0 && e.name != MAIN) {
            unsupported.push(BinaryUnsupported::new(e.name));
        }
    }
    let main = entries
        .iter()
        .find(|e| e.name == MAIN)
        .ok_or(BinaryError::Malformed)?;
    if main.method != 0 {
        return Err(BinaryError::VariantUnsupported);
    }
    let xml = std::str::from_utf8(&b[main.data.clone()]).map_err(|_| BinaryError::Malformed)?;
    let mut segments = Vec::new();
    let mut rest = 0;
    while let Some(open) = xml[rest..].find("<w:t").map(|i| i + rest) {
        let after = xml[open + 4..].chars().next();
        let Some(gt) = xml[open..].find('>').map(|i| i + open + 1) else {
            return Err(BinaryError::Malformed);
        };
        rest = gt;
        if !matches!(after, Some('>' | ' ')) {
            continue; // another element, such as <w:tbl>
        }
        let close = xml[gt..]
            .find("</w:t>")
            .map(|i| i + gt)
            .ok_or(BinaryError::Malformed)?;
        rest = close;
        let text = unescape(&xml[gt..close]);
        if text.is_empty() {
            continue;
        }
        let start = (main.data.start + gt) as u64;
        let end = (main.data.start + close) as u64;
        let locator = format!("{MAIN}#w:t[{}]", segments.len() + 1);
        segments.push(BinarySegment::new(
            MAIN,
            locator,
            Span::new(start, end),
            text,
            "prose",
            "body",
        ));
    }
    Ok(if segments.is_empty() {
        BinaryOutcome::Empty { unsupported }
    } else {
        BinaryOutcome::Extracted {
            segments,
            unsupported,
        }
    })
}

fn drawio(doc: &BinaryDocument, _ctx: &Context) -> Result<BinaryOutcome, BinaryError> {
    let b = &doc.bytes;
    if !b.starts_with(PNG) {
        return Err(BinaryError::Malformed);
    }
    let mut at = PNG.len();
    while at < b.len() {
        let len = u32::from_be_bytes(
            b.get(at..at + 4)
                .ok_or(BinaryError::Malformed)?
                .try_into()
                .map_err(|_| BinaryError::Malformed)?,
        );
        let len = usize::try_from(len).map_err(|_| BinaryError::Malformed)?;
        let kind = b.get(at + 4..at + 8).ok_or(BinaryError::Malformed)?;
        let data_at = at + 8;
        let data = b
            .get(data_at..data_at + len)
            .ok_or(BinaryError::Malformed)?;
        if kind == b"tEXt" && data.starts_with(b"mxfile\0") {
            return labels(data_at + 7, &data[7..]);
        }
        if kind == b"IEND" {
            break;
        }
        at = data_at + len + 4;
    }
    Ok(BinaryOutcome::NoSource)
}

/// The `value="..."` labels of the diagram XML that starts at byte `base` of the file.
fn labels(base: usize, xml: &[u8]) -> Result<BinaryOutcome, BinaryError> {
    let xml = std::str::from_utf8(xml).map_err(|_| BinaryError::Malformed)?;
    let mut segments = Vec::new();
    let mut rest = 0;
    while let Some(at) = xml[rest..].find(" value=\"").map(|i| i + rest + 8) {
        let end = xml[at..]
            .find('"')
            .map(|i| i + at)
            .ok_or(BinaryError::Malformed)?;
        rest = end;
        let text = unescape(&xml[at..end]);
        if text.is_empty() {
            continue;
        }
        let span = Span::new((base + at) as u64, (base + end) as u64);
        let locator = format!("drawio/label[{}]", segments.len() + 1);
        segments.push(BinarySegment::new(
            "tEXt:mxfile",
            locator,
            span,
            text,
            "prose",
            "label",
        ));
    }
    Ok(if segments.is_empty() {
        BinaryOutcome::Empty {
            unsupported: Vec::new(),
        }
    } else {
        BinaryOutcome::Extracted {
            segments,
            unsupported: Vec::new(),
        }
    })
}

fn main() -> Result<(), SetupError> {
    Plugin::new("example-binary-extractor", "1.0.0")?
        .binary_extractor("office", &["docx"], office)?
        .binary_extractor("drawio", &["drawio-png"], drawio)?
        .run()
}
