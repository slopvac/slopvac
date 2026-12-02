//! Where a rule or category file that does not parse goes wrong, and what it names.
//!
//! Each parser reports a position in its own terms: `toml` a byte span, `serde_json` a line
//! and a byte column, `serde-saphyr` a location. This module turns each into a byte offset,
//! and [`LineIndex`] turns that into the line and code-point column of the positions contract.
//!
//! A key that no table member matches comes from a struct that embeds the `x-` extension keys
//! with `#[serde(flatten)]`. Serde buffers such a table before it rejects the key, so the
//! parser's position is the table's, not the key's. The loader then looks for the key in the
//! text next to that position and reports where the key is written. When it cannot find the
//! key, it keeps the table's position.

use frontmatter_spans::LineIndex;

use crate::error::LoadErrorKind;

/// A parse error with its one-based line and column, when they are known.
pub(crate) struct Located {
    pub(crate) line: Option<u32>,
    pub(crate) column: Option<u32>,
    pub(crate) kind: LoadErrorKind,
}

/// An unknown key and the keys its table defines.
#[derive(Debug, PartialEq, Eq)]
struct Unknown {
    key: String,
    expected: Vec<String>,
}

impl Unknown {
    fn into_kind(self) -> LoadErrorKind {
        let nearest =
            slopvac_messages::closest(&self.key, self.expected.iter().map(String::as_str))
                .map(str::to_owned);
        LoadErrorKind::UnknownKey {
            key: self.key,
            nearest,
        }
    }
}

/// Locate a `serde_json` error. The parser's position is the end of the table that holds
/// the unknown key, so the key is a member of the object that closes last before it.
pub(crate) fn json(text: &str, e: &serde_json::Error) -> Located {
    let reason = e.to_string();
    let anchor = json_offset(text, e.line(), e.column());
    locate(text, anchor, None, find_json_key, unknown(&reason), reason)
}

/// Locate a `toml` error. The parser's position is the start of the table.
pub(crate) fn toml(text: &str, e: &toml::de::Error) -> Located {
    let anchor = e.span().map(|s| s.start);
    let unknown = unknown(e.message());
    locate(
        text,
        anchor,
        None,
        find_key,
        unknown,
        e.message().to_owned(),
    )
}

/// Locate a `serde-saphyr` error. The reason leaves out the snippet the parser can render,
/// because the snippet quotes the document. The parser's position is the start of the table.
pub(crate) fn yaml(text: &str, e: &serde_saphyr::Error) -> Located {
    let bare = e.without_snippet();
    let unknown = match bare {
        serde_saphyr::Error::SerdeUnknownField {
            field, expected, ..
        } => Some(Unknown {
            key: field.clone(),
            expected: expected.iter().map(|n| (*n).to_owned()).collect(),
        }),
        serde_saphyr::Error::Message { msg, .. } => unknown(msg),
        _ => None,
    };
    let location = e.location();
    let anchor = location
        .and_then(|l| l.span().byte_offset())
        .and_then(|o| usize::try_from(o).ok());
    let fallback = location.and_then(|l| {
        let line = u32::try_from(l.line()).ok().filter(|n| *n > 0)?;
        Some((line, u32::try_from(l.column()).ok().filter(|n| *n > 0)))
    });
    locate(text, anchor, fallback, find_key, unknown, bare.to_string())
}

/// Finds where an unknown key is written, from the parser's position.
type FindKey = fn(&str, &str, usize) -> Option<usize>;

fn locate(
    text: &str,
    anchor: Option<usize>,
    fallback: Option<(u32, Option<u32>)>,
    find: FindKey,
    unknown: Option<Unknown>,
    reason: String,
) -> Located {
    let offset = match (&unknown, anchor) {
        (Some(u), Some(at)) => find(text, &u.key, at).or(anchor),
        _ => anchor,
    };
    let (line, column) = match offset {
        Some(offset) => {
            let at = LineIndex::new(text).line_col(offset);
            match (u32::try_from(at.line), u32::try_from(at.column)) {
                (Ok(line), Ok(column)) => (Some(line), Some(column)),
                _ => (None, None),
            }
        }
        None => fallback.map_or((None, None), |(line, column)| (Some(line), column)),
    };
    let kind = unknown.map_or(LoadErrorKind::Parse(reason), Unknown::into_kind);
    Located { line, column, kind }
}

