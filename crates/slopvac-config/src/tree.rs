//! A parsed document with a byte span on every key and value.
//!
//! TOML (`toml_edit`) and YAML (`saphyr`) parse into the same tree, so
//! validation, merging and diagnostics never depend on the source format.

use std::ops::Range;

use saphyr::{LoadableYamlNode, MarkedYaml, Scalar, YamlData};
use serde_json::{Map, Number, Value as Json};

use crate::messages::ConfigPhrase;

/// A parsed value and the byte range of the text that produced it.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    /// Byte range of the value in the source text.
    pub span: Range<usize>,
    /// The value.
    pub value: Value,
}

/// One key of a table.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// The key text.
    pub key: String,
    /// Byte range of the key in the source text.
    pub key_span: Range<usize>,
    /// The value under the key.
    pub node: Node,
}

/// A parsed value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// YAML `null`.
    Null,
    /// A boolean.
    Bool(bool),
    /// An integer.
    Int(i64),
    /// A floating-point number.
    Float(f64),
    /// A string.
    Str(String),
    /// A TOML date-time, kept as text. It is never a string.
    Datetime(String),
    /// A sequence.
    Array(Vec<Node>),
    /// A mapping, in source order.
    Table(Vec<Entry>),
}

impl Node {
    /// The entry for `key`, when this node is a table that has it.
    #[must_use]
    pub fn entry(&self, key: &str) -> Option<&Entry> {
        match &self.value {
            Value::Table(entries) => entries.iter().find(|e| e.key == key),
            _ => None,
        }
    }

    /// The value under `key`, when this node is a table that has it.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Node> {
        self.entry(key).map(|e| &e.node)
    }

    /// A short name of the value kind, for messages.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self.value {
            Value::Null => ConfigPhrase::KindNull.as_static(),
            Value::Bool(_) => ConfigPhrase::KindBoolean.as_static(),
            Value::Int(_) => ConfigPhrase::KindInteger.as_static(),
            Value::Float(_) => ConfigPhrase::KindFloat.as_static(),
            Value::Str(_) => ConfigPhrase::KindString.as_static(),
            Value::Datetime(_) => ConfigPhrase::KindDatetime.as_static(),
            Value::Array(_) => ConfigPhrase::KindArray.as_static(),
            Value::Table(_) => ConfigPhrase::KindTable.as_static(),
        }
    }

    /// The string, when this node is one.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match &self.value {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    /// The value as JSON, without spans. A non-finite float becomes `null`; validation rejects
    /// those before any caller sees the JSON.
    #[must_use]
    pub fn to_json(&self) -> Json {
        match &self.value {
            Value::Null => Json::Null,
            Value::Bool(b) => Json::Bool(*b),
            Value::Int(i) => Json::Number((*i).into()),
            Value::Float(f) => Number::from_f64(*f).map_or(Json::Null, Json::Number),
            Value::Str(s) | Value::Datetime(s) => Json::String(s.clone()),
            Value::Array(items) => Json::Array(items.iter().map(Node::to_json).collect()),
            Value::Table(entries) => {
                let mut map = Map::with_capacity(entries.len());
                for e in entries {
                    map.insert(e.key.clone(), e.node.to_json());
                }
                Json::Object(map)
            }
        }
    }

    /// Move every span by `offset` bytes, for a block cut out of a larger document.
    pub fn shift(&mut self, offset: usize) {
        self.span = shifted(&self.span, offset);
        match &mut self.value {
            Value::Array(items) => items.iter_mut().for_each(|n| n.shift(offset)),
            Value::Table(entries) => {
                for e in entries {
                    e.key_span = shifted(&e.key_span, offset);
                    e.node.shift(offset);
                }
            }
            _ => {}
        }
    }
}

fn shifted(r: &Range<usize>, offset: usize) -> Range<usize> {
    r.start + offset..r.end + offset
}

/// Why a document did not parse.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("{message}")]
pub struct ParseError {
    /// The parser's message.
    pub message: String,
    /// Where the parser stopped, when it says.
    pub span: Option<Range<usize>>,
    /// Whether a third-party parser panicked on the input, as opposed to the input being
    /// malformed. Such an error has no span, and no position in the text is the cause.
    pub parser_failure: bool,
}

