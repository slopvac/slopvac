//! A builder for `OpenDocument` packages: the mimetype, the manifest, `content.xml`,
//! `styles.xml` and raw entries.
#![allow(
    dead_code,
    unreachable_pub,
    reason = "test-support module shared by several test binaries; each uses a subset"
)]

use zip::CompressionMethod;

use super::written;

/// The mimetype of a text document.
pub const ODT: &str = "application/vnd.oasis.opendocument.text";
/// The mimetype of a text document template.
pub const OTT: &str = "application/vnd.oasis.opendocument.text-template";
/// The mimetype of a presentation.
pub const ODP: &str = "application/vnd.oasis.opendocument.presentation";
/// The mimetype of a presentation template.
pub const OTP: &str = "application/vnd.oasis.opendocument.presentation-template";
/// The mimetype of a spreadsheet.
pub const ODS: &str = "application/vnd.oasis.opendocument.spreadsheet";
/// The mimetype of a spreadsheet template.
pub const OTS: &str = "application/vnd.oasis.opendocument.spreadsheet-template";
/// The manifest namespace.
pub const MANIFEST: &str = "urn:oasis:names:tc:opendocument:xmlns:manifest:1.0";

/// The namespace declarations every document part of the builder carries.
pub const NS: &str = concat!(
    r#" xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0""#,
    r#" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0""#,
    r#" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0""#,
    r#" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0""#,
    r#" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0""#,
    r#" xmlns:presentation="urn:oasis:names:tc:opendocument:xmlns:presentation:1.0""#,
    r#" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0""#,
    r#" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0""#,
    r#" xmlns:xlink="http://www.w3.org/1999/xlink""#,
    r#" xmlns:dc="http://purl.org/dc/elements/1.1/""#,
    r#" xmlns:meta="urn:oasis:names:tc:opendocument:xmlns:meta:1.0""#,
);

/// One paragraph holding `text`.
pub fn p(text: &str) -> String {
    format!("<text:p>{text}</text:p>")
}

/// A spreadsheet row of `cells`.
pub fn row(cells: &str) -> String {
    format!("<table:table-row>{cells}</table:table-row>")
}

/// A string cell holding one paragraph of `text`.
pub fn cell(text: &str) -> String {
    format!(
        r#"<table:table-cell office:value-type="string">{}</table:table-cell>"#,
        p(text)
    )
}

/// A sheet of `rows`.
pub fn sheet(rows: &str) -> String {
    format!(r#"<table:table table:name="Sheet">{rows}</table:table>"#)
}

/// Where the builder puts the `mimetype` entry.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Marker {
    First,
    Last,
    Missing,
}

/// An `OpenDocument` package under construction.
pub struct Odf {
    mimetype: String,
    marker: Marker,
    marker_method: CompressionMethod,
    kind: &'static str,
    automatic: String,
    body: String,
    content: Option<String>,
    styles: Option<String>,
    manifest: Option<String>,
    manifest_entries: String,
    entries: Vec<(String, Vec<u8>)>,
    method: CompressionMethod,
}

impl Odf {
    fn new(mimetype: &str, kind: &'static str, body: &str) -> Self {
        Self {
            mimetype: mimetype.to_owned(),
            marker: Marker::First,
            marker_method: CompressionMethod::Stored,
            kind,
            automatic: String::new(),
            body: body.to_owned(),
            content: None,
            styles: None,
            manifest: None,
            manifest_entries: String::new(),
            entries: Vec::new(),
            method: CompressionMethod::Deflated,
        }
    }

    /// A text document whose `office:text` holds `body`.
    pub fn text(body: &str) -> Self {
        Self::new(ODT, "text", body)
    }

    /// A presentation whose `office:presentation` holds `body`.
    pub fn presentation(body: &str) -> Self {
        Self::new(ODP, "presentation", body)
    }

    /// A spreadsheet whose `office:spreadsheet` holds `body`.
    pub fn spreadsheet(body: &str) -> Self {
        Self::new(ODS, "spreadsheet", body)
    }

    /// Store `value` in the `mimetype` entry.
    pub fn mimetype(mut self, value: &str) -> Self {
        value.clone_into(&mut self.mimetype);
        self
    }

