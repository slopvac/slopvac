//! The `OpenDocument` extractor for odt, odp and ods, and their template forms.
//!
//! The package rules follow `OpenDocument` 1.3 Part 2:
//!
//! - The first file of the container, whose local header starts it, is a stored `mimetype`
//!   whose value is the document or template mimetype of the requested format (section
//!   3.3). Its place in the central directory does not count. A deflated, missing or later
//!   one, or one that names another format, is malformed.
//! - `META-INF/manifest.xml` must exist (section 3.2) and is read under the limits. A
//!   `manifest:encryption-data` element on any entry (section 4.4) is `binary-encrypted`,
//!   before any text part is read.
//! - The reader reads `content.xml` and, for odt and ods, the master pages of `styles.xml`.
//!   It follows no link and opens no embedded object. A part that holds an embedded object
//!   inline, or an ods hidden sheet, is one `unsupported` entry. After the read, each other entry
//!   that may hold prose is one `unsupported` entry, with the media type the manifest
//!   gives it. The entries that [`quiet`] names hold none and are never reported.
//!
//! The text model of the paragraphs is in [`text`], the cell model of ods in [`ods`].

mod ods;
mod text;

use std::collections::HashMap;

use slopvac_extract::{BinaryFormat, Failure};

use crate::error::{Check, ReadError};
use crate::extract::Output;
use crate::limits::Limits;
use crate::package::Package;
use crate::part::Part;
use crate::xml::{Document, Element, Node, elements, parse_xml};
use text::Walk;

/// The office namespace.
const OFFICE: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
/// The style namespace.
const STYLE: &str = "urn:oasis:names:tc:opendocument:xmlns:style:1.0";
/// The text namespace.
const TEXT: &str = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";
/// The table namespace.
const TABLE: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
/// The drawing namespace.
const DRAW: &str = "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0";
/// The presentation namespace.
const PRESENTATION: &str = "urn:oasis:names:tc:opendocument:xmlns:presentation:1.0";
/// The manifest namespace (Part 2, section 4).
const MANIFEST: &str = "urn:oasis:names:tc:opendocument:xmlns:manifest:1.0";

/// The marker entry, which names the format (Part 2, section 3.3).
const MIMETYPE: &str = "mimetype";
/// The manifest (Part 2, section 3.2).
const MANIFEST_PART: &str = "META-INF/manifest.xml";
/// The document content: the body and its automatic styles (Part 3, section 3.1.3.2).
pub(crate) const CONTENT: &str = "content.xml";
/// The styles and master pages (Part 3, section 3.1.3.3).
const STYLES: &str = "styles.xml";

/// A refusal for a package that breaks a packaging rule.
fn broken() -> Failure {
    ReadError::malformed(Check::Package).into()
}

/// Read an `OpenDocument` package of `format` into `out`.
pub(crate) fn read(
    format: BinaryFormat,
    bytes: &[u8],
    limits: &Limits,
    out: &mut Output,
) -> Result<(), Failure> {
    let mut package = Package::open(bytes, limits)?;
    let mimetype_at = check_mimetype(&mut package, format)?;
    let manifest_at = find(&package, MANIFEST_PART).ok_or_else(broken)?;
    let manifest_bytes = package.read_at(manifest_at)?;
    let manifest = parse_xml(&manifest_bytes, limits)?;
    let media_types = media_types(&manifest)?;
    let mut read = vec![false; package.len()];
    for at in [mimetype_at, manifest_at] {
        mark(&mut read, at);
    }

    let content_at = find(&package, CONTENT).ok_or_else(broken)?;
    let content = Part::read(&mut package, content_at)?;
    mark(&mut read, content_at);
    let doc = parse_xml(&content.bytes, limits)?;
    let body = body(&doc, format)?;
    let mut walk = Walk::new(&content, &doc, out)?;
    match format {
        BinaryFormat::Ods => ods::read(&mut walk, &doc, body)?,
        _ => walk.block(body, "body")?,
    }
    walk.finish()?;

    // The master pages of odp, which hold slide layouts, are left for a later reader:
    // styles.xml stays unread, so it is reported.
    if format != BinaryFormat::Odp
        && let Some(styles_at) = find(&package, STYLES)
    {
        let styles = Part::read(&mut package, styles_at)?;
        mark(&mut read, styles_at);
        let doc = parse_xml(&styles.bytes, limits)?;
        let root = doc.root();
        if !root.has_name(Some(OFFICE), "document-styles") {
            return Err(broken());
        }
        let mut walk = Walk::new(&styles, &doc, out)?;
        for master in elements(root).filter(|e| e.has_name(Some(OFFICE), "master-styles")) {
            master_pages(&mut walk, master)?;
        }
        walk.finish()?;
    }
    unread(&package, &read, &media_types, out)
}

