//! PNG chunk walker: finds the one text chunk that holds a diagram source.
//!
//! [`walk`] checks the PNG signature and the CRC of every chunk, and reads the chunk stream
//! up to `IEND` before it returns anything, so a bad chunk after the source is still seen.
//! The first chunk must be the one `IHDR`, of 13 data bytes. At least one `IDAT` must
//! come before an `IEND` with no data, and the `IDAT` chunks must be consecutive. The walk
//! inflates no pixel data. Bytes after `IEND` are ignored. It reads three text chunk types:
//!
//! - `tEXt`: a keyword, a NUL byte, then Latin-1 text.
//! - `zTXt`: a keyword, a NUL byte, compression method 0, then a zlib stream of Latin-1 text.
//! - `iTXt`: a keyword, a NUL byte, a compression flag, compression method 0, a language tag
//!   and a translated keyword, each ended by a NUL byte, then UTF-8 text. Flag 1 means the
//!   text is a zlib stream.
//!
//! A keyword has 1 to 79 bytes. [`SOURCES`] maps each source keyword to a [`Format`] and
//! the chunk types that may carry it. Other text chunks, such as `Software`, are ignored.
//! Two chunks that both match a source keyword make the PNG ambiguous, so it is malformed.
//!
//! The walk inflates nothing. [`Source::text`] inflates the source chunk on demand, under
//! an inflation budget that the caller shares with the rest of the file.
//!
//! Limits, each reported as [`ExtractionStatus::BudgetExhausted`]:
//!
//! - at most [`MAX_CHUNKS`] chunks (`png-chunks`);
//! - at most [`MAX_TEXT_CHUNK`] bytes in one text chunk (`png-chunk`);
//! - at most [`MAX_INFLATED`] inflated bytes per file (`png-inflated`).
#![warn(clippy::indexing_slicing, clippy::string_slice)]

use std::io::Read as _;
use std::ops::Range;

use flate2::Crc;
use flate2::read::ZlibDecoder;

use crate::messages::DiagramPhrase;
use crate::sink::{CAP_PNG_CHUNK, CAP_PNG_CHUNKS, CAP_PNG_INFLATED, MAX_INFLATED};
use crate::{BudgetHit, ExtractionStatus, Format};

/// The eight bytes every PNG starts with.
const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
/// Most chunks one PNG may hold, `IEND` included.
pub(crate) const MAX_CHUNKS: usize = 10_000;
/// Most data bytes of one text chunk, before any inflation.
pub(crate) const MAX_TEXT_CHUNK: usize = 16 * 1024 * 1024;
/// Largest chunk length the PNG specification allows.
const MAX_CHUNK_LENGTH: u32 = 0x7FFF_FFFF;
/// Data bytes of an `IHDR` chunk.
const HEADER_LENGTH: usize = 13;
/// Most bytes of a keyword.
const MAX_KEYWORD: usize = 79;

/// A text chunk type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextKind {
    /// `tEXt`.
    Text,
    /// `zTXt`.
    Ztxt,
    /// `iTXt`.
    Itxt,
}

impl TextKind {
    const fn of(chunk_type: [u8; 4]) -> Option<TextKind> {
        match &chunk_type {
            b"tEXt" => Some(TextKind::Text),
            b"zTXt" => Some(TextKind::Ztxt),
            b"iTXt" => Some(TextKind::Itxt),
            _ => None,
        }
    }
}

/// A keyword that marks a diagram source, the format it holds and the chunk types that
/// may carry it.
pub(crate) struct SourceKeyword {
    /// The chunk keyword.
    pub(crate) keyword: &'static [u8],
    /// The format of the source.
    pub(crate) format: Format,
    /// The chunk types the writer of the format uses.
    pub(crate) kinds: &'static [TextKind],
}

/// The source keywords. A chunk that matches a keyword but not one of its types is ignored.
pub(crate) const SOURCES: &[SourceKeyword] = &[
    SourceKeyword {
        keyword: b"mxfile",
        format: Format::DrawioPng,
        kinds: &[TextKind::Text, TextKind::Ztxt, TextKind::Itxt],
    },
    SourceKeyword {
        keyword: b"application/vnd.excalidraw+json",
        format: Format::ExcalidrawPng,
        kinds: &[TextKind::Text],
    },
    SourceKeyword {
        keyword: b"plantuml",
        format: Format::PlantUmlPng,
        kinds: &[TextKind::Text, TextKind::Ztxt, TextKind::Itxt],
    },
];

