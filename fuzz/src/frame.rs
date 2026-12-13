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
    /// The ids the host sent: the `document` or `item` string of every entry of `results`, and
    /// one id that no entry has.
    pub sent: Vec<String>,
}

/// The side inputs for `value`, derived without reading anything but `value`.
#[must_use]
pub fn side_inputs(value: &Value) -> SideInputs {
    let results = value.get("results").and_then(Value::as_array);
    let entry = results
        .and_then(|r| r.first())
        .unwrap_or(value)
        .clone();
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
        .filter_map(|e| e.get("document").or_else(|| e.get("item")))
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    sent.push("unsent".to_owned());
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
        let s = side_inputs(&v);
        assert_eq!(s.entry, json!({"document": "d1"}));
        assert_eq!(s.text, "hello world!");
        assert_eq!(s.sent, ["d1", "i2", "unsent"]);
        assert_eq!(s.findings[1].span, Span { start: 3, end: 9 });
    }

    #[test]
    fn a_value_with_no_results_is_its_own_entry() {
        let v = json!(7);
        let s = side_inputs(&v);
        assert_eq!(s.entry, v);
        assert_eq!(s.text.len(), 64);
        assert_eq!(s.sent, ["unsent"]);
    }
}
