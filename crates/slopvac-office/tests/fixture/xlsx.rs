//! A builder for xlsx packages: sheets, shared strings, the parts each sheet relates, and
//! raw entries.
#![allow(
    dead_code,
    unreachable_pub,
    reason = "test-support module shared by several test binaries; each uses a subset"
)]

use std::collections::BTreeMap;
use std::fmt::Write as _;

use zip::CompressionMethod;

use super::written;

/// The main part content type of an xlsx workbook.
pub const XLSX_MAIN: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml";
/// The prefix of every transitional relationship type.
pub const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
/// The `SpreadsheetML` namespace.
pub const S: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
/// The relationship type of a threaded comments part (MS-XLSX).
pub const THREADED_REL: &str =
    "http://schemas.microsoft.com/office/2017/10/relationships/threadedComment";
/// The content type of a threaded comments part (MS-XLSX).
pub const THREADED_TYPE: &str = "application/vnd.ms-excel.threadedcomments+xml";
/// The namespace of a threaded comments part.
pub const TC: &str = "http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments";
/// The content type of a VML drawing.
pub const VML_TYPE: &str = "application/vnd.openxmlformats-officedocument.vmlDrawing";
/// The content type of a `DrawingML` drawing part.
pub const DRAWING_TYPE: &str = "application/vnd.openxmlformats-officedocument.drawing+xml";
/// The content type of a `DrawingML` chart part.
pub const CHART_TYPE: &str = "application/vnd.openxmlformats-officedocument.drawingml.chart+xml";
/// The namespace declarations of a drawing or chart root: `xdr`, `a`, `c` and `r`.
pub const DRAWING_NS: &str = concat!(
    r#" xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing""#,
    r#" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main""#,
    r#" xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart""#,
    r#" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#,
);
/// The namespace declarations of a `SpreadsheetML` root.
pub const NS: &str = concat!(
    r#" xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main""#,
    r#" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#,
);

/// The content type of a `SpreadsheetML` part such as `worksheet` or `comments`.
pub fn part_type(kind: &str) -> String {
    format!("application/vnd.openxmlformats-officedocument.spreadsheetml.{kind}+xml")
}

/// A worksheet part whose `sheetData` holds `rows`, followed by `rest`.
pub fn sheet_xml(rows: &str, rest: &str) -> String {
    format!("<worksheet{NS}><sheetData>{rows}</sheetData>{rest}</worksheet>")
}