/// How the text of a chunk is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Body<'a> {
    /// Latin-1 bytes.
    Latin1(&'a [u8]),
    /// A zlib stream of Latin-1 bytes.
    ZlibLatin1(&'a [u8]),
    /// UTF-8 bytes.
    Utf8(&'a [u8]),
    /// A zlib stream of UTF-8 bytes.
    ZlibUtf8(&'a [u8]),
}

/// The text chunk that holds the diagram source of a checked PNG.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Source<'a> {
    /// The format the keyword names.
    pub(crate) format: Format,
    /// The byte range of the chunk data in the file, keyword included.
    pub(crate) span: Range<usize>,
    body: Body<'a>,
}

impl Source<'_> {
    /// The text of the chunk. A compressed chunk is inflated against `inflated_left`, the
    /// bytes the file may still inflate, which this lowers by the inflated size.
    pub(crate) fn text(&self, inflated_left: &mut u64) -> Result<String> {
        match self.body {
            Body::Latin1(bytes) => Ok(latin1(bytes)),
            Body::ZlibLatin1(bytes) => inflate(bytes, inflated_left).map(|b| latin1(&b)),
            Body::Utf8(bytes) => utf8(bytes.to_vec()),
            Body::ZlibUtf8(bytes) => inflate(bytes, inflated_left).and_then(utf8),
        }
    }
}

/// Where the walk is in the run of `IDAT` chunks, which the PNG specification requires to
/// be consecutive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Image {
    /// No `IDAT` chunk yet.
    NotStarted,
    /// The last chunk was an `IDAT`.
    Reading,
    /// Another chunk followed the run of `IDAT` chunks.
    Ended,
}

/// Check a PNG and find its diagram source.
///
/// Return `Ok(None)` for a valid PNG with no source chunk. Every other failure is
/// [`ExtractionStatus::Malformed`] or [`ExtractionStatus::BudgetExhausted`].
pub(crate) fn walk(bytes: &[u8]) -> Result<Option<Source<'_>>, ExtractionStatus> {
    if !bytes.starts_with(SIGNATURE) {
        return Err(malformed(DiagramPhrase::PngSignature));
    }
    let mut at = SIGNATURE.len();
    let mut source: Option<Source<'_>> = None;
    let mut image = Image::NotStarted;
    for index in 0..MAX_CHUNKS {
        let chunk = chunk(bytes, at)?;
        if envelope(index, &chunk, &mut image)? {
            return Ok(source);
        }
        if let Some(found) = text_chunk(&chunk)? {
            if source.is_some() {
                return Err(malformed(DiagramPhrase::PngAmbiguousSource));
            }
            source = Some(found);
        }
        at = chunk.end;
    }
    Err(ExtractionStatus::BudgetExhausted(BudgetHit::new(
        CAP_PNG_CHUNKS,
        MAX_CHUNKS as u64,
    )))
}

/// Check where `chunk`, the chunk at `index`, sits in the PNG envelope, and track the run
/// of `IDAT` chunks in `image`. Return whether the chunk is the `IEND` that ends the walk.
fn envelope(index: usize, chunk: &Chunk<'_>, image: &mut Image) -> Result<bool, ExtractionStatus> {
    let header = &chunk.kind == b"IHDR";
    if (index == 0) != header || (header && chunk.data.len() != HEADER_LENGTH) {
        return Err(malformed(DiagramPhrase::PngHeader));
    }
    match &chunk.kind {
        b"IEND" if !chunk.data.is_empty() => Err(malformed(DiagramPhrase::PngEndData)),
        b"IEND" if *image == Image::NotStarted => Err(malformed(DiagramPhrase::PngNoImage)),
        b"IEND" => Ok(true),
        b"IDAT" if *image == Image::Ended => Err(malformed(DiagramPhrase::PngImageSplit)),
        b"IDAT" => {
            *image = Image::Reading;
            Ok(false)
        }
        _ => {
            if *image == Image::Reading {
                *image = Image::Ended;
            }
            Ok(false)
        }
    }
}

/// One chunk whose length and CRC were checked.
struct Chunk<'a> {
    kind: [u8; 4],
    /// The data range in the file.
    span: Range<usize>,
    data: &'a [u8],
    /// The offset just past the CRC.
    end: usize,
}

