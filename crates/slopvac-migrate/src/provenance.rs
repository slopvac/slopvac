//! The line of every key in a TOML text, behind the lines that migrate's diagnostics report.
//!
//! A diagnostic shows a key by its path: `a.b` for key `b` in table `a`, and `a[2]` for the
//! third table of an array, with no quoting. That text is ambiguous, since the quoted key
//! `"a.b"` shows the same way. [`KeyLines`] therefore looks a key up by a [`KeyPath`], the
//! parts of the path, and keeps the parts in a trie, so the nested key `a.b` and the quoted
//! key `"a.b"` are two entries. A table name shared by many keys is stored once, however long
//! it is.
//!
//! # Memory bound
//!
//! For a text of `n` bytes, a [`KeyLines`] stores at most `n` bytes of key names and at most
//! `n + 1` trie nodes. Each node is one fixed-size line slot and one fixed-size map entry. A
//! config is at most [`slopvac_config::MAX_CONFIG_BYTES`] long, so its map holds at most that
//! many name bytes and one node more than that. The bound holds because every key and every
//! table of an array takes bytes of the text of its own, and a stored name is no longer than
//! its decoded key, which is no longer than its text.

use std::collections::HashMap;

use frontmatter_spans::LineIndex;
use toml_edit::{Document, Item, Key, TableLike, Value};

use crate::messages::{MigratePhrase, MigrateText};
use crate::nesting;

/// The node of the empty path.
const ROOT: usize = 0;

/// One part of a key path: the whole name of a key, or the position of a table in an array.
/// A key whose name holds a `.` or a `[` is one part, not several.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Part {
    /// A key name, as the TOML text decodes it.
    Key(Box<str>),
    /// `[n]`, the table at position `n` of an array.
    Index(usize),
}

impl Part {
    /// The bytes of key name this part stores.
    #[cfg(test)]
    fn name_bytes(&self) -> usize {
        match self {
            Self::Key(s) => s.len(),
            Self::Index(_) => 0,
        }
    }
}

/// A key path as its parts, so that the nested key `a.b` and the quoted key `"a.b"` are two
/// paths. [`Display`](std::fmt::Display) writes the dotted form that diagnostics show, with no
/// quoting.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct KeyPath(Vec<Part>);

impl KeyPath {
    /// The path of the key `name` directly below this path. `name` is one whole key.
    #[must_use]
    pub(crate) fn key(&self, name: &str) -> Self {
        let mut parts = self.0.clone();
        parts.push(Part::Key(name.into()));
        Self(parts)
    }

    /// The path of the table at position `n` of the array at this path.
    #[must_use]
    pub(crate) fn index(&self, n: usize) -> Self {
        let mut parts = self.0.clone();
        parts.push(Part::Index(n));
        Self(parts)
    }

    /// This path below the keys `names`, in order.
    #[must_use]
    pub(crate) fn below(&self, names: &[&str]) -> Self {
        let mut parts: Vec<Part> = names.iter().map(|n| Part::Key((*n).into())).collect();
        parts.extend(self.0.iter().cloned());
        Self(parts)
    }

    /// The path that `text` writes, cut at each `.` and at each `[n]`. For a path that is
    /// written as text, such as a message's key. A caller that holds the key names uses
    /// [`KeyPath::key`] and [`KeyPath::index`], which keep a name that holds a `.` whole.
    #[must_use]
    pub(crate) fn parse(text: &str) -> Self {
        let mut parts = Vec::new();
        let mut name = String::new();
        let mut rest = text;
        // The text before the first `.` is a name even when empty, as the key `""` is one.
        let mut named = !text.is_empty();
        while let Some(c) = rest.chars().next() {
            let after = rest.get(c.len_utf8()..).unwrap_or_default();
            let bracket = if c == '[' { index(after) } else { None };
            match (c, bracket) {
                ('[', Some((n, tail))) => {
                    if named {
                        parts.push(Part::Key(std::mem::take(&mut name).into()));
                    }
                    named = false;
                    parts.push(Part::Index(n));
                    rest = tail;
                }
                ('.', _) => {
                    if named {
                        parts.push(Part::Key(std::mem::take(&mut name).into()));
                    }
                    named = true;
                    rest = after;
                }
                _ => {
                    named = true;
                    name.push(c);
                    rest = after;
                }
            }
        }
        if named {
            parts.push(Part::Key(name.into()));
        }
        Self(parts)
    }
}

impl std::fmt::Display for KeyPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (i, part) in self.0.iter().enumerate() {
            match part {
                Part::Key(name) if i == 0 => write!(f, "{name}")?,
                Part::Key(name) => write!(f, ".{name}")?,
                Part::Index(n) => write!(f, "[{n}]")?,
            }
        }
        Ok(())
    }
}

