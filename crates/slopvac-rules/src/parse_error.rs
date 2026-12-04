//! Where a rule or category file that does not parse goes wrong, and what it names.
//!
//! Each parser reports a position in its own terms: `toml` a byte span, `serde_json` a line
//! and a byte column, `serde-saphyr` a location. This module turns each into a byte offset,
//! and [`LineIndex`] turns that into the line and code-point column of the positions contract.
//!
//! A key that no table member matches comes from a struct that embeds the `x-` extension keys
//! with `#[serde(flatten)]`. Serde buffers such a table before it rejects the key, so the
//! parser's position is the table's, not the key's. The loader then reads the members of the
//! table at that position and reports where the member with the key's name is written. For
//! TOML and YAML it takes the members and their spans from the parser's own tree (`toml`'s
//! spanned document, the `serde-saphyr` parser's event marks), so text inside a string or a
//! block scalar is never read as a key. `serde_json` exposes no spans, so a JSON text is read as
//! JSON tokens up to the parser's position. When the loader cannot find the key, it keeps the
//! table's position.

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
    let find = |key: &str, at: usize| find_json_key(text, key, at);
    locate(text, anchor, None, &find, unknown(&reason), reason)
}

/// Read a TOML rule file into `T`, locating the error of a rejected one.
///
/// The text is parsed once. `T` is read from a copy of that parse (a linear copy, no second
/// parse), and a rejected file's key spans come from the original. The parser's position is the
/// start of the table it rejected.
pub(crate) fn toml<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, Located> {
    step(text.len());
    let root = match parse_toml(text) {
        Ok(root) => root,
        Err(e) => return Err(locate_toml(text, None, &e)),
    };
    T::deserialize(toml::de::Deserializer::from(root.clone()))
        .map_err(|e| locate_toml(text, Some(&root), &e))
}

/// The one place a TOML rule file is parsed. A test counts the calls, so a second parse of the
/// same text fails it.
fn parse_toml(text: &str) -> Result<toml::Spanned<toml::de::DeTable<'_>>, toml::de::Error> {
    #[cfg(test)]
    tests::PARSES.with(|p| p.set(p.get() + 1));
    toml::de::DeTable::parse(text)
}

fn locate_toml(
    text: &str,
    root: Option<&toml::Spanned<toml::de::DeTable<'_>>>,
    e: &toml::de::Error,
) -> Located {
    let anchor = e.span().map(|s| s.start);
    let unknown = unknown(e.message());
    let find = |key: &str, at: usize| root.and_then(|root| find_toml_key(root, key, at));
    locate(text, anchor, None, &find, unknown, e.message().to_owned())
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
    locate(
        text,
        anchor,
        fallback,
        &|key, at| find_yaml_key(text, key, at),
        unknown,
        bare.to_string(),
    )
}

/// Finds where the file writes an unknown key, from the parser's position.
type FindKey<'a> = &'a dyn Fn(&str, usize) -> Option<usize>;