/// Read the chunk that starts at `at` and check its CRC.
fn chunk(bytes: &[u8], at: usize) -> Result<Chunk<'_>, ExtractionStatus> {
    let rest = bytes.get(at..).unwrap_or_default();
    if rest.is_empty() {
        return Err(malformed(DiagramPhrase::PngNoEnd));
    }
    let truncated = || malformed(DiagramPhrase::PngTruncated);
    let (length, rest) = rest.split_first_chunk::<4>().ok_or_else(truncated)?;
    let (kind, rest) = rest.split_first_chunk::<4>().ok_or_else(truncated)?;
    let length = u32::from_be_bytes(*length);
    if length > MAX_CHUNK_LENGTH {
        return Err(malformed(DiagramPhrase::PngLength));
    }
    let length = usize::try_from(length).map_err(|_| malformed(DiagramPhrase::PngLength))?;
    let (data, rest) = rest.split_at_checked(length).ok_or_else(truncated)?;
    let (crc, _) = rest.split_first_chunk::<4>().ok_or_else(truncated)?;
    let mut sum = Crc::new();
    sum.update(kind);
    sum.update(data);
    if sum.sum() != u32::from_be_bytes(*crc) {
        return Err(malformed(DiagramPhrase::PngCrc));
    }
    let start = at + 8;
    Ok(Chunk {
        kind: *kind,
        span: start..start + length,
        data,
        end: start + length + 4,
    })
}

/// Parse a text chunk. Return the source it holds, or `None` for any other chunk.
fn text_chunk<'a>(chunk: &Chunk<'a>) -> Result<Option<Source<'a>>, ExtractionStatus> {
    let Some(kind) = TextKind::of(chunk.kind) else {
        return Ok(None);
    };
    if chunk.data.len() > MAX_TEXT_CHUNK {
        return Err(ExtractionStatus::BudgetExhausted(BudgetHit::new(
            CAP_PNG_CHUNK,
            MAX_TEXT_CHUNK as u64,
        )));
    }
    let (keyword, rest) = split_nul(chunk.data, MAX_KEYWORD)
        .filter(|(keyword, _)| !keyword.is_empty())
        .ok_or_else(|| malformed(DiagramPhrase::PngKeyword))?;
    let body = match kind {
        TextKind::Text => Body::Latin1(rest),
        TextKind::Ztxt => match rest.split_first() {
            Some((0, stream)) => Body::ZlibLatin1(stream),
            _ => return Err(malformed(DiagramPhrase::PngCompression)),
        },
        TextKind::Itxt => itxt_body(rest)?,
    };
    let source = SOURCES
        .iter()
        .find(|s| s.keyword == keyword && s.kinds.contains(&kind))
        .map(|s| Source {
            format: s.format,
            span: chunk.span.clone(),
            body,
        });
    Ok(source)
}

/// Parse what follows the keyword of an `iTXt` chunk.
fn itxt_body(rest: &[u8]) -> Result<Body<'_>, ExtractionStatus> {
    let Some((&[flag, method], rest)) = rest.split_first_chunk::<2>() else {
        return Err(malformed(DiagramPhrase::PngTextLayout));
    };
    // The method byte means something only when the flag marks the text as compressed.
    if flag > 1 || (flag == 1 && method != 0) {
        return Err(malformed(DiagramPhrase::PngCompression));
    }
    let (_language, rest) =
        split_nul(rest, rest.len()).ok_or_else(|| malformed(DiagramPhrase::PngTextLayout))?;
    let (_translated, text) =
        split_nul(rest, rest.len()).ok_or_else(|| malformed(DiagramPhrase::PngTextLayout))?;
    Ok(if flag == 1 {
        Body::ZlibUtf8(text)
    } else {
        Body::Utf8(text)
    })
}

/// Split `bytes` at the first NUL byte within its first `max + 1` bytes, dropping the NUL.
fn split_nul(bytes: &[u8], max: usize) -> Option<(&[u8], &[u8])> {
    let nul = bytes.iter().take(max + 1).position(|&b| b == 0)?;
    let (head, tail) = bytes.split_at_checked(nul)?;
    Some((head, tail.get(1..)?))
}

/// The result of a decode, failing with [`DecodeError`] unless another error is named.
pub(crate) type Result<T, E = DecodeError> = std::result::Result<T, E>;

