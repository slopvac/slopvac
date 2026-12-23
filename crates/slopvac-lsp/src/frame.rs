//! Bounded LSP framing for standard input.
//!
//! `lsp-server` 0.10 reads a frame with an unbounded `read_line` for each header and a
//! `buf.resize(size, 0)` of the claimed `Content-Length` before it reads a body byte
//! (`msg.rs`, `read_msg_text`), so a 28-byte frame can make the process allocate gigabytes
//! or panic with `capacity overflow`. [`read_message`] bounds every read first.
//!
//! The caps: a header line is at most [`MAX_HEADER_LINE`] bytes with its `\r\n`, a frame
//! has at most [`MAX_HEADERS`] header lines, and the body is at most [`MAX_FRAME_BYTES`],
//! which is the 64 MiB document cap of `docs/design/0003-release-validation.md` and room for the envelope. The body
//! buffer grows with the bytes that arrive, never with the bytes the header claims.
//!
//! The body is also bounded by what it decodes to. `serde_json` builds a `Value` for each
//! element, so a 64 MiB body of `0,0,0,` becomes about 32M values and about 2 GiB. Before it
//! decodes, [`read_message`] counts the separators and container openings outside strings
//! and refuses the frame once the count exceeds [`MAX_BODY_VALUES`]; a count of exactly
//! [`MAX_BODY_VALUES`] passes. The two limits are separate and a body must meet both. Text
//! inside strings adds nothing to the count, but the whole encoded body, envelope and
//! escapes included, must still fit the [`MAX_FRAME_BYTES`] wire cap.
//!
//! A [`FrameError`] names a kind and carries no client bytes.

#[cfg(test)]
mod tests;

use std::io::{self, BufRead, Read};

use lsp_server::Message;

/// The longest header line, `\r\n` included.
pub const MAX_HEADER_LINE: usize = 8 * 1024;

/// The body is read and its buffer grown this many bytes at a time.
pub const BODY_CHUNK: usize = 64 * 1024;

/// The most header lines in one frame.
pub const MAX_HEADERS: usize = 32;

/// The room that a frame keeps for its JSON envelope (method, uri, version) around a document.
pub const ENVELOPE_BYTES: u64 = 1024 * 1024;

/// The largest body a frame may claim: the document cap, [`slopvac_fs::MAX_DOCUMENT_BYTES`],
/// and the envelope that wraps it. A `didOpen` that holds a document of the cap does not fit a
/// frame of the cap alone, and a frame that is refused ends the session, so the server reads a
/// document of one byte over the cap and answers it with `document-too-large`.
pub const MAX_FRAME_BYTES: u64 = slopvac_fs::MAX_DOCUMENT_BYTES + ENVELOPE_BYTES;

/// The most separators (`,`) and container openings (`[`, `{`) a body may hold outside
/// strings. Each stands for at most two decoded values, so this bounds the number of values
/// the decode builds. It is a structural limit, not a byte ceiling: a large escaped string
/// is not counted, and while it decodes `serde_json`'s scratch buffer, Serde's intermediate
/// string and the final `Value::String` can coexist. The wire limit, [`MAX_FRAME_BYTES`],
/// still caps the whole body. A real message holds a few hundred counted bytes.
pub const MAX_BODY_VALUES: usize = 1 << 20;

/// Why a frame could not be read. It names the kind only, because the bytes belong to the
/// client and can hold document text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    /// A header line is longer than [`MAX_HEADER_LINE`].
    #[error("header line too long")]
    HeaderTooLong,
    /// The frame has more than [`MAX_HEADERS`] header lines.
    #[error("too many headers")]
    TooManyHeaders,
    /// A header line does not end in `\r\n` or has no `name: value` shape.
    #[error("malformed header")]
    BadHeader,
    /// The frame has no `Content-Length`.
    #[error("missing Content-Length")]
    NoContentLength,
    /// `Content-Length` is repeated, empty, signed or not a decimal number.
    #[error("invalid Content-Length")]
    BadContentLength,
    /// `Content-Length` is above [`MAX_FRAME_BYTES`].
    #[error("frame too large")]
    TooLarge,
    /// The body holds more than [`MAX_BODY_VALUES`] separators and containers outside strings.
    #[error("frame body has too many values")]
    TooManyValues,
    /// The body buffer could not be reserved.
    #[error("frame buffer unavailable")]
    OutOfMemory,
    /// The input ended inside the body.
    #[error("frame body ended early")]
    ShortBody,
    /// The body is not a JSON-RPC message.
    #[error("frame body is not a message")]
    BadJson,
    /// Reading failed, or the input ended inside the headers.
    #[error("read failed: {0}")]
    Io(io::ErrorKind),
}

impl FrameError {
    /// The [`io::ErrorKind`] that names this error to the user: `UnexpectedEof` for input
    /// that ends early, the reader's own kind for a failed read, and `InvalidData` for a
    /// frame that breaks a cap or the framing. It matches what `lsp-server` reported, so
    /// `lsp-io-failed` keeps its wording.
    #[must_use]
    pub fn io_kind(self) -> io::ErrorKind {
        match self {
            Self::ShortBody => io::ErrorKind::UnexpectedEof,
            Self::OutOfMemory => io::ErrorKind::OutOfMemory,
            Self::Io(kind) => kind,
            _ => io::ErrorKind::InvalidData,
        }
    }
}

/// Read one message. `Ok(None)` means the input ended before the first header byte.
///
/// # Errors
///
/// A [`FrameError`] when a header or the body breaks a cap or the framing, or when reading
/// fails. Nothing is allocated for a body the headers refuse.
pub fn read_message<R: BufRead + ?Sized>(reader: &mut R) -> Result<Option<Message>, FrameError> {
    let Some(length) = read_headers(reader)? else {
        return Ok(None);
    };
    let body = read_body(reader, length)?;
    check_values(&body)?;
    serde_json::from_slice(&body)
        .map(Some)
        .map_err(|_| FrameError::BadJson)
}

