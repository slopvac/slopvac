//! A binary extractor's reply in a text form, and the validator's rules written out again.
//!
//! The `extract_reply` target decodes its input with [`decode`], calls
//! `slopvac_extract::validate`, and compares the result with [`expected`]. The limits and the
//! codes below are literals from `docs/contract/plugin-protocol.md`, not the constants of
//! `slopvac-extract`, so a changed constant makes the target fail.
//!
//! # Input
//!
//! The text has a header line and then one record for each line:
//!
//! ```text
//! <extractor> <kind> <number> [<budget name>]
//! S<TAB>part<TAB>locator<TAB>start<TAB>end<TAB>text<TAB>context<TAB>role<TAB>kind
//! U<TAB>part<TAB>locator<TAB>media type
//! ```
//!
//! - `extractor` is `builtin` or `plugin`.
//! - `kind` is `extracted`, `empty` or `no-source` for a read document, `declined-unknown`,
//!   `declined-variant`, `encrypted`, `malformed` or `budget` for a failure. A failure takes
//!   no records. `budget` takes the budget name as the fourth word.
//! - `number` is the file length in bytes of a read document, and the limit of `budget`.
//!   A word that is not a number, or a record with the wrong number of fields, ends the
//!   decoding: the input is not a reply.
//! - In a segment, the kind field `-` is no kind. In a skipped entry, `-` as the locator or
//!   the media type is none. A text with a tab or a line break cannot be written.

use slopvac_extract::{
    BudgetName, ByteSpan, DeclineReason, Extraction, Extractor, Failure, ReadOutcome, Reply,
    Segment, Unsupported,
};

/// Segments and skipped entries of one document: `docs/contract/plugin-protocol.md:316`.
pub const MAX_SEGMENTS: u64 = 1_000_000;
/// Code points of a part: `plugin-protocol.md:317`.
pub const MAX_PART_CHARS: usize = 1024;
/// Code points of a locator as sent: `plugin-protocol.md:318` and `:328`.
pub const MAX_LOCATOR_CHARS: usize = 1024;
/// Code points of a locator once escaped: `plugin-protocol.md:318` and `:329`.
pub const MAX_ESCAPED_LOCATOR_CHARS: usize = 3072;
/// Bytes of text across all segments, 32 MiB: `plugin-protocol.md:319`.
pub const MAX_TEXT_BYTES: u64 = 33_554_432;
/// Bytes of request buffers in flight, 64 MiB: `plugin-protocol.md:320`.
pub const MAX_IN_FLIGHT_BYTES: u64 = 67_108_864;
/// Code points of a role: `plugin-protocol.md:254`.
pub const MAX_ROLE_CHARS: usize = 64;
/// Code points of a media type: `plugin-protocol.md:259`.
pub const MAX_MEDIA_TYPE_CHARS: usize = 1024;
/// The largest `data.limit`, 2^53 - 1: `schemas/v3/plugin-protocol.schema.json:407`.
pub const MAX_LIMIT: u64 = 9_007_199_254_740_991;

/// The code of a breached budget, `-32010`: `crates/slopvac-extract/src/codes.rs:10`.
pub const CODE_BUDGET: &str = "extract-budget";
/// The code of rejected output from a built-in extractor: `codes.rs:16`.
pub const CODE_INVALID_BUILT_IN: &str = "extract-output-invalid";
/// The code of rejected output from a plugin: `codes.rs:18`.
pub const CODE_INVALID_PLUGIN: &str = "plugin-output-invalid";

/// A decoded reply.
#[derive(Debug)]
pub struct Decoded {
    /// Who produced the reply.
    pub extractor: Extractor,
    /// The file length that the validator checks spans against.
    pub byte_length: u64,
    /// The reply.
    pub reply: Reply,
}

/// Read `text` as a reply. `None` when it is not one.
#[must_use]
pub fn decode(text: &str) -> Option<Decoded> {
    let mut lines = text.lines();
    let mut head = lines.next()?.split(' ');
    let extractor = match head.next()? {
        "builtin" => Extractor::BuiltIn,
        "plugin" => Extractor::Plugin,
        _ => return None,
    };
    let kind = head.next()?;
    let number: u64 = head.next()?.parse().ok()?;
    let name = head.next();
    if head.next().is_some() {
        return None;
    }
    let failure = |failure| Some(Reply::Failed(failure));
    let reply = match kind {
        "declined-unknown" => failure(Failure::Declined(DeclineReason::UnknownFormat)),
        "declined-variant" => failure(Failure::Declined(DeclineReason::VariantUnsupported)),
        "encrypted" => failure(Failure::Encrypted),
        "malformed" => failure(Failure::Malformed),
        "budget" => failure(Failure::Budget {
            budget: BudgetName::parse(name?),
            limit: number,
        }),
        "extracted" => read(ReadOutcome::Extracted, lines),
        "empty" => read(ReadOutcome::Empty, lines),
        "no-source" => read(ReadOutcome::NoSource, lines),
        _ => return None,
    }?;
    Some(Decoded {
        extractor,
        byte_length: number,
        reply,
    })
}

