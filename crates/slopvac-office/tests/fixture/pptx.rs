//! A builder for pptx packages: slides, the parts each slide relates, and raw entries.
#![allow(
    dead_code,
    unreachable_pub,
    reason = "test-support module shared by several test binaries; each uses a subset"
)]

use std::collections::BTreeMap;
use std::fmt::Write as _;

use zip::CompressionMethod;

use super::written;

/// The main part content type of a pptx presentation.
pub const PPTX_MAIN: &str =
    "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml";
/// The prefix of every transitional relationship type.
pub const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
/// The relationship type of a modern comments part.
pub const MODERN_COMMENTS_REL: &str =
    "http://schemas.microsoft.com/office/2018/10/relationships/comments";
/// The content type of a legacy comments part.
pub const COMMENTS_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.presentationml.comments+xml";
/// The content type of a modern comments part.
pub const MODERN_COMMENTS_TYPE: &str = "application/vnd.ms-powerpoint.comments+xml";
/// The namespace declarations every part of the builder carries.
pub const NS: &str = concat!(
    r#" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main""#,
    r#" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main""#,
    r#" xmlns:p188="http://schemas.microsoft.com/office/powerpoint/2018/8/main""#,
    r#" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006""#,
    r#" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#,
);

/// The content type of a `PresentationML` part such as `slide` or `notesSlide`.
pub fn part_type(kind: &str) -> String {
    format!("application/vnd.openxmlformats-officedocument.presentationml.{kind}+xml")
}

/// The paragraphs of a text body, one run each.
pub fn paras(texts: &[&str]) -> String {
    let mut out = String::new();
    for t in texts {
        write!(out, "<a:p><a:r><a:t>{t}</a:t></a:r></a:p>").expect("write to a String");
    }
    out
}