/// Parse a TOML document.
///
/// A panic in `toml_edit` becomes a [`ParseError`] with a fixed message and no span.
pub fn parse_toml(text: &str) -> Result<Node, ParseError> {
    crate::contain::contain(|| {
        #[cfg(test)]
        crate::contain::maybe_panic();
        let doc = toml_edit::Document::parse(text).map_err(|e| ParseError {
            message: e.message().to_owned(),
            span: e.span(),
            parser_failure: false,
        })?;
        Ok(Node {
            span: 0..text.len(),
            value: toml_table(doc.as_table(), &(0..text.len())),
        })
    })
}

fn toml_table(table: &toml_edit::Table, fallback: &Range<usize>) -> Value {
    let mut entries = Vec::new();
    for (key, item) in table {
        let key_span = table
            .key(key)
            .and_then(toml_edit::Key::span)
            .unwrap_or_else(|| fallback.clone());
        entries.push(Entry {
            key: key.to_owned(),
            node: toml_item(item, &key_span),
            key_span,
        });
    }
    Value::Table(entries)
}

fn toml_inline_table(table: &toml_edit::InlineTable, fallback: &Range<usize>) -> Value {
    let mut entries = Vec::new();
    for (key, value) in table {
        let key_span = table
            .get_key_value(key)
            .and_then(|(k, _)| k.span())
            .unwrap_or_else(|| fallback.clone());
        entries.push(Entry {
            key: key.to_owned(),
            node: toml_value(value),
            key_span,
        });
    }
    Value::Table(entries)
}

fn toml_item(item: &toml_edit::Item, fallback: &Range<usize>) -> Node {
    match item {
        toml_edit::Item::Value(v) => toml_value(v),
        toml_edit::Item::Table(t) => {
            let span = t.span().unwrap_or_else(|| fallback.clone());
            Node {
                value: toml_table(t, &span),
                span,
            }
        }
        toml_edit::Item::ArrayOfTables(a) => {
            let items = a
                .iter()
                .map(|t| {
                    let span = t.span().unwrap_or_else(|| fallback.clone());
                    Node {
                        value: toml_table(t, &span),
                        span,
                    }
                })
                .collect();
            Node {
                span: fallback.clone(),
                value: Value::Array(items),
            }
        }
        toml_edit::Item::None => Node {
            span: fallback.clone(),
            value: Value::Null,
        },
    }
}

fn toml_value(v: &toml_edit::Value) -> Node {
    let span = v.span().unwrap_or(0..0);
    let value = match v {
        toml_edit::Value::String(s) => Value::Str(s.value().clone()),
        toml_edit::Value::Integer(i) => Value::Int(*i.value()),
        toml_edit::Value::Float(f) => Value::Float(*f.value()),
        toml_edit::Value::Boolean(b) => Value::Bool(*b.value()),
        toml_edit::Value::Datetime(d) => Value::Datetime(d.value().to_string()),
        toml_edit::Value::Array(a) => Value::Array(a.iter().map(toml_value).collect()),
        toml_edit::Value::InlineTable(t) => toml_inline_table(t, &span),
    };
    Node { span, value }
}

/// Parse a YAML document. JSON parses as YAML.
pub fn parse_yaml(text: &str) -> Result<Node, ParseError> {
    let docs = MarkedYaml::load_from_str(text).map_err(|e| {
        let at = char_to_byte(text, e.marker().index());
        ParseError {
            message: e.info().to_owned(),
            span: Some(at..at),
            parser_failure: false,
        }
    })?;
    let Some(first) = docs.first() else {
        return Ok(Node {
            span: 0..0,
            value: Value::Null,
        });
    };
    Ok(yaml_node(first, &ByteIndex::new(text)))
}

struct ByteIndex(Vec<usize>);

impl ByteIndex {
    fn new(text: &str) -> Self {
        let mut v: Vec<usize> = text.char_indices().map(|(b, _)| b).collect();
        v.push(text.len());
        Self(v)
    }