/// The index in `[n]`, given the text after the `[`, and the text after the `]`. `None` unless
/// the text starts with the decimal form of a `usize` with no leading zero, then `]`.
fn index(body: &str) -> Option<(usize, &str)> {
    // Digits cannot hold a `[`, so the scan stops before the next `[` and the total over a
    // text stays linear.
    let end = body.bytes().take_while(u8::is_ascii_digit).count();
    #[cfg(test)]
    scanned(end + 1);
    let (digits, tail) = body.split_at(end);
    let tail = tail.strip_prefix(']')?;
    let canonical = !digits.is_empty() && (digits == "0" || !digits.starts_with('0'));
    canonical
        .then(|| digits.parse().ok())
        .flatten()
        .map(|n| (n, tail))
}

#[cfg(test)]
thread_local! {
    /// The bytes [`index`] has examined on this thread.
    static SCANNED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn scanned(n: usize) {
    SCANNED.with(|c| c.set(c.get() + n));
}

/// The one-based line of every key path in a TOML text. Array-of-tables elements use
/// `name[index]`. When two keys have the same path, the later one in the walk wins.
#[derive(Debug)]
pub(crate) struct KeyLines {
    /// The line of each node, by node number. A node with no key of its own has none.
    lines: Vec<Option<usize>>,
    /// The child of a node along a piece.
    children: HashMap<(usize, Part), usize>,
}

impl Default for KeyLines {
    fn default() -> Self {
        Self {
            lines: vec![None],
            children: HashMap::new(),
        }
    }
}

impl KeyLines {
    /// The line of the key at `path`, if the text has one.
    pub(crate) fn line(&self, path: &KeyPath) -> Option<usize> {
        let mut at = ROOT;
        for part in &path.0 {
            at = *self.children.get(&(at, part.clone()))?;
        }
        self.lines.get(at).copied().flatten()
    }

    /// The child of `at` along `part`, added if it is new.
    fn child(&mut self, at: usize, part: Part) -> usize {
        let lines = &mut self.lines;
        *self.children.entry((at, part)).or_insert_with(|| {
            lines.push(None);
            lines.len() - 1
        })
    }

    fn set(&mut self, at: usize, offset: usize, index: &LineIndex<'_>) {
        if let Some(slot) = self.lines.get_mut(at) {
            *slot = Some(index.line_col(offset).line);
        }
    }

    /// Record every key below `t`, whose path is the path of `at`.
    fn walk(&mut self, t: &dyn TableLike, at: usize, index: &LineIndex<'_>) {
        for (name, item) in t.iter() {
            let node = self.child(at, Part::Key(name.into()));
            if let Some(span) = t.key(name).and_then(Key::span) {
                self.set(node, span.start, index);
            }
            match item {
                Item::ArrayOfTables(aot) => {
                    for (i, table) in aot.iter().enumerate() {
                        let element = self.child(node, Part::Index(i));
                        if let Some(span) = table.span() {
                            self.set(element, span.start, index);
                        }
                        self.walk(table, element, index);
                    }
                }
                Item::Value(Value::Array(arr)) => {
                    for (i, v) in arr.iter().enumerate() {
                        // Every element has a line, so a rejected scalar reports its own.
                        let element = self.child(node, Part::Index(i));
                        if let Some(span) = v.span() {
                            self.set(element, span.start, index);
                        }
                        if let Some(it) = v.as_inline_table() {
                            self.walk(it, element, index);
                        }
                    }
                }
                other => {
                    if let Some(tl) = other.as_table_like() {
                        self.walk(tl, node, index);
                    }
                }
            }
        }
    }

    /// What this map holds, for the bound in the module docs.
    #[cfg(test)]
    fn held(&self) -> Held {
        Held {
            name_bytes: self.children.keys().map(|(_, p)| p.name_bytes()).sum(),
            records: self.lines.len(),
        }
    }
}

/// Map every key path in `text` to its one-based line.
///
/// # Errors
/// The parser's message when `text` is not valid TOML.
pub(crate) fn key_lines(text: &str) -> Result<KeyLines, String> {
    // A parser panic is contained like the one in `nesting::check`: it reports the fixed
    // message of the failure, which names no line and quotes no text.
    let doc = slopvac_config::contained(|| {
        #[cfg(test)]
        assert!(
            !nesting::inject::take(),
            "injected panic with secret text at /home/user/x"
        );
        Document::parse(text.to_owned())
    })
    .map_err(|_| MigratePhrase::ParserFailed.as_static().to_owned())?
    .map_err(|e| crate::parse_detail(text, e.span(), e.message()))?;
    nesting::check_document(&doc, text).map_err(|_| {
        MigrateText::NestingTooDeep {
            limit: nesting::MAX_DEPTH,
        }
        .to_string()
    })?;
    let index = LineIndex::new(text);
    let mut out = KeyLines::default();
    out.walk(doc.as_table(), ROOT, &index);
    #[cfg(test)]
    record(out.held());
    Ok(out)
}

/// What one provenance map holds: stored key-name bytes and trie nodes.
#[cfg(test)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Held {
    name_bytes: usize,
    records: usize,
}