/// Why the text of a source chunk did not decode.
///
/// A variant keeps the decoder error as its source. The caller turns it into the fixed
/// [`ExtractionStatus`] with [`From`], so no source text reaches the public status.
#[derive(Debug, thiserror::Error)]
pub(crate) enum DecodeError {
    /// The zlib stream is corrupt or cut short.
    #[error("{}", DiagramPhrase::PngInvalidCompressed.as_static())]
    Inflate(#[source] std::io::Error),
    /// Bytes follow the end of the zlib stream in the same field.
    #[error("{}", DiagramPhrase::PngInvalidCompressed.as_static())]
    TrailingBytes,
    /// The inflated text passed the inflation budget of the file.
    #[error("{}", DiagramPhrase::BudgetReached.as_static())]
    Budget,
    /// The text of an `iTXt` chunk is not UTF-8.
    #[error("{}", DiagramPhrase::NotUtf8.as_static())]
    NotUtf8(#[source] std::str::Utf8Error),
}

impl From<DecodeError> for ExtractionStatus {
    fn from(error: DecodeError) -> Self {
        match error {
            DecodeError::Inflate(_) | DecodeError::TrailingBytes => {
                malformed(DiagramPhrase::PngInvalidCompressed)
            }
            DecodeError::Budget => {
                ExtractionStatus::BudgetExhausted(BudgetHit::new(CAP_PNG_INFLATED, MAX_INFLATED))
            }
            DecodeError::NotUtf8(_) => malformed(DiagramPhrase::NotUtf8),
        }
    }
}

/// Inflate a zlib stream, reading at most one byte past the budget.
///
/// The stream must fill the whole compressed field: bytes after its end, such as a second
/// stream, make it malformed.
pub(crate) fn inflate(stream: &[u8], inflated_left: &mut u64) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut decoder = ZlibDecoder::new(stream);
    (&mut decoder)
        .take(*inflated_left + 1)
        .read_to_end(&mut out)
        .map_err(DecodeError::Inflate)?;
    let size = u64::try_from(out.len()).map_err(|_| DecodeError::Budget)?;
    *inflated_left = inflated_left.checked_sub(size).ok_or(DecodeError::Budget)?;
    if usize::try_from(decoder.total_in()).ok() != Some(stream.len()) {
        return Err(DecodeError::TrailingBytes);
    }
    Ok(out)
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().copied().map(char::from).collect()
}

/// Read UTF-8 text. The error keeps only the position of the bad byte, not the bytes.
pub(crate) fn utf8(bytes: Vec<u8>) -> Result<String> {
    String::from_utf8(bytes).map_err(|e| DecodeError::NotUtf8(e.utf8_error()))
}

const fn malformed(phrase: DiagramPhrase) -> ExtractionStatus {
    ExtractionStatus::Malformed(phrase.as_static())
}

#[cfg(test)]
mod tests {
    use std::error::Error as _;
    use std::io::Write as _;

    use flate2::Compression;
    use flate2::write::ZlibEncoder;

    use super::*;

    fn zlib(bytes: &[u8]) -> Vec<u8> {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(bytes).unwrap();
        enc.finish().unwrap()
    }

    #[test]
    fn a_corrupt_stream_keeps_the_decoder_error_as_its_source() {
        let error = inflate(b"not a zlib stream", &mut { MAX_INFLATED }).unwrap_err();
        assert!(matches!(error, DecodeError::Inflate(_)), "{error:?}");
        assert!(error.source().is_some());
        assert_eq!(
            ExtractionStatus::from(error),
            ExtractionStatus::Malformed("invalid compressed PNG text")
        );
    }

    #[test]
    fn invalid_utf8_keeps_the_utf8_error_as_its_source() {
        let error = utf8(b"ok\xffok".to_vec()).unwrap_err();
        let source = error
            .source()
            .and_then(|s| s.downcast_ref::<std::str::Utf8Error>());
        assert_eq!(source.map(std::str::Utf8Error::valid_up_to), Some(2));
        assert_eq!(
            ExtractionStatus::from(error),
            ExtractionStatus::Malformed("input is not valid UTF-8")
        );
    }

    #[test]
    fn trailing_bytes_and_the_budget_map_to_their_statuses() {
        let stream = [zlib(b"text"), b"tail".to_vec()].concat();
        let error = inflate(&stream, &mut { MAX_INFLATED }).unwrap_err();
        assert!(matches!(error, DecodeError::TrailingBytes), "{error:?}");
        let error = inflate(&zlib(b"text"), &mut 3).unwrap_err();
        assert_eq!(
            ExtractionStatus::from(error),
            ExtractionStatus::BudgetExhausted(BudgetHit::new("png-inflated", MAX_INFLATED))
        );
    }
}
