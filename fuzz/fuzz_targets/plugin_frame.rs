//! The plugin protocol's parsers must refuse any bytes without a panic: the frame reader,
//! the strict JSON reader, the envelope check, and the `hooks::parse_*` functions.
//!
//! The first byte picks the parser through `slopvac_fuzz::frame::Parser::from_byte`, and the
//! rest is its input. `slopvac_fuzz::frame` documents the byte values and how a parser gets
//! its side inputs.

#![no_main]

use std::io::Cursor;

use libfuzzer_sys::fuzz_target;
use slopvac_fuzz::contract::{FRAME_MAX_BYTES, check_frame_claim};
use slopvac_fuzz::frame::{Ids, PARSERS, Parser, side_inputs};
use slopvac_plugins::frame::{encode_frame, read_frame};
use slopvac_plugins::host::check_envelope_for_fuzzing;
use slopvac_plugins::{hooks, strict};

fuzz_target!(|data: &[u8]| {
    let Some((&first, rest)) = data.split_first() else {
        return;
    };
    let parser = Parser::from_byte(first);
    match parser {
        Parser::Frame => frame(rest),
        Parser::FrameOverCap(extra) => {
            // A header that claims the 16 MiB cap of `docs/contract/plugin-protocol.md:45`
            // passes the size check and ends in a missing body. A claim one or two bytes over
            // is refused for its size, and no body byte is read: the reader records it.
            check_frame_claim(usize::from(extra % 3));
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
                run_hook(hook, &value, Ids::from_selector(first / PARSERS));
            }
        }
    }
});

/// Read frames from `bytes` until the stream ends or a frame is refused.
fn frame(bytes: &[u8]) {
    let mut reader = Cursor::new(bytes);
    while let Ok(Some(body)) = read_frame(&mut reader, FRAME_MAX_BYTES) {
        assert!(body.len() <= FRAME_MAX_BYTES);
        // A body that was framed reads back as the same body.
        let again = read_frame(&mut Cursor::new(encode_frame(&body)), FRAME_MAX_BYTES);
        assert_eq!(again.ok().flatten().as_deref(), Some(body.as_slice()));
    }
}

fn run_hook(hook: slopvac_fuzz::frame::Hook, value: &serde_json::Value, ids: Ids) {
    use slopvac_fuzz::frame::Hook;
    let side = side_inputs(value, ids);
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
            let parsed = hooks::parse_completions(value, &sent);
            if let Ok(entries) = &parsed {
                // One answer for each sent item, in the order of `sent`.
                assert_eq!(entries.len(), sent.len());
            }
            // One sent id more or fewer than the entries have is never accepted. The one id
            // that the case adds is `unsent`, so an entry that already has that id is no case.
            let duplicate = side.sent.iter().filter(|s| *s == "unsent").count() > 1;
            match ids {
                Ids::Exact => {}
                Ids::Extra if !duplicate => assert!(parsed.is_err(), "an id with no entry"),
                Ids::Missing if !sent.is_empty() => {
                    assert!(parsed.is_err(), "an entry that was not sent");
                }
                _ => {}
            }
        }
        Hook::Recipe => drop(hooks::parse_recipe(value)),
    }
}
