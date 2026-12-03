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

/// Finds where the file writes an unknown key, from the parser's position.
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

/// The byte offset of the first place at or after `anchor` where the text writes `key` as a key.
///
/// One pass reads the text from `anchor` as key tokens. A key token starts a line or follows
/// `{`, `,` or a YAML sequence dash, after any spaces or tabs. It is a double-quoted or
/// single-quoted name, or a bare name that runs to the next `:`, `=`, `,`, `{`, `}` or line
/// end, and a `:`, `=` or dotted-key `.` follows it. The scan reads each token once and goes
/// on after it, so its work is linear in the text.
fn find_key(text: &str, key: &str, anchor: usize) -> Option<usize> {
    let double = serde_json::to_string(key).ok()?;
    let single = format!("'{key}'");
    let bytes = text.as_bytes();
    let mut opens = opens_at(bytes, anchor);
    let mut i = anchor;
    while i < bytes.len() {
        if !opens {
            step(1);
            opens = matches!(bytes.get(i), Some(b'\n' | b'\r' | b'{' | b','));
            i += 1;
            continue;
        }
        opens = false;
        let at = skip_blanks(bytes, i);
        match bytes.get(at).copied() {
            Some(b'-') if bytes.get(at + 1).is_none_or(u8::is_ascii_whitespace) => {
                i = at + 1;
                opens = true;
            }
            Some(quote @ (b'"' | b'\'')) => match quoted_end(bytes, at, quote) {
                Ok(end) => {
                    let after = skip_blanks(bytes, end);
                    let named = text
                        .get(at..end)
                        .is_some_and(|token| token == double || token == single);
                    if named && matches!(bytes.get(after), Some(b':' | b'=' | b'.')) {
                        return Some(at);
                    }
                    i = after;
                }
                Err(stop) => i = stop,
            },
            Some(_) => {
                let end = bare_end(bytes, at);
                let named = text
                    .get(at..end)
                    .is_some_and(|token| is_bare_key(token.trim_end_matches([' ', '\t']), key));
                if named && matches!(bytes.get(end), Some(b':' | b'=')) {
                    return Some(at);
                }
                i = end;
            }
            None => break,
        }
    }
    None
}

/// Whether a key token may start at `at`: at the start of the text, or after a line end,
/// `{`, `,` or a YAML sequence dash, with only spaces or tabs between.
fn opens_at(bytes: &[u8], at: usize) -> bool {
    let mut i = at;
    while i > 0 && bytes.get(i - 1).copied().is_some_and(is_blank) {
        i -= 1;
    }
    step(at - i);
    match i.checked_sub(1).and_then(|j| bytes.get(j)) {
        None | Some(b'\n' | b'\r' | b'{' | b',') => true,
        Some(b'-') => i
            .checked_sub(2)
            .and_then(|j| bytes.get(j))
            .is_none_or(u8::is_ascii_whitespace),
        Some(_) => false,
    }
}

/// Whether the bare token `token` is `key`, alone or as the first part of a dotted key.
fn is_bare_key(token: &str, key: &str) -> bool {
    !key.is_empty()
        && token.strip_prefix(key).is_some_and(|rest| {
            rest.is_empty() || rest.trim_start_matches([' ', '\t']).starts_with('.')
        })
}

/// Spaces and tabs, which may surround a key.
fn is_blank(b: u8) -> bool {
    b == b' ' || b == b'\t'
}

/// The first offset at or after `from` that holds no space or tab.
fn skip_blanks(bytes: &[u8], from: usize) -> usize {
    let mut i = from;
    while bytes.get(i).copied().is_some_and(is_blank) {
        i += 1;
    }
    step(i - from);
    i
}

/// The end of the bare token that starts at `start`: the first `:`, `=`, `,`, `{`, `}` or
/// line end, or the end of the text.
fn bare_end(bytes: &[u8], start: usize) -> usize {
    let end = bytes
        .get(start..)
        .and_then(|rest| {
            rest.iter()
                .position(|b| matches!(b, b':' | b'=' | b',' | b'{' | b'}' | b'\n' | b'\r'))
        })
        .map_or(bytes.len(), |n| start + n);
    step(end.saturating_sub(start));
    end
}

/// The end, after the closing quote, of the string that `quote` opens at `start`. A backslash
/// escapes the next byte of a double-quoted string. `Err` holds where the scan stopped when a
/// line or the text ends first.
fn quoted_end(bytes: &[u8], start: usize, quote: u8) -> Result<usize, usize> {
    let mut i = start + 1;
    let end = loop {
        match bytes.get(i).copied() {
            None | Some(b'\n' | b'\r') => break Err(i.min(bytes.len())),
            Some(b'\\') if quote == b'"' => i += 2,
            Some(b) if b == quote => break Ok(i + 1),
            Some(_) => i += 1,
        }
    };
    step(i.min(bytes.len()) - start);
    end
}

