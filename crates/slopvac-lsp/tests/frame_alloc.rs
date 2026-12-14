//! Allocation bounds of the LSP frame reader, measured with a counting global allocator.
//!
//! A hostile `Content-Length` must not reserve what it claims, and a body that really
//! arrives must not reserve more than its length. The measure is the allocator's high-water
//! mark (`Cap::max_allocated`, updated on every allocation), so an allocation that is made
//! and freed inside one call is counted too. The mark cannot be reset, so each case runs in
//! a fresh process: the test re-executes this binary with `--exact <case>` and the case
//! variable set, and the child asserts its own peak and exits non-zero on failure. The
//! baseline is taken in the child just before the measured call, so the allocations of
//! libtest before it are not counted. The peak is the growth of the mark above that baseline,
//! so it can understate by at most what libtest held above its live bytes at that moment,
//! which is kilobytes against the megabytes of the over-reservations this guards.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]
#![allow(
    clippy::print_stderr,
    reason = "test code: the measured numbers go to the test log"
)]

use std::alloc::System;
use std::io::{self, BufRead, Read};
use std::process::Command;

use cap::Cap;
use slopvac_lsp::FrameError;
use slopvac_lsp::frame::{BODY_CHUNK, MAX_FRAME_BYTES, MAX_HEADER_LINE, read_message};

#[global_allocator]
static ALLOCATOR: Cap<System> = Cap::new(System, usize::MAX);

/// Set in the child; its value is the case name.
const CASE_VAR: &str = "SLOPVAC_FRAME_ALLOC_CASE";

/// What a measured read may hold above its baseline besides the body itself: one body chunk
/// (the last growth step) and the header line buffer. A fixed 72 KiB; `serde_json` parsing
/// of the small test message and the result fit inside it.
const SLACK: usize = BODY_CHUNK + MAX_HEADER_LINE;

static SPACES: [u8; BODY_CHUNK] = [b' '; BODY_CHUNK];
const JSON: &str = r#"{"jsonrpc":"2.0","method":"exit","params":null}"#;

/// Run `measure` in a fresh process of this test binary and require that it passes.
/// In the child (the case variable is set) it runs `measure` itself.
fn isolated(case: &str, measure: fn()) {
    if std::env::var_os(CASE_VAR).is_some() {
        measure();
        return;
    }
    let out = Command::new(std::env::current_exe().expect("test binary path"))
        .args([case, "--exact", "--nocapture", "--test-threads=1"])
        .env(CASE_VAR, case)
        .output()
        .expect("child starts");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    eprint!("{stderr}");
    assert!(
        out.status.success(),
        "case {case} failed: {}\n{stdout}\n{stderr}",
        out.status
    );
    // `--exact` with a wrong name runs nothing and exits 0.
    assert!(
        stdout.contains("1 passed"),
        "case {case} did not run:\n{stdout}"
    );
}

/// A part of the stream: literal bytes or a run of spaces made on demand, so a 64 MiB body
/// costs the test nothing.
enum Part {
    Bytes(Vec<u8>),
    Spaces(u64),
}

struct Source {
    parts: Vec<Part>,
    part: usize,
    at: usize,
}

impl Source {
    fn new(parts: Vec<Part>) -> Self {
        Self {
            parts,
            part: 0,
            at: 0,
        }
    }

    /// One frame: headers claiming `claim`, then `JSON` and `pad` more spaces, or just `pad`
    /// spaces when `json` is false.
    fn frame(claim: &str, json: bool, pad: u64) -> Vec<Part> {
        let mut head = format!("Content-Length: {claim}\r\n\r\n").into_bytes();
        if json {
            head.extend_from_slice(JSON.as_bytes());
        }
        vec![Part::Bytes(head), Part::Spaces(pad)]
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
        // Step past exhausted parts first, so the match below only borrows.
        while match self.parts.get(self.part) {
            Some(Part::Bytes(b)) => self.at >= b.len(),
            Some(Part::Spaces(n)) => *n == 0,
            None => false,
        } {
            self.part += 1;
            self.at = 0;
        }
        match self.parts.get(self.part) {
            Some(Part::Bytes(b)) => Ok(&b[self.at..]),
            Some(Part::Spaces(n)) => {
                let left = usize::try_from(*n).unwrap_or(usize::MAX).min(SPACES.len());
                Ok(&SPACES[..left])
            }
            None => Ok(&[]),
        }
    }

    fn consume(&mut self, amt: usize) {
        match self.parts.get_mut(self.part) {
            Some(Part::Bytes(_)) => self.at += amt,
            Some(Part::Spaces(n)) => *n -= amt as u64,
            None => {}
        }
    }
}

