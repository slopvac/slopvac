//! Limits of the plugin protocol and the lock format, pinned as literals, and a reader that
//! counts what a parser takes from it.
//!
//! The `lockfile` and `plugin_frame` targets compare the code under test with these values and
//! messages, never with what the code under test says about itself. A refusal that every
//! input got, or a cap that moved, then fails the target. Unit tests pin each literal to the
//! constant of the crate, so a change of the limit shows as a failing test and not as a quiet
//! change of the oracle.

use std::io::{self, BufRead, Read};

use slopvac_plugins::frame::{FrameError, read_frame};
use slopvac_plugins::lock::LockError;

/// The lockfile cap, 1 MiB: `docs/contract/policies.md:224` (the lockfile row) and
/// `docs/design/0003-release-validation.md:315`.
pub const LOCK_MAX_BYTES: usize = 1_048_576;

/// The plugin frame body cap, 16 MiB (16777216): `docs/contract/plugin-protocol.md:45`
/// (`maxMessageBytes`) and `docs/contract/policies.md:283`.
pub const FRAME_MAX_BYTES: usize = 16_777_216;

/// Fail unless the limits that the shipped crate defaults to are the literals of this module.
/// The campaigns pass the literals, so a changed default is otherwise never exercised. The
/// check runs once per process, on the first input.
///
/// # Panics
/// When the shipped frame limit (`HostConfig::default().max_message_bytes`) or lock cap
/// (`MAX_LOCK_BYTES`) is not the contract value.
pub fn check_pins() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        assert_eq!(
            slopvac_plugins::host::HostConfig::default().max_message_bytes,
            FRAME_MAX_BYTES,
            "the shipped frame limit drifted from the 16 MiB contract"
        );
        assert_eq!(
            slopvac_plugins::lock::MAX_LOCK_BYTES,
            LOCK_MAX_BYTES,
            "the shipped lockfile cap drifted from the 1 MiB contract"
        );
    });
}

/// The refusal of a lock text over the cap: a whole-file error with the contract's cap.
#[must_use]
pub fn lock_too_large() -> LockError {
    LockError {
        pointer: String::new(),
        message: format!("larger than {LOCK_MAX_BYTES} bytes"),
    }
}

/// The framing error of a header that claims `len` bytes, over the cap.
#[must_use]
pub fn body_too_long(len: usize) -> String {
    format!("body of {len} bytes exceeds the limit of {FRAME_MAX_BYTES}")
}

/// The framing error of a body that ends early.
pub const END_IN_BODY: &str = "stream ended inside a body";

/// A reader over bytes that records how far a parser has taken them.
#[derive(Debug)]
pub struct Counting<'a> {
    data: &'a [u8],
    taken: usize,
}

impl<'a> Counting<'a> {
    /// A reader over `data`, with nothing taken.
    #[must_use]
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, taken: 0 }
    }

    /// The number of bytes consumed so far.
    #[must_use]
    pub fn taken(&self) -> usize {
        self.taken
    }
}

impl Read for Counting<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let rest = &self.data[self.taken..];
        let n = rest.len().min(out.len());
        out[..n].copy_from_slice(&rest[..n]);
        self.taken += n;
        Ok(n)
    }
}

impl BufRead for Counting<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        Ok(&self.data[self.taken..])
    }

    fn consume(&mut self, amt: usize) {
        self.taken = (self.taken + amt).min(self.data.len());
    }
}

/// The header of a frame that claims `len` body bytes.
#[must_use]
pub fn header(len: usize) -> Vec<u8> {
    format!("Content-Length: {len}\r\n\r\n").into_bytes()
}

/// Read a header that claims `FRAME_MAX_BYTES + over` bytes, followed by a few body bytes that a
/// reader could take. Panics unless the contract holds:
///
/// - `over == 0`: the claim passes the size check, and the body that is missing is the only
///   refusal, `stream ended inside a body`;
/// - `over > 0`: the refusal is a framing error that names the claim and the cap, and no body
///   byte was read.
pub fn check_frame_claim(over: usize) {
    let claim = FRAME_MAX_BYTES + over;
    let head = header(claim);
    let mut bytes = head.clone();
    // Body bytes that exist, so a reader that took them would show it. At the cap the body is
    // missing, so nothing follows.
    if over > 0 {
        bytes.extend_from_slice(&[b'x'; 64]);
    }
    let mut reader = Counting::new(&bytes);
    let err = read_frame(&mut reader, FRAME_MAX_BYTES).expect_err("the claim is refused");
    let FrameError::Framing(msg) = err else {
        panic!("a claim of {claim} bytes is a framing error, not {err:?}");
    };
    if over == 0 {
        assert_eq!(msg, END_IN_BODY);
    } else {
        assert_eq!(msg, body_too_long(claim));
    }
    assert_eq!(
        reader.taken(),
        head.len(),
        "a body byte was read for a claim of {claim}"
    );
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use slopvac_plugins::host::HostConfig;
    use slopvac_plugins::lock::{Lockfile, MAX_LOCK_BYTES};

    use super::*;

    #[test]
    fn the_pinned_limits_are_the_limits_of_the_crate() {
        assert_eq!(LOCK_MAX_BYTES, MAX_LOCK_BYTES);
        assert_eq!(FRAME_MAX_BYTES, HostConfig::default().max_message_bytes);
    }

    #[test]
    fn the_pins_hold_for_the_shipped_defaults() {
        check_pins();
        check_pins();
    }

    #[test]
    fn a_claim_over_the_cap_is_refused_before_a_body_byte() {
        check_frame_claim(1);
        check_frame_claim(2);
        check_frame_claim(1 << 32);
    }

    #[test]
    fn a_claim_at_the_cap_passes_the_size_check() {
        check_frame_claim(0);
        let mut bytes = header(FRAME_MAX_BYTES);
        bytes.resize(bytes.len() + FRAME_MAX_BYTES, b'x');
        let body = read_frame(&mut Cursor::new(bytes), FRAME_MAX_BYTES)
            .expect("a body at the cap is read")
            .expect("a frame");
        assert_eq!(body.len(), FRAME_MAX_BYTES);
    }

    #[test]
    fn the_counter_sees_a_body_that_is_read() {
        // With a larger limit the same claim is read, and the counter shows it.
        let head = header(FRAME_MAX_BYTES + 1);
        let mut bytes = head.clone();
        bytes.extend_from_slice(&[b'x'; 64]);
        let mut reader = Counting::new(&bytes);
        assert!(read_frame(&mut reader, FRAME_MAX_BYTES + 1).is_err());
        assert_eq!(reader.taken(), head.len() + 64);
    }

    #[test]
    fn a_lock_at_the_cap_parses_and_one_byte_over_does_not() {
        let base = "schema_version = 3\nplugins = []\n";
        let at = format!("{base}{}", " ".repeat(LOCK_MAX_BYTES - base.len()));
        assert_eq!(at.len(), LOCK_MAX_BYTES);
        assert!(Lockfile::parse(&at).is_ok(), "{:?}", Lockfile::parse(&at));
        let over = format!("{at} ");
        assert_eq!(Lockfile::parse(&over), Err(lock_too_large()));
    }
}
