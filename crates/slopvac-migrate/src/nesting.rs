//! The nesting bound on the TOML that migrate walks.
//!
//! `toml_edit` limits each construct on its own: an inline table or array may nest 79 deep,
//! and one dotted key or `[a.b.c]` header may name 79 tables. The limits multiply. A key
//! `a.b.c…` with 70 parts inside an inline table inside another one, and so on, builds
//! thousands of nested tables from well under [`slopvac_config::MAX_CONFIG_BYTES`], and the
//! recursive walks in this crate and in `slopvac-config` would overflow the stack on them.
//!
//! [`check`] counts every table and array on the way from the root to a value, whatever
//! construct made it, and refuses a document that nests more than [`MAX_DEPTH`] levels. It
//! walks with an explicit stack, so the check itself uses constant stack. Run it before any
//! recursive walk of a document.
//!
//! # Bound
//!
//! After the check, every recursive walk is at most [`MAX_DEPTH`] calls deep. A real config
//! nests under ten levels (`overrides[0].categories.x.rules.y`), and `extends` chains are
//! bounded at the same number by the config loader.

use std::path::Path;

use frontmatter_spans::LineIndex;
use toml_edit::{ArrayOfTables, Document, Item, Key, TableLike, TomlError, Value};

use crate::Dropped;
use crate::messages::MigrateText;

/// Most levels of tables and arrays between the root and any value.
pub(crate) const MAX_DEPTH: usize = 32;

/// A document that nests deeper than [`MAX_DEPTH`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TooDeep {
    /// One-based line of the first table or array past the bound.
    pub(crate) line: usize,
}

/// The key a record names when the refusal is about the document as a whole.
pub(crate) const TABLES_KEY: &str = "tables";

impl TooDeep {
    /// The refusal as a blocking record: `config-legacy-dropped`, exit 2. The content parses
    /// but migrate cannot carry it over, so it is not a syntax failure. `key` is the key the
    /// record names.
    pub(crate) fn dropped(self, file: &Path, key: &str) -> Dropped {
        Dropped::new(
            file,
            key,
            self.line,
            MigrateText::NestingTooDeep { limit: MAX_DEPTH }.to_string(),
        )
    }
}

enum Node<'a> {
    Table(&'a dyn TableLike),
    Tables(&'a ArrayOfTables),
    Value(&'a Value),
}

/// Stack for the thread that parses, checks and drops a document in [`check`].
///
/// The parser takes about 80 dotted parts in each of about 80 nested inline tables, so a
/// tree it accepts can nest some 6,500 levels. Building the tree and dropping it both
/// recurse once per level, and an unoptimized build spends a few hundred bytes a level, more
/// than a default 2 MiB thread stack holds. 16 MiB leaves several times that worst case.
/// The pages are reserved, not committed, until the recursion reaches them.
const CHECK_STACK_BYTES: usize = 16 << 20;

/// Why [`check`] refuses a document.
#[derive(Debug)]
pub(crate) enum Refusal {
    /// The document nests deeper than [`MAX_DEPTH`].
    TooDeep(TooDeep),
    /// The text is not valid TOML. The parser's error is plain data, so a caller reports it
    /// without parsing the text again on its own stack.
    Invalid(TomlError),
    /// The parser panicked on the text. A caller reports it with the registry's fixed text
    /// ([`crate::messages::MigratePhrase::ParserFailed`]) and no position, because no part of
    /// the text is the cause and the panic payload can quote it.
    ParserFailed,
}

/// Parse `text` and check its nesting. A caller parses the text itself only after this
/// returns `Ok`.
///
/// The parse, the check and the drop of the parsed tree, or of the partial tree a failed
/// parse built, run on a thread of their own with [`CHECK_STACK_BYTES`] of stack, so a
/// refused document cannot overflow the caller's stack.
pub(crate) fn check(text: &str) -> Result<(), Refusal> {
    #[cfg(test)]
    let inject = inject::take();
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("slopvac-migrate-nesting".to_owned())
            .stack_size(CHECK_STACK_BYTES)
            .spawn_scoped(scope, || {
                // The worker is its own thread, so the containment flag the panic hook reads
                // is set here, on the thread that parses.
                let parsed = slopvac_config::contained(|| {
                    #[cfg(test)]
                    assert!(!inject, "injected panic with secret text at /home/user/x");
                    Document::parse(text)
                });
                match parsed {
                    Ok(Ok(doc)) => check_document(&doc, text).map_err(Refusal::TooDeep),
                    Ok(Err(e)) => Err(Refusal::Invalid(e)),
                    Err(_) => Err(Refusal::ParserFailed),
                }
            });
        match worker {
            Ok(handle) => handle
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            // No thread, no check: refuse rather than walk an unchecked document.
            Err(_) => Err(Refusal::TooDeep(TooDeep { line: 1 })),
        }
    })
}

