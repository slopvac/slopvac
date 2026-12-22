//! Content-Length framing (plugin-protocol.md section 2.1).
//!
//! The codec is `slopvac_plugin`'s, the one copy the SDKs share. This module keeps the host's
//! error type: it renders each framing rule the core names through the host's registry.

use std::io::{self, BufRead};

use slopvac_plugin as wire;
use slopvac_plugin::FramingError;
use slopvac_sanitize::line as esc;
use thiserror::Error;

use crate::messages::host::{self as messages, HostPhrase, HostText};

pub use slopvac_plugin::{
    MAX_HEADER_LINE, MAX_HEADER_LINES, encode_frame, frame_header, write_frame,
};

/// Why a frame could not be read.
#[derive(Debug, Error)]
pub enum FrameError {
    /// The bytes break the framing rules. Fatal for the connection.
    #[error("{}", esc(.0))]
    Framing(String),
    /// The stream failed.
    #[error("{}", messages::frame_read_failed(.0))]
    Io(#[from] io::Error),
}

/// The host's text for a broken framing rule. The core names the rule; the host renders it
/// through its registry, so the diagnostic reads as it did before the core existed.
fn framing_text(rule: FramingError) -> String {
    let phrase = match rule {
        FramingError::HeaderTooLong { max } => return HostText::HeaderTooLong { max }.to_string(),
        FramingError::TooManyHeaders { max } => {
            return HostText::TooManyHeaders { max }.to_string();
        }
        FramingError::BodyTooLong { len, max } => {
            return HostText::BodyTooLong { len, max }.to_string();
        }
        FramingError::EndInHeaderLine => HostPhrase::EndInHeaderLine,
        FramingError::NoCrlf => HostPhrase::NoCrlf,
        FramingError::StrayCrLf => HostPhrase::StrayCrLf,
        FramingError::LengthNotDecimal => HostPhrase::LengthNotDecimal,
        FramingError::LengthLeadingZeros => HostPhrase::LengthLeadingZeros,
        FramingError::LengthOverflow64 => HostPhrase::LengthOverflow64,
        FramingError::LengthOverflowSize => HostPhrase::LengthOverflowSize,
        FramingError::EndInHeaderBlock => HostPhrase::EndInHeaderBlock,
        FramingError::NoColon => HostPhrase::NoColon,
        FramingError::DuplicateLength => HostPhrase::DuplicateLength,
        FramingError::MissingLength => HostPhrase::MissingLength,
        FramingError::EndInBody => HostPhrase::EndInBody,
        other => return other.to_string(),
    };
    phrase.as_static().to_owned()
}

impl From<wire::FrameError> for FrameError {
    fn from(e: wire::FrameError) -> Self {
        match e {
            wire::FrameError::Framing(rule) => Self::Framing(framing_text(rule)),
            wire::FrameError::Io(e) => Self::Io(e),
            other => Self::Framing(other.to_string()),
        }
    }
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
/// A limit that changes while the reader waits for the next frame (the
/// `initialize` negotiation) applies to the frame that arrives afterwards.
///
/// # Errors
/// As [`read_frame`].
pub fn read_frame_with<R: BufRead>(
    r: &mut R,
    max_body: &dyn Fn() -> usize,
) -> Result<Option<Vec<u8>>, FrameError> {
    Ok(wire::read_frame_with(r, max_body)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(bytes: &[u8], max: usize) -> Result<Option<Vec<u8>>, FrameError> {
        read_frame(&mut io::BufReader::new(bytes), max)
    }

    fn is_framing(r: &Result<Option<Vec<u8>>, FrameError>) -> bool {
        matches!(r, Err(FrameError::Framing(_)))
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
        let r = read(b"Content-Length: 5\r\n\r\n", 4);
        match r {
            Err(FrameError::Framing(m)) => assert!(m.contains("exceeds the limit"), "{m}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn bad_content_length_values() {
        let cases: &[&[u8]] = &[
            b"Content-Length: -1\r\n\r\n",
            b"Content-Length: +1\r\n\r\n",
            b"Content-Length: 0x10\r\n\r\n",
            b"Content-Length: 01\r\n\r\n",
            b"Content-Length: \r\n\r\n",
            b"Content-Length: 18446744073709551616\r\n\r\n",
            b"Content-Length: 99999999999999999999999\r\n\r\n",
            b"Content-Length: 2\r\nContent-Length: 2\r\n\r\n{}",
            b"Content-Length: 2\r\nContent-Length: 3\r\n\r\n{}",
            b"Content-Type: x\r\n\r\n{}",
        ];
        for case in cases {
            assert!(
                is_framing(&read(case, 1 << 20)),
                "{}",
                String::from_utf8_lossy(case)
            );
        }
    }

    #[test]
    fn length_over_u32_with_small_limit_is_refused_before_allocating() {
        // 4294967296 fits in usize on 64-bit hosts and must still hit the limit.
        assert!(is_framing(&read(
            b"Content-Length: 4294967296\r\n\r\n",
            16 * 1024 * 1024
        )));
    }

    #[test]
    fn length_zero_is_valid() {
        assert_eq!(
            read(b"Content-Length: 0\r\n\r\n", 10).unwrap().unwrap(),
            b""
        );
    }

    #[test]
    fn a_header_line_without_a_colon_is_a_framing_error() {
        assert!(is_framing(&read(
            b"Content-Length: 2\r\nContent-Type\r\n\r\n{}",
            10
        )));
    }

    #[test]
    fn bare_newline_is_a_framing_error() {
        assert!(is_framing(&read(b"Content-Length: 2\n\n{}", 10)));
    }

    #[test]
    fn long_header_line_is_a_framing_error() {
        let mut v = b"X: ".to_vec();
        v.extend(std::iter::repeat_n(b'a', 2000));
        v.extend_from_slice(b"\r\nContent-Length: 0\r\n\r\n");
        assert!(is_framing(&read(&v, 10)));
    }

    #[test]
    fn nine_header_lines_fail_and_eight_pass() {
        let mut ok = "X: a\r\n".repeat(7);
        ok.push_str("Content-Length: 0\r\n\r\n");
        assert!(read(ok.as_bytes(), 10).is_ok());
        let bad = format!("X7: a\r\n{ok}");
        assert!(is_framing(&read(bad.as_bytes(), 10)));
    }

    #[test]
    fn stray_text_before_a_frame_is_a_framing_error() {
        assert!(is_framing(&read(
            b"hello world\r\nContent-Length: 0\r\n\r\n",
            10
        )));
    }

    #[test]
    fn truncated_body_is_a_framing_error() {
        assert!(is_framing(&read(b"Content-Length: 10\r\n\r\nabc", 100)));
    }
}
