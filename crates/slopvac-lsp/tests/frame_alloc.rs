//! Allocation bounds of the LSP frame reader, measured with a counting global allocator.
//!
//! A hostile `Content-Length` must not reserve what it claims, and a body that really
//! arrives must not reserve more than its length. The measure is the allocator's high-water
//! mark (`Cap::max_allocated`, updated on every allocation), so an allocation that is made
//! and freed inside one call is counted too. The mark cannot be reset, so each case runs in
//! a fresh process: the test re-executes this binary with `--exact <case>` and the case
//! variables set, and the child asserts its own peak and exits non-zero on failure. The
//! baseline is the live bytes (`Cap::allocated`) just before the measured call and the peak
//! is the mark after the call minus that baseline, so a transient allocation is seen even
//! when libtest's own earlier peak is higher than its live bytes. If the mark before the
//! call is already above the baseline plus the budget, an over-reservation up to that mark
//! would be invisible, so the case fails instead of passing on a baseline that proves nothing.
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

/// Set to `1` in the child: the process measures instead of spawning.
const CHILD_VAR: &str = "SLOPVAC_FRAME_ALLOC_CHILD";

/// Set in the child; its value must be the name of the case it runs.
const CASE_VAR: &str = "SLOPVAC_FRAME_ALLOC_CASE";

/// What a measured read may hold above its baseline besides the body itself: one body chunk
/// (the last growth step) and the header line buffer. A fixed 72 KiB; `serde_json` parsing
/// of the small test message and the result fit inside it.
const SLACK: usize = BODY_CHUNK + MAX_HEADER_LINE;

static SPACES: [u8; BODY_CHUNK] = [b' '; BODY_CHUNK];
const JSON: &str = r#"{"jsonrpc":"2.0","method":"exit","params":null}"#;

/// Run `measure` in a fresh process of this test binary and require that it passes.
/// In the child (the marker is set) it runs `measure` itself, and panics when the case
/// variable is not `case`, so a wrong or missing case never spawns another child.
fn isolated(case: &str, measure: fn()) {
    if std::env::var_os(CHILD_VAR).is_some() {
        let given = std::env::var(CASE_VAR).ok();
        assert!(
            given.as_deref() == Some(case),
            "child mode for case {case}, but {CASE_VAR} is {given:?}"
        );
        measure();
        return;
    }
    let out = Command::new(std::env::current_exe().expect("test binary path"))
        .args([case, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD_VAR, "1")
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

/// Run `f` and require that it held at most `budget` bytes above the live bytes just before
/// the call. Fails first when the high-water mark before the call is already above
/// `live + budget`, because the measurement could not see an over-reservation up to it.
fn within_budget<T>(label: &str, budget: usize, f: impl FnOnce() -> T) -> T {
    let live = ALLOCATOR.allocated();
    let mark = ALLOCATOR.max_allocated();
    assert!(
        mark <= live.saturating_add(budget),
        "{label}: the high-water mark before the call already exceeds the bound, so the \
         measurement cannot prove it (live {live}, mark {mark}, budget {budget})"
    );
    let value = f();
    let peak = ALLOCATOR.max_allocated().saturating_sub(live);
    eprintln!("{label}: peak {peak} bytes (live {live}, mark {mark}, budget {budget})");
    assert!(
        peak <= budget,
        "{label}: held {peak} bytes above {live} live, over the budget of {budget}"
    );
    value
}

fn read_one(label: &str, budget: usize, mut source: Source) -> Result<bool, FrameError> {
    within_budget(label, budget, move || {
        read_message(&mut source).map(|m| m.is_some())
    })
}

/// A frame that claims `claim` and sends `pad` bytes (or none) behind its headers is refused
/// as too large while holding at most `SLACK`.
fn hostile(claim: &str) {
    for (json, pad) in [(false, 0), (true, 1)] {
        let label = format!("claim {claim}, json {json}");
        let result = read_one(&label, SLACK, Source::new(Source::frame(claim, json, pad)));
        assert_eq!(result, Err(FrameError::TooLarge), "{label}");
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
            let source = Source::new(Source::frame(&claim, false, 1024));
            let result = read_one("64 MiB claim, 1 KiB sent", SLACK, source);
            assert_eq!(result, Err(FrameError::ShortBody));
        },
    );
}

/// A body that arrives in full holds at most its length plus `SLACK`.
fn real_body(total: u64) {
    let pad = total - JSON.len() as u64;
    let source = Source::new(Source::frame(&total.to_string(), true, pad));
    let budget = usize::try_from(total).expect("body fits in usize") + SLACK;
    let result = read_one(&format!("body of {total} bytes"), budget, source);
    assert_eq!(result, Ok(true), "body of {total} bytes");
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
        let budget = usize::try_from(total).expect("body fits in usize") + SLACK;
        let (first, second) =
            within_budget(&format!("two bodies of {total} bytes"), budget, || {
                let first = read_message(&mut source).map(|m| m.is_some());
                let second = read_message(&mut source).map(|m| m.is_some());
                (first, second)
            });
        assert_eq!((first, second), (Ok(true), Ok(true)));
    });
}