/// Check the nesting of a document parsed from `text`.
pub(crate) fn check_document<S>(doc: &Document<S>, text: &str) -> Result<(), TooDeep> {
    let mut stack = vec![(Node::Table(doc.as_table()), 0usize, 0usize)];
    while let Some((node, depth, at)) = stack.pop() {
        let mut push = |child, span_start: Option<usize>| {
            let (child_depth, child_at) = (depth + 1, span_start.unwrap_or(at));
            if child_depth > MAX_DEPTH {
                return Err(TooDeep {
                    line: LineIndex::new(text).line_col(child_at).line,
                });
            }
            stack.push((child, child_depth, child_at));
            Ok(())
        };
        match node {
            Node::Table(t) => {
                for (name, item) in t.iter() {
                    let key_at = t.key(name).and_then(Key::span).map(|s| s.start);
                    match item {
                        Item::Table(sub) => push(Node::Table(sub), key_at)?,
                        Item::ArrayOfTables(aot) => push(Node::Tables(aot), key_at)?,
                        Item::Value(v) => descend(v, key_at, &mut push)?,
                        Item::None => {}
                    }
                }
            }
            Node::Tables(aot) => {
                for table in aot {
                    push(Node::Table(table), table.span().map(|s| s.start))?;
                }
            }
            Node::Value(Value::Array(arr)) => {
                for v in arr {
                    descend(v, v.span().map(|s| s.start), &mut push)?;
                }
            }
            Node::Value(Value::InlineTable(t)) => {
                for (name, v) in t {
                    let key_at = t.get_key_value(name).and_then(|(k, _)| k.span());
                    descend(v, key_at.map(|s| s.start), &mut push)?;
                }
            }
            Node::Value(_) => {}
        }
    }
    Ok(())
}

/// Queue `v` when it holds more values; scalars end a path.
fn descend<'a>(
    v: &'a Value,
    at: Option<usize>,
    push: &mut impl FnMut(Node<'a>, Option<usize>) -> Result<(), TooDeep>,
) -> Result<(), TooDeep> {
    match v {
        Value::Array(_) | Value::InlineTable(_) => push(Node::Value(v), at),
        _ => Ok(()),
    }
}

/// Injection of a parser panic for the tests of every caller of [`check`].
#[cfg(test)]
pub(crate) mod inject {
    use std::cell::Cell;

    thread_local! {
        /// How many contained parses on this thread pass before one panics.
        static NEXT: Cell<Option<usize>> = const { Cell::new(None) };
    }

    /// Make the next contained parse on this thread panic, the parse of
    /// [`check`](super::check) or of [`key_lines`](crate::provenance::key_lines).
    pub(crate) fn next_check_panics() {
        nth_parse_panics(0);
    }

    /// Let `skip` contained parses on this thread pass, then make the next one panic.
    pub(crate) fn nth_parse_panics(skip: usize) {
        NEXT.with(|f| f.set(Some(skip)));
    }

    /// Whether this contained parse panics, counting it.
    pub(crate) fn take() -> bool {
        NEXT.with(|f| match f.get() {
            Some(0) => {
                f.set(None);
                true
            }
            Some(n) => {
                f.set(Some(n - 1));
                false
            }
            None => false,
        })
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    #[test]
    fn a_parser_panic_is_a_refusal_with_fixed_text_and_no_position() {
        inject::next_check_panics();
        assert!(matches!(check("a = 1\n"), Err(Refusal::ParserFailed)));
        // The injection fired once.
        assert!(check("a = 1\n").is_ok());
    }

    fn nested_headers(levels: usize) -> String {
        format!("x = 1\n[{}]\n", vec!["a"; levels].join("."))
    }

    fn nested_dotted(levels: usize) -> String {
        format!("x = 1\n{} = 1\n", vec!["a"; levels + 1].join("."))
    }

    fn nested_inline(levels: usize) -> String {
        format!(
            "x = 1\na = {}1{}\n",
            "{a = ".repeat(levels),
            "}".repeat(levels)
        )
    }

    fn nested_arrays(levels: usize) -> String {
        format!("x = 1\na = {}1{}\n", "[".repeat(levels), "]".repeat(levels))
    }

    /// `[[a.a…]]` with `levels - 1` parts: the tables, the array, and its element.
    fn nested_array_of_tables(levels: usize) -> String {
        format!("x = 1\n[[{}]]\n", vec!["a"; levels - 1].join("."))
    }

    /// An array of tables whose element holds alternating inline arrays and inline tables.
    fn mixed(levels: usize) -> String {
        let rest = levels - 2;
        let (pairs, odd) = (rest / 2, rest % 2 == 1);
        format!(
            "x = 1\n[[a]]\nb = {}{}1{}{}\n",
            "[{c = ".repeat(pairs),
            if odd { "[" } else { "" },
            if odd { "]" } else { "" },
            "}]".repeat(pairs)
        )
    }

    // Each shape at exactly MAX_DEPTH levels passes, and one more is refused.
    // Levels count tables and arrays between the root and the value: `[a.a]` and `a.a.a = 1`
    // are two, `a = {a = 1}` is one, `a = [[1]]` is two, and `[[a]]` is two (the array and
    // its element).
    #[rstest]
    #[case::headers(nested_headers, 2)]
    #[case::dotted_keys(nested_dotted, 2)]
    #[case::inline_tables(nested_inline, 2)]
    #[case::arrays(nested_arrays, 2)]
    #[case::arrays_of_tables(nested_array_of_tables, 2)]
    #[case::arrays_and_tables_mixed(mixed, 3)]
    fn a_shape_is_refused_one_level_past_the_bound(
        #[case] shape: fn(usize) -> String,
        #[case] line: usize,
    ) {
        assert!(check(&shape(MAX_DEPTH)).is_ok(), "at the bound");
        assert!(
            matches!(
                check(&shape(MAX_DEPTH + 1)),
                Err(Refusal::TooDeep(TooDeep { line: got })) if got == line
            ),
            "past the bound"
        );
    }

    #[test]
    fn text_that_is_not_toml_is_returned_as_the_parsers_error() {
        assert!(matches!(check("a = = 1"), Err(Refusal::Invalid(_))));
    }
}