/// The byte offset of a `serde_json` position: `column` bytes into `line`, both one-based,
/// which is the byte the parser stopped at. `None` for an error without a position.
fn json_offset(text: &str, line: usize, column: usize) -> Option<usize> {
    let start = match line {
        0 => return None,
        1 => 0,
        n => text.match_indices('\n').nth(n - 2)?.0 + 1,
    };
    Some((start + column.saturating_sub(1)).min(text.len()))
}

/// The unknown key of serde's `unknown field` message, with the keys it names as expected.
///
/// Serde words it as ``unknown field `k`, expected one of `a`, `b` `` (or `` `a` or `b` ``, or
/// `` `a` ``), or ``unknown field `k`, there are no fields``. `serde_json` appends the position.
/// The key is what the file wrote and may hold any text, so the split takes the last
/// separator: the expected names are table members and never hold one.
fn unknown(message: &str) -> Option<Unknown> {
    let rest = message.strip_prefix("unknown field `")?;
    if let Some((key, names)) = rest.rsplit_once("`, expected ") {
        let expected = names
            .split('`')
            .skip(1)
            .step_by(2)
            .map(str::to_owned)
            .collect();
        return Some(Unknown {
            key: key.to_owned(),
            expected,
        });
    }
    let (key, _) = rest.rsplit_once("`, there are no fields")?;
    Some(Unknown {
        key: key.to_owned(),
        expected: Vec::new(),
    })
}

/// The byte offset of `key` written as a key, nearest to `anchor` in `direction`.
///
/// A key is the bare, double-quoted or single-quoted name that starts a line or follows `{`,
/// `,` or a YAML sequence dash, and that a `:`, `=` or a dotted-key `.` follows.
fn find_key(text: &str, key: &str, anchor: usize, direction: Direction) -> Option<usize> {
    let needles = [
        key.to_owned(),
        serde_json::to_string(key).ok()?,
        format!("'{key}'"),
    ];
    let (base, hay) = match direction {
        Direction::Forward => (anchor, text.get(anchor..)?),
        Direction::Backward => (0, text.get(..anchor)?),
    };
    let hits = needles
        .iter()
        .filter(|n| !n.is_empty())
        .flat_map(|n| {
            hay.match_indices(n.as_str())
                .map(|(i, m)| (base + i, m.len()))
        })
        .inspect(|_| step(1))
        .filter(|&(at, len)| is_key_at(text, at, len))
        .map(|(at, _)| at);
    match direction {
        Direction::Forward => hits.min(),
        Direction::Backward => hits.max(),
    }
}

fn is_key_at(text: &str, at: usize, len: usize) -> bool {
    let (Some(before), Some(after)) = (text.get(..at), text.get(at + len..)) else {
        return false;
    };
    let full = before.len();
    let before = before.trim_end_matches([' ', '\t']);
    step(full - before.len());
    let mut back = before.chars().rev();
    let opens = match back.next() {
        None | Some('\n' | '\r' | '{' | ',') => true,
        Some('-') => back.next().is_none_or(char::is_whitespace),
        Some(_) => false,
    };
    let trimmed = after.trim_start_matches([' ', '\t']);
    step(after.len() - trimmed.len());
    opens && trimmed.starts_with([':', '=', '.'])
}

#[cfg(test)]
fn step(n: usize) {
    tests::STEPS.with(|s| s.set(s.get().saturating_add(n)));
}

