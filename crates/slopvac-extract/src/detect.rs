//! Format detection: the file signature, the name table and the resolution of both into
//! one [`Detection`] (plugin-protocol.md section 5.5.1, subsection Format ids).
//!
//! Detection parses no container. The caller reads the first bytes for
//! [`Signature::sniff`], and for a ZIP or PNG file it supplies the markers in a
//! [`ZipProbe`] or [`PngProbe`]: only the stored `mimetype` entry and
//! `[Content_Types].xml` of a ZIP, and the text-chunk keywords of a PNG.

use crate::codes;
use crate::outcome::Disposition;
use slopvac_plugin::binary::{BinaryFormat, Family, UnsupportedFormat};

/// What the first bytes of a file say about its container.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Signature {
    /// The PNG signature `89 50 4E 47 0D 0A 1A 0A`.
    Png,
    /// A ZIP local file header, `PK\x03\x04`.
    Zip,
    /// The OLE compound file signature `D0 CF 11 E0 A1 B1 1A E1`, which an encrypted Office
    /// Open XML package carries.
    CompoundFile,
    /// The PDF header `%PDF-`.
    Pdf,
    /// Any other start, including a file shorter than a signature.
    Other,
}

const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
const ZIP_MAGIC: &[u8] = b"PK\x03\x04";
const COMPOUND_FILE_MAGIC: &[u8] = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1";
const PDF_MAGIC: &[u8] = b"%PDF-";

impl Signature {
    /// The number of leading bytes that [`Signature::sniff`] reads. A shorter slice is fine.
    pub const SNIFF_LEN: usize = 8;

    /// Classify a file from its first bytes.
    ///
    /// ```
    /// use slopvac_extract::Signature;
    /// assert_eq!(Signature::sniff(b"PK\x03\x04rest"), Signature::Zip);
    /// assert_eq!(Signature::sniff(b"# notes"), Signature::Other);
    /// ```
    #[must_use]
    pub fn sniff(head: &[u8]) -> Self {
        if head.starts_with(PNG_MAGIC) {
            Self::Png
        } else if head.starts_with(ZIP_MAGIC) {
            Self::Zip
        } else if head.starts_with(COMPOUND_FILE_MAGIC) {
            Self::CompoundFile
        } else if head.starts_with(PDF_MAGIC) {
            Self::Pdf
        } else {
            Self::Other
        }
    }
}

/// What a file name says about its format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NameClass {
    /// The suffix names a listed format.
    Format(BinaryFormat),
    /// A bare `.png`: a PNG whose variant the text-chunk keyword decides.
    Png,
    /// The suffix names a format that slopvac recognises but does not read.
    Unsupported(UnsupportedFormat),
    /// The name is not a binary input.
    Other,
}

/// The name table, longest suffix first so `.drawio.png` wins over `.png`. Suffixes match
/// ASCII case-insensitively at the end of the name.
const SUFFIXES: &[(&str, NameClass)] = &[
    (
        ".excalidraw.png",
        NameClass::Format(BinaryFormat::ExcalidrawPng),
    ),
    (".drawio.png", NameClass::Format(BinaryFormat::DrawioPng)),
    (".docx", NameClass::Format(BinaryFormat::Docx)),
    (".docm", NameClass::Format(BinaryFormat::Docm)),
    (".dotx", NameClass::Format(BinaryFormat::Dotx)),
    (".dotm", NameClass::Format(BinaryFormat::Dotm)),
    (".pptx", NameClass::Format(BinaryFormat::Pptx)),
    (".pptm", NameClass::Format(BinaryFormat::Pptm)),
    (".ppsx", NameClass::Format(BinaryFormat::Ppsx)),
    (".ppsm", NameClass::Format(BinaryFormat::Ppsm)),
    (".potx", NameClass::Format(BinaryFormat::Potx)),
    (".potm", NameClass::Format(BinaryFormat::Potm)),
    (".xlsx", NameClass::Format(BinaryFormat::Xlsx)),
    (".xlsm", NameClass::Format(BinaryFormat::Xlsm)),
    (".xltx", NameClass::Format(BinaryFormat::Xltx)),
    (".xltm", NameClass::Format(BinaryFormat::Xltm)),
    (".epub", NameClass::Unsupported(UnsupportedFormat::Epub)),
    (".odt", NameClass::Format(BinaryFormat::Odt)),
    (".ott", NameClass::Format(BinaryFormat::Odt)),
    (".odp", NameClass::Format(BinaryFormat::Odp)),
    (".otp", NameClass::Format(BinaryFormat::Odp)),
    (".ods", NameClass::Format(BinaryFormat::Ods)),
    (".ots", NameClass::Format(BinaryFormat::Ods)),
    (".png", NameClass::Png),
    (".pdf", NameClass::Unsupported(UnsupportedFormat::Pdf)),
];

fn ends_with_ignore_ascii_case(name: &str, suffix: &str) -> bool {
    name.len()
        .checked_sub(suffix.len())
        .and_then(|start| name.as_bytes().get(start..))
        .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix.as_bytes()))
}

