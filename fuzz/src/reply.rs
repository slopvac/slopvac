//! A binary extractor's reply in a text form, and the validator's rules written out again.
//!
//! The `extract_reply` property (proptest in `cases.rs`) decodes its input with [`decode`], calls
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
//! - `extractor` is `builtin`; any other word is `plugin`.
//! - `kind` is `extracted`, `empty` or `no-source` for a read document, `declined-unknown`,
//!   `declined-variant`, `encrypted`, `malformed` or `budget` for a failure. A failure takes
//!   no records. `budget` takes the budget name as the fourth word. Any other word is
//!   `extracted`.
//! - `number` is the file length in bytes of a read document, and the limit of `budget`.
//!   A word that is not a number is 0 in the header and `u64::MAX` in a span.
//! - In a segment, the kind field `-` is no kind. In a skipped entry, `-` as the locator or
//!   the media type is none. A text with a tab or a line break cannot be written.
//!
//! No input is dropped. Decoding never rejects: a malformed header word or record becomes
//! the field value that the reply then carries (a missing field is the empty string), so
//! `validate` runs on every input and must refuse the reply the oracle refuses. A line whose
//! first field is not `S` is a skipped entry.

use slopvac_extract::{
    BudgetName, ByteSpan, DeclineReason, Extraction, Extractor, Failure, Outcome, ReadOutcome,
    Reply, Segment, Unsupported, ValidationError, validate,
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

/// Read `text` as a reply. It never fails: see the module docs.
#[must_use]
pub fn decode(text: &str) -> Decoded {
    let mut lines = text.lines();
    let mut head = lines.next().unwrap_or_default().split(' ');
    let extractor = match head.next() {
        Some("builtin") => Extractor::BuiltIn,
        _ => Extractor::Plugin,
    };
    let kind = head.next().unwrap_or_default();
    let number: u64 = head.next().and_then(|w| w.parse().ok()).unwrap_or(0);
    let name = head.next().unwrap_or_default();
    let failure = |failure| Reply::Failed(failure);
    let reply = match kind {
        "declined-unknown" => failure(Failure::Declined(DeclineReason::UnknownFormat)),
        "declined-variant" => failure(Failure::Declined(DeclineReason::VariantUnsupported)),
        "encrypted" => failure(Failure::Encrypted),
        "malformed" => failure(Failure::Malformed),
        "budget" => failure(Failure::Budget {
            budget: BudgetName::parse(name),
            limit: number,
        }),
        "empty" => read(ReadOutcome::Empty, lines),
        "no-source" => read(ReadOutcome::NoSource, lines),
        _ => read(ReadOutcome::Extracted, lines),
    };
    Decoded {
        extractor,
        byte_length: number,
        reply,
    }
}

fn read<'a>(outcome: ReadOutcome, lines: impl Iterator<Item = &'a str>) -> Reply {
    let mut segments = Vec::new();
    let mut unsupported = Vec::new();
    for line in lines.filter(|l| !l.is_empty()) {
        let fields: Vec<&str> = line.split('\t').collect();
        let field = |at: usize| fields.get(at).copied().unwrap_or_default();
        // A span word that is not a number is the largest span, which no file holds.
        let span = |at: usize| field(at).parse().unwrap_or(u64::MAX);
        if field(0) == "S" {
            let segment = Segment::new(
                field(1),
                field(2),
                ByteSpan::new(span(3), span(4)),
                field(5),
                field(6),
                field(7),
            );
            segments.push(if field(8) == "-" {
                segment
            } else {
                segment.with_kind(field(8))
            });
        } else {
            let mut entry = Unsupported::new(field(1));
            if field(2) != "-" {
                entry = entry.with_locator(field(2));
            }
            if field(3) != "-" {
                entry = entry.with_media_type(field(3));
            }
            unsupported.push(entry);
        }
    }
    Reply::Read(Extraction::new(outcome, segments, unsupported))
}

