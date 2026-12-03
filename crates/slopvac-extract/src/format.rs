//! The closed list of binary format ids and the formats that slopvac recognises but does
//! not read (plugin-protocol.md section 5.5.1).

use std::fmt;

/// The family of a format: the container that holds it and the marker detection reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Family {
    /// A ZIP package with a `[Content_Types].xml` entry.
    OfficeOpenXml,
    /// A ZIP package with a stored `mimetype` entry.
    OpenDocument,
    /// A PNG image with an embedded diagram source in a text chunk.
    Png,
}

/// A binary format id from the 3.0 list of plugin-protocol.md section 5.5.1.
///
/// The list is extensible in later releases (section 9), so the enum is `#[non_exhaustive]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum BinaryFormat {
    /// Word document.
    Docx,
    /// Word document with macros.
    Docm,
    /// Word template.
    Dotx,
    /// Word template with macros.
    Dotm,
    /// `PowerPoint` presentation.
    Pptx,
    /// `PowerPoint` presentation with macros.
    Pptm,
    /// `PowerPoint` slide show.
    Ppsx,
    /// `PowerPoint` slide show with macros.
    Ppsm,
    /// `PowerPoint` template.
    Potx,
    /// `PowerPoint` template with macros.
    Potm,
    /// Excel workbook.
    Xlsx,
    /// Excel workbook with macros.
    Xlsm,
    /// Excel template.
    Xltx,
    /// Excel template with macros.
    Xltm,
    /// `OpenDocument` text, including its template form.
    Odt,
    /// `OpenDocument` presentation, including its template form.
    Odp,
    /// `OpenDocument` spreadsheet, including its template form.
    Ods,
    /// PNG with an embedded draw.io source.
    DrawioPng,
    /// PNG with an embedded Excalidraw source.
    ExcalidrawPng,
    /// PNG with an embedded `PlantUML` source.
    PlantumlPng,
}

/// The `OpenDocument` `mimetype` values (`OpenDocument` 1.3 Part 2, section 3.3) and the format
/// each names. The template form maps to the same id as the document form.
const ODF_MIMETYPES: &[(&str, BinaryFormat)] = &[
    ("application/vnd.oasis.opendocument.text", BinaryFormat::Odt),
    (
        "application/vnd.oasis.opendocument.text-template",
        BinaryFormat::Odt,
    ),
    (
        "application/vnd.oasis.opendocument.presentation",
        BinaryFormat::Odp,
    ),
    (
        "application/vnd.oasis.opendocument.presentation-template",
        BinaryFormat::Odp,
    ),
    (
        "application/vnd.oasis.opendocument.spreadsheet",
        BinaryFormat::Ods,
    ),
    (
        "application/vnd.oasis.opendocument.spreadsheet-template",
        BinaryFormat::Ods,
    ),
];