/// Record that the entry at `at` was read.
fn mark(read: &mut [bool], at: usize) {
    if let Some(flag) = read.get_mut(at) {
        *flag = true;
    }
}

/// The index of the entry named exactly `name`. `OpenDocument` part names are
/// case-sensitive, and the package refuses two names that differ only in ASCII case.
fn find(package: &Package<'_>, name: &str) -> Option<usize> {
    package.names().position(|raw| raw == name.as_bytes())
}

/// Check that the first file of the container is a stored `mimetype` that names `format`
/// (Part 2, section 3.3), and return its index. The first file is the one whose local
/// header is at offset 0, whatever the order of the central directory. The comparison is
/// exact: the value is a fixed ASCII string.
fn check_mimetype(package: &mut Package<'_>, format: BinaryFormat) -> Result<usize, Failure> {
    let at = find(package, MIMETYPE).ok_or_else(broken)?;
    if package.local_offset(at) != Some(0) {
        return Err(broken());
    }
    let (_, stored) = package.data_span(at).ok_or_else(broken)?;
    if !stored {
        return Err(broken());
    }
    let value = package.read_at(at)?;
    let named = std::str::from_utf8(&value)
        .ok()
        .and_then(BinaryFormat::from_odf_mimetype);
    if named != Some(format) {
        return Err(broken());
    }
    Ok(at)
}

/// The media type of each entry that the manifest lists, by full path. An encrypted entry
/// (`manifest:encryption-data`, Part 2 section 4.4) anywhere in the manifest fails the
/// read as encrypted. The root must be `manifest:manifest` (section 4.2).
fn media_types<'d>(manifest: &'d Document<'_>) -> Result<HashMap<&'d str, &'d str>, Failure> {
    let root = manifest.root();
    if !root.has_name(Some(MANIFEST), "manifest") {
        return Err(broken());
    }
    let encrypted = manifest.nodes().any(
        |node| matches!(node, Node::Element(e) if e.has_name(Some(MANIFEST), "encryption-data")),
    );
    if encrypted {
        return Err(Failure::Encrypted);
    }
    let mut types = HashMap::new();
    for entry in elements(root).filter(|e| e.has_name(Some(MANIFEST), "file-entry")) {
        if let (Some(path), Some(media_type)) = (
            entry.attribute(Some(MANIFEST), "full-path"),
            entry.attribute(Some(MANIFEST), "media-type"),
        ) {
            types.entry(path).or_insert(media_type);
        }
    }
    Ok(types)
}

/// The body of `format` in the content document `doc`: the one `office:text`,
/// `office:presentation` or `office:spreadsheet` inside the one `office:body` of
/// `office:document-content` (Part 3, section 3.3). A body of another kind is malformed.
fn body<'d>(doc: &'d Document<'_>, format: BinaryFormat) -> Result<Element<'d>, Failure> {
    let root = doc.root();
    if !root.has_name(Some(OFFICE), "document-content") {
        return Err(broken());
    }
    let kind = match format {
        BinaryFormat::Odt => "text",
        BinaryFormat::Odp => "presentation",
        _ => "spreadsheet",
    };
    let mut bodies = elements(root).filter(|e| e.has_name(Some(OFFICE), "body"));
    let (Some(office_body), None) = (bodies.next(), bodies.next()) else {
        return Err(broken());
    };
    let mut kinds = elements(office_body).filter(|e| e.namespace() == Some(OFFICE));
    match (kinds.next(), kinds.next()) {
        (Some(e), None) if e.local_name() == kind => Ok(e),
        _ => Err(broken()),
    }
}

/// Read the headers and footers of each `style:master-page` (Part 3, section 16.9) in
/// `master_styles`: `style:header`, `style:footer` and their `-left` and `-first` forms
/// (sections 16.10 to 16.15). Other master page content is not read.
fn master_pages(walk: &mut Walk<'_, '_>, master_styles: Element<'_>) -> Result<(), Failure> {
    for page in elements(master_styles).filter(|e| e.has_name(Some(STYLE), "master-page")) {
        for region in elements(page).filter(|e| e.namespace() == Some(STYLE)) {
            let role = match region.local_name() {
                "header" | "header-left" | "header-first" => "header",
                "footer" | "footer-left" | "footer-first" => "footer",
                _ => continue,
            };
            walk.block(region, role)?;
        }
    }
    Ok(())
}

