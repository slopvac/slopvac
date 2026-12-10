//! A builder for docx packages: a body, the parts the document relates, and raw entries.
#![allow(
    dead_code,
    unreachable_pub,
    reason = "test-support module shared by several test binaries; each uses a subset"
)]

use std::fmt::Write as _;

use zip::CompressionMethod;

use super::written;

/// The main part content type of a docx document.
pub const DOCX_MAIN: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
/// The prefix of every transitional relationship type.
pub const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
/// The namespace declarations every part of the builder carries.
pub const NS: &str = concat!(
    r#" xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#,
    r#" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml""#,
    r#" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006""#,
    r#" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape""#,
    r#" xmlns:v="urn:schemas-microsoft-com:vml""#,
    r#" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#,
);

/// The content type of a `WordprocessingML` part such as `header` or `comments`.
pub fn part_type(kind: &str) -> String {
    format!("application/vnd.openxmlformats-officedocument.wordprocessingml.{kind}+xml")
}

/// One paragraph with one run of `text`.
pub fn p(text: &str) -> String {
    format!(r#"<w:p><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#)
}

/// A docx package under construction.
pub struct Docx {
    main_type: String,
    main: String,
    office_document: String,
    document: String,
    entries: Vec<(String, Option<String>, Vec<u8>)>,
    rels: String,
    types: String,
    method: CompressionMethod,
}

impl Docx {
    /// A package whose body holds `body`, the XML inside `w:body`.
    pub fn new(body: &str) -> Self {
        Self {
            main_type: DOCX_MAIN.to_owned(),
            main: "word/document.xml".to_owned(),
            office_document: format!("{REL}officeDocument"),
            document: format!("<w:document{NS}><w:body>{body}</w:body></w:document>"),
            entries: Vec::new(),
            rels: String::new(),
            types: String::new(),
            method: CompressionMethod::Deflated,
        }
    }

    /// Declare `main_type` as the content type of the main part.
    pub fn main_type(mut self, main_type: &str) -> Self {
        main_type.clone_into(&mut self.main_type);
        self
    }

    /// Store the main part at `name` instead of `word/document.xml`.
    pub fn main_part(mut self, name: &str) -> Self {
        name.clone_into(&mut self.main);
        self
    }

    /// Relate the main part from the package with `kind` instead of `officeDocument`.
    pub fn office_document(mut self, kind: &str) -> Self {
        kind.clone_into(&mut self.office_document);
        self
    }

    /// Replace the whole main part.
    pub fn document(mut self, xml: &str) -> Self {
        xml.clone_into(&mut self.document);
        self
    }

    /// A `WordprocessingML` part of `kind` at `word/<target>`, with the root element `root`
    /// around `inner`, related from the main part.
    pub fn part(self, kind: &str, target: &str, root: &str, inner: &str) -> Self {
        let xml = format!("<w:{root}{NS}>{inner}</w:{root}>");
        self.related(kind, target, Some(&part_type(kind)), xml.as_bytes())
    }

    /// An entry at `word/<target>` with the content type `content_type`, related from the
    /// main part with the relationship type `REL` + `kind`.
    pub fn related(
        self,
        kind: &str,
        target: &str,
        content_type: Option<&str>,
        bytes: &[u8],
    ) -> Self {
        self.rel(&format!("{REL}{kind}"), target, false).entry(
            &format!("word/{target}"),
            content_type,
            bytes,
        )
    }

    /// A relationship of the main part, with no entry behind it.
    pub fn rel(mut self, kind: &str, target: &str, external: bool) -> Self {
        let n = self.rels.matches("<Relationship ").count() + 1;
        let mode = if external {
            r#" TargetMode="External""#
        } else {
            ""
        };
        write!(
            self.rels,
            r#"<Relationship Id="rId{n}" Type="{kind}" Target="{target}"{mode}/>"#
        )
        .expect("write to a String");
        self
    }

    /// Raw XML appended to the relationships of the main part.
    pub fn raw_rel(mut self, xml: &str) -> Self {
        self.rels.push_str(xml);
        self
    }

    /// Raw XML appended to the declarations of `[Content_Types].xml`.
    pub fn raw_type(mut self, xml: &str) -> Self {
        self.types.push_str(xml);
        self
    }

    /// An entry, with an `Override` for `content_type` when it is given.
    pub fn entry(mut self, name: &str, content_type: Option<&str>, bytes: &[u8]) -> Self {
        self.entries.push((
            name.to_owned(),
            content_type.map(str::to_owned),
            bytes.to_vec(),
        ));
        self
    }

    /// Store every entry uncompressed.
    pub const fn stored(mut self) -> Self {
        self.method = CompressionMethod::Stored;
        self
    }

    /// The package bytes.
    pub fn build(&self) -> Vec<u8> {
        let mut types = String::from(concat!(
            r#"<?xml version="1.0" encoding="UTF-8"?>"#,
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#,
            r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
            r#"<Default Extension="xml" ContentType="application/xml"/>"#,
        ));
        write!(
            types,
            r#"<Override PartName="/{}" ContentType="{}"/>"#,
            self.main, self.main_type
        )
        .expect("write to a String");
        for (name, content_type, _) in &self.entries {
            if let Some(content_type) = content_type {
                write!(
                    types,
                    r#"<Override PartName="/{name}" ContentType="{content_type}"/>"#
                )
                .expect("write to a String");
            }
        }
        types.push_str(&self.types);
        types.push_str("</Types>");
        let rels_open = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#;
        let root = format!(
            r#"{rels_open}<Relationship Id="rId1" Type="{}" Target="{}"/></Relationships>"#,
            self.office_document, self.main
        );
        let (dir, file) = self.main.rsplit_once('/').unwrap_or(("", &self.main));
        let rels_name = format!("{dir}/_rels/{file}.rels");
        let document_rels = format!("{rels_open}{}</Relationships>", self.rels);
        let mut all: Vec<(&str, &[u8], CompressionMethod)> = vec![
            ("[Content_Types].xml", types.as_bytes(), self.method),
            ("_rels/.rels", root.as_bytes(), self.method),
            (&self.main, self.document.as_bytes(), self.method),
            (&rels_name, document_rels.as_bytes(), self.method),
        ];
        for (name, _, bytes) in &self.entries {
            all.push((name, bytes, self.method));
        }
        written(&all)
    }
}
