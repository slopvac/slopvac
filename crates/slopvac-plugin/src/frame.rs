//! Content-Length framing (plugin-protocol.md section 2.1).
//!
//! The reader is bounded and incremental: it takes one header line at a time from a
//! [`BufRead`], checks `Content-Length` against the limit before it allocates, and reads the
//! body only then. A stream that ends between frames is end of input; one that ends inside a
//! frame is a framing error.

use std::io::{self, BufRead, Read, Write};

use thiserror::Error;

/// Longest header line, without its line ending.
pub const MAX_HEADER_LINE: usize = 1024;
/// Most header lines in one block.
pub const MAX_HEADER_LINES: usize = 8;

/// Which framing rule the bytes break. It names the rule and the numbers only, never bytes of
/// the stream, because a frame can hold document text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum FramingError {
    /// The stream ended inside a header line.
    #[error("stream ended inside a header line")]
    EndInHeaderLine,
    /// A header line is longer than `max` bytes.
    #[error("header line over {max} bytes")]
    HeaderTooLong {
        /// The limit, [`MAX_HEADER_LINE`].
        max: usize,
    },
    /// A header line does not end in `\r\n`.
    #[error("header line without CRLF")]
    NoCrlf,
    /// A header line holds a CR or LF before its end.
    #[error("stray CR or LF in a header line")]
    StrayCrLf,
    /// `Content-Length` is not a decimal number.
    #[error("Content-Length not decimal")]
    LengthNotDecimal,
    /// `Content-Length` has leading zeros.
    #[error("Content-Length has leading zeros")]
    LengthLeadingZeros,
    /// `Content-Length` overflows 64 bits.
    #[error("Content-Length overflows u64")]
    LengthOverflow64,
    /// `Content-Length` overflows the platform size type.
    #[error("Content-Length overflows usize")]
    LengthOverflowSize,
    /// The stream ended inside a header block.
    #[error("stream ended inside a header block")]
    EndInHeaderBlock,
    /// The header block has more than `max` lines.
    #[error("more than {max} header lines")]
    TooManyHeaders {
        /// The limit, [`MAX_HEADER_LINES`].
        max: usize,
    },
    /// A header line has no colon.
    #[error("header line without a colon")]
    NoColon,
    /// `Content-Length` appears twice.
    #[error("duplicate Content-Length")]
    DuplicateLength,
    /// No `Content-Length` header.
    #[error("missing Content-Length")]
    MissingLength,
    /// The body is longer than the limit.
    #[error("body of {len} bytes over the limit of {max}")]
    BodyTooLong {
        /// The declared body length.
        len: usize,
        /// The limit it broke.
        max: usize,
    },
    /// The stream ended inside the body.
    #[error("stream ended inside a body")]
    EndInBody,
}