#[cfg(not(test))]
fn step(_: usize) {}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|n| (*n).to_owned()).collect()
    }

    #[rstest]
    #[case::one_of("unknown field `mni`, expected one of `min`, `max`, `x`", "mni", &["min", "max", "x"])]
    #[case::two("unknown field `mni`, expected `min` or `max`", "mni", &["min", "max"])]
    #[case::one("unknown field `mni`, expected `min`", "mni", &["min"])]
    #[case::none("unknown field `mni`, there are no fields", "mni", &[])]
    #[case::json_position(
        "unknown field `mni`, expected `min` or `max` at line 3 column 9",
        "mni",
        &["min", "max"]
    )]
    #[case::key_with_the_separator(
        "unknown field `a`, expected `b`, expected `min`",
        "a`, expected `b",
        &["min"]
    )]
    fn serde_unknown_field_wording_yields_the_key_and_the_expected_names(
        #[case] message: &str,
        #[case] key: &str,
        #[case] expected: &[&str],
    ) {
        assert_eq!(
            unknown(message),
            Some(Unknown {
                key: key.to_owned(),
                expected: names(expected),
            })
        );
    }

    #[test]
    fn other_messages_name_no_unknown_key() {
        assert_eq!(unknown("missing field `title`"), None);
        assert_eq!(
            unknown("invalid type: unknown field `x`, expected `y`"),
            None
        );
    }

    #[rstest]
    #[case::toml_line("a = 1\n  sev = 2\n", "sev", 0, Direction::Forward, Some(8))]
    #[case::toml_inline("m = { a = 1, sev = 2 }\n", "sev", 0, Direction::Forward, Some(13))]
    #[case::toml_quoted("\"sev\" = 2\n", "sev", 0, Direction::Forward, Some(0))]
    #[case::yaml_dash("- sev: 1\n", "sev", 0, Direction::Forward, Some(2))]
    #[case::json_last(
        "{\"sev\": {\"sev\": 1}, \"b\": 2}",
        "sev",
        27,
        Direction::Backward,
        Some(9)
    )]
    #[case::value_not_key("a = \"sev\"\n", "sev", 0, Direction::Forward, None)]
    #[case::extension_suffix("x-sev: 1\n", "sev", 0, Direction::Forward, None)]
    #[case::longer_key("seven = 1\n", "sev", 0, Direction::Forward, None)]
    fn a_key_is_found_only_where_it_is_written_as_a_key(
        #[case] text: &str,
        #[case] key: &str,
        #[case] anchor: usize,
        #[case] direction: Direction,
        #[case] want: Option<usize>,
    ) {
        assert_eq!(find_key(text, key, anchor, direction), want);
    }

    #[test]
    fn a_json_position_is_the_byte_the_parser_stopped_at() {
        let text = "{\n  oops\n}";
        assert_eq!(json_offset(text, 2, 3), Some(4));
        assert_eq!(json_offset(text, 1, 1), Some(0));
        assert_eq!(json_offset(text, 0, 0), None);
        assert_eq!(json_offset(text, 9, 1), None);
    }

    thread_local! {
        /// The bytes and candidates a key search on this thread examined, through [`step`].
        pub(super) static STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// A whitespace-only key of 1 KiB, written after a 1.5 MiB run of spaces in a string, so
    /// the key text occurs in the run about 1,500 times.
    fn blank_key_case(syntax: &str) -> (String, u32) {
        let key = " ".repeat(1024);
        let pad = " ".repeat(1536 * 1024);
        match syntax {
            "json" => (
                format!("{{\n\"source\": \"s\",\n\"note\": \"{pad}\",\n\"{key}\": 1\n}}\n"),
                4,
            ),
            _ => (
                format!("source = \"s\"\nnote = \"{pad}\"\n\"{key}\" = 1\n"),
                3,
            ),
        }
    }

    /// The key search reads each byte of the text a bounded number of times, so a
    /// whitespace-only key in a file under the size cap costs work linear in the file.
    #[rstest]
    #[case::json("json")]
    #[case::toml("toml")]
    fn a_whitespace_only_key_is_found_in_linear_work(#[case] syntax: &str) {
        let (text, line) = blank_key_case(syntax);
        assert!(u64::try_from(text.len()).unwrap() < crate::MAX_RULE_FILE_BYTES);
        STEPS.with(|s| s.set(0));
        let located = match syntax {
            "json" => json(
                &text,
                &serde_json::from_str::<crate::Citation>(&text).unwrap_err(),
            ),
            _ => toml(
                &text,
                &toml::from_str::<crate::Citation>(&text).unwrap_err(),
            ),
        };
        let steps = STEPS.with(std::cell::Cell::get);
        assert!(
            matches!(&located.kind, LoadErrorKind::UnknownKey { key, .. } if key.len() == 1024),
            "{}",
            located.kind
        );
        assert_eq!((located.line, located.column), (Some(line), Some(1)));
        assert!(
            steps <= 4 * text.len(),
            "{steps} steps for {} bytes",
            text.len()
        );
    }
}
