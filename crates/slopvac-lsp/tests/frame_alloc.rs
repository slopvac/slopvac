//! Allocation bounds of the LSP frame reader, measured with a counting global allocator.
//!
//! A hostile `Content-Length` must not reserve what it claims, and a body that really
//! arrives must not reserve more than its length. The source below samples the live bytes
//! each time the framer asks it for input, which is right after the framer reserved a
//! buffer, so the highest sample is the peak of the read. The allocator counts every
//! thread, so the tests of this binary run one at a time.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]
#![allow(
    clippy::print_stderr,
    reason = "test code: the measured numbers go to the test log"
)]

use std::alloc::System;
use std::io::{self, BufRead, Read};
use std::sync::{Mutex, MutexGuard, PoisonError};

use cap::Cap;
use slopvac_lsp::FrameError;
use slopvac_lsp::frame::{BODY_CHUNK, MAX_FRAME_BYTES, MAX_HEADER_LINE, read_message};

#[global_allocator]
static ALLOCATOR: Cap<System> = Cap::new(System, usize::MAX);

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(PoisonError::into_inner)
}

static SPACES: [u8; BODY_CHUNK] = [b' '; BODY_CHUNK];
const JSON: &str = r#"{"jsonrpc":"2.0","method":"exit","params":null}"#;

/// A stream of `lead` bytes and then `fill` spaces, made on demand so a 64 MiB body costs
/// the test nothing. It records the highest live allocation it saw above its start.
struct Source {
    lead: Vec<u8>,
    at: usize,
    fill: u64,
    base: usize,
    peak: usize,
}

impl Source {
    fn new(lead: Vec<u8>, fill: u64) -> Self {
        Self {
            lead,
            at: 0,
            fill,
            base: ALLOCATOR.allocated(),
            peak: 0,
        }
    }

    fn sample(&mut self) {
        self.peak = self
            .peak
            .max(ALLOCATOR.allocated().saturating_sub(self.base));
    }
}

impl Read for Source {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = {
            let chunk = self.fill_buf()?;
            let n = chunk.len().min(out.len());
            out[..n].copy_from_slice(&chunk[..n]);
            n
        };
        self.consume(n);
        Ok(n)
    }
}

impl BufRead for Source {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.sample();
        if self.at < self.lead.len() {
            return Ok(&self.lead[self.at..]);
        }
        let left = usize::try_from(self.fill)
            .unwrap_or(usize::MAX)
            .min(SPACES.len());
        Ok(&SPACES[..left])
    }

    fn consume(&mut self, amt: usize) {
        let in_lead = amt.min(self.lead.len() - self.at.min(self.lead.len()));
        self.at += in_lead;
        self.fill -= (amt - in_lead) as u64;
    }
}

/// Read one frame whose headers claim `claim` and whose body is `JSON` plus `pad` spaces.
/// Returns the result and the peak live bytes of the read.
fn run(claim: &str, pad: u64) -> (Result<bool, FrameError>, usize) {
    let mut lead = format!("Content-Length: {claim}\r\n\r\n").into_bytes();
    if pad > 0 {
        lead.extend_from_slice(JSON.as_bytes());
    }
    let mut source = Source::new(lead, pad);
    let result = read_message(&mut source).map(|m| m.is_some());
    source.sample();
    (result, source.peak)
}

/// The most a refused or empty frame may hold: one body chunk and the header line buffer.
const SMALL: usize = BODY_CHUNK + MAX_HEADER_LINE;

#[test]
fn a_hostile_claim_with_an_empty_body_allocates_next_to_nothing() {
    let _serial = serial();
    for claim in ["67108865", "3000000000", "18446744073709551615"] {
        for pad in [0, 1] {
            let (result, peak) = run(claim, pad);
            assert_eq!(result, Err(FrameError::TooLarge), "claim {claim}");
            assert!(peak <= SMALL, "claim {claim} held {peak} bytes");
        }
    }
}

#[test]
fn a_64_mib_claim_with_one_kib_then_eof_is_a_short_body() {
    let _serial = serial();
    let claim = MAX_FRAME_BYTES.to_string();
    // The lead is the header and then no JSON: 1 KiB of spaces.
    let mut lead = format!("Content-Length: {claim}\r\n\r\n").into_bytes();
    lead.resize(lead.len() + 1024, b' ');
    let mut source = Source::new(lead, 0);
    let result = read_message(&mut source);
    source.sample();
    assert_eq!(result.unwrap_err(), FrameError::ShortBody);
    eprintln!("64 MiB claim, 1 KiB sent: peak {} bytes", source.peak);
    assert!(source.peak <= SMALL, "peak {} bytes", source.peak);
}

/// A body that arrives in full holds at most its length and one chunk, at the cap and at a
/// length just over a power of two, where a doubling buffer would hold twice the claim.
#[test]
fn a_real_body_holds_at_most_its_length_and_one_chunk() {
    let _serial = serial();
    for total in [
        MAX_FRAME_BYTES,
        (1_u64 << 25) + 1,
        3 * BODY_CHUNK as u64 + 5,
    ] {
        let pad = total - JSON.len() as u64;
        let (result, peak) = run(&total.to_string(), pad);
        assert_eq!(result, Ok(true), "body of {total} bytes");
        eprintln!("body of {total} bytes: peak {peak} bytes");
        assert!(
            peak as u64 <= total + BODY_CHUNK as u64,
            "body of {total} bytes held {peak} bytes"
        );
    }
}