    fn at(&self, char_index: usize) -> usize {
        self.0
            .get(char_index)
            .copied()
            .unwrap_or_else(|| self.0.last().copied().unwrap_or(0))
    }

    fn range(&self, start: usize, end: usize) -> Range<usize> {
        self.at(start)..self.at(end)
    }
}

fn char_to_byte(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(b, _)| b)
}

fn yaml_node(n: &MarkedYaml<'_>, idx: &ByteIndex) -> Node {
    let span = idx.range(n.span.start.index(), n.span.end.index());
    let value = match &n.data {
        YamlData::Value(Scalar::Boolean(b)) => Value::Bool(*b),
        YamlData::Value(Scalar::Integer(i)) => Value::Int(*i),
        YamlData::Value(Scalar::FloatingPoint(f)) => Value::Float(f.0),
        YamlData::Sequence(items) => {
            Value::Array(items.iter().map(|i| yaml_node(i, idx)).collect())
        }
        YamlData::Mapping(map) => Value::Table(
            map.iter()
                .map(|(k, v)| Entry {
                    key: yaml_key(k),
                    key_span: idx.range(k.span.start.index(), k.span.end.index()),
                    node: yaml_node(v, idx),
                })
                .collect(),
        ),
        YamlData::Value(Scalar::String(s)) | YamlData::Representation(s, ..) => {
            Value::Str(s.to_string())
        }
        _ => Value::Null,
    };
    Node { span, value }
}

fn yaml_key(k: &MarkedYaml<'_>) -> String {
    match &k.data {
        YamlData::Value(Scalar::String(s)) | YamlData::Representation(s, ..) => s.to_string(),
        YamlData::Value(Scalar::Integer(i)) => i.to_string(),
        YamlData::Value(Scalar::Boolean(b)) => b.to_string(),
        YamlData::Value(Scalar::FloatingPoint(f)) => f.0.to_string(),
        YamlData::Value(Scalar::Null) => "null".to_owned(),
        _ => "?".to_owned(),
    }
}

#[cfg(test)]
thread_local! {
    /// The bytes of the indexed text that a [`LineIndex`] has read through its text on this
    /// thread, so a test can count the work of a lookup instead of timing it.
    pub(crate) static TEXT_BYTES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The text a [`LineIndex`] reads. Outside tests it is the plain `&str`.
#[cfg(not(test))]
type Text<'a> = &'a str;
/// The text a [`LineIndex`] reads. In tests every read through it is counted.
#[cfg(test)]
type Text<'a> = counted::Text<'a>;

#[cfg(test)]
mod counted {
    use std::ops::Range;

    /// A `&str` that adds each byte read through it to [`super::TEXT_BYTES_READ`]. It counts
    /// only reads through the `text` field of [`super::LineIndex`]. A rescan of another copy of
    /// the text, or a rescan inside `frontmatter_spans::LineIndex`, is not counted.
    #[derive(Debug, Clone, Copy)]
    pub(crate) struct Text<'a>(&'a str);

    impl<'a> From<&'a str> for Text<'a> {
        fn from(text: &'a str) -> Self {
            Self(text)
        }
    }

    fn charge(bytes: usize) {
        super::TEXT_BYTES_READ.with(|n| n.set(n.get() + bytes));
    }

    impl<'a> Text<'a> {
        /// The length is known without reading the text, so it costs nothing.
        pub(crate) fn len(self) -> usize {
            self.0.len()
        }

        /// Reads the byte at `index`.
        pub(crate) fn is_char_boundary(self, index: usize) -> bool {
            charge(1);
            self.0.is_char_boundary(index)
        }

        /// Returns the bytes of `range` and counts each of them as read. The count covers only
        /// reads through the `text` field of `LineIndex`.
        #[expect(
            dead_code,
            reason = "test-only: a rescan of `self.text` in `LineIndex` must read through this \
                      counted path, and no code calls it today"
        )]
        pub(crate) fn get(self, range: Range<usize>) -> Option<&'a str> {
            let slice = self.0.get(range);
            charge(slice.map_or(0, str::len));
            slice
        }
    }
}