    /// Deflate the `mimetype` entry.
    pub const fn deflated_mimetype(mut self) -> Self {
        self.marker_method = CompressionMethod::Deflated;
        self
    }

    /// Write the `mimetype` entry last.
    pub const fn mimetype_last(mut self) -> Self {
        self.marker = Marker::Last;
        self
    }

    /// Leave the `mimetype` entry out.
    pub const fn no_mimetype(mut self) -> Self {
        self.marker = Marker::Missing;
        self
    }

    /// Put `xml` in the `office:automatic-styles` of `content.xml`.
    pub fn automatic_styles(mut self, xml: &str) -> Self {
        xml.clone_into(&mut self.automatic);
        self
    }

    /// Replace the whole `content.xml`.
    pub fn content(mut self, xml: &str) -> Self {
        self.content = Some(xml.to_owned());
        self
    }

    /// A `styles.xml` whose `office:master-styles` holds `inner`.
    pub fn master_styles(self, inner: &str) -> Self {
        self.styles(&format!(
            "<office:document-styles{NS}><office:styles/><office:master-styles>{inner}</office:master-styles></office:document-styles>"
        ))
    }

    /// A `styles.xml` of `xml`.
    pub fn styles(mut self, xml: &str) -> Self {
        self.styles = Some(xml.to_owned());
        self
    }

    /// Add `xml` to the file entries of the manifest.
    pub fn manifest_entry(mut self, xml: &str) -> Self {
        self.manifest_entries.push_str(xml);
        self
    }

    /// Replace the whole manifest; `None` leaves it out.
    pub fn manifest(mut self, xml: Option<&str>) -> Self {
        self.manifest = Some(xml.unwrap_or_default().to_owned());
        self
    }

    /// An entry `name` holding `bytes`.
    pub fn entry(mut self, name: &str, bytes: &[u8]) -> Self {
        self.entries.push((name.to_owned(), bytes.to_vec()));
        self
    }

    /// Store `content.xml`, `styles.xml` and the other entries uncompressed.
    pub const fn stored(mut self) -> Self {
        self.method = CompressionMethod::Stored;
        self
    }

    /// The `content.xml` of the package.
    fn content_xml(&self) -> String {
        self.content.clone().unwrap_or_else(|| {
            format!(
                "<office:document-content{NS} office:version=\"1.3\"><office:automatic-styles>{}</office:automatic-styles><office:body><office:{kind}>{}</office:{kind}></office:body></office:document-content>",
                self.automatic,
                self.body,
                kind = self.kind,
            )
        })
    }

    /// The manifest of the package, or `None` when it is left out.
    fn manifest_xml(&self) -> Option<String> {
        if let Some(xml) = &self.manifest {
            return (!xml.is_empty()).then(|| xml.clone());
        }
        let styles = if self.styles.is_some() {
            r#"<manifest:file-entry manifest:full-path="styles.xml" manifest:media-type="text/xml"/>"#
        } else {
            ""
        };
        Some(format!(
            r#"<manifest:manifest xmlns:manifest="{MANIFEST}" manifest:version="1.3"><manifest:file-entry manifest:full-path="/" manifest:media-type="{}"/><manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>{styles}{}</manifest:manifest>"#,
            self.mimetype, self.manifest_entries,
        ))
    }

    /// The container bytes.
    pub fn build(&self) -> Vec<u8> {
        let content = self.content_xml();
        let manifest = self.manifest_xml();
        let marker = ("mimetype", self.mimetype.as_bytes(), self.marker_method);
        let mut all: Vec<(&str, &[u8], CompressionMethod)> = Vec::new();
        if self.marker == Marker::First {
            all.push(marker);
        }
        if let Some(manifest) = &manifest {
            all.push(("META-INF/manifest.xml", manifest.as_bytes(), self.method));
        }
        all.push(("content.xml", content.as_bytes(), self.method));
        if let Some(styles) = &self.styles {
            all.push(("styles.xml", styles.as_bytes(), self.method));
        }
        for (name, bytes) in &self.entries {
            all.push((name, bytes, self.method));
        }
        if self.marker == Marker::Last {
            all.push(marker);
        }
        written(&all)
    }
}