#[cfg(test)]
thread_local! {
    /// The largest of each measure over the maps this thread built.
    static LARGEST: std::cell::Cell<Held> = const {
        std::cell::Cell::new(Held { name_bytes: 0, records: 0 })
    };
}

#[cfg(test)]
fn record(held: Held) {
    LARGEST.with(|l| {
        let was = l.get();
        l.set(Held {
            name_bytes: was.name_bytes.max(held.name_bytes),
            records: was.records.max(held.records),
        });
    });
}

#[cfg(test)]
fn largest_built() -> Held {
    LARGEST.with(std::cell::Cell::get)
}

#[cfg(test)]
mod tests {
    use super::{KeyPath, key_lines};
    use rstest::rstest;
    use slopvac_config::MAX_CONFIG_BYTES;

    /// A panic in the parse of `key_lines`, the second contained parse of `migrate_config`
    /// after the nesting check, is the typed parse error of the file with the registry's text.
    #[test]
    fn a_parser_panic_in_key_lines_is_a_parse_error_of_migrate_config() {
        crate::nesting::inject::nth_parse_panics(1);
        let err = migrate_config(
            "[profile]\nname = \"x\"\n",
            "slopvac.toml",
            &RenameTable::bundled(),
            Options::default(),
        )
        .unwrap_err();
        let want = crate::messages::MigratePhrase::ParserFailed.as_static();
        assert!(
            matches!(&err, Error::Parse { file, message } if file == "slopvac.toml" && message == want),
            "{err:?}"
        );
    }

    use super::largest_built;
    use crate::{Error, Options, RenameTable, migrate_config};

    /// A config just under the cap: one table name of seven eighths of it, then as many short
    /// keys as fit.
    fn long_table_with_many_keys() -> String {
        let cap = usize::try_from(MAX_CONFIG_BYTES).unwrap();
        let mut text = format!("[{}]\n", "a".repeat(cap / 8 * 7));
        for i in 0.. {
            let line = format!("k{i} = 1\n");
            if text.len() + line.len() > cap {
                break;
            }
            text.push_str(&line);
        }
        text
    }

    #[test]
    fn a_long_table_name_shared_by_many_keys_is_stored_once() {
        let text = long_table_with_many_keys();
        let result = migrate_config(
            &text,
            "slopvac.toml",
            &RenameTable::bundled(),
            Options::default(),
        );
        assert!(
            matches!(result, Err(Error::Dropped(_))),
            "the unknown table should block the run"
        );
        let held = largest_built();
        assert!(
            held.name_bytes <= text.len(),
            "{held:?} for {} bytes",
            text.len()
        );
        assert!(
            held.records <= text.len() + 1,
            "{held:?} for {} bytes",
            text.len()
        );
    }

    #[test]
    fn a_dotted_key_and_a_nested_key_are_two_paths() {
        let lines = key_lines("a.b = 1\n\"a.b\" = 2\n").unwrap();
        assert_eq!(lines.line(&KeyPath::parse("a.b")), Some(1));
        assert_eq!(lines.line(&KeyPath::default().key("a").key("b")), Some(1));
        assert_eq!(lines.line(&KeyPath::default().key("a.b")), Some(2));
    }

    #[rstest]
    #[case::plain("a")]
    #[case::dotted("a.b")]
    #[case::indexed("a[0]")]
    #[case::nested("a[2].b.c")]
    #[case::non_numeric_index("a[x]")]
    #[case::two_digit_index("overrides[10].rules")]
    fn a_path_parses_and_displays_as_written(#[case] text: &str) {
        assert_eq!(KeyPath::parse(text).to_string(), text);
    }

    #[rstest]
    #[case::index_between_keys("a[1].b", KeyPath::default().key("a").index(1).key("b"))]
    #[case::leading_zero_is_a_name("a[01]", KeyPath::default().key("a[01]"))]
    fn a_path_parses_to_its_parts(#[case] text: &str, #[case] want: KeyPath) {
        assert_eq!(KeyPath::parse(text), want);
    }

    /// The bytes that parsing `text` examines for an index close.
    fn scanned_parsing(text: &str) -> usize {
        super::SCANNED.with(|c| c.set(0));
        let _ = KeyPath::parse(text);
        super::SCANNED.with(std::cell::Cell::get)
    }

    #[rstest]
    #[case::no_bracket("a".repeat(20_000))]
    #[case::open_brackets("[".repeat(20_000))]
    #[case::open_brackets_with_digits("[1".repeat(10_000))]
    #[case::one_long_digit_run(format!("[{}", "1".repeat(20_000)))]
    fn parsing_a_name_without_a_close_bracket_is_linear(#[case] text: String) {
        let work = scanned_parsing(&text);
        assert!(
            work <= text.len() + 1,
            "{work} bytes examined for {} bytes",
            text.len()
        );
    }
}