fn locate(
    text: &str,
    anchor: Option<usize>,
    fallback: Option<(u32, Option<u32>)>,
    find: FindKey<'_>,
    unknown: Option<Unknown>,
    reason: String,
) -> Located {
    let offset = match (&unknown, anchor) {
        (Some(u), Some(at)) => find(&u.key, at).or(anchor),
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

/// The byte offset of `key` as a member name of the TOML table that starts at `anchor`.
///
/// `toml` reports the span of the table it rejected, so the table is one that starts at
/// `anchor` in the parser's spanned document, and the key is one of its members. The first such
/// table, outer before inner, that has a member of the name gives the member's span. This runs
/// only after [`toml()`] has rejected the text, and it reads the parse that call made, so the text
/// is not parsed again. It costs one walk that visits each table, array and member once.
/// `None` when no such table holds the key.
fn find_toml_key(
    root: &toml::Spanned<toml::de::DeTable<'_>>,
    key: &str,
    anchor: usize,
) -> Option<usize> {
    let mut tables: Vec<(usize, &toml::de::DeTable<'_>)> =
        vec![(root.span().start, root.get_ref())];
    let mut arrays = Vec::new();
    loop {
        while let Some(array) = arrays.pop() {
            for value in array {
                step(1);
                queue_toml_value(value, &mut tables, &mut arrays);
            }
        }
        let (start, table) = tables.pop()?;
        if start == anchor
            && let Some(at) = table.keys().find_map(|name| {
                step(1 + name.get_ref().len().min(key.len()));
                (name.get_ref() == key).then(|| name.span().start)
            })
        {
            return Some(at);
        }
        for value in table.values() {
            step(1);
            queue_toml_value(value, &mut tables, &mut arrays);
        }
    }
}

/// Queues a TOML table, with its start, or an array for [`find_toml_key`]'s walk. Other values
/// hold no members.
fn queue_toml_value<'a, 'i>(
    value: &'a toml::Spanned<toml::de::DeValue<'i>>,
    tables: &mut Vec<(usize, &'a toml::de::DeTable<'i>)>,
    arrays: &mut Vec<&'a toml::de::DeArray<'i>>,
) {
    match value.get_ref() {
        toml::de::DeValue::Table(table) => tables.push((value.span().start, table)),
        toml::de::DeValue::Array(array) => arrays.push(array),
        _ => {}
    }
}

/// One open mapping or sequence of a YAML document, as [`find_yaml_key`] reads its events.
struct YamlFrame {
    /// A mapping that starts at the parser's position, whose keys are the candidates.
    at_anchor: bool,
    mapping: bool,
    /// The next node of the mapping is a key.
    expects_key: bool,
    /// The offset of the key with the name sought.
    found: Option<usize>,
}

/// The byte offset of `key` as a key of the YAML mapping that starts at `anchor`.
///
/// `serde-saphyr` reports the start of the mapping it rejected. One pass reads the document as
/// the events of its parser, `granit-parser`, and notes the key of each mapping that starts at
/// `anchor`: a scalar in key position whose value is the name. The parser reads block scalars
/// and quoted scalars whole, so their text is never a key. The first such mapping to close with
/// the key gives its mark. `None` when the events stop on an error or no such mapping holds it.
fn find_yaml_key(text: &str, key: &str, anchor: usize) -> Option<usize> {
    use serde_saphyr::granit_parser::{Event, Parser};

    let mut stack: Vec<YamlFrame> = Vec::new();
    for event in Parser::new_from_str(text) {
        let Ok((event, span)) = event else {
            return None;
        };
        step(1);
        let node = matches!(
            event,
            Event::Scalar(..)
                | Event::Alias(..)
                | Event::UnresolvedAlias(..)
                | Event::MappingStart(..)
                | Event::SequenceStart(..)
        );
        if node && let Some(top) = stack.last_mut().filter(|top| top.mapping) {
            let is_key = top.expects_key;
            top.expects_key = !is_key;
            if let Event::Scalar(value, ..) = &event
                && is_key
                && top.at_anchor
                && top.found.is_none()
            {
                step(value.len().min(key.len()));
                if value == key {
                    top.found = span.start.byte_offset();
                }
            }
        }
        match event {
            Event::MappingStart(..) | Event::SequenceStart(..) => {
                let mapping = matches!(event, Event::MappingStart(..));
                stack.push(YamlFrame {
                    at_anchor: mapping && span.start.byte_offset() == Some(anchor),
                    mapping,
                    expects_key: mapping,
                    found: None,
                });
            }
            Event::MappingEnd | Event::SequenceEnd => {
                if let Some(found) = stack.pop().and_then(|frame| frame.found) {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    None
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

/// Counts the bytes, nodes and events a parse and key search read, so a test can bound its work.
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

    /// The TOML search of `text`, parsed here, for the cases that start from a text.
    fn find_toml_key_in_text(text: &str, key: &str, anchor: usize) -> Option<usize> {
        let root = parse_toml(text).expect("the case text is valid TOML");
        find_toml_key(&root, key, anchor)
    }

    /// The anchor is the start of the table the parser rejected, and the key is one of its
    /// members as the parser read them, never text inside a value or a member of another table.
    #[rstest]
    #[case::toml_line(find_toml_key_in_text, "a = 1\n  sev = 2\n", "sev", 0, Some(8))]
    #[case::toml_inline(find_toml_key_in_text, "m = { a = 1, sev = 2 }\n", "sev", 4, Some(13))]
    #[case::toml_inline_is_not_outer(
        find_toml_key_in_text,
        "m = { a = 1, sev = 2 }\n",
        "sev",
        0,
        None
    )]
    #[case::toml_quoted(find_toml_key_in_text, "\"sev\" = 2\n", "sev", 0, Some(0))]
    #[case::toml_dotted(find_toml_key_in_text, "sev.x = 2\n", "sev", 0, Some(0))]
    #[case::toml_after_anchor(find_toml_key_in_text, "sev = 1\n[t]\nsev = 2\n", "sev", 8, Some(12))]
    #[case::toml_value_not_key(find_toml_key_in_text, "a = \"sev\"\n", "sev", 0, None)]
    #[case::toml_longer_key(find_toml_key_in_text, "seven = 1\n", "sev", 0, None)]
    #[case::toml_multiline_string(
        find_toml_key_in_text,
        "a = '''\nsev = 1\n'''\nsev = 2\n",
        "sev",
        0,
        Some(20)
    )]
    #[case::yaml_dash(find_yaml_key, "- sev: 1\n", "sev", 2, Some(2))]
    #[case::yaml_spaced_key(find_yaml_key, "long name: 1\n", "long name", 0, Some(0))]
    #[case::yaml_quoted(find_yaml_key, "a: 1\n\"sev\": 2\n", "sev", 0, Some(5))]
    #[case::yaml_value_not_key(find_yaml_key, "a: sev\n", "sev", 0, None)]
    #[case::yaml_extension_suffix(find_yaml_key, "x-sev: 1\n", "sev", 0, None)]
    #[case::yaml_nested_is_not_outer(find_yaml_key, "a:\n  sev: 1\nb: 2\n", "sev", 0, None)]
    #[case::yaml_block_scalar(find_yaml_key, "a: |\n  sev: 1\nsev: 2\n", "sev", 0, Some(14))]
    #[case::yaml_not_parsed(find_yaml_key, "a: [1\nsev: 2\n", "sev", 0, None)]
    fn a_key_is_found_only_where_it_is_written_as_a_key(
        #[case] find: fn(&str, &str, usize) -> Option<usize>,
        #[case] text: &str,
        #[case] key: &str,
        #[case] anchor: usize,
        #[case] want: Option<usize>,
    ) {
        assert_eq!(find(text, key, anchor), want);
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
        /// The TOML parses this thread ran, through [`parse_toml`].
        pub(super) static PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        /// The bytes and candidates a key search on this thread examined, through [`step`].
        pub(super) static STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// A whitespace-only key of 1 KiB, written after a 1.5 MiB run of spaces in a string, so
    /// the key text occurs in the run about 1,500 times, with the line and column of the key.
    /// YAML writes the key as an explicit `? ` key, because an implicit key holds at most 1024
    /// characters.
    fn blank_key_case(syntax: &str) -> (String, u32, u32) {
        let key = " ".repeat(1024);
        let pad = " ".repeat(1536 * 1024);
        match syntax {
            "json" => (
                format!("{{\n\"source\": \"s\",\n\"note\": \"{pad}\",\n\"{key}\": 1\n}}\n"),
                4,
                1,
            ),
            "yaml" => (
                format!("source: s\nnote: \"{pad}\"\n? \"{key}\"\n: 1\n"),
                3,
                3,
            ),
            _ => (
                format!("source = \"s\"\nnote = \"{pad}\"\n\"{key}\" = 1\n"),
                3,
                1,
            ),
        }
    }

    /// The key search reads each byte of the text a bounded number of times, so a
    /// whitespace-only key in a file under the size cap costs work linear in the file.
    #[rstest]
    #[case::json("json")]
    #[case::toml("toml")]
    fn a_whitespace_only_key_is_found_in_linear_work(#[case] syntax: &str) {
        let (text, line, column) = blank_key_case(syntax);
        assert!(u64::try_from(text.len()).unwrap() < crate::MAX_RULE_FILE_BYTES);
        STEPS.with(|s| s.set(0));
        PARSES.with(|p| p.set(0));
        let located = match syntax {
            "json" => json(
                &text,
                &serde_json::from_str::<crate::Citation>(&text).unwrap_err(),
            ),
            _ => toml::<crate::Citation>(&text).unwrap_err(),
        };
        let steps = STEPS.with(std::cell::Cell::get);
        assert!(
            matches!(&located.kind, LoadErrorKind::UnknownKey { key, .. } if key.len() == 1024),
            "{}",
            located.kind
        );
        assert_eq!((located.line, located.column), (Some(line), Some(column)));
        if syntax == "toml" {
            assert_eq!(
                PARSES.with(std::cell::Cell::get),
                1,
                "the text is parsed once"
            );
        }
        assert!(
            steps <= 4 * text.len(),
            "{steps} steps for {} bytes",
            text.len()
        );
    }

    /// A file the parser rejects is parsed once, and an accepted one is parsed once.
    #[test]
    fn a_toml_rule_file_is_parsed_once() {
        PARSES.with(|p| p.set(0));
        let ok = toml::<crate::Citation>("source = \"s\"\n");
        assert!(ok.is_ok());
        assert_eq!(PARSES.with(std::cell::Cell::get), 1);
        PARSES.with(|p| p.set(0));
        assert!(toml::<crate::Citation>("source = \"s\"\nsev = 1\n").is_err());
        assert_eq!(PARSES.with(std::cell::Cell::get), 1);
        PARSES.with(|p| p.set(0));
        assert!(toml::<crate::Citation>("source = = 1\n").is_err());
        assert_eq!(PARSES.with(std::cell::Cell::get), 1);
    }

    /// The YAML key search reads each event once. `serde-saphyr` gives no position for a key
    /// of the top mapping, so the search starts from that mapping, at offset 0.
    #[test]
    fn a_whitespace_only_yaml_key_is_found_in_linear_work() {
        let (text, line, column) = blank_key_case("yaml");
        assert!(u64::try_from(text.len()).unwrap() < crate::MAX_RULE_FILE_BYTES);
        STEPS.with(|s| s.set(0));
        let at = find_yaml_key(&text, &" ".repeat(1024), 0);
        let steps = STEPS.with(std::cell::Cell::get);
        let at = LineIndex::new(&text).line_col(at.unwrap());
        assert_eq!(
            (
                u32::try_from(at.line).unwrap(),
                u32::try_from(at.column).unwrap()
            ),
            (line, column)
        );
        assert!(
            steps <= 4 * text.len(),
            "{steps} steps for {} bytes",
            text.len()
        );
    }
}