/// Classify a file name or path by its suffix.
///
/// ```
/// use slopvac_extract::{BinaryFormat, NameClass, classify_name};
/// assert_eq!(classify_name("Report.DOCX"), NameClass::Format(BinaryFormat::Docx));
/// assert_eq!(classify_name("flow.drawio.png"), NameClass::Format(BinaryFormat::DrawioPng));
/// assert_eq!(classify_name("figure.png"), NameClass::Png);
/// ```
#[must_use]
pub fn classify_name(name: &str) -> NameClass {
    SUFFIXES
        .iter()
        .find(|(suffix, _)| ends_with_ignore_ascii_case(name, suffix))
        .map_or(NameClass::Other, |(_, class)| *class)
}

/// Whether the name alone selects a listed format. Discovery and the language server use it.
/// A bare `.png` does not, because only its bytes can say whether it holds a source.
///
/// ```
/// assert!(slopvac_extract::is_binary_name("deck.ppsx"));
/// assert!(!slopvac_extract::is_binary_name("figure.png"));
/// assert!(!slopvac_extract::is_binary_name("book.epub"));
/// ```
#[must_use]
pub fn is_binary_name(name: &str) -> bool {
    matches!(classify_name(name), NameClass::Format(_))
}

/// Whether the name promises an embedded diagram source, so that a `no-source` outcome
/// leaves the document unchecked (plugin-protocol.md section 5.5.4).
#[must_use]
pub fn name_promises_source(name: &str) -> bool {
    [".drawio.png", ".excalidraw.png", ".drawio.svg"]
        .iter()
        .any(|suffix| ends_with_ignore_ascii_case(name, suffix))
}

/// The markers of a ZIP package that detection reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ZipProbe {
    mimetype: Option<String>,
    /// `None` when the package holds no `[Content_Types].xml`.
    content_types: Option<MainContentType>,
}

/// How far the caller got with the main part content type of `[Content_Types].xml`.
///
/// Only [`MainContentType::Found`] with the type of the name's variant selects an Office
/// Open XML format. The other states never claim the format, and [`resolve`] gives
/// [`Detection::Mismatch`] for them.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MainContentType {
    /// The probe is unfinished: the caller did not read the entry, or could not.
    Unread,
    /// The caller read the entry to the end and found no main part content type.
    NotFound,
    /// The caller read this main part content type.
    Found(String),
}

impl ZipProbe {
    /// A package with neither marker.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The value of a stored `mimetype` entry.
    #[must_use]
    pub fn with_mimetype(mut self, value: impl Into<String>) -> Self {
        self.mimetype = Some(value.into());
        self
    }

    /// The package holds `[Content_Types].xml`, and `main` says what the caller read of it.
    #[must_use]
    pub fn with_content_types(mut self, main: MainContentType) -> Self {
        self.content_types = Some(main);
        self
    }

    /// Whether the package holds a stored `mimetype` of `application/epub+zip`. That marker
    /// wins over `[Content_Types].xml`: it is the ZIP's first entry, stored uncompressed.
    fn is_epub(&self) -> bool {
        self.mimetype.as_deref() == Some(EPUB_MIMETYPE)
    }
}

/// The text-chunk keywords of a PNG that detection reads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PngProbe {
    format: Option<BinaryFormat>,
}

impl PngProbe {
    /// Keep the format of the first known keyword, in chunk order. Keywords that
    /// [`BinaryFormat::from_png_keyword`] does not know are skipped.
    #[must_use]
    pub fn from_keywords<I, S>(keywords: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self {
            format: keywords
                .into_iter()
                .find_map(|k| BinaryFormat::from_png_keyword(k.as_ref())),
        }
    }

    /// The format of the first known keyword, if any.
    #[must_use]
    pub const fn format(&self) -> Option<BinaryFormat> {
        self.format
    }
}

/// The signature of a file together with the markers its container needs, so a ZIP or PNG
/// file cannot reach [`resolve`] without them.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Evidence {
    /// A PNG file and its keywords.
    Png(PngProbe),
    /// A ZIP file and its markers.
    Zip(ZipProbe),
    /// An OLE compound file.
    CompoundFile,
    /// A PDF file.
    Pdf,
    /// Any other file.
    Other,
}

impl Evidence {
    /// The signature this evidence stands for.
    #[must_use]
    pub const fn signature(&self) -> Signature {
        match self {
            Self::Png(_) => Signature::Png,
            Self::Zip(_) => Signature::Zip,
            Self::CompoundFile => Signature::CompoundFile,
            Self::Pdf => Signature::Pdf,
            Self::Other => Signature::Other,
        }
    }
}

/// What the host does with a file before any extractor runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Detection {
    /// Send the file to the extractor for this format.
    Format(BinaryFormat),
    /// A plain `.png` without a known keyword: an `info` notice `binary-no-source`, exit 0.
    NoSource,
    /// An Office Open XML name on an OLE compound file: `binary-encrypted`, exit 2.
    Encrypted,
    /// The signature, the markers and the name disagree: `binary-format-mismatch`, exit 2.
    Mismatch,
    /// A format slopvac does not read: `input-unsupported` with `data.format`, exit 2.
    Unsupported(UnsupportedFormat),
    /// The name is not a binary input, so the text pipeline decides.
    NotBinary,
}