/// A frame whose body is `params` of `count` one-byte numbers, the cheapest way to make
/// `serde_json` build a `Value` for every two bytes: a 64 MiB body is 32M elements.
fn many_small_values(total: u64) -> Source {
    const HEAD: &str = r#"{"jsonrpc":"2.0","method":"exit","params":["#;
    const TAIL: &str = "0]}";
    let elements = (total - (HEAD.len() + TAIL.len()) as u64) / 2;
    let mut body = Vec::with_capacity(usize::try_from(total).expect("body fits in usize"));
    body.extend_from_slice(HEAD.as_bytes());
    for _ in 0..elements {
        body.extend_from_slice(b"0,");
    }
    body.extend_from_slice(TAIL.as_bytes());
    // Odd leftover bytes become trailing spaces so the claim is exact.
    body.resize(usize::try_from(total).expect("body fits in usize"), b' ');
    let mut parts = format!("Content-Length: {total}\r\n\r\n").into_bytes();
    parts.shrink_to_fit();
    Source::new(vec![Part::Bytes(parts), Part::Bytes(body)])
}

/// A body of tiny array elements must be refused before `serde_json` builds a value for
/// each, so the read holds the body and `SLACK` and no more.
#[test]
fn a_64_mib_body_of_small_array_elements_is_refused_without_building_values() {
    isolated(
        "a_64_mib_body_of_small_array_elements_is_refused_without_building_values",
        || {
            let budget = usize::try_from(MAX_FRAME_BYTES).expect("cap fits in usize") + SLACK;
            let source = many_small_values(MAX_FRAME_BYTES);
            let result = read_one("64 MiB of small elements", budget, source);
            assert_eq!(result, Err(FrameError::TooManyValues));
        },
    );
}

/// Child mode with a missing or mismatched case variable must fail without spawning a
/// grandchild. A spawn would run the real case and exit 0, so a failure proves none ran.
#[test]
fn child_mode_with_a_wrong_or_missing_case_fails_without_spawning() {
    let exe = std::env::current_exe().expect("test binary path");
    let real = "a_claim_of_u64_max_allocates_next_to_nothing";
    for given in [Some("some_other_case"), None] {
        let mut cmd = Command::new(&exe);
        cmd.args([real, "--exact", "--nocapture", "--test-threads=1"])
            .env(CHILD_VAR, "1")
            .env_remove(CASE_VAR);
        if let Some(value) = given {
            cmd.env(CASE_VAR, value);
        }
        let out = cmd.output().expect("child starts");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success(),
            "case variable {given:?} was accepted"
        );
        assert!(
            stderr.contains("child mode for case"),
            "case variable {given:?} failed for another reason:\n{stderr}"
        );
    }
}