fn read<'a>(outcome: ReadOutcome, lines: impl Iterator<Item = &'a str>) -> Option<Reply> {
    let mut segments = Vec::new();
    let mut unsupported = Vec::new();
    for line in lines.filter(|l| !l.is_empty()) {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields.as_slice() {
            ["S", part, locator, start, end, text, context, role, kind] => {
                let span = ByteSpan::new(start.parse().ok()?, end.parse().ok()?);
                let segment = Segment::new(*part, *locator, span, *text, *context, *role);
                segments.push(if *kind == "-" {
                    segment
                } else {
                    segment.with_kind(*kind)
                });
            }
            ["U", part, locator, media] => {
                let mut entry = Unsupported::new(*part);
                if *locator != "-" {
                    entry = entry.with_locator(*locator);
                }
                if *media != "-" {
                    entry = entry.with_media_type(*media);
                }
                unsupported.push(entry);
            }
            _ => return None,
        }
    }
    Some(Reply::Read(Extraction::new(outcome, segments, unsupported)))
}

/// `docs/contract/plugin-protocol.md:272`: a control character (U+0000 to U+001F, U+007F to
/// U+009F) or a bidirectional control (U+202A to U+202E, U+2066 to U+2069).
const fn forbidden(c: char) -> bool {
    matches!(
        c,
        '\u{0}'..='\u{1F}' | '\u{7F}'..='\u{9F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// `lint-report.md`, section Locator: the report escapes `%`, the controls, U+2028, U+2029
/// and the bidirectional controls as `%XX` for each UTF-8 byte, so such a character takes
/// three code points for each byte.
fn escaped_chars(locator: &str) -> usize {
    locator
        .chars()
        .map(|c| {
            if c == '%' || c == '\u{2028}' || c == '\u{2029}' || forbidden(c) {
                3 * c.len_utf8()
            } else {
                1
            }
        })
        .sum()
}

/// `docs/contract/plugin-protocol.md:254`: a slug is a lower-case ASCII letter, then lower-case
/// letters, digits and `-`.
fn slug(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn name_ok(value: &str) -> bool {
    !value.is_empty() && !value.chars().any(forbidden)
}

/// Whether any budget of `docs/contract/plugin-protocol.md:316-320` is breached.
fn over_budget(segments: &[Segment], unsupported: &[Unsupported]) -> bool {
    let count = segments.len() as u64 + unsupported.len() as u64;
    if count > MAX_SEGMENTS {
        return true;
    }
    let mut text = 0_u64;
    for s in segments {
        text += s.text.len() as u64;
        if s.part.chars().count() > MAX_PART_CHARS
            || s.locator.chars().count() > MAX_LOCATOR_CHARS
            || escaped_chars(&s.locator) > MAX_ESCAPED_LOCATOR_CHARS
            || text > MAX_TEXT_BYTES
        {
            return true;
        }
    }
    unsupported.iter().any(|u| {
        u.part.chars().count() > MAX_PART_CHARS
            || u.locator.as_deref().is_some_and(|l| {
                l.chars().count() > MAX_LOCATOR_CHARS
                    || escaped_chars(l) > MAX_ESCAPED_LOCATOR_CHARS
            })
    })
}

/// Whether a read result breaks a rule of `docs/contract/plugin-protocol.md:244-272`.
fn breaks_a_rule(extraction: &Extraction, byte_length: u64) -> bool {
    let (segments, unsupported) = (&extraction.segments, &extraction.unsupported);
    let shape = match extraction.outcome {
        ReadOutcome::Extracted => segments.is_empty(),
        ReadOutcome::Empty => !segments.is_empty(),
        ReadOutcome::NoSource => !segments.is_empty() || !unsupported.is_empty(),
        _ => false,
    };
    if shape {
        return true;
    }
    let mut locators = std::collections::HashSet::new();
    let bad_segment = segments.iter().any(|s| {
        !name_ok(&s.part)
            || !name_ok(&s.locator)
            || s.span.start() > s.span.end()
            || s.span.end() > byte_length
            || s.text.is_empty()
            || !slug(&s.context)
            || !slug(&s.role)
            || s.role.chars().count() > MAX_ROLE_CHARS
            || s.kind
                .as_deref()
                .is_some_and(|k| k != "resource" && k != "element")
            // The locator alone identifies a segment (`plugin-protocol.md:270`).
            || !locators.insert(s.locator.as_str())
    });
    bad_segment
        || unsupported.iter().any(|u| {
            !name_ok(&u.part)
                || u.locator.as_deref().is_some_and(|l| !name_ok(l))
                || u.media_type
                    .as_deref()
                    .is_some_and(|m| m.is_empty() || m.chars().count() > MAX_MEDIA_TYPE_CHARS)
        })
}

/// What `validate` must answer for `decoded`: `Ok(())` for output it accepts, or the code of
/// the error it must give.
///
/// # Errors
/// The expected stable code, when the reply must be refused.
pub fn expected(decoded: &Decoded) -> Result<(), &'static str> {
    let invalid = match decoded.extractor {
        Extractor::Plugin => CODE_INVALID_PLUGIN,
        _ => CODE_INVALID_BUILT_IN,
    };
    match &decoded.reply {
        Reply::Failed(Failure::Budget { budget, limit }) => {
            // A listed name takes only its own limits (`plugin-protocol.md:316-320`); any
            // other name takes any limit in range.
            let listed: &[u64] = match budget.as_str() {
                "segments" => &[MAX_SEGMENTS],
                "part" => &[MAX_PART_CHARS as u64],
                "locator" => &[MAX_LOCATOR_CHARS as u64, MAX_ESCAPED_LOCATOR_CHARS as u64],
                "text" => &[MAX_TEXT_BYTES],
                "in-flight" => &[MAX_IN_FLIGHT_BYTES],
                _ => &[],
            };
            let known = !listed.is_empty();
            if *limit > MAX_LIMIT || (known && !listed.contains(limit)) {
                Err(invalid)
            } else {
                Ok(())
            }
        }
        Reply::Read(extraction) => {
            if over_budget(&extraction.segments, &extraction.unsupported) {
                Err(CODE_BUDGET)
            } else if breaks_a_rule(extraction, decoded.byte_length) {
                Err(invalid)
            } else {
                Ok(())
            }
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use slopvac_extract::{Outcome, validate};

    use super::*;

    const GOOD: &str = "builtin extracted 100\n\
        S\tword/document.xml\tw:p[1]\t0\t8\tHello there.\tprose\tbody\t-\n\
        S\tword/comments.xml\tw:c[1]\t0\t8\tReword this.\tprose\tcomment\telement\n\
        U\tword/media/a.bin\t-\tapplication/octet-stream\n";

    fn check(text: &str) -> (Result<(), &'static str>, Result<Outcome, String>) {
        let decoded = decode(text).expect("a reply");
        let result = validate(
            decoded.byte_length,
            decoded.reply.clone(),
            decoded.extractor,
        )
        .map_err(|e| e.code().to_owned());
        (expected(&decoded), result)
    }

    #[test]
    fn a_good_reply_reaches_the_builder_and_is_accepted() {
        // `validate` returns `Ok` only after the budget, shape and field checks and `build`.
        let (expect, got) = check(GOOD);
        assert_eq!(expect, Ok(()));
        let Ok(Outcome::Read(valid)) = got else {
            panic!("not accepted: {got:?}");
        };
        assert_eq!(valid.segments().len(), 2);
        assert_eq!(valid.segments()[1].id().as_str(), "s2");
        assert_eq!(valid.unsupported().len(), 1);
    }

    #[test]
    fn each_rule_has_a_text_that_breaks_only_it() {
        let break_one = |from: &str, to: &str| GOOD.replacen(from, to, 1);
        for (text, code) in [
            // Shape.
            ("builtin extracted 100\n".to_owned(), CODE_INVALID_BUILT_IN),
            (GOOD.replace("extracted", "empty"), CODE_INVALID_BUILT_IN),
            (
                GOOD.replace("extracted", "no-source"),
                CODE_INVALID_BUILT_IN,
            ),
            // Fields.
            (break_one("word/document.xml", ""), CODE_INVALID_BUILT_IN),
            (break_one("w:p[1]", "w:\u{1}p"), CODE_INVALID_BUILT_IN),
            (
                break_one("\t0\t8\tHello", "\t9\t8\tHello"),
                CODE_INVALID_BUILT_IN,
            ),
            (
                break_one("\t0\t8\tHello", "\t0\t101\tHello"),
                CODE_INVALID_BUILT_IN,
            ),
            (break_one("Hello there.", ""), CODE_INVALID_BUILT_IN),
            (break_one("prose", "Prose"), CODE_INVALID_BUILT_IN),
            (break_one("body", "Body"), CODE_INVALID_BUILT_IN),
            (break_one("element", "other"), CODE_INVALID_BUILT_IN),
            (break_one("w:c[1]", "w:p[1]"), CODE_INVALID_BUILT_IN),
            (
                break_one("application/octet-stream", ""),
                CODE_INVALID_BUILT_IN,
            ),
            // The code follows the extractor.
            (
                break_one("builtin", "plugin").replace("[1]\t0", "[1]\t9"),
                CODE_INVALID_PLUGIN,
            ),
        ] {
            let (expect, got) = check(&text);
            assert_eq!(expect, Err(code), "oracle: {text:?}");
            assert_eq!(got.map(drop), Err(code.to_owned()), "validate: {text:?}");
        }
    }

    #[test]
    fn a_locator_at_the_cap_passes_and_one_over_is_a_budget() {
        let at = format!(
            "builtin extracted 9\nS\tp\t{}\t0\t1\tx\tprose\tbody\t-\n",
            "a".repeat(1024)
        );
        assert_eq!(check(&at).0, Ok(()));
        assert!(check(&at).1.is_ok());
        let over = at.replace(&"a".repeat(1024), &"a".repeat(1025));
        assert_eq!(check(&over).0, Err(CODE_BUDGET));
        assert_eq!(check(&over).1.map(drop), Err(CODE_BUDGET.to_owned()));
        // 1024 characters that escape to 3072 are at the escaped cap; 1025 of 3 are over it.
        let escaped = |n: usize| {
            format!(
                "builtin extracted 9\nS\tp\t{}\t0\t1\tx\tprose\tbody\t-\n",
                "%".repeat(n)
            )
        };
        assert_eq!(check(&escaped(1024)).0, Ok(()));
        assert_eq!(check(&escaped(1025)).0, Err(CODE_BUDGET));
        assert_eq!(
            check(&escaped(1025)).1.map(drop),
            Err(CODE_BUDGET.to_owned())
        );
    }

    #[test]
    fn budget_failures_take_only_the_limits_of_their_name() {
        for (text, ok) in [
            ("builtin budget 1000000 segments", true),
            ("builtin budget 5 segments", false),
            ("plugin budget 1024 locator", true),
            ("plugin budget 3072 locator", true),
            ("plugin budget 2048 locator", false),
            ("plugin budget 33554432 text", true),
            ("plugin budget 67108864 in-flight", true),
            ("plugin budget 5 zip-entries", true),
            ("plugin budget 9007199254740992 zip-entries", false),
        ] {
            let (expect, got) = check(text);
            assert_eq!(expect.is_ok(), ok, "{text}");
            assert_eq!(got.is_ok(), ok, "{text}");
        }
    }

    #[test]
    fn text_that_is_not_a_reply_does_not_decode() {
        for text in [
            "",
            "x extracted 1",
            "builtin extracted",
            "builtin extracted one",
            "builtin budget 1",
            "builtin extracted 1 extra word",
            "builtin extracted 1\nS\ttoo\tfew",
            "builtin extracted 1\nS\tp\tl\ta\tb\tt\tprose\tbody\t-",
        ] {
            assert!(decode(text).is_none(), "{text:?}");
        }
    }

    // The caps the fuzzer cannot reach within `-max_len`, built directly.
    #[test]
    fn the_segment_and_text_caps_hold_at_the_edge() {
        let seg = |n: u64, text: String| {
            Segment::new(
                "p",
                n.to_string(),
                ByteSpan::new(0, 1),
                text,
                "prose",
                "body",
            )
        };
        let run = |segments: Vec<Segment>| {
            let reply = Reply::Read(Extraction::new(ReadOutcome::Extracted, segments, vec![]));
            validate(1, reply, Extractor::BuiltIn)
                .map(drop)
                .map_err(|e| e.code())
        };
        let many = |n: u64| (0..n).map(|i| seg(i, "x".to_owned())).collect::<Vec<_>>();
        assert_eq!(run(many(1_000_000)), Ok(()));
        assert_eq!(run(many(1_000_001)), Err(CODE_BUDGET));
        let big = |n: usize| vec![seg(0, "x".repeat(n))];
        assert_eq!(run(big(33_554_432)), Ok(()));
        assert_eq!(run(big(33_554_433)), Err(CODE_BUDGET));
    }
}
