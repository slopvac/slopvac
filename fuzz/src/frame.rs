//! Which plugin-protocol parser a fuzz input drives, and the side inputs that a hook parser
//! needs besides the JSON value.
//!
//! The `plugin_frame` target uses it. The first byte of an input, modulo [`PARSERS`], picks
//! the parser through [`Parser::from_byte`]; the rest is that parser's input.

use serde_json::Value;
use slopvac_plugins::hooks::{Finding, Span};

/// The number of values of [`Parser::from_byte`] before it wraps.
pub const PARSERS: u8 = 14;

/// One entry point of the plugin protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parser {
    /// `frame::read_frame` over the bytes, until the stream ends or a frame is refused.
    Frame,
    /// A header whose `Content-Length` is the frame cap, one over it or two over it. The
    /// byte after the parser byte picks which, modulo 3. No body follows.
    FrameOverCap(u8),
    /// `strict::parse`.
    Strict,
    /// `host::check_envelope`, through the `fuzzing` feature, on the strict value.
    Envelope,
    /// One `hooks::parse_*` function on the strict value.
    Hook(Hook),
}

/// A `hooks::parse_*` function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hook {
    /// `parse_error_object`.
    ErrorObject,
    /// `parse_tags`.
    Tags,
    /// `parse_segments`.
    Segments,
    /// `parse_score`.
    Score,
    /// `parse_edits`.
    Edits,
    /// `parse_rendered`.
    Rendered,
    /// `parse_completions`.
    Completions,
    /// `parse_recipe`.
    Recipe,
}

impl Parser {
    /// The parser for a first byte, taken modulo [`PARSERS`]: 0 is `read_frame`, 1 the frame
    /// cap, 2 `strict::parse`, 3 the envelope check, and 4 to 11 are `parse_error_object`,
    /// `parse_tags`, `parse_segments`, `parse_score`, `parse_edits`, `parse_rendered`,
    /// `parse_completions` and `parse_recipe`. The values 12 and 13 are `read_frame` again, so
    /// that a seed of the stream form stays one byte from the frame cap form.
    #[must_use]
    pub fn from_byte(byte: u8) -> Self {
        match byte % PARSERS {
            1 => Self::FrameOverCap(byte / PARSERS),
            2 => Self::Strict,
            3 => Self::Envelope,
            4 => Self::Hook(Hook::ErrorObject),
            5 => Self::Hook(Hook::Tags),
            6 => Self::Hook(Hook::Segments),
            7 => Self::Hook(Hook::Score),
            8 => Self::Hook(Hook::Edits),
            9 => Self::Hook(Hook::Rendered),
            10 => Self::Hook(Hook::Completions),
            11 => Self::Hook(Hook::Recipe),
            _ => Self::Frame,
        }
    }
}

/// What a hook parser takes besides the plugin's JSON.
#[derive(Debug)]
pub struct SideInputs {
    /// The entry to check: the first element of `results` when the value has one, else the
    /// value itself.
    pub entry: Value,
    /// The document text. A string `text` of the value, else 64 spaces.
    pub text: String,
    /// Two findings of the host over that text: all of it, and the middle half.
    pub findings: Vec<Finding>,
    /// The ids the host sent: the `item` string of every entry of `results`, changed as `ids`
    /// says. `hooks::parse_completions` matches on `item` (`hooks.rs:617`); the other hook
    /// parsers here take no ids. `document` belongs to the `match_entries` callers of
    /// `api.rs:154` and `binary.rs:356`, which the target does not drive, so it is never read.
    pub sent: Vec<String>,
}

/// How the ids that the host sent relate to the entries of `results`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ids {
    /// The ids of the entries, exactly. A valid reply reaches the payload decoders.
    Exact,
    /// The ids of the entries but the last: the reply has an entry that nobody sent.
    Missing,
    /// The ids of the entries and one more: the reply lacks an answer.
    Extra,
}

impl Ids {
    /// The case for a selector: 0 is [`Ids::Exact`], 1 is [`Ids::Missing`], 2 is [`Ids::Extra`],
    /// and the selector wraps modulo 3. The `plugin_frame` target takes it from the parser
    /// byte divided by [`PARSERS`], so the input picks the case.
    #[must_use]
    pub fn from_selector(selector: u8) -> Self {
        match selector % 3 {
            0 => Self::Exact,
            1 => Self::Missing,
            _ => Self::Extra,
        }
    }
}

/// `unsent-<n>` for the smallest `n` that no id of `taken` has, so no entry can carry it.
fn unused_id(taken: &[String]) -> String {
    (0..)
        .map(|n| format!("unsent-{n}"))
        .find(|id| !taken.contains(id))
        .expect("an unbounded range has a free id")
}