impl Detection {
    /// What the detection adds to the report, or `None` when the file goes on to an
    /// extractor or to the text pipeline.
    #[must_use]
    pub const fn disposition(self) -> Option<Disposition> {
        match self {
            Self::Format(_) | Self::NotBinary => None,
            Self::NoSource => Some(Disposition::InfoNotice(codes::BINARY_NO_SOURCE)),
            Self::Encrypted => Some(Disposition::Incomplete(codes::BINARY_ENCRYPTED)),
            Self::Mismatch => Some(Disposition::Incomplete(codes::BINARY_FORMAT_MISMATCH)),
            Self::Unsupported(_) => Some(Disposition::Incomplete(codes::INPUT_UNSUPPORTED)),
        }
    }
}

const EPUB_MIMETYPE: &str = "application/epub+zip";

/// Decide a file's format from its name and its evidence.
///
/// The name picks the candidate (suffix first), and the bytes must agree with it. The bytes
/// decide first in one case: a ZIP package whose stored `mimetype` is `application/epub+zip`
/// is [`Detection::Unsupported`] EPUB under any name in the table, even when it also holds
/// `[Content_Types].xml`. A name outside the table is [`Detection::NotBinary`] whatever its
/// bytes. See the Format ids subsection of plugin-protocol.md section 5.5.1 for every rule.
///
/// ```
/// use slopvac_extract::{
///     BinaryFormat, Detection, Evidence, MainContentType, PngProbe, ZipProbe, resolve,
/// };
///
/// let main = "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
/// let docx = ZipProbe::new().with_content_types(MainContentType::Found(main.to_owned()));
/// assert_eq!(resolve("a.docx", &Evidence::Zip(docx)), Detection::Format(BinaryFormat::Docx));
/// let unread = ZipProbe::new().with_content_types(MainContentType::Unread);
/// assert_eq!(resolve("a.docx", &Evidence::Zip(unread)), Detection::Mismatch);
/// assert_eq!(resolve("a.docx", &Evidence::CompoundFile), Detection::Encrypted);
///
/// let plain = Evidence::Png(PngProbe::from_keywords(["Software"]));
/// assert_eq!(resolve("figure.png", &plain), Detection::NoSource);
/// ```
#[must_use]
pub fn resolve(name: &str, evidence: &Evidence) -> Detection {
    let class = classify_name(name);
    if class != NameClass::Other && matches!(evidence, Evidence::Zip(zip) if zip.is_epub()) {
        return Detection::Unsupported(UnsupportedFormat::Epub);
    }
    match class {
        NameClass::Other => Detection::NotBinary,
        NameClass::Format(format) => match format.family() {
            Family::OfficeOpenXml => resolve_ooxml(format, evidence),
            Family::OpenDocument => resolve_odf(format, evidence),
            Family::Png => match evidence {
                Evidence::Png(_) => Detection::Format(format),
                _ => Detection::Mismatch,
            },
            // A family added later has no reader here yet: its evidence cannot match.
            _ => Detection::Mismatch,
        },
        NameClass::Png => match evidence {
            Evidence::Png(probe) => probe
                .format()
                .map_or(Detection::NoSource, Detection::Format),
            _ => Detection::Mismatch,
        },
        NameClass::Unsupported(UnsupportedFormat::Epub) => match evidence {
            Evidence::Zip(zip) if zip.content_types.is_none() && zip.mimetype.is_none() => {
                Detection::Unsupported(UnsupportedFormat::Epub)
            }
            _ => Detection::Mismatch,
        },
        NameClass::Unsupported(UnsupportedFormat::Pdf) => match evidence {
            Evidence::Pdf => Detection::Unsupported(UnsupportedFormat::Pdf),
            _ => Detection::Mismatch,
        },
        // An unsupported format added later has no probe here yet.
        NameClass::Unsupported(_) => Detection::Mismatch,
    }
}

fn resolve_ooxml(format: BinaryFormat, evidence: &Evidence) -> Detection {
    match evidence {
        Evidence::CompoundFile => Detection::Encrypted,
        Evidence::Zip(ZipProbe {
            mimetype: None,
            content_types: Some(MainContentType::Found(found)),
        }) if format
            .main_content_type()
            .is_some_and(|expected| found.eq_ignore_ascii_case(expected)) =>
        {
            Detection::Format(format)
        }
        _ => Detection::Mismatch,
    }
}

fn resolve_odf(format: BinaryFormat, evidence: &Evidence) -> Detection {
    match evidence {
        Evidence::Zip(zip) if zip.content_types.is_none() => {
            match zip
                .mimetype
                .as_deref()
                .and_then(BinaryFormat::from_odf_mimetype)
            {
                Some(found) if found == format => Detection::Format(format),
                _ => Detection::Mismatch,
            }
        }
        _ => Detection::Mismatch,
    }
}