/// Why a frame could not be read.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum FrameError {
    /// The bytes break the framing rules. Fatal for the connection.
    #[error(transparent)]
    Framing(#[from] FramingError),
    /// The stream failed.
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Read one header line. `Ok(None)` is end of stream before any byte.
fn read_line<R: BufRead>(r: &mut R) -> Result<Option<Vec<u8>>, FrameError> {
    let mut line: Vec<u8> = Vec::new();
    loop {
        let buf = r.fill_buf()?;
        if buf.is_empty() {
            if line.is_empty() {
                return Ok(None);
            }
            return Err(FramingError::EndInHeaderLine.into());
        }
        let (take, found) = match buf.iter().position(|&b| b == b'\n') {
            Some(i) => (i + 1, true),
            None => (buf.len(), false),
        };
        // The line ending adds two bytes beyond the content limit.
        if line.len() + take > MAX_HEADER_LINE + 2 {
            return Err(FramingError::HeaderTooLong {
                max: MAX_HEADER_LINE,
            }
            .into());
        }
        line.extend_from_slice(buf.get(..take).unwrap_or(buf));
        r.consume(take);
        if found {
            break;
        }
    }
    let Some(content) = line.strip_suffix(b"\r\n") else {
        return Err(FramingError::NoCrlf.into());
    };
    if content.contains(&b'\r') || content.contains(&b'\n') {
        return Err(FramingError::StrayCrLf.into());
    }
    let len = content.len();
    line.truncate(len);
    Ok(Some(line))
}

/// Parse a `Content-Length` value with checked arithmetic.
fn parse_length(value: &[u8]) -> Result<usize, FramingError> {
    if value.is_empty() || !value.iter().all(u8::is_ascii_digit) {
        return Err(FramingError::LengthNotDecimal);
    }
    if value.len() > 1 && value.first() == Some(&b'0') {
        return Err(FramingError::LengthLeadingZeros);
    }
    let mut n: u64 = 0;
    for &d in value {
        n = n
            .checked_mul(10)
            .and_then(|n| n.checked_add(u64::from(d - b'0')))
            .ok_or(FramingError::LengthOverflow64)?;
    }
    usize::try_from(n).map_err(|_| FramingError::LengthOverflowSize)
}

/// Read one frame body, or `None` at a clean end of stream.
///
/// `max_body` is checked before any body byte is read or buffer allocated.
///
/// # Errors
/// [`FrameError::Framing`] for any rule violation, [`FrameError::Io`] for a stream failure.
pub fn read_frame<R: BufRead>(r: &mut R, max_body: usize) -> Result<Option<Vec<u8>>, FrameError> {
    read_frame_with(r, &|| max_body)
}

/// Like [`read_frame`], but asks for the limit once the header block is in.
///
/// A limit that changes while the reader waits for the next frame (the `initialize`
/// negotiation) applies to the frame that arrives afterwards.
///
/// # Errors
/// As [`read_frame`].
pub fn read_frame_with<R: BufRead>(
    r: &mut R,
    max_body: &dyn Fn() -> usize,
) -> Result<Option<Vec<u8>>, FrameError> {
    let mut length: Option<usize> = None;
    let mut lines = 0;
    let mut first = true;
    loop {
        let Some(line) = read_line(r)? else {
            return if first {
                Ok(None)
            } else {
                Err(FramingError::EndInHeaderBlock.into())
            };
        };
        first = false;
        if line.is_empty() {
            break;
        }
        lines += 1;
        if lines > MAX_HEADER_LINES {
            return Err(FramingError::TooManyHeaders {
                max: MAX_HEADER_LINES,
            }
            .into());
        }
        let Some(colon) = line.iter().position(|&b| b == b':') else {
            return Err(FramingError::NoColon.into());
        };
        let (name, value) = line.split_at(colon);
        let value = value.get(1..).unwrap_or_default();
        if name.eq_ignore_ascii_case(b"content-length") {
            if length.is_some() {
                return Err(FramingError::DuplicateLength.into());
            }
            length = Some(parse_length(value.trim_ascii())?);
        }
    }
    let len = length.ok_or(FramingError::MissingLength)?;
    let max_body = max_body();
    if len > max_body {
        return Err(FramingError::BodyTooLong { len, max: max_body }.into());
    }
    let mut body = Vec::new();
    let got = r.take(len as u64).read_to_end(&mut body)?;
    if got < len {
        return Err(FramingError::EndInBody.into());
    }
    Ok(Some(body))
}

/// The header of a frame whose body has `len` bytes.
#[must_use]
pub fn frame_header(len: usize) -> Vec<u8> {
    // ast-grep-ignore: user-text-literal
    format!("Content-Length: {len}\r\n\r\n").into_bytes()
}

/// Encode one frame.
#[must_use]
pub fn encode_frame(body: &[u8]) -> Vec<u8> {
    let mut out = frame_header(body.len());
    out.extend_from_slice(body);
    out
}

/// Write one frame and flush.
///
/// # Errors
/// Any write error.
pub fn write_frame<W: Write>(w: &mut W, body: &[u8]) -> io::Result<()> {
    w.write_all(&encode_frame(body))?;
    w.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(bytes: &[u8], max: usize) -> Result<Option<Vec<u8>>, FrameError> {
        read_frame(&mut io::BufReader::new(bytes), max)
    }

    fn framing(r: Result<Option<Vec<u8>>, FrameError>) -> Option<FramingError> {
        match r.err()? {
            FrameError::Framing(e) => Some(e),
            _ => None,
        }
    }

    #[test]
    fn round_trips_a_body() {
        let framed = encode_frame(b"{\"a\":1}");
        assert_eq!(read(&framed, 100).unwrap().unwrap(), b"{\"a\":1}");
    }

    #[test]
    fn clean_end_of_stream_is_none() {
        assert!(read(b"", 10).unwrap().is_none());
    }

    #[test]
    fn extra_headers_and_case_are_accepted() {
        let r = read(b"content-length:  2\r\nContent-Type: x\r\n\r\n{}", 10).unwrap();
        assert_eq!(r.unwrap(), b"{}");
    }

    #[test]
    fn body_at_limit_passes_and_one_more_fails_before_reading() {
        assert!(read(b"Content-Length: 4\r\n\r\nabcd", 4).is_ok());
        // The body is absent: the error must come from the length check alone.
        assert_eq!(
            framing(read(b"Content-Length: 5\r\n\r\n", 4)),
            Some(FramingError::BodyTooLong { len: 5, max: 4 })
        );
    }

    #[rstest::rstest]
    #[case(b"Content-Length: -1\r\n\r\n", FramingError::LengthNotDecimal)]
    #[case(b"Content-Length: +1\r\n\r\n", FramingError::LengthNotDecimal)]
    #[case(b"Content-Length: 0x10\r\n\r\n", FramingError::LengthNotDecimal)]
    #[case(b"Content-Length: 01\r\n\r\n", FramingError::LengthLeadingZeros)]
    #[case(b"Content-Length: \r\n\r\n", FramingError::LengthNotDecimal)]
    #[case(
        b"Content-Length: 18446744073709551616\r\n\r\n",
        FramingError::LengthOverflow64
    )]
    #[case(
        b"Content-Length: 2\r\nContent-Length: 2\r\n\r\n{}",
        FramingError::DuplicateLength
    )]
    #[case(b"Content-Type: x\r\n\r\n{}", FramingError::MissingLength)]
    #[case(b"Content-Length: 2\r\nContent-Type\r\n\r\n{}", FramingError::NoColon)]
    #[case(b"Content-Length: 2\n\n{}", FramingError::NoCrlf)]
    #[case(b"Content-Length: 2\r\r\n\r\n{}", FramingError::StrayCrLf)]
    #[case(b"Content-Length: 10\r\n\r\nabc", FramingError::EndInBody)]
    #[case(b"Content-Length: 10\r\n", FramingError::EndInHeaderBlock)]
    #[case(b"Content-Length: 10", FramingError::EndInHeaderLine)]
    fn each_broken_rule_has_its_kind(#[case] bytes: &[u8], #[case] want: FramingError) {
        assert_eq!(framing(read(bytes, 1 << 20)), Some(want));
    }

    #[test]
    fn length_over_u32_with_small_limit_is_refused_before_allocating() {
        assert_eq!(
            framing(read(
                b"Content-Length: 4294967296\r\n\r\n",
                16 * 1024 * 1024
            )),
            Some(FramingError::BodyTooLong {
                len: 4_294_967_296,
                max: 16 * 1024 * 1024
            })
        );
    }

    #[test]
    fn long_header_line_and_nine_header_lines_fail() {
        let mut v = b"X: ".to_vec();
        v.extend(std::iter::repeat_n(b'a', 2000));
        v.extend_from_slice(b"\r\nContent-Length: 0\r\n\r\n");
        assert_eq!(
            framing(read(&v, 10)),
            Some(FramingError::HeaderTooLong {
                max: MAX_HEADER_LINE
            })
        );
        let mut ok = "X: a\r\n".repeat(7);
        ok.push_str("Content-Length: 0\r\n\r\n");
        assert!(read(ok.as_bytes(), 10).is_ok());
        let bad = format!("X7: a\r\n{ok}");
        assert_eq!(
            framing(read(bad.as_bytes(), 10)),
            Some(FramingError::TooManyHeaders {
                max: MAX_HEADER_LINES
            })
        );
    }

    /// Raises the limit once the reader has consumed the first header line, so a reader that
    /// asked for the limit before the header block sees the old one.
    struct RaiseAfterFirstLine<'a> {
        data: &'a [u8],
        pos: usize,
        first_line: usize,
        limit: &'a std::cell::Cell<usize>,
    }

    impl io::Read for RaiseAfterFirstLine<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = io::BufRead::fill_buf(self)?.len().min(buf.len());
            buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
            io::BufRead::consume(self, n);
            Ok(n)
        }
    }

    impl io::BufRead for RaiseAfterFirstLine<'_> {
        fn fill_buf(&mut self) -> io::Result<&[u8]> {
            // One byte at a time, so the reader consumes the header line by line.
            Ok(&self.data[self.pos..(self.pos + 1).min(self.data.len())])
        }

        fn consume(&mut self, n: usize) {
            self.pos += n;
            if self.pos >= self.first_line {
                self.limit.set(100);
            }
        }
    }

    #[test]
    fn the_limit_is_read_after_the_header_block() {
        let stream = encode_frame(&[b' '; 100]);
        let limit = std::cell::Cell::new(10);
        let mut r = RaiseAfterFirstLine {
            first_line: b"Content-Length: 100\r\n".len(),
            data: &stream,
            pos: 0,
            limit: &limit,
        };
        let body = read_frame_with(&mut r, &|| limit.get()).unwrap();
        assert_eq!(body.map(|b| b.len()), Some(100));
    }
}