/// The side inputs for `value` and the `ids` case, derived without reading anything but
/// `value`.
#[must_use]
pub fn side_inputs(value: &Value, ids: Ids) -> SideInputs {
    let results = value.get("results").and_then(Value::as_array);
    let entry = results.and_then(|r| r.first()).unwrap_or(value).clone();
    let text = value
        .get("text")
        .and_then(Value::as_str)
        .map_or_else(|| " ".repeat(64), str::to_owned);
    let len = text.len() as u64;
    let finding = |start: u64, end: u64| Finding {
        message: "finding".to_owned(),
        rule: "core/rule".to_owned(),
        severity: "warning".to_owned(),
        span: Span { start, end },
    };
    let mut sent: Vec<String> = results
        .into_iter()
        .flatten()
        .filter_map(|e| e.get("item"))
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    match ids {
        Ids::Exact => {}
        Ids::Missing => drop(sent.pop()),
        Ids::Extra => sent.push(unused_id(&sent)),
    }
    SideInputs {
        entry,
        text,
        findings: vec![finding(0, len), finding(len / 4, len - len / 4)],
        sent,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use slopvac_plugins::hooks;

    use super::*;

    #[test]
    fn the_byte_picks_the_parser() {
        assert_eq!(Parser::from_byte(0), Parser::Frame);
        assert_eq!(Parser::from_byte(2), Parser::Strict);
        assert_eq!(Parser::from_byte(3), Parser::Envelope);
        assert_eq!(Parser::from_byte(8), Parser::Hook(Hook::Edits));
        assert_eq!(Parser::from_byte(11), Parser::Hook(Hook::Recipe));
        assert_eq!(Parser::from_byte(12), Parser::Frame);
        assert_eq!(Parser::from_byte(14 + 2), Parser::Strict);
        assert_eq!(Parser::from_byte(14 * 2 + 1), Parser::FrameOverCap(2));
    }

    #[test]
    fn side_inputs_come_from_the_value() {
        let v = json!({"results": [{"document": "d1"}, {"item": "i2"}], "text": "hello world!"});
        let s = side_inputs(&v, Ids::Extra);
        assert_eq!(s.entry, json!({"document": "d1"}));
        assert_eq!(s.text, "hello world!");
        assert_eq!(s.sent, ["i2", "unsent-0"]);
        assert_eq!(s.findings[1].span, Span { start: 3, end: 9 });
    }

    #[test]
    fn a_value_with_no_results_is_its_own_entry() {
        let v = json!(7);
        let s = side_inputs(&v, Ids::Extra);
        assert_eq!(s.entry, v);
        assert_eq!(s.text.len(), 64);
        assert_eq!(s.sent, ["unsent-0"]);
    }

    #[test]
    fn the_selector_picks_the_id_case() {
        assert_eq!(Ids::from_selector(0), Ids::Exact);
        assert_eq!(Ids::from_selector(1), Ids::Missing);
        assert_eq!(Ids::from_selector(2), Ids::Extra);
        assert_eq!(Ids::from_selector(255), Ids::Exact);
        assert_eq!(Ids::from_selector(254), Ids::Extra);
    }

    #[test]
    fn the_id_cases_differ_by_one_id() {
        let v = json!({"results": [{"item": "a"}, {"item": "b"}]});
        assert_eq!(side_inputs(&v, Ids::Exact).sent, ["a", "b"]);
        assert_eq!(side_inputs(&v, Ids::Missing).sent, ["a"]);
        assert_eq!(side_inputs(&v, Ids::Extra).sent, ["a", "b", "unsent-0"]);
    }

    /// The exact-id case gets a valid reply past `match_entries` into the payload decoders.
    /// With one id too many or too few it stops there, as every input did before.
    #[test]
    fn exact_ids_reach_the_payload_decoders() {
        let v = json!({"results": [
            {"item": "a", "text": "t", "model": "m"},
            {"item": "b", "error": {"code": -1, "message": "no", "data": {"slopvac_code": "plugin-refused"}}},
        ]});
        let sent = |ids| {
            let s = side_inputs(&v, ids);
            let ids: Vec<&str> = s.sent.iter().map(String::as_str).collect();
            hooks::parse_completions(&v, &ids)
        };
        let done = sent(Ids::Exact).expect("matching ids are accepted");
        assert_eq!(done.len(), 2);
        assert_eq!(done[0].as_ref().ok().map(|c| c.text.as_str()), Some("t"));
        assert!(
            done[1].is_err(),
            "the error entry reached parse_error_object"
        );
        assert!(sent(Ids::Missing).is_err());
        assert!(sent(Ids::Extra).is_err());
    }

    /// A non-string `document` next to an `item` named `unsent`: the id is the `item`, the one
    /// that `parse_completions` reads, so the extra id is a different one and is refused.
    #[test]
    fn a_non_string_document_does_not_hide_the_item() {
        let v = json!({"results": [{"document": 7, "item": "unsent", "text": "t", "model": "m"}]});
        assert_eq!(side_inputs(&v, Ids::Exact).sent, ["unsent"]);
        let s = side_inputs(&v, Ids::Extra);
        assert_eq!(s.sent, ["unsent", "unsent-0"]);
        let ids: Vec<&str> = s.sent.iter().map(String::as_str).collect();
        assert!(hooks::parse_completions(&v, &ids).is_err());
    }

    #[test]
    fn a_sent_id_named_unsent_is_not_reused() {
        let v =
            json!({"results": [{"item": "unsent"}, {"item": "unsent-0"}, {"item": "unsent-1"}]});
        assert_eq!(
            side_inputs(&v, Ids::Extra).sent,
            ["unsent", "unsent-0", "unsent-1", "unsent-2"]
        );
    }

    #[test]
    fn the_extra_id_is_always_refused() {
        for v in [
            json!({"results": []}),
            json!({"results": [{"item": "unsent", "text": "t", "model": "m"}]}),
            json!({"results": [{"item": "unsent-0", "text": "t", "model": "m"},
                               {"item": "unsent", "text": "t", "model": "m"}]}),
            json!({"results": [{"document": "unsent", "item": "a", "text": "t", "model": "m"}]}),
            json!(7),
        ] {
            let s = side_inputs(&v, Ids::Extra);
            let ids: Vec<&str> = s.sent.iter().map(String::as_str).collect();
            assert!(hooks::parse_completions(&v, &ids).is_err(), "{v}");
        }
    }
}