/// Whether the entry `name` holds no prose, so it is never reported.
fn quiet(name: &str) -> bool {
    match name {
        // The marker that names the format (Part 2, section 3.3), checked on open.
        "mimetype"
        // The manifest (Part 2, section 3.2), read for its encryption data.
        | "META-INF/manifest.xml"
        // Document metadata: title, author and statistics. Like the OOXML core
        // properties, it describes the document and is not its prose.
        | "meta.xml"
        // Application settings: view and print options.
        | "settings.xml"
        // The RDF metadata manifest (Part 2, section 6), which lists metadata files.
        | "manifest.rdf" => true,
        _ => {
            // The preview image, the pictures, and the application's toolbar and menu
            // configuration.
            ["Thumbnails/", "Pictures/", "Configurations2/"]
                .iter()
                .any(|dir| name.starts_with(dir))
                // A digital signatures file: a path under META-INF whose name contains
                // "signatures" (Part 2, section 3.5). It holds signatures, as in OOXML.
                || name.strip_prefix("META-INF/").is_some_and(|rest| {
                    rest.rsplit('/').next().is_some_and(|file| file.contains("signatures"))
                })
        }
    }
}

/// Report every entry not read that may hold prose to `out`, in container order: each
/// entry that is not a directory and that [`quiet`] does not name, with the media type
/// the manifest gives it.
fn unread(
    package: &Package<'_>,
    read: &[bool],
    media_types: &HashMap<&str, &str>,
    out: &mut Output,
) -> Result<(), Failure> {
    for (raw, done) in package.names().zip(read) {
        if *done || raw.ends_with(b"/") {
            continue;
        }
        let name = String::from_utf8_lossy(raw);
        if quiet(&name) {
            continue;
        }
        out.skip(&name, media_types.get(name.as_ref()).copied())?;
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod testkit {
    //! Packages and checked reads for the unit tests that count the reader's work.
    #![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

    use std::io::{Cursor, Write as _};

    use slopvac_extract::{BinaryFormat, Extraction, Extractor, Failure, Outcome, Reply, validate};
    use zip::CompressionMethod;
    use zip::write::{SimpleFileOptions, ZipWriter};

    use crate::extract::{OutputLimits, run};
    use crate::limits::Limits;

    /// A stored package of `format` whose body element holds `body`.
    pub(crate) fn package(format: BinaryFormat, body: &str) -> Vec<u8> {
        let (mimetype, kind) = match format {
            BinaryFormat::Odt => ("application/vnd.oasis.opendocument.text", "text"),
            BinaryFormat::Odp => (
                "application/vnd.oasis.opendocument.presentation",
                "presentation",
            ),
            _ => (
                "application/vnd.oasis.opendocument.spreadsheet",
                "spreadsheet",
            ),
        };
        let content = format!(
            r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:{kind}>{body}</office:{kind}></office:body></office:document-content>"#
        );
        let manifest = format!(
            r#"<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0"><manifest:file-entry manifest:full-path="/" manifest:media-type="{mimetype}"/></manifest:manifest>"#
        );
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in [
            ("mimetype", mimetype),
            ("META-INF/manifest.xml", manifest.as_str()),
            ("content.xml", content.as_str()),
        ] {
            writer.start_file(name, stored).expect("start entry");
            writer.write_all(data.as_bytes()).expect("write entry");
        }
        writer.finish().expect("finish").into_inner()
    }

    /// Read `bytes` as `format` under the contract budgets, and require the contract
    /// validator to accept the reply.
    pub(crate) fn checked(format: BinaryFormat, bytes: &[u8]) -> Result<Extraction, Failure> {
        let result = run(format, bytes, &Limits::default(), OutputLimits::CONTRACT);
        let reply = match result.clone() {
            Ok(extraction) => Reply::Read(extraction),
            Err(failure) => Reply::Failed(failure),
        };
        let outcome = validate(
            u64::try_from(bytes.len()).expect("small package"),
            reply,
            Extractor::BuiltIn,
        )
        .expect("valid reply");
        assert_eq!(
            matches!(outcome, Outcome::Read(_)),
            result.is_ok(),
            "{outcome:?}"
        );
        result
    }
}