/// A row `r` with the cells `cells`.
pub fn row(r: u32, cells: &str) -> String {
    format!(r#"<row r="{r}">{cells}</row>"#)
}

/// A shared-string cell at `r` that references index `i`.
pub fn shared(r: &str, i: usize) -> String {
    format!(r#"<c r="{r}" t="s"><v>{i}</v></c>"#)
}

/// An inline-string cell at `r` with the text `text`.
pub fn inline(r: &str, text: &str) -> String {
    format!(r#"<c r="{r}" t="inlineStr"><is><t>{text}</t></is></c>"#)
}

/// A legacy comment on `r` with the text `text`.
pub fn note(r: &str, text: &str) -> String {
    format!(r#"<comment ref="{r}" authorId="0"><text><r><t>{text}</t></r></text></comment>"#)
}

/// A legacy comments part with the comments `inner`.
pub fn comments_xml(inner: &str) -> String {
    format!(
        "<comments{NS}><authors><author>A</author></authors><commentList>{inner}</commentList></comments>"
    )
}

/// A threaded comment on `r` with the id `id`, the parent `parent` (none when empty) and
/// the text `text`.
pub fn threaded(r: &str, id: &str, parent: &str, text: &str) -> String {
    let parent = if parent.is_empty() {
        String::new()
    } else {
        format!(r#" parentId="{parent}""#)
    };
    format!(
        r#"<threadedComment ref="{r}" dT="2024-01-01T00:00:00.00" personId="{{P}}" id="{id}"{parent}><text>{text}</text></threadedComment>"#
    )
}

/// A threaded comments part with the comments `inner`.
pub fn threaded_xml(inner: &str) -> String {
    format!(r#"<ThreadedComments xmlns="{TC}">{inner}</ThreadedComments>"#)
}

/// A VML drawing with the shapes `shapes`.
pub fn vml(shapes: &str) -> String {
    format!(
        r#"<xml xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:x="urn:schemas-microsoft-com:office:excel"><o:shapelayout v:ext="edit"/><v:shapetype id="_x0000_t202" coordsize="21600,21600"><v:path gradientshapeok="t"/></v:shapetype>{shapes}</xml>"#
    )
}

/// A VML shape whose client data has the object type `kind`.
pub fn vml_shape(kind: &str) -> String {
    vml_note_text(kind, "")
}

/// A VML shape whose client data has the object type `kind` and whose textbox holds
/// `text`.
pub fn vml_note_text(kind: &str, text: &str) -> String {
    format!(
        r##"<v:shape id="_x0000_s1025" type="#_x0000_t202"><v:textbox><div style="text-align:left">{text}</div></v:textbox><x:ClientData ObjectType="{kind}"><x:Row>0</x:Row><x:Column>0</x:Column></x:ClientData></v:shape>"##
    )
}

/// A legacy comment on `r` by the author at index `author` with the text `text`.
pub fn note_by(r: &str, author: usize, text: &str) -> String {
    format!(r#"<comment ref="{r}" authorId="{author}"><text><r><t>{text}</t></r></text></comment>"#)
}

/// A legacy comments part with the authors `authors` and the comments `inner`.
pub fn comments_xml_by(authors: &[&str], inner: &str) -> String {
    let mut list = String::new();
    for a in authors {
        write!(list, "<author>{a}</author>").expect("write to a String");
    }
    format!("<comments{NS}><authors>{list}</authors><commentList>{inner}</commentList></comments>")
}

/// A drawing part whose `xdr:wsDr` holds `anchors`.
pub fn drawing_xml(anchors: &str) -> String {
    format!("<xdr:wsDr{DRAWING_NS}>{anchors}</xdr:wsDr>")
}

/// A `twoCellAnchor` around the object `object`, with its cell positions.
pub fn anchor(object: &str) -> String {
    let at = "<xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>2</xdr:row><xdr:rowOff>0</xdr:rowOff>";
    format!(
        "<xdr:twoCellAnchor><xdr:from>{at}</xdr:from><xdr:to>{at}</xdr:to>{object}<xdr:clientData/></xdr:twoCellAnchor>"
    )
}

/// A shape with the `cNvPr` id `id` whose text body holds one paragraph `text`.
pub fn text_shape(id: u32, text: &str) -> String {
    format!(
        r#"<xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="{id}" name="TextBox {id}"/><xdr:cNvSpPr txBox="1"/></xdr:nvSpPr><xdr:spPr/><xdr:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="en-US"/><a:t>{text}</a:t></a:r></a:p></xdr:txBody></xdr:sp>"#
    )
}

/// A graphic frame with the `cNvPr` id `id` that holds the chart of relationship `rid`.
pub fn chart_frame(id: u32, rid: &str) -> String {
    format!(
        r#"<xdr:graphicFrame macro=""><xdr:nvGraphicFramePr><xdr:cNvPr id="{id}" name="Chart {id}"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart r:id="{rid}"/></a:graphicData></a:graphic></xdr:graphicFrame>"#
    )
}

/// A chart part whose `c:chart` holds `inner`.
pub fn chart_xml(inner: &str) -> String {
    format!("<c:chartSpace{DRAWING_NS}><c:chart>{inner}</c:chart></c:chartSpace>")
}

/// A chart or axis title of rich text with one paragraph `text`.
pub fn rich_title(text: &str) -> String {
    format!(
        r#"<c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr/></a:pPr><a:r><a:rPr lang="en-US"/><a:t>{text}</a:t></a:r></a:p></c:rich></c:tx><c:overlay val="0"/></c:title>"#
    )
}

/// A title given as the cell reference `f`, with the cached text `cached`.
pub fn ref_title(f: &str, cached: &str) -> String {
    format!(
        r#"<c:title><c:tx><c:strRef><c:f>{f}</c:f><c:strCache><c:ptCount val="1"/><c:pt idx="0"><c:v>{cached}</c:v></c:pt></c:strCache></c:strRef></c:tx><c:overlay val="0"/></c:title>"#
    )
}

/// A bar chart plot area with one series, `series_extra` inside the series, and a category
/// and a value axis with the titles `cat_title` and `val_title`.
pub fn plot_area(series_extra: &str, cat_title: &str, val_title: &str) -> String {
    format!(
        concat!(
            r#"<c:plotArea><c:layout/><c:barChart><c:barDir val="col"/><c:ser><c:idx val="0"/><c:order val="0"/>"#,
            r#"<c:tx><c:strRef><c:f>Sheet1!$B$1</c:f><c:strCache><c:ptCount val="1"/><c:pt idx="0"><c:v>Sales</c:v></c:pt></c:strCache></c:strRef></c:tx>"#,
            r#"{}<c:cat><c:strRef><c:f>Sheet1!$A$2</c:f><c:strCache><c:ptCount val="1"/><c:pt idx="0"><c:v>2024</c:v></c:pt></c:strCache></c:strRef></c:cat>"#,
            r#"<c:val><c:numRef><c:f>Sheet1!$B$2</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val="1"/><c:pt idx="0"><c:v>12</c:v></c:pt></c:numCache></c:numRef></c:val>"#,
            r#"</c:ser><c:axId val="1"/><c:axId val="2"/></c:barChart>"#,
            r#"<c:catAx><c:axId val="1"/><c:delete val="0"/>{}<c:crossAx val="2"/></c:catAx>"#,
            r#"<c:valAx><c:axId val="2"/><c:delete val="0"/>{}<c:numFmt formatCode="General" sourceLinked="1"/><c:crossAx val="1"/></c:valAx></c:plotArea>"#,
        ),
        series_extra, cat_title, val_title
    )
}

/// The relationships part of a drawing or chart: each `(id, type, target, external)`.
pub fn rels_xml(rels: &[(&str, &str, &str, bool)]) -> String {
    let mut inner = String::new();
    for (id, kind, target, external) in rels {
        let mode = if *external {
            r#" TargetMode="External""#
        } else {
            ""
        };
        write!(
            inner,
            r#"<Relationship Id="{id}" Type="{kind}" Target="{target}"{mode}/>"#
        )
        .expect("write to a String");
    }
    format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{inner}</Relationships>"#
    )
}

/// One sheet of the workbook.
struct Sheet {
    n: u32,
    name: String,
    state: Option<String>,
    xml: String,
}

/// An xlsx package under construction.
pub struct Xlsx {
    main_type: String,
    office_document: String,
    workbook: Option<String>,
    sheets: Vec<Sheet>,
    order: Option<Vec<u32>>,
    strings: Option<String>,
    sheet_rels: BTreeMap<u32, String>,
    entries: Vec<(String, Option<String>, Vec<u8>)>,
    rels: String,
    types: String,
    method: CompressionMethod,
}

impl Xlsx {
    /// A package with no sheets.
    pub fn new() -> Self {
        Self {
            main_type: XLSX_MAIN.to_owned(),
            office_document: format!("{REL}officeDocument"),
            workbook: None,
            sheets: Vec::new(),
            order: None,
            strings: None,
            sheet_rels: BTreeMap::new(),
            entries: Vec::new(),
            rels: String::new(),
            types: String::new(),
            method: CompressionMethod::Deflated,
        }
    }

    /// A package with one sheet, number 1 and named `Sheet1`, whose `sheetData` holds
    /// `rows`.
    pub fn with_rows(rows: &str) -> Self {
        Self::new().sheet(1, "Sheet1", &sheet_xml(rows, ""))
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

    /// Replace the whole workbook part.
    pub fn workbook(mut self, xml: &str) -> Self {
        self.workbook = Some(xml.to_owned());
        self
    }

    /// The worksheet `xl/worksheets/sheet<n>.xml` named `name` with the whole XML `xml`,
    /// listed in the order of the calls.
    pub fn sheet(mut self, n: u32, name: &str, xml: &str) -> Self {
        self.sheets.push(Sheet {
            n,
            name: name.to_owned(),
            state: None,
            xml: xml.to_owned(),
        });
        self
    }

    /// Give sheet `n` the `state` attribute `state`.
    pub fn state(mut self, n: u32, state: &str) -> Self {
        for sheet in &mut self.sheets {
            if sheet.n == n {
                sheet.state = Some(state.to_owned());
            }
        }
        self
    }

    /// List the sheets in this order of sheet numbers instead of the order of the calls.
    pub fn order(mut self, order: &[u32]) -> Self {
        self.order = Some(order.to_vec());
        self
    }

    /// A shared-strings part with one plain `si` for each of `texts`.
    pub fn strings(self, texts: &[&str]) -> Self {
        let mut inner = String::new();
        for t in texts {
            write!(inner, "<si><t>{t}</t></si>").expect("write to a String");
        }
        self.strings_xml(&inner)
    }

    /// A shared-strings part whose `sst` holds `inner`.
    pub fn strings_xml(mut self, inner: &str) -> Self {
        self.strings = Some(format!("<sst{NS}>{inner}</sst>"));
        self
    }

    /// A shared-strings part with the whole XML `xml`.
    pub fn strings_part(mut self, xml: &str) -> Self {
        self.strings = Some(xml.to_owned());
        self
    }

    /// An entry `name` of `content_type` that sheet `n` relates with `kind`.
    pub fn sheet_part(
        mut self,
        n: u32,
        kind: &str,
        name: &str,
        content_type: Option<&str>,
        bytes: &[u8],
    ) -> Self {
        self.add_sheet_rel(n, kind, &format!("/{name}"), false);
        self.entry(name, content_type, bytes)
    }

    /// The legacy comments of sheet `n`, the comments `inner`.
    pub fn comments(self, n: u32, inner: &str) -> Self {
        self.comments_by(n, &["A"], inner)
    }

    /// The legacy comments of sheet `n`, with the authors `authors` and the comments
    /// `inner`.
    pub fn comments_by(self, n: u32, authors: &[&str], inner: &str) -> Self {
        self.sheet_part(
            n,
            &format!("{REL}comments"),
            &format!("xl/comments{n}.xml"),
            Some(&part_type("comments")),
            comments_xml_by(authors, inner).as_bytes(),
        )
    }

    /// The threaded comments of sheet `n`, the comments `inner`.
    pub fn threaded(self, n: u32, inner: &str) -> Self {
        self.sheet_part(
            n,
            THREADED_REL,
            &format!("xl/threadedComments/threadedComment{n}.xml"),
            Some(THREADED_TYPE),
            threaded_xml(inner).as_bytes(),
        )
    }

    /// The VML drawing of sheet `n`, with the shapes `shapes`.
    pub fn vml(self, n: u32, shapes: &str) -> Self {
        self.sheet_part(
            n,
            &format!("{REL}vmlDrawing"),
            &format!("xl/drawings/vmlDrawing{n}.vml"),
            Some(VML_TYPE),
            vml(shapes).as_bytes(),
        )
    }

    /// The drawing of sheet `n`, `xl/drawings/drawing<n>.xml` with the XML `xml`. The sheet
    /// names it with `<drawing r:id>` itself.
    pub fn drawing(self, n: u32, xml: &str) -> Self {
        self.sheet_part(
            n,
            &format!("{REL}drawing"),
            &format!("xl/drawings/drawing{n}.xml"),
            Some(DRAWING_TYPE),
            xml.as_bytes(),
        )
    }

    /// A relationship of sheet `n`, with no entry behind it.
    pub fn sheet_rel(mut self, n: u32, kind: &str, target: &str, external: bool) -> Self {
        self.add_sheet_rel(n, kind, target, external);
        self
    }

    fn add_sheet_rel(&mut self, n: u32, kind: &str, target: &str, external: bool) {
        let rels = self.sheet_rels.entry(n).or_default();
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

    /// Raw XML appended to the relationships of the workbook part.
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

    /// An entry that the workbook relates with the relationship type `REL` + `kind`.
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

    /// The package bytes.
    pub fn build(&self) -> Vec<u8> {
        let types = self.content_types();
        let rels_open = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#;
        let root = format!(
            r#"{rels_open}<Relationship Id="rId1" Type="{}" Target="xl/workbook.xml"/></Relationships>"#,
            self.office_document
        );
        let (workbook, workbook_rels) = self.workbook_parts();
        let workbook_rels = format!("{rels_open}{workbook_rels}</Relationships>");
        let rest = self.sheet_entries(rels_open);
        let m = self.method;
        let mut all: Vec<(&str, &[u8], CompressionMethod)> = vec![
            ("[Content_Types].xml", types.as_bytes(), m),
            ("_rels/.rels", root.as_bytes(), m),
            ("xl/workbook.xml", workbook.as_bytes(), m),
            ("xl/_rels/workbook.xml.rels", workbook_rels.as_bytes(), m),
        ];
        if let Some(strings) = &self.strings {
            all.push(("xl/sharedStrings.xml", strings.as_bytes(), m));
        }
        for (name, xml) in &rest {
            all.push((name, xml.as_bytes(), m));
        }
        for (name, _, bytes) in &self.entries {
            all.push((name, bytes, m));
        }
        written(&all)
    }

    /// The `[Content_Types].xml` of the package.
    fn content_types(&self) -> String {
        let sheet_type = part_type("worksheet");
        let mut types = String::from(concat!(
            r#"<?xml version="1.0" encoding="UTF-8"?>"#,
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#,
            r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
            r#"<Default Extension="xml" ContentType="application/xml"/>"#,
        ));
        write!(
            types,
            r#"<Override PartName="/xl/workbook.xml" ContentType="{}"/>"#,
            self.main_type
        )
        .expect("write to a String");
        for sheet in &self.sheets {
            write!(
                types,
                r#"<Override PartName="/xl/worksheets/sheet{}.xml" ContentType="{sheet_type}"/>"#,
                sheet.n
            )
            .expect("write to a String");
        }
        if self.strings.is_some() {
            write!(
                types,
                r#"<Override PartName="/xl/sharedStrings.xml" ContentType="{}"/>"#,
                part_type("sharedStrings")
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
        types
    }

    /// The workbook part and the inner XML of its relationships part.
    fn workbook_parts(&self) -> (String, String) {
        let mut workbook_rels = self.rels.clone();
        for sheet in &self.sheets {
            write!(
                workbook_rels,
                r#"<Relationship Id="s{n}" Type="{REL}worksheet" Target="worksheets/sheet{n}.xml"/>"#,
                n = sheet.n
            )
            .expect("write to a String");
        }
        if self.strings.is_some() {
            write!(
                workbook_rels,
                r#"<Relationship Id="sst" Type="{REL}sharedStrings" Target="sharedStrings.xml"/>"#
            )
            .expect("write to a String");
        }
        let numbers: Vec<u32> = self
            .order
            .clone()
            .unwrap_or_else(|| self.sheets.iter().map(|s| s.n).collect());
        let mut list = String::new();
        for (i, n) in numbers.iter().enumerate() {
            let sheet = self
                .sheets
                .iter()
                .find(|s| s.n == *n)
                .expect("a listed sheet");
            let state = sheet
                .state
                .as_ref()
                .map(|s| format!(r#" state="{s}""#))
                .unwrap_or_default();
            write!(
                list,
                r#"<sheet name="{}" sheetId="{}"{state} r:id="s{n}"/>"#,
                sheet.name,
                i + 1
            )
            .expect("write to a String");
        }
        let workbook = self
            .workbook
            .clone()
            .unwrap_or_else(|| format!("<workbook{NS}><sheets>{list}</sheets></workbook>"));
        (workbook, workbook_rels)
    }

    /// The parts of the package after the workbook: each sheet and its relationships.
    fn sheet_entries(&self, rels_open: &str) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = self
            .sheets
            .iter()
            .map(|s| (format!("xl/worksheets/sheet{}.xml", s.n), s.xml.clone()))
            .collect();
        out.extend(self.sheet_rels.iter().map(|(n, rels)| {
            (
                format!("xl/worksheets/_rels/sheet{n}.xml.rels"),
                format!("{rels_open}{rels}</Relationships>"),
            )
        }));
        out
    }
}