/// A shape with id `id` (none when empty), the placeholder type `ph` (none when empty) and
/// the paragraphs `texts`.
pub fn sp(id: &str, ph: &str, texts: &[&str]) -> String {
    let id = if id.is_empty() {
        String::new()
    } else {
        format!(r#" id="{id}""#)
    };
    let ph = if ph.is_empty() {
        String::new()
    } else {
        format!(r#"<p:ph type="{ph}"/>"#)
    };
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr{id} name="S"/><p:cNvSpPr/><p:nvPr>{ph}</p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/>{}</p:txBody></p:sp>"#,
        paras(texts)
    )
}

/// A slide part with the shape tree `shapes`.
pub fn slide_xml(root: &str, shapes: &str) -> String {
    format!(
        r#"<p:{root}{NS}><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{shapes}</p:spTree></p:cSld></p:{root}>"#
    )
}

/// A pptx package under construction.
pub struct Pptx {
    main_type: String,
    office_document: String,
    presentation: Option<String>,
    slides: Vec<(u32, String)>,
    unlisted: Vec<(u32, String)>,
    order: Option<Vec<u32>>,
    hidden: Vec<u32>,
    slide_rels: BTreeMap<u32, String>,
    part_rels: BTreeMap<String, String>,
    entries: Vec<(String, Option<String>, Vec<u8>)>,
    rels: String,
    types: String,
    method: CompressionMethod,
}

impl Pptx {
    /// A package with no slides.
    pub fn new() -> Self {
        Self {
            main_type: PPTX_MAIN.to_owned(),
            office_document: format!("{REL}officeDocument"),
            presentation: None,
            slides: Vec::new(),
            unlisted: Vec::new(),
            order: None,
            hidden: Vec::new(),
            slide_rels: BTreeMap::new(),
            part_rels: BTreeMap::new(),
            entries: Vec::new(),
            rels: String::new(),
            types: String::new(),
            method: CompressionMethod::Deflated,
        }
    }

    /// A package with one slide, number 1, whose shape tree holds `shapes`.
    pub fn with_slide(shapes: &str) -> Self {
        Self::new().slide(1, shapes)
    }

    /// Declare `main_type` as the content type of the main part.
    pub fn main_type(mut self, main_type: &str) -> Self {
        main_type.clone_into(&mut self.main_type);
        self
    }

    /// Relate the main part from the package with `kind` instead of `officeDocument`.
    pub fn office_document(mut self, kind: &str) -> Self {
        kind.clone_into(&mut self.office_document);
        self
    }

    /// Replace the whole presentation part.
    pub fn presentation(mut self, xml: &str) -> Self {
        self.presentation = Some(xml.to_owned());
        self
    }

    /// The slide `ppt/slides/slide<n>.xml`, listed in the order of the calls.
    pub fn slide(mut self, n: u32, shapes: &str) -> Self {
        self.slides.push((n, slide_xml("sld", shapes)));
        self
    }

    /// A slide part with the whole XML `xml`, listed in the order of the calls.
    pub fn slide_xml(mut self, n: u32, xml: &str) -> Self {
        self.slides.push((n, xml.to_owned()));
        self
    }

    /// A slide the presentation relates but its slide list does not name.
    pub fn unlisted_slide(mut self, n: u32, shapes: &str) -> Self {
        self.unlisted.push((n, slide_xml("sld", shapes)));
        self
    }

    /// List the slides in this order of slide numbers instead of the order of the calls.
    pub fn order(mut self, order: &[u32]) -> Self {
        self.order = Some(order.to_vec());
        self
    }

    /// Mark slide `n` hidden: `show="0"` on the `p:sld` root of its part (ECMA-376 part 1,
    /// section 19.3.1.38).
    pub fn hidden(mut self, n: u32) -> Self {
        self.hidden.push(n);
        self
    }

    /// An entry `name` of `content_type` that slide `n` relates with `kind`.
    pub fn slide_part(
        mut self,
        n: u32,
        kind: &str,
        name: &str,
        content_type: Option<&str>,
        bytes: &[u8],
    ) -> Self {
        self.add_slide_rel(n, kind, &format!("/{name}"), false);
        self.entry(name, content_type, bytes)
    }

    /// The notes slide of slide `n`, with the shape tree `shapes`.
    pub fn notes(self, n: u32, shapes: &str) -> Self {
        let xml = slide_xml("notes", shapes);
        self.slide_part(
            n,
            &format!("{REL}notesSlide"),
            &format!("ppt/notesSlides/notesSlide{n}.xml"),
            Some(&part_type("notesSlide")),
            xml.as_bytes(),
        )
    }

    /// The legacy comments of slide `n`, the XML inside `p:cmLst`.
    pub fn comments(self, n: u32, inner: &str) -> Self {
        let xml = format!("<p:cmLst{NS}>{inner}</p:cmLst>");
        self.slide_part(
            n,
            &format!("{REL}comments"),
            &format!("ppt/comments/comment{n}.xml"),
            Some(COMMENTS_TYPE),
            xml.as_bytes(),
        )
    }

    /// The modern comments of slide `n`, the XML inside `p188:cmLst`.
    pub fn modern_comments(self, n: u32, inner: &str) -> Self {
        let xml = format!("<p188:cmLst{NS}>{inner}</p188:cmLst>");
        self.slide_part(
            n,
            MODERN_COMMENTS_REL,
            &format!("ppt/comments/modernComment_{n}.xml"),
            Some(MODERN_COMMENTS_TYPE),
            xml.as_bytes(),
        )
    }

    /// A relationship of slide `n`, with no entry behind it.
    pub fn slide_rel(mut self, n: u32, kind: &str, target: &str, external: bool) -> Self {
        self.add_slide_rel(n, kind, target, external);
        self
    }

    fn add_slide_rel(&mut self, n: u32, kind: &str, target: &str, external: bool) {
        let rels = self.slide_rels.entry(n).or_default();
        let id = rels.matches("<Relationship ").count() + 1;
        let mode = if external {
            r#" TargetMode="External""#
        } else {
            ""
        };
        write!(
            rels,
            r#"<Relationship Id="rId{id}" Type="{kind}" Target="{target}"{mode}/>"#
        )
        .expect("write to a String");
    }

    /// A relationship of the part `source`, which is not a slide, to `target`.
    pub fn part_rel(mut self, source: &str, kind: &str, target: &str) -> Self {
        let rels = self.part_rels.entry(source.to_owned()).or_default();
        let id = rels.matches("<Relationship ").count() + 1;
        write!(
            rels,
            r#"<Relationship Id="rId{id}" Type="{kind}" Target="{target}"/>"#
        )
        .expect("write to a String");
        self
    }

    /// Raw XML appended to the relationships of the presentation part.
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

    /// An entry that the presentation relates with the relationship type `REL` + `kind`.
    pub fn related(self, kind: &str, name: &str, content_type: Option<&str>, bytes: &[u8]) -> Self {
        let id = self.rels.matches("<Relationship ").count() + 1;
        let rel = format!(r#"<Relationship Id="x{id}" Type="{REL}{kind}" Target="/{name}"/>"#);
        self.raw_rel(&rel).entry(name, content_type, bytes)
    }

    /// Store every entry uncompressed.
    pub const fn stored(mut self) -> Self {
        self.method = CompressionMethod::Stored;
        self
    }

    /// The part `xml` of slide `n`, with `show="0"` on its root when the slide is hidden.
    fn shown(&self, n: u32, xml: &str) -> String {
        if self.hidden.contains(&n) {
            xml.replacen("<p:sld ", r#"<p:sld show="0" "#, 1)
        } else {
            xml.to_owned()
        }
    }

    /// The package bytes.
    pub fn build(&self) -> Vec<u8> {
        let slide_type = part_type("slide");
        let mut types = String::from(concat!(
            r#"<?xml version="1.0" encoding="UTF-8"?>"#,
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#,
            r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
            r#"<Default Extension="xml" ContentType="application/xml"/>"#,
        ));
        write!(
            types,
            r#"<Override PartName="/ppt/presentation.xml" ContentType="{}"/>"#,
            self.main_type
        )
        .expect("write to a String");
        let all_slides: Vec<&(u32, String)> = self.slides.iter().chain(&self.unlisted).collect();
        for (n, _) in &all_slides {
            write!(
                types,
                r#"<Override PartName="/ppt/slides/slide{n}.xml" ContentType="{slide_type}"/>"#
            )
            .expect("write to a String");
        }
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
            r#"{rels_open}<Relationship Id="rId1" Type="{}" Target="ppt/presentation.xml"/></Relationships>"#,
            self.office_document
        );
        let mut presentation_rels = self.rels.clone();
        for (n, _) in &all_slides {
            write!(
                presentation_rels,
                r#"<Relationship Id="s{n}" Type="{REL}slide" Target="slides/slide{n}.xml"/>"#
            )
            .expect("write to a String");
        }
        let numbers: Vec<u32> = self
            .order
            .clone()
            .unwrap_or_else(|| self.slides.iter().map(|(n, _)| *n).collect());
        let mut list = String::new();
        for (i, n) in numbers.iter().enumerate() {
            write!(list, r#"<p:sldId id="{}" r:id="s{n}"/>"#, 256 + i).expect("write to a String");
        }
        let presentation = self.presentation.clone().unwrap_or_else(|| {
            format!("<p:presentation{NS}><p:sldIdLst>{list}</p:sldIdLst></p:presentation>")
        });
        let presentation_rels = format!("{rels_open}{presentation_rels}</Relationships>");
        let slide_rels: Vec<(String, String)> = self
            .slide_rels
            .iter()
            .map(|(n, rels)| {
                (
                    format!("ppt/slides/_rels/slide{n}.xml.rels"),
                    format!("{rels_open}{rels}</Relationships>"),
                )
            })
            .chain(self.part_rels.iter().map(|(source, rels)| {
                let (dir, file) = source.rsplit_once('/').unwrap_or(("", source));
                (
                    format!("{dir}/_rels/{file}.rels"),
                    format!("{rels_open}{rels}</Relationships>"),
                )
            }))
            .collect();
        let slide_names: Vec<String> = all_slides
            .iter()
            .map(|(n, _)| format!("ppt/slides/slide{n}.xml"))
            .collect();
        let slide_xmls: Vec<String> = all_slides
            .iter()
            .map(|(n, xml)| self.shown(*n, xml))
            .collect();
        let m = self.method;
        let mut all: Vec<(&str, &[u8], CompressionMethod)> = vec![
            ("[Content_Types].xml", types.as_bytes(), m),
            ("_rels/.rels", root.as_bytes(), m),
            ("ppt/presentation.xml", presentation.as_bytes(), m),
            (
                "ppt/_rels/presentation.xml.rels",
                presentation_rels.as_bytes(),
                m,
            ),
        ];
        for (name, xml) in slide_names.iter().zip(&slide_xmls) {
            all.push((name, xml.as_bytes(), m));
        }
        for (name, xml) in &slide_rels {
            all.push((name, xml.as_bytes(), m));
        }
        for (name, _, bytes) in &self.entries {
            all.push((name, bytes, m));
        }
        written(&all)
    }
}