/// Maps byte offsets to one-based lines and columns, as `docs/contract/positions.md` defines.
///
/// A line ends at LF, CRLF or a CR that does not precede LF. Nothing else ends a line. A leading
/// byte order mark is not part of line 1, so offsets 0 and 3 are both line 1, column 1.
///
/// It wraps [`frontmatter_spans::LineIndex`], the one home of line and column in the workspace,
/// so a lookup costs a binary search and not a scan of the line.
#[derive(Debug, Clone)]
pub struct LineIndex<'a> {
    text: Text<'a>,
    index: frontmatter_spans::LineIndex<'a>,
}

impl<'a> LineIndex<'a> {
    /// Index `text`.
    #[must_use]
    pub fn new(text: &'a str) -> Self {
        Self {
            text: Text::from(text),
            index: frontmatter_spans::LineIndex::new(text),
        }
    }

    /// One-based line and column of a byte offset. The column counts code points. An offset
    /// inside a character is column 1 of its line.
    #[must_use]
    pub fn line_col(&self, offset: usize) -> (usize, usize) {
        let at = self.index.line_col(offset);
        let clamped = offset.min(self.text.len());
        if self.text.is_char_boundary(clamped) {
            (at.line, at.column)
        } else {
            (at.line, 1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_at<'a>(text: &'a str, r: &Range<usize>) -> &'a str {
        &text[r.clone()]
    }

    #[test]
    fn toml_keys_and_values_carry_spans() {
        let text = "mode = \"prose\"\n\n[thresholds]\nmax_errors = 3\n";
        let root = parse_toml(text).unwrap();
        let mode = root.entry("mode").unwrap();
        assert_eq!(text_at(text, &mode.key_span), "mode");
        assert_eq!(text_at(text, &mode.node.span), "\"prose\"");
        let errors = root.get("thresholds").unwrap().entry("max_errors").unwrap();
        assert_eq!(text_at(text, &errors.key_span), "max_errors");
        assert_eq!(text_at(text, &errors.node.span), "3");
    }

    #[test]
    fn toml_array_of_tables_and_inline_tables() {
        let text = "[[overrides]]\nfiles = [\"a\"]\nprofile = { name = \"strict\" }\n";
        let root = parse_toml(text).unwrap();
        let Value::Array(items) = &root.get("overrides").unwrap().value else {
            panic!("overrides is not an array");
        };
        assert_eq!(items.len(), 1);
        let name = items[0].get("profile").unwrap().entry("name").unwrap();
        assert_eq!(text_at(text, &name.key_span), "name");
        assert_eq!(text_at(text, &name.node.span), "\"strict\"");
    }

    #[test]
    fn yaml_spans_are_byte_offsets_after_multibyte_text() {
        let text = "# é — note\nlocale: en-GB\n";
        let root = parse_yaml(text).unwrap();
        let locale = root.entry("locale").unwrap();
        assert_eq!(text_at(text, &locale.key_span), "locale");
        assert_eq!(text_at(text, &locale.node.span), "en-GB");
    }

    #[test]
    fn json_round_trip_drops_spans() {
        let root = parse_toml("a = 1\nb = [\"x\"]\n").unwrap();
        assert_eq!(root.to_json(), serde_json::json!({"a": 1, "b": ["x"]}));
    }

    #[test]
    fn shift_moves_every_span() {
        let mut root = parse_yaml("a: b\n").unwrap();
        root.shift(10);
        let e = root.entry("a").unwrap();
        assert_eq!(e.key_span, 10..11);
        assert_eq!(e.node.span, 13..14);
    }

    #[test]
    fn line_col_counts_characters() {
        let text = "ab\néx = 1\n";
        let idx = LineIndex::new(text);
        assert_eq!(idx.line_col(0), (1, 1));
        assert_eq!(idx.line_col(3), (2, 1));
        assert_eq!(idx.line_col(text.find('x').unwrap()), (2, 2));
    }

    #[test]
    fn toml_syntax_error_reports_a_span() {
        let err = parse_toml("a = = 1\n").unwrap_err();
        assert!(err.span.is_some());
    }
}
