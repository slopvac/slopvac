//! Validation plugin `rs-binary-extractor`: the binary-extractor sentinel on the Rust SDK.
//!
//! The hook `probe` declares `docx` and reads the text runs of a `.docx` file whose entries
//! are stored, as the SDK's `binary_extractor` example does. Each run becomes a segment with
//! the plugin-only locator `VP-part-<n>`, which no built-in extractor writes, so a finding
//! with that locator can only come from this plugin. A deflated entry goes in `unsupported`,
//! and a deflated main part declines the document as a variant it does not handle.
//!
//! With one argument, the plugin appends a line to the file it names when it starts. The
//! untrusted case lists that file to show the plugin never started.

use std::io::Write;

use slopvac_plugin::{
    BinaryDocument, BinaryError, BinaryOutcome, BinarySegment, BinaryUnsupported, Context, Plugin,
    SetupError, Span,
};

const CFB: &[u8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";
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

fn probe(doc: &BinaryDocument, _ctx: &Context) -> Result<BinaryOutcome, BinaryError> {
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
        let locator = format!("VP-part-{}", segments.len() + 1);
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

fn main() -> Result<(), SetupError> {
    if let Some(log) = std::env::args_os().nth(1) {
        let opened = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log);
        if let Ok(mut file) = opened {
            let _ = writeln!(file, "started");
        }
    }
    Plugin::new("rs-binary-extractor", "1.0.0")?
        .binary_extractor("probe", &["docx"], probe)?
        .run()
}