/// Refuse a body that would decode to more than a bounded number of values. It is one pass
/// over the bytes that tracks strings and their escapes, and it stops at the first byte over
/// [`MAX_BODY_VALUES`]. A body that is not valid JSON reaches the decoder only if it passes
/// this count, and then fails to decode.
fn check_values(body: &[u8]) -> Result<(), FrameError> {
    let mut values = 0_usize;
    let mut in_string = false;
    let mut escaped = false;
    for &byte in body {
        if in_string {
            match (escaped, byte) {
                (true, _) => escaped = false,
                (false, b'\\') => escaped = true,
                (false, b'"') => in_string = false,
                _ => {}
            }
        } else {
            match byte {
                b'"' => in_string = true,
                b',' | b'[' | b'{' => {
                    values += 1;
                    if values > MAX_BODY_VALUES {
                        return Err(FrameError::TooManyValues);
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Read exactly `length` body bytes. `length` is already at most [`MAX_FRAME_BYTES`].
///
/// The buffer grows by at most [`BODY_CHUNK`] bytes, and only after the previous chunk
/// arrived, so an empty body behind a large claim costs one chunk. It does not use
/// `Read::read_to_end`: std's `default_read_to_end` reserves before it learns of the end of
/// input, and `Take` does not cap that reservation, so a body that fills a 64 MiB claim can
/// reserve twice the claim. `try_reserve_exact` asks for no more than the bytes still owed,
/// so the capacity never passes `length`, and a failed reservation is an error, not an abort.
fn read_body<R: BufRead + ?Sized>(reader: &mut R, length: u64) -> Result<Vec<u8>, FrameError> {
    let length = usize::try_from(length).map_err(|_| FrameError::TooLarge)?;
    let mut body: Vec<u8> = Vec::new();
    while body.len() < length {
        let start = body.len();
        let step = BODY_CHUNK.min(length - start);
        body.try_reserve_exact(step)
            .map_err(|_| FrameError::OutOfMemory)?;
        body.resize(start + step, 0);
        let read = loop {
            match reader.read(&mut body[start..]) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(FrameError::Io(e.kind())),
                Ok(n) => break n,
            }
        };
        body.truncate(start + read);
        if read == 0 {
            return Err(FrameError::ShortBody);
        }
    }
    Ok(body)
}

/// Read the header block and return the body length, or `None` at a clean end of input.
fn read_headers<R: BufRead + ?Sized>(reader: &mut R) -> Result<Option<u64>, FrameError> {
    let mut length = None;
    let mut lines = 0_usize;
    let mut line = Vec::new();
    loop {
        line.clear();
        // One byte over the cap tells a line that is too long from one that fits.
        let read = reader
            .take(MAX_HEADER_LINE as u64 + 1)
            .read_until(b'\n', &mut line)
            .map_err(|e| FrameError::Io(e.kind()))?;
        if read == 0 {
            return if lines == 0 {
                Ok(None)
            } else {
                Err(FrameError::Io(io::ErrorKind::UnexpectedEof))
            };
        }
        if line.last() != Some(&b'\n') {
            return Err(if line.len() > MAX_HEADER_LINE {
                FrameError::HeaderTooLong
            } else {
                FrameError::Io(io::ErrorKind::UnexpectedEof)
            });
        }
        if line.len() > MAX_HEADER_LINE {
            return Err(FrameError::HeaderTooLong);
        }
        let Some(text) = line.strip_suffix(b"\r\n") else {
            return Err(FrameError::BadHeader);
        };
        if text.is_empty() {
            return length.ok_or(FrameError::NoContentLength).map(Some);
        }
        lines += 1;
        if lines > MAX_HEADERS {
            return Err(FrameError::TooManyHeaders);
        }
        let (name, value) = split_header(text)?;
        if name.eq_ignore_ascii_case(b"content-length") {
            if length.is_some() {
                return Err(FrameError::BadContentLength);
            }
            let size = parse_length(value)?;
            if size > MAX_FRAME_BYTES {
                return Err(FrameError::TooLarge);
            }
            length = Some(size);
        }
    }
}

/// Split `name: value` after the shape of an HTTP header field (RFC 9110 section 5): a
/// non-empty `token` name, a colon directly after it, then visible ASCII, spaces and tabs.
/// Any control byte, including CR, LF and NUL, and any non-ASCII byte is refused, so a
/// value never carries bytes `lsp-server`'s UTF-8 `read_line` would have refused.
fn split_header(text: &[u8]) -> Result<(&[u8], &[u8]), FrameError> {
    let name_len = text.iter().take_while(|&&b| is_tchar(b)).count();
    if name_len == 0 || text.get(name_len) != Some(&b':') {
        return Err(FrameError::BadHeader);
    }
    let (name, rest) = text.split_at(name_len);
    let value = &rest[1..];
    if !value
        .iter()
        .all(|&b| b == b' ' || b == b'\t' || b.is_ascii_graphic())
    {
        return Err(FrameError::BadHeader);
    }
    Ok((name, value))
}

/// An RFC 9110 `tchar`: a letter, a digit or one of ``!#$%&'*+-.^_`|~``.
fn is_tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

/// A decimal `Content-Length` value: digits only, with optional spaces around them.
fn parse_length(value: &[u8]) -> Result<u64, FrameError> {
    let digits = value.trim_ascii();
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return Err(FrameError::BadContentLength);
    }
    // A number too long for `u64` is a malformed length, not a large one.
    std::str::from_utf8(digits)
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or(FrameError::BadContentLength)
}