/// One open object or array of a JSON text, as [`find_json_key`] reads it.
struct Frame {
    object: bool,
    /// The next string of the object is a member name.
    expects_key: bool,
    /// The offset of the first member named as the key sought.
    found: Option<usize>,
}

/// The byte offset of `key` as a member name of the object that `serde_json` rejected.
///
/// `serde_json` stops on the closing brace of the object that holds the unknown key. So the
/// object is the one whose brace is at `anchor`, or else, when no brace is there, the one whose
/// brace is at `anchor - 1`. The brace at `anchor` wins even when another object closes right
/// before it, so a nested `x-` object that ends beside its holder never stands for it. One
/// forward pass reads the text as JSON up to the anchor and notes the first member of each
/// object that has the name. A member of a nested object, such as an `x-` extension, belongs to
/// that object only, so it never stands for a member of the object that holds it.
fn find_json_key(text: &str, key: &str, anchor: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut stack: Vec<Frame> = Vec::new();
    let mut just_before = None;
    let mut i = 0;
    while i <= anchor {
        let Some(&b) = bytes.get(i) else { break };
        match b {
            b'{' | b'[' => stack.push(Frame {
                object: b == b'{',
                expects_key: b == b'{',
                found: None,
            }),
            b'}' | b']' => {
                let frame = stack.pop();
                if let Some(frame) = frame.filter(|_| b == b'}') {
                    if i + 1 == anchor {
                        just_before = frame.found;
                    } else if i == anchor {
                        return frame.found;
                    }
                }
            }
            b',' => {
                if let Some(top) = stack.last_mut() {
                    top.expects_key = top.object;
                }
            }
            b'"' => {
                let end = match quoted_end(bytes, i, b'"') {
                    Ok(end) | Err(end) => end,
                };
                if let Some(top) = stack.last_mut()
                    && top.expects_key
                {
                    top.expects_key = false;
                    let named = text
                        .get(i..end)
                        .and_then(|raw| serde_json::from_str::<String>(raw).ok())
                        .is_some_and(|name| name == key);
                    if named && top.found.is_none() {
                        top.found = Some(i);
                    }
                }
                i = end;
                continue;
            }
            _ => {}
        }
        step(1);
        i += 1;
    }
    just_before
}

/// Counts the bytes a key search reads, so a test can bound its work.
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
    #[case::toml_line("a = 1\n  sev = 2\n", "sev", 0, Some(8))]
    #[case::toml_inline("m = { a = 1, sev = 2 }\n", "sev", 0, Some(13))]
    #[case::toml_quoted("\"sev\" = 2\n", "sev", 0, Some(0))]
    #[case::toml_dotted("sev.x = 2\n", "sev", 0, Some(0))]
    #[case::yaml_dash("- sev: 1\n", "sev", 0, Some(2))]
    #[case::yaml_spaced_key("long name: 1\n", "long name", 0, Some(0))]
    #[case::after_anchor("sev = 1\n[t]\nsev = 2\n", "sev", 8, Some(12))]
    #[case::value_not_key("a = \"sev\"\n", "sev", 0, None)]
    #[case::extension_suffix("x-sev: 1\n", "sev", 0, None)]
    #[case::longer_key("seven = 1\n", "sev", 0, None)]
    fn a_key_is_found_only_where_it_is_written_as_a_key(
        #[case] text: &str,
        #[case] key: &str,
        #[case] anchor: usize,
        #[case] want: Option<usize>,
    ) {
        assert_eq!(find_key(text, key, anchor), want);
    }

    /// `serde_json` stops after the closing brace of the object that rejected the key, or on
    /// it when it is the last byte. The key is a member of that object, never of one inside it.
    #[rstest]
    #[case::outer_object("{\"sev\": {\"sev\": 1}, \"b\": 2}", 27, Some(1))]
    #[case::inner_object("{\"sev\": {\"sev\": 1}, \"b\": 2}", 18, Some(9))]
    #[case::later_extension("{\"a\": 1, \"x-n\": {\"sev\": 1}, \"sev\": 2}", 37, Some(28))]
    #[case::on_the_last_brace("{\"sev\": 1, \"x\": {\"a\": 1}}", 24, Some(1))]
    #[case::beside_an_extension("{\"sev\": 1, \"x-n\": {\"sev\": 2}}", 28, Some(1))]
    #[case::in_a_value("{\"a\": \"\\\"sev\\\": 1\", \"b\": 2}", 27, None)]
    fn a_json_key_is_a_member_of_the_object_the_parser_rejected(
        #[case] text: &str,
        #[case] anchor: usize,
        #[case] want: Option<usize>,
    ) {
        assert_eq!(find_json_key(text, "sev", anchor), want);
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