/// `docs/contract/plugin-protocol.md:272`: a control character (U+0000 to U+001F, U+007F to
/// U+009F) or a bidirectional control (U+061C, U+200E, U+200F, U+202A to U+202E, U+2066 to
/// U+2069).
const fn forbidden(c: char) -> bool {
    matches!(
        c,
        '\u{0}'..='\u{1F}'
            | '\u{7F}'..='\u{9F}'
            | '\u{61C}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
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

/// Every budget of `docs/contract/plugin-protocol.md:316-320` that a read result breaches, as
/// name and limit. The contract does not order the checks, so a reply that breaches more than
/// one cap may be refused naming any of them.
fn breached_budgets(segments: &[Segment], unsupported: &[Unsupported]) -> Vec<(&'static str, u64)> {
    let mut hits = Vec::new();
    let count = segments.len() as u64 + unsupported.len() as u64;
    if count > MAX_SEGMENTS {
        hits.push(("segments", MAX_SEGMENTS));
    }
    let mut names = |part: &str, locator: Option<&str>| {
        if part.chars().count() > MAX_PART_CHARS {
            hits.push(("part", MAX_PART_CHARS as u64));
        }
        if let Some(locator) = locator {
            if locator.chars().count() > MAX_LOCATOR_CHARS {
                hits.push(("locator", MAX_LOCATOR_CHARS as u64));
            }
            if escaped_chars(locator) > MAX_ESCAPED_LOCATOR_CHARS {
                hits.push(("locator", MAX_ESCAPED_LOCATOR_CHARS as u64));
            }
        }
    };
    let mut text = 0_u64;
    for s in segments {
        names(&s.part, Some(&s.locator));
        text += s.text.len() as u64;
    }
    for u in unsupported {
        names(&u.part, u.locator.as_deref());
    }
    if text > MAX_TEXT_BYTES {
        hits.push(("text", MAX_TEXT_BYTES));
    }
    hits.sort_unstable();
    hits.dedup();
    hits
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

/// What `validate` must refuse a reply with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The stable code.
    pub code: &'static str,
    /// The budgets that the reply breaches, as name and limit, when the code is
    /// [`CODE_BUDGET`]. The refusal names any one of them.
    pub budgets: Vec<(&'static str, u64)>,
}

impl Refusal {
    const fn invalid(code: &'static str) -> Self {
        Self {
            code,
            budgets: Vec::new(),
        }
    }
}

/// What `validate` must answer for `decoded`: `Ok(())` for output it accepts, or the refusal
/// it must give.
///
/// # Errors
/// The expected code, and the budget it names, when the reply must be refused.
pub fn expected(decoded: &Decoded) -> Result<(), Refusal> {
    let invalid = Refusal::invalid(match decoded.extractor {
        Extractor::Plugin => CODE_INVALID_PLUGIN,
        _ => CODE_INVALID_BUILT_IN,
    });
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
            let budgets = breached_budgets(&extraction.segments, &extraction.unsupported);
            if !budgets.is_empty() {
                Err(Refusal {
                    code: CODE_BUDGET,
                    budgets,
                })
            } else if breaks_a_rule(extraction, decoded.byte_length) {
                Err(invalid)
            } else {
                Ok(())
            }
        }
        _ => Ok(()),
    }
}

/// Whether the outcome of `validate` is the reply that was sent: a read document is a read
/// document with the same segments in the same order, and a failure is the same failure.
///
/// # Errors
/// What differs.
pub fn outcome_matches(sent: &Reply, got: &Outcome) -> Result<(), String> {
    match (sent, got) {
        (Reply::Read(sent), Outcome::Read(valid)) => {
            if valid.segments().len() != sent.segments.len() {
                return Err(format!(
                    "segments {} of {}",
                    valid.segments().len(),
                    sent.segments.len()
                ));
            }
            if valid.unsupported() != sent.unsupported.as_slice() {
                return Err("the skipped entries differ".to_owned());
            }
            // `plugin-protocol.md:269`: the segments are numbered s1 to sN in reading order.
            for (n, (got, was)) in valid.segments().iter().zip(&sent.segments).enumerate() {
                let id = format!("s{}", n + 1);
                if got.id().as_str() != id
                    || (got.part(), got.locator(), got.text())
                        != (&*was.part, &*was.locator, &*was.text)
                {
                    return Err(format!("segment {id} differs: {got:?} for {was:?}"));
                }
            }
            Ok(())
        }
        (Reply::Failed(sent), Outcome::Failed(got)) if sent == got => Ok(()),
        _ => Err(format!("sent {sent:?}, accepted as {got:?}")),
    }
}

/// What `validate` answers: the outcome that it accepts, or the refusal.
pub type Verdict = Result<Outcome, ValidationError>;

/// Run one input: decode it, validate it, and compare with the oracle. This is the whole of
/// the `extract_reply` property.
///
/// # Errors
/// The first disagreement.
pub fn judge(text: &str) -> Result<(), String> {
    judge_with(text, validate)
}

/// [`judge`] with the validator named, so that a test can inject the answer it judges.
///
/// # Errors
/// The first disagreement.
pub fn judge_with(
    text: &str,
    validator: impl FnOnce(u64, Reply, Extractor) -> Verdict,
) -> Result<(), String> {
    let decoded = decode(text);
    let result = validator(
        decoded.byte_length,
        decoded.reply.clone(),
        decoded.extractor,
    );
    match (expected(&decoded), result) {
        (Ok(()), Ok(outcome)) => outcome_matches(&decoded.reply, &outcome),
        (Err(want), Err(got)) => {
            if got.code() != want.code {
                return Err(format!("want {}, got {got}", want.code));
            }
            let named = match &got {
                ValidationError::Budget { budget, limit } => Some((budget.as_str(), *limit)),
                _ => None,
            };
            let fits = match named {
                Some(hit) => want.budgets.contains(&hit),
                None => want.budgets.is_empty(),
            };
            if fits {
                Ok(())
            } else {
                Err(format!("want one of {:?}, got {named:?}", want.budgets))
            }
        }
        (want, got) => Err(format!("oracle {want:?}, validate {got:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "builtin extracted 100\n\
        S\tword/document.xml\tw:p[1]\t0\t8\tHello there.\tprose\tbody\t-\n\
        S\tword/comments.xml\tw:c[1]\t0\t8\tReword this.\tprose\tcomment\telement\n\
        U\tword/media/a.bin\t-\tapplication/octet-stream\n";

    type Pair = (Result<(), Refusal>, Verdict);

    fn check(text: &str) -> Pair {
        let decoded = decode(text);
        let result = validate(
            decoded.byte_length,
            decoded.reply.clone(),
            decoded.extractor,
        );
        (expected(&decoded), result)
    }

    fn code(verdict: Pair) -> (Option<&'static str>, Option<&'static str>) {
        (
            verdict.0.err().map(|r| r.code),
            verdict.1.err().map(|e| e.code()),
        )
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
        assert_eq!(judge(GOOD), Ok(()));
    }

    #[test]
    fn each_rule_has_a_text_that_breaks_only_it() {
        let break_one = |from: &str, to: &str| GOOD.replacen(from, to, 1);
        for (text, want) in [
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
            (break_one("w:p[1]", "w:\u{61C}p"), CODE_INVALID_BUILT_IN),
            (break_one("w:p[1]", "w:\u{200E}p"), CODE_INVALID_BUILT_IN),
            (break_one("w:p[1]", "w:\u{200F}p"), CODE_INVALID_BUILT_IN),
            (
                break_one("word/document.xml", "word/\u{200E}document.xml"),
                CODE_INVALID_BUILT_IN,
            ),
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
            assert_eq!(code(check(&text)), (Some(want), Some(want)), "{text:?}");
            assert_eq!(judge(&text), Ok(()), "{text:?}");
        }
    }

    // `decode` used to drop any input with a bad header word or record, so `validate` never
    // saw one. Each of these must decode to a reply that `validate` then refuses.
    #[test]
    fn a_malformed_header_decodes_to_a_reply_that_validate_refuses() {
        for text in [
            "",
            "x extracted 1",
            "builtin extracted",
            "builtin extracted one",
            "builtin extracted 1 extra word",
            "garbage",
        ] {
            let decoded = decode(text);
            assert!(matches!(decoded.reply, Reply::Read(_)) || text.contains("budget"));
            // The unknown extractor word is a plugin, an unknown kind is a read document with
            // no segments, and `validate` refuses that.
            let (want, got) = code(check(text));
            assert!(want.is_some() && want == got, "{text:?}: {want:?} {got:?}");
            assert_eq!(judge(text), Ok(()), "{text:?}");
        }
        assert_eq!(decode("x extracted 1").extractor, Extractor::Plugin);
        assert_eq!(decode("builtin extracted one").byte_length, 0);
        // A budget with no name is a name that is not listed, so any limit is in range.
        assert_eq!(code(check("builtin budget 1")), (None, None));
    }

    #[test]
    fn a_malformed_record_decodes_to_a_reply_that_validate_refuses() {
        for text in [
            "builtin extracted 1\nS\ttoo\tfew",
            "builtin extracted 1\nS\tp\tl\ta\tb\tt\tprose\tbody\t-",
            "builtin extracted 9\nS\tp\tl\t0\tb\tt\tprose\tbody\t-",
            "builtin extracted 9\nS\tp\tl\t0\t1\tt\tprose\tbody\t-\textra",
            "builtin extracted 9\nX\tp",
            "builtin extracted 9\nU",
        ] {
            let decoded = decode(text);
            let Reply::Read(read) = &decoded.reply else {
                panic!("not a read reply: {text:?}");
            };
            assert_eq!(read.segments.len() + read.unsupported.len(), 1, "{text:?}");
            let (want, got) = code(check(text));
            // A span word that is not a number is the largest span, a missing field is empty.
            // The record with a stray last field keeps its first nine fields and is valid.
            if text.ends_with("extra") {
                assert_eq!((want, got), (None, None), "{text:?}");
            } else {
                assert_eq!(want, Some(CODE_INVALID_BUILT_IN), "{text:?}");
                assert_eq!(got, want, "{text:?}");
            }
            assert_eq!(judge(text), Ok(()), "{text:?}");
        }
    }

    #[test]
    fn an_accepted_reply_with_the_wrong_outcome_variant_is_a_mismatch() {
        let decoded = decode(GOOD);
        let Ok(read) = validate(
            decoded.byte_length,
            decoded.reply.clone(),
            decoded.extractor,
        ) else {
            panic!("GOOD is accepted");
        };
        assert_eq!(outcome_matches(&decoded.reply, &read), Ok(()));
        // A read document accepted as a failure, a failure accepted as a read document, and
        // a failure accepted as another failure.
        let failed = Outcome::Failed(Failure::Encrypted);
        assert!(outcome_matches(&decoded.reply, &failed).is_err());
        assert!(outcome_matches(&Reply::Failed(Failure::Encrypted), &read).is_err());
        assert!(outcome_matches(&Reply::Failed(Failure::Malformed), &failed).is_err());
        assert_eq!(
            outcome_matches(&Reply::Failed(Failure::Encrypted), &failed),
            Ok(())
        );
        // Segments that differ from the ones sent.
        let other = decode(&GOOD.replace("Hello there.", "Hello you."));
        assert!(outcome_matches(&other.reply, &read).is_err());
        // A read reply that validate accepts as a failure is caught by `judge` through the
        // same comparison: each failure kind of the header gives its own failure back.
        for kind in [
            "declined-unknown",
            "declined-variant",
            "encrypted",
            "malformed",
        ] {
            assert_eq!(judge(&format!("builtin {kind} 0")), Ok(()), "{kind}");
        }
    }

    #[test]
    fn a_locator_with_a_bidirectional_mark_is_refused_by_both_sides() {
        // The nightly crash of slopvac-8l4.23.121: line separators around one U+200E.
        let path = format!(
            "{}/seeds/extract_reply/regression-slopvac-8l4.23.121",
            env!("CARGO_MANIFEST_DIR")
        );
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains('\u{200E}'));
        assert_eq!(
            code(check(&text)),
            (Some(CODE_INVALID_BUILT_IN), Some(CODE_INVALID_BUILT_IN))
        );
        assert_eq!(judge(&text), Ok(()));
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
        let locator_1024 = Refusal {
            code: CODE_BUDGET,
            budgets: vec![("locator", 1024)],
        };
        assert_eq!(check(&over).0, Err(locator_1024));
        assert_eq!(
            check(&over).1,
            Err(ValidationError::Budget {
                budget: BudgetName::Locator,
                limit: 1024
            })
        );
        // 1024 characters that escape to 3072 are at the escaped cap; 1025 of 3 are over it.
        let escaped = |n: usize| {
            format!(
                "builtin extracted 9\nS\tp\t{}\t0\t1\tx\tprose\tbody\t-\n",
                "%".repeat(n)
            )
        };
        assert_eq!(check(&escaped(1024)).0, Ok(()));
        // 1025 characters are over the sent cap first, as the section orders the checks.
        assert_eq!(
            check(&escaped(1025)).1,
            Err(ValidationError::Budget {
                budget: BudgetName::Locator,
                limit: 1024
            })
        );
        // Under 1024 characters, the escaped cap alone: U+202A escapes to 9 code points.
        let bidi = |n: usize| {
            format!(
                "builtin extracted 9\nS\tp\t{}\t0\t1\tx\tprose\tbody\t-\n",
                "\u{202A}".repeat(n)
            )
        };
        // The bidirectional control is a forbidden character too, but the budgets come first.
        let over = check(&bidi(342)).1.expect_err("over the escaped cap");
        assert_eq!(
            over,
            ValidationError::Budget {
                budget: BudgetName::Locator,
                limit: 3072
            }
        );
        let under = check(&bidi(341)).1.expect_err("a forbidden character");
        assert!(
            matches!(under, ValidationError::Invalid { .. }),
            "{under:?}"
        );
        for n in [341, 342] {
            assert_eq!(judge(&bidi(n)), Ok(()), "{n}");
        }
        assert_eq!(judge(&escaped(1025)), Ok(()));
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
            validate(1, reply, Extractor::BuiltIn).map(drop)
        };
        let many = |n: u64| (0..n).map(|i| seg(i, "x".to_owned())).collect::<Vec<_>>();
        assert_eq!(run(many(1_000_000)), Ok(()));
        // The segment cap specifically: `extract-budget` naming `segments` and 1,000,000.
        let error = run(many(1_000_001)).expect_err("one over the segment cap");
        assert_eq!(error.code(), CODE_BUDGET);
        assert_eq!(
            error,
            ValidationError::Budget {
                budget: BudgetName::Segments,
                limit: 1_000_000
            }
        );
        let big = |n: usize| vec![seg(0, "x".repeat(n))];
        assert_eq!(run(big(33_554_432)), Ok(()));
        assert_eq!(
            run(big(33_554_433)),
            Err(ValidationError::Budget {
                budget: BudgetName::Text,
                limit: 33_554_432
            })
        );
    }

    // The `judge` tests below inject the validator's answer, so each runs the comparison that
    // the target runs. Replacing the accepted branch of `judge_with` by `Ok(())` fails
    // `an_accepted_reply_must_be_the_reply_that_was_sent`.
    fn accepted(text: &str) -> Outcome {
        let decoded = decode(text);
        validate(decoded.byte_length, decoded.reply, decoded.extractor).expect("accepted")
    }

    fn answering(answer: Verdict) -> impl FnOnce(u64, Reply, Extractor) -> Verdict {
        move |_, _, _| answer
    }

    fn over_locator(chars: usize) -> String {
        format!(
            "builtin extracted 9\nS\tp\t{}\t0\t1\tx\tprose\tbody\t-\n",
            "a".repeat(chars)
        )
    }

    #[test]
    fn an_accepted_reply_must_be_the_reply_that_was_sent() {
        let right = accepted(GOOD);
        assert_eq!(judge_with(GOOD, answering(Ok(right.clone()))), Ok(()));
        // The wrong variant: a failure for a read document, and the other way round.
        let failed = Outcome::Failed(Failure::Encrypted);
        assert!(judge_with(GOOD, answering(Ok(failed.clone()))).is_err());
        assert!(judge_with("builtin encrypted 0", answering(Ok(right))).is_err());
        assert!(judge_with("builtin malformed 0", answering(Ok(failed.clone()))).is_err());
        assert_eq!(
            judge_with("builtin encrypted 0", answering(Ok(failed))),
            Ok(())
        );
        // The right variant with other segments.
        let other = accepted(&GOOD.replace("Hello there.", "Hello you."));
        assert!(judge_with(GOOD, answering(Ok(other))).is_err());
    }

    #[test]
    fn a_refusal_of_an_accepted_reply_or_an_acceptance_of_a_refused_one_is_a_disagreement() {
        let refused = ValidationError::Budget {
            budget: BudgetName::Segments,
            limit: 1_000_000,
        };
        assert!(judge_with(GOOD, answering(Err(refused))).is_err());
        let over = over_locator(1025);
        assert!(judge_with(&over, answering(Ok(accepted(GOOD)))).is_err());
    }

    #[test]
    fn a_refused_reply_must_name_the_budget_and_limit_that_it_breaches() {
        let over = over_locator(1025);
        let named = |budget, limit| answering(Err(ValidationError::Budget { budget, limit }));
        assert_eq!(judge_with(&over, named(BudgetName::Locator, 1024)), Ok(()));
        // The wrong limit, the wrong name, and a code that is no budget.
        assert!(judge_with(&over, named(BudgetName::Locator, 3072)).is_err());
        assert!(judge_with(&over, named(BudgetName::Part, 1024)).is_err());
        assert!(judge_with(&over, named(BudgetName::Text, 1024)).is_err());
        let invalid = check(&GOOD.replacen("prose", "Prose", 1))
            .1
            .expect_err("invalid");
        assert!(judge_with(&over, answering(Err(invalid.clone()))).is_err());
        // A reply that breaks only a field rule takes no budget.
        let broken = GOOD.replacen("prose", "Prose", 1);
        assert_eq!(judge_with(&broken, answering(Err(invalid))), Ok(()));
        assert!(judge_with(&broken, named(BudgetName::Locator, 1024)).is_err());
    }

    // 1025 percent signs breach the sent cap (1024) and the escaped cap (3072), and the
    // contract orders neither check, so either name and limit is right, and no other.
    #[test]
    fn a_reply_that_breaches_two_caps_may_be_refused_naming_either() {
        let text = format!(
            "builtin extracted 9\nS\tp\t{}\t0\t1\tx\tprose\tbody\t-\n",
            "%".repeat(1025)
        );
        let named = |budget, limit| answering(Err(ValidationError::Budget { budget, limit }));
        assert_eq!(judge_with(&text, named(BudgetName::Locator, 1024)), Ok(()));
        assert_eq!(judge_with(&text, named(BudgetName::Locator, 3072)), Ok(()));
        assert!(judge_with(&text, named(BudgetName::Locator, 2048)).is_err());
        assert!(judge_with(&text, named(BudgetName::Part, 1024)).is_err());
    }
}