impl BinaryFormat {
    /// Every 3.0 format, in the order of plugin-protocol.md section 5.5.1.
    pub const ALL: &'static [Self] = &[
        Self::Docx,
        Self::Docm,
        Self::Dotx,
        Self::Dotm,
        Self::Pptx,
        Self::Pptm,
        Self::Ppsx,
        Self::Ppsm,
        Self::Potx,
        Self::Potm,
        Self::Xlsx,
        Self::Xlsm,
        Self::Xltx,
        Self::Xltm,
        Self::Odt,
        Self::Odp,
        Self::Ods,
        Self::DrawioPng,
        Self::ExcalidrawPng,
        Self::PlantumlPng,
    ];

    /// The wire id, such as `docx` or `drawio-png`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Docx => "docx",
            Self::Docm => "docm",
            Self::Dotx => "dotx",
            Self::Dotm => "dotm",
            Self::Pptx => "pptx",
            Self::Pptm => "pptm",
            Self::Ppsx => "ppsx",
            Self::Ppsm => "ppsm",
            Self::Potx => "potx",
            Self::Potm => "potm",
            Self::Xlsx => "xlsx",
            Self::Xlsm => "xlsm",
            Self::Xltx => "xltx",
            Self::Xltm => "xltm",
            Self::Odt => "odt",
            Self::Odp => "odp",
            Self::Ods => "ods",
            Self::DrawioPng => "drawio-png",
            Self::ExcalidrawPng => "excalidraw-png",
            Self::PlantumlPng => "plantuml-png",
        }
    }

    /// The format with this wire id, or `None` for an id outside the 3.0 list.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|f| f.as_str() == id)
    }

    /// The family of the format.
    #[must_use]
    pub const fn family(self) -> Family {
        match self {
            Self::Odt | Self::Odp | Self::Ods => Family::OpenDocument,
            Self::DrawioPng | Self::ExcalidrawPng | Self::PlantumlPng => Family::Png,
            _ => Family::OfficeOpenXml,
        }
    }

    /// For an Office Open XML format, the main part content type in `[Content_Types].xml`
    /// that names its variant. The transitional strings are those of ECMA-376 Part 1 and the
    /// macro-enabled ones those of Microsoft's Office macro-enabled file format
    /// specification (MS-OFFMACRO).
    #[must_use]
    pub const fn main_content_type(self) -> Option<&'static str> {
        let value = match self {
            Self::Docx => {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"
            }
            Self::Docm => "application/vnd.ms-word.document.macroEnabled.main+xml",
            Self::Dotx => {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.template.main+xml"
            }
            Self::Dotm => "application/vnd.ms-word.template.macroEnabledTemplate.main+xml",
            Self::Pptx => {
                "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"
            }
            Self::Pptm => "application/vnd.ms-powerpoint.presentation.macroEnabled.main+xml",
            Self::Ppsx => {
                "application/vnd.openxmlformats-officedocument.presentationml.slideshow.main+xml"
            }
            Self::Ppsm => "application/vnd.ms-powerpoint.slideshow.macroEnabled.main+xml",
            Self::Potx => {
                "application/vnd.openxmlformats-officedocument.presentationml.template.main+xml"
            }
            Self::Potm => "application/vnd.ms-powerpoint.template.macroEnabled.main+xml",
            Self::Xlsx => {
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"
            }
            Self::Xlsm => "application/vnd.ms-excel.sheet.macroEnabled.main+xml",
            Self::Xltx => {
                "application/vnd.openxmlformats-officedocument.spreadsheetml.template.main+xml"
            }
            Self::Xltm => "application/vnd.ms-excel.template.macroEnabled.main+xml",
            Self::Odt
            | Self::Odp
            | Self::Ods
            | Self::DrawioPng
            | Self::ExcalidrawPng
            | Self::PlantumlPng => return None,
        };
        Some(value)
    }

    /// The `OpenDocument` format a stored `mimetype` value names, if it names a listed one.
    /// The comparison is exact, because the value is a fixed ASCII string in the package.
    #[must_use]
    pub fn from_odf_mimetype(mimetype: &str) -> Option<Self> {
        ODF_MIMETYPES
            .iter()
            .find(|(m, _)| *m == mimetype)
            .map(|(_, f)| *f)
    }

    /// The PNG format that a text-chunk keyword names: `mxfile` for draw.io,
    /// `application/vnd.excalidraw+json` for Excalidraw and `plantuml` for `PlantUML`.
    #[must_use]
    pub fn from_png_keyword(keyword: &str) -> Option<Self> {
        match keyword {
            "mxfile" => Some(Self::DrawioPng),
            "application/vnd.excalidraw+json" => Some(Self::ExcalidrawPng),
            "plantuml" => Some(Self::PlantumlPng),
            _ => None,
        }
    }
}

impl fmt::Display for BinaryFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A format that slopvac recognises by name or bytes but does not read. The host reports a
/// file of it that the user names with `input-unsupported`, and `data.format` holds
/// [`UnsupportedFormat::as_str`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum UnsupportedFormat {
    /// EPUB, a ZIP package whose `mimetype` is `application/epub+zip`.
    Epub,
    /// PDF, a file that starts with `%PDF-`.
    Pdf,
}

impl UnsupportedFormat {
    /// The id that `data.format` names, `epub` or `pdf`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Epub => "epub",
            Self::Pdf => "pdf",
        }
    }
}

impl fmt::Display for UnsupportedFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
