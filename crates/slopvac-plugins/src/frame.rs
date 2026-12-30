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
    fn length_zero_is_valid() {
        assert_eq!(
            read(b"Content-Length: 0\r\n\r\n", 10).unwrap().unwrap(),
            b""
        );
    }
}
