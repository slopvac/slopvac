//! The plugin protocol's parsers must refuse any bytes without a panic: the frame reader,
//! the strict JSON reader, the envelope check, and the `hooks::parse_*` functions.
//!
//! The first byte picks the parser through `slopvac_fuzz::frame::Parser::from_byte`, and the
//! rest is its input. `slopvac_fuzz::frame` documents the byte values and how a parser gets
//! its side inputs.

#![no_main]

use std::io::Cursor;

use libfuzzer_sys::fuzz_target;
use slopvac_fuzz::frame::{Parser, side_inputs};
use slopvac_plugins::frame::{FrameError, encode_frame, read_frame};
use slopvac_plugins::host::{HostConfig, check_envelope_for_fuzzing};
use slopvac_plugins::{hooks, strict};

/// The frame cap: `max_message_bytes` of `HostConfig`, 16 MiB
/// (`crates/slopvac-plugins/src/host.rs:319`).
fn max_message_bytes() -> usize {
    HostConfig::default().max_message_bytes
}

/// The text of the refusal of a header that claims the cap, one over it and two over it.
fn refusals() -> &'static [String; 3] {
    static MSG: std::sync::OnceLock<[String; 3]> = std::sync::OnceLock::new();
    MSG.get_or_init(|| {
        let refuse = |len: usize| {
            let head = format!("Content-Length: {len}\r\n\r\n");
            match read_frame(&mut Cursor::new(head.into_bytes()), max_message_bytes()) {
                Err(FrameError::Framing(msg)) => msg,
                other => panic!("expected a framing error, got {other:?}"),
            }
        };
        let cap = max_message_bytes();
        [refuse(cap), refuse(cap + 1), refuse(cap + 2)]
    })
}

fuzz_target!(|data: &[u8]| {
    let Some((&first, rest)) = data.split_first() else {
        return;
    };
    let parser = Parser::from_byte(first);
    match parser {
        Parser::Frame => frame(rest),
        Parser::FrameOverCap(extra) => {
            // A header that claims more than the cap is refused before any body is read or
            // allocated: the 16 MiB cap of `crates/slopvac-plugins/src/host.rs:319`.
            let over = usize::from(extra % 3);
            let head = format!("Content-Length: {}\r\n\r\n", max_message_bytes() + over);
            let err = read_frame(&mut Cursor::new(head.into_bytes()), max_message_bytes())
                .expect_err("a frame whose body is missing or too long is refused");
            let FrameError::Framing(msg) = err else {
                panic!("not a framing error");
            };
            let refusals = refusals();
            assert_eq!(msg, refusals[over]);
            // The cap itself passes the size check and ends in the missing body. One byte
            // over is refused for its size.
            assert_eq!(msg == refusals[0], over == 0);
            assert!(over == 0 || msg.contains(&(max_message_bytes() + over).to_string()));
        }
        Parser::Strict => {
            if let Ok(value) = strict::parse(rest) {
                // A value that the strict reader took still passes it when written again. The
                // numbers may differ in their last digit, so only the outcome is compared.
                let text = serde_json::to_vec(&value).expect("a value serialises");
                assert!(strict::parse(&text).is_ok());
            }
        }
        Parser::Envelope | Parser::Hook(_) => {
            let Ok(value) = strict::parse(rest) else {
                return;
            };
            if matches!(parser, Parser::Envelope) {
                let _ = check_envelope_for_fuzzing(&value);
            } else if let Parser::Hook(hook) = parser {
                run_hook(hook, &value);
            }
        }
    }
});

/// Read frames from `bytes` until the stream ends or a frame is refused.
fn frame(bytes: &[u8]) {
    let mut reader = Cursor::new(bytes);
    while let Ok(Some(body)) = read_frame(&mut reader, max_message_bytes()) {
        assert!(body.len() <= max_message_bytes());
        // A body that was framed reads back as the same body.
        let again = read_frame(&mut Cursor::new(encode_frame(&body)), max_message_bytes());
        assert_eq!(again.ok().flatten().as_deref(), Some(body.as_slice()));
    }
}

fn run_hook(hook: slopvac_fuzz::frame::Hook, value: &serde_json::Value) {
    use slopvac_fuzz::frame::Hook;
    let side = side_inputs(value);
    match hook {
        Hook::ErrorObject => drop(hooks::parse_error_object(value)),
        Hook::Tags => drop(hooks::parse_tags(&side.entry, &side.text)),
        Hook::Segments => drop(hooks::parse_segments(&side.entry, &side.text)),
        Hook::Score => drop(hooks::parse_score(&side.entry)),
        Hook::Edits => {
            if let Ok(edits) = hooks::parse_edits(&side.entry, &side.text, &side.findings) {
                // `hooks.rs:522`: every edit names a finding, fits the text and lies inside
                // that finding's span, and no two edits overlap.
                let mut spans: Vec<(u64, u64)> = Vec::new();
                for e in &edits {
                    let finding = &side.findings[usize::try_from(e.finding).expect("index")];
                    assert!(finding.span.start <= e.span.start && e.span.end <= finding.span.end);
                    assert!(e.span.start <= e.span.end);
                    assert!(e.span.end <= side.text.len() as u64);
                    spans.push((e.span.start, e.span.end));
                }
                spans.sort_unstable();
                assert!(spans.windows(2).all(|w| w[0].1 <= w[1].0));
            }
        }
        Hook::Rendered => drop(hooks::parse_rendered(value)),
        Hook::Completions => {
            let sent: Vec<&str> = side.sent.iter().map(String::as_str).collect();
            if let Ok(entries) = hooks::parse_completions(value, &sent) {
                // One answer for each sent item, in the order of `sent`.
                assert_eq!(entries.len(), sent.len());
            }
        }
        Hook::Recipe => drop(hooks::parse_recipe(value)),
    }
}