/// Run `f` and return its result and how far the allocator's high-water mark rose above its
/// value just before the call.
fn peak_of<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let before = ALLOCATOR.max_allocated();
    let value = f();
    (value, ALLOCATOR.max_allocated().saturating_sub(before))
}

fn read_one(mut source: Source) -> (Result<bool, FrameError>, usize) {
    peak_of(move || read_message(&mut source).map(|m| m.is_some()))
}

/// A frame that claims `claim` and sends `pad` bytes (or none) behind its headers is refused
/// as too large while holding at most `SLACK`.
fn hostile(claim: &str) {
    for (json, pad) in [(false, 0), (true, 1)] {
        let (result, peak) = read_one(Source::new(Source::frame(claim, json, pad)));
        eprintln!("claim {claim}, json {json}: peak {peak} bytes");
        assert_eq!(result, Err(FrameError::TooLarge), "claim {claim}");
        assert!(peak <= SLACK, "claim {claim} held {peak} bytes");
    }
}

#[test]
fn a_claim_just_over_the_cap_allocates_next_to_nothing() {
    isolated(
        "a_claim_just_over_the_cap_allocates_next_to_nothing",
        || hostile("67108865"),
    );
}

#[test]
fn a_claim_of_three_billion_allocates_next_to_nothing() {
    isolated("a_claim_of_three_billion_allocates_next_to_nothing", || {
        hostile("3000000000");
    });
}

#[test]
fn a_claim_of_u64_max_allocates_next_to_nothing() {
    isolated("a_claim_of_u64_max_allocates_next_to_nothing", || {
        hostile("18446744073709551615");
    });
}

#[test]
fn a_64_mib_claim_with_one_kib_then_eof_is_a_short_body() {
    isolated(
        "a_64_mib_claim_with_one_kib_then_eof_is_a_short_body",
        || {
            let claim = MAX_FRAME_BYTES.to_string();
            // The headers, then 1 KiB of spaces, then end of input.
            let (result, peak) = read_one(Source::new(Source::frame(&claim, false, 1024)));
            eprintln!("64 MiB claim, 1 KiB sent: peak {peak} bytes");
            assert_eq!(result, Err(FrameError::ShortBody));
            assert!(peak <= SLACK, "peak {peak} bytes");
        },
    );
}

/// A body that arrives in full holds at most its length plus `SLACK`.
fn real_body(total: u64) {
    let pad = total - JSON.len() as u64;
    let (result, peak) = read_one(Source::new(Source::frame(&total.to_string(), true, pad)));
    eprintln!("body of {total} bytes: peak {peak} bytes");
    assert_eq!(result, Ok(true), "body of {total} bytes");
    assert!(
        peak as u64 <= total + SLACK as u64,
        "body of {total} bytes held {peak} bytes"
    );
}

#[test]
fn a_body_of_the_64_mib_cap_holds_its_length() {
    isolated("a_body_of_the_64_mib_cap_holds_its_length", || {
        real_body(MAX_FRAME_BYTES);
    });
}

/// Just over a power of two, where a doubling buffer would hold twice the claim.
#[test]
fn a_body_just_over_a_power_of_two_holds_its_length() {
    isolated("a_body_just_over_a_power_of_two_holds_its_length", || {
        real_body((1 << 25) + 1);
    });
}

#[test]
fn a_body_of_three_chunks_and_a_few_bytes_holds_its_length() {
    isolated(
        "a_body_of_three_chunks_and_a_few_bytes_holds_its_length",
        || real_body(3 * BODY_CHUNK as u64 + 5),
    );
}

#[test]
fn two_frames_back_to_back_hold_one_body_at_a_time() {
    isolated("two_frames_back_to_back_hold_one_body_at_a_time", || {
        let total = 1_u64 << 23;
        let pad = total - JSON.len() as u64;
        let mut parts = Source::frame(&total.to_string(), true, pad);
        parts.extend(Source::frame(&total.to_string(), true, pad));
        let mut source = Source::new(parts);
        let ((first, second), peak) = peak_of(|| {
            let first = read_message(&mut source).map(|m| m.is_some());
            let second = read_message(&mut source).map(|m| m.is_some());
            (first, second)
        });
        eprintln!("two bodies of {total} bytes: peak {peak} bytes");
        assert_eq!((first, second), (Ok(true), Ok(true)));
        assert!(
            peak as u64 <= total + SLACK as u64,
            "two frames of {total} bytes held {peak} bytes"
        );
    });
}
