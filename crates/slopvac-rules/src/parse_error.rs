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
//!
//! Serde checks a table's required fields before it reads the flattened `x-` keys, so a
//! misspelled required key reports the missing field. The loader then reads the members of the
//! rejected table. It names a misspelling only when the table fits a schema object that
//! requires the field: each other member is a member name of that object or a key whose nearest
//! member name is the field, and the table does not hold the field. Of those keys, the one
//! nearest the field is the misspelling, with the field as its nearest valid key. When no table
//! fits, a table that fits holds no misspelling, two keys are equally near (two occurrences of
//! one spelling count as two), two objects the table fits disagree, or the nearest key is not
//! written in the table itself, the loader keeps the missing-field error.
//!
//! `serde-saphyr` reports a missing field of a nested mapping, such as a rule's `match`, at the
//! key that holds it, so when the table fits no object that requires the field, the loader reads
//! the mapping that key holds instead, but only when the key is a field the schema declares
//! whose value must hold the missing field. Serde reads each value of a table before it checks
//! the table's required fields, so a table that fits is the one that misses the field, and a
//! mapping it holds, such as the value of an `x-` key that serde never reads, is not. A YAML
//! merge (`<<`) adds the keys of its mapping to the table, except a key the table writes itself:
//! they count as present, but the loader never names one, because the mapping can stand in more
//! than one table. For the same reason it never names a key of an anchored mapping, or of a
//! table that merges an alias.

use std::collections::HashSet;

use frontmatter_spans::LineIndex;
use schemars::JsonSchema;

use crate::error::LoadErrorKind;
use crate::ext::{fields_holding, tables_requiring};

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

/// A key of a table, where the file writes it.
#[derive(Debug, PartialEq, Eq)]
struct Member {
    at: usize,
    name: String,
    /// The table writes the key itself. A key a YAML merge brings in, or a key of an anchored
    /// mapping, which an alias can copy into another table, is not the table's own.
    own: bool,
}

impl Member {
    fn own((at, name): (usize, String)) -> Self {
        Self {
            at,
            name,
            own: true,
        }
    }
}

/// A required field serde found missing, with the member names of each object schema that
/// requires it.
///
/// Serde checks required fields before the flattened `x-` keys, so a misspelled required key
/// reports the missing field, not itself.
struct Missing {
    field: String,
    tables: Vec<Vec<String>>,
}

impl Missing {
    /// The missing field of serde's ``missing field `f` `` message. `serde_json` appends the
    /// position.
    fn of<T: JsonSchema>(message: &str) -> Option<Self> {
        let (field, _) = message.strip_prefix("missing field `")?.split_once('`')?;
        Some(Self {
            field: field.to_owned(),
            tables: tables_requiring::<T>(field),
        })
    }

    /// The key of `tables`, the rejected table and the tables it holds that the parser's
    /// position points at, that misspells the missing field. Every schema object a table fits
    /// must name the same key, and at least one must.
    ///
    /// A held table counts only when the rejected table fits no object that requires the field.
    /// Serde reads the value of each key of a table before it checks the table's required
    /// fields, so a table that fits is the one that misses the field, and a mapping it holds is
    /// either valid or an `x-` value serde never reads. The YAML search holds only the value of
    /// a declared field whose schema requires the field, never of an `x-` or undeclared key.
    fn misspelling(&self, tables: &[Vec<Member>]) -> Option<(usize, String)> {
        let (rejected, held) = tables.split_first()?;
        let mut fitted = self.fits(rejected);
        if fitted.is_empty() {
            fitted = held.iter().flat_map(|members| self.fits(members)).collect();
        }
        let mut answers = fitted.iter().map(|candidates| self.nearest(candidates));
        let first = answers.next()??;
        answers
            .all(|answer| answer == Some(first))
            .then(|| (first.at, first.name.clone()))
    }

    /// The misspellings of the field in `members` for each schema object the table fits.
    fn fits<'a>(&self, members: &'a [Member]) -> Vec<Vec<&'a Member>> {
        self.tables
            .iter()
            .filter_map(|names| self.fit(names, members))
            .collect()
    }

    /// The keys of `members` that misspell the field, when `members` fits the object with
    /// member names `names`, which can be none. `None` when the table holds the field or holds
    /// a key that is neither an `x-` key, a member name, nor a misspelling of the field.
    fn fit<'a>(&self, names: &[String], members: &'a [Member]) -> Option<Vec<&'a Member>> {
        let mut candidates = Vec::new();
        for member in members {
            let key = member.name.as_str();
            if key == self.field {
                return None;
            }
            if key.starts_with("x-") || names.iter().any(|n| n == key) {
                continue;
            }
            if slopvac_messages::closest(key, names.iter().map(String::as_str))
                != Some(self.field.as_str())
            {
                return None;
            }
            candidates.push(member);
        }
        Some(candidates)
    }

    /// The candidate nearest the field. `None` when there is none, when two are equally near,
    /// including two occurrences of one spelling, or when the nearest is not the table's own
    /// key.
    fn nearest<'a>(&self, candidates: &[&'a Member]) -> Option<&'a Member> {
        let keys = candidates.iter().map(|m| m.name.as_str());
        // `closest` keeps the last of equally near keys, so the two orders differ on a tie.
        let last = slopvac_messages::closest(&self.field, keys.clone())?;
        let first = slopvac_messages::closest(&self.field, keys.rev())?;
        let mut winners = candidates.iter().copied().filter(|m| m.name == last);
        let winner = winners.next()?;
        (first == last && winners.next().is_none() && winner.own).then_some(winner)
    }
}

/// Locate a `serde_json` error. The parser's position is the end of the table that holds
/// the unknown key, so the key is a member of the object that closes last before it.
pub(crate) fn json<T: JsonSchema>(text: &str, e: &serde_json::Error) -> Located {
    let reason = e.to_string();
    let anchor = json_offset(text, e.line(), e.column());
    let find = |pick: Pick<'_>, at: usize| own_table(find_json_member(text, pick, at));
    let missing = Missing::of::<T>(&reason);
    locate(text, anchor, None, &find, unknown(&reason), missing, reason)
}

/// Read a TOML rule file into `T`, locating the error of a rejected one.
///
/// The text is parsed once. `T` is read from a copy of that parse (a linear copy, no second
/// parse), and a rejected file's key spans come from the original. The parser's position is the
/// start of the table it rejected.
pub(crate) fn toml<T: serde::de::DeserializeOwned + JsonSchema>(text: &str) -> Result<T, Located> {
    step(text.len());
    let root = match parse_toml(text) {
        Ok(root) => root,
        Err(e) => return Err(locate_toml::<T>(text, None, &e)),
    };
    T::deserialize(toml::de::Deserializer::from(root.clone()))
        .map_err(|e| locate_toml::<T>(text, Some(&root), &e))
}

/// The one place a TOML rule file is parsed. A test counts the calls, so a second parse of the
/// same text fails it.
fn parse_toml(text: &str) -> Result<toml::Spanned<toml::de::DeTable<'_>>, toml::de::Error> {
    #[cfg(test)]
    tests::PARSES.with(|p| p.set(p.get() + 1));
    toml::de::DeTable::parse(text)
}

fn locate_toml<T: JsonSchema>(
    text: &str,
    root: Option<&toml::Spanned<toml::de::DeTable<'_>>>,
    e: &toml::de::Error,
) -> Located {
    let anchor = e.span().map(|s| s.start);
    let unknown = unknown(e.message());
    let missing = Missing::of::<T>(e.message());
    let find = |pick: Pick<'_>, at: usize| {
        own_table(root.and_then(|root| find_toml_member(root, pick, at)))
    };
    locate(
        text,
        anchor,
        None,
        &find,
        unknown,
        missing,
        e.message().to_owned(),
    )
}

/// Locate a `serde-saphyr` error. The reason leaves out the snippet the parser can render,
/// because the snippet quotes the document. The parser's position is the start of the table,
/// or for a missing field the last key it read in that table.
pub(crate) fn yaml<T: JsonSchema>(text: &str, e: &serde_saphyr::Error) -> Located {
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
    let missing = Missing::of::<T>(&bare.to_string());
    let location = e.location();
    let anchor = location
        .and_then(|l| l.span().byte_offset())
        .and_then(|o| usize::try_from(o).ok());
    let fallback = location.and_then(|l| {
        let line = u32::try_from(l.line()).ok().filter(|n| *n > 0)?;
        Some((line, u32::try_from(l.column()).ok().filter(|n| *n > 0)))
    });
    let holding = missing
        .as_ref()
        .map_or_else(Vec::new, |m| fields_holding::<T>(&m.field));
    let holder = |key: &str| holding.iter().any(|h| h == key);
    locate(
        text,
        anchor,
        fallback,
        &|pick, at| find_yaml_member(text, pick, &holder, at),
        unknown,
        missing,
        bare.to_string(),
    )
}

/// Which member name a key search looks for.
type Pick<'a> = &'a dyn Fn(&str) -> bool;

/// Finds where the file writes each member name `Pick` accepts in the tables at the parser's
/// position, with the name: the table at the position first, which can be empty, then any table
/// it holds there, each in the order the file writes them. An unknown key is a key of the first.
type FindKey<'a> = &'a dyn Fn(Pick<'_>, usize) -> Option<Vec<Vec<Member>>>;

/// The one table a TOML or JSON search finds, whose keys are all its own.
fn own_table(found: Option<Vec<(usize, String)>>) -> Option<Vec<Vec<Member>>> {
    found.map(|keys| vec![keys.into_iter().map(Member::own).collect()])
}

fn locate(
    text: &str,
    anchor: Option<usize>,
    fallback: Option<(u32, Option<u32>)>,
    find: FindKey<'_>,
    unknown: Option<Unknown>,
    missing: Option<Missing>,
    reason: String,
) -> Located {
    // A `pos` entry that breaks its schema is reported at the rule's `pos` key, which is a
    // member of the `match` table at the parser's position.
    let pos_refusal = unknown
        .is_none()
        .then(|| crate::PosEntryRefusal::of(&reason))
        .flatten();
    let (offset, unknown) = match (unknown, missing, anchor) {
        (None, _, Some(at)) if pos_refusal.is_some() => {
            // `serde_json` stops on the brace of the `match` table, or on the brace right after
            // it when `match` is the last member of its rule.
            let pos_key = |at: usize| {
                find(&|name| name == "pos", at)
                    .and_then(|tables| tables.into_iter().next()?.into_iter().next())
                    .map(|member| member.at)
            };
            let found = pos_key(at).or_else(|| at.checked_sub(1).and_then(pos_key));
            (found.or(anchor), None)
        }
        (Some(u), _, Some(at)) => {
            let found = find(&|name| name == u.key, at)
                .and_then(|tables| tables.into_iter().next()?.into_iter().next())
                .map(|member| member.at);
            (found.or(anchor), Some(u))
        }
        (None, Some(m), Some(at)) => {
            match find(&|_| true, at).and_then(|tables| m.misspelling(&tables)) {
                Some((offset, key)) => (
                    Some(offset),
                    Some(Unknown {
                        key,
                        expected: vec![m.field],
                    }),
                ),
                None => (anchor, None),
            }
        }
        (unknown, _, _) => (anchor, unknown),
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
    let kind = match (unknown, pos_refusal) {
        (Some(u), _) => u.into_kind(),
        (None, Some(refusal)) => LoadErrorKind::PosEntry { refusal, reason },
        (None, None) => LoadErrorKind::Parse(reason),
    };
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

/// The byte offset and name of each member name `pick` accepts in the TOML table that starts
/// at `anchor`.
///
/// `toml` reports the span of the table it rejected, so the table is one that starts at
/// `anchor` in the parser's spanned document, and the key is one of its members. The first such
/// table, outer before inner, that has such a member gives the members' spans. This runs
/// only after [`toml()`] has rejected the text, and it reads the parse that call made, so the text
/// is not parsed again. It costs one walk that visits each table, array and member once.
/// `None` when no such table holds one.
fn find_toml_member(
    root: &toml::Spanned<toml::de::DeTable<'_>>,
    pick: Pick<'_>,
    anchor: usize,
) -> Option<Vec<(usize, String)>> {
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
        if start == anchor {
            let found: Vec<_> = table
                .keys()
                .filter_map(|name| {
                    step(1 + name.get_ref().len());
                    pick(name.get_ref()).then(|| (name.span().start, name.get_ref().to_string()))
                })
                .collect();
            if !found.is_empty() {
                return Some(found);
            }
        }
        for value in table.values() {
            step(1);
            queue_toml_value(value, &mut tables, &mut arrays);
        }
    }
}

/// Queues a TOML table, with its start, or an array for [`find_toml_member`]'s walk. Other values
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

/// What a value of a YAML mapping is to [`find_yaml_member`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum YamlValue {
    /// The value of a key that needs no notice.
    Plain,
    /// The value of a `<<` merge key.
    Merge,
    /// The value of the key at the parser's position.
    AtAnchor,
}

/// The next node of an open YAML mapping or sequence.
#[derive(Clone, Copy, PartialEq, Eq)]
enum YamlSlot {
    /// An item of a sequence.
    Item,
    /// A key of a mapping.
    Key,
    /// A value of a mapping, as its key makes it.
    Value(YamlValue),
}

/// One open mapping or sequence of a YAML document, as [`find_yaml_member`] reads its events.
struct YamlFrame {
    slot: YamlSlot,
    /// What the node is as a value of the mapping that holds it.
    role: YamlValue,
    /// A mapping that starts, or has a key, at the parser's position, or that merges a mapping
    /// that does, whose keys are the candidates.
    at_anchor: bool,
    /// The keys are not the table's own. The node is anchored, so an alias can copy it into
    /// another table, or it is or sits in a merged mapping, or it merges an alias, whose keys the
    /// search does not read.
    borrowed: bool,
    /// The stack index of the mapping that this merged mapping, or each mapping of this merged
    /// sequence, adds its keys to.
    merge_into: Option<usize>,
    /// The offset and name of each key `pick` accepts.
    found: Vec<(usize, String)>,
    /// The keys `pick` accepts that merged mappings add.
    merged: Vec<Member>,
}

/// The keys `pick` accepts in the YAML mapping at `anchor`, then in the mapping its key at
/// `anchor` holds, when `holder` accepts that key.
///
/// `serde-saphyr` reports the start of the mapping it rejected, or for a missing field the last
/// key it read there. That key can hold a nested mapping whose field is missing, or come from a
/// merged mapping. One pass reads the document as the events of its parser, `granit-parser`,
/// and notes the accepted keys of each mapping: a scalar in key position. The parser reads
/// block scalars and quoted scalars whole, so their text is never a key. A plain `<<` key is a
/// merge, not a key: the keys of the mapping it merges, or of each mapping of the sequence it
/// merges, join the merging mapping as keys that are not its own, unless it writes a key of that
/// name itself, and a position in them is
/// the merging mapping's. The first mapping to close that starts or has a key at `anchor` and
/// holds such a key, or holds a mapping at that key that does, gives their marks. `None` when
/// the events stop on an error or no such mapping holds one.
fn find_yaml_member(
    text: &str,
    pick: Pick<'_>,
    holder: Pick<'_>,
    anchor: usize,
) -> Option<Vec<Vec<Member>>> {
    use serde_saphyr::granit_parser::{Event, Parser};

    let mut stack: Vec<YamlFrame> = Vec::new();
    // The tables of mappings at the key at `anchor`, until the mapping that holds the key closes.
    let mut held: Vec<Vec<Member>> = Vec::new();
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
        let (value, merge_into) = if node {
            yaml_node(
                &mut stack,
                &event,
                span.start.byte_offset(),
                pick,
                holder,
                anchor,
            )
        } else {
            (YamlValue::Plain, None)
        };
        match &event {
            Event::Alias(..) | Event::UnresolvedAlias(..) => {
                if let Some(into) = merge_into.and_then(|i| stack.get_mut(i)) {
                    into.borrowed = true;
                }
            }
            &Event::MappingStart(_, anchor_id, _) | &Event::SequenceStart(_, anchor_id, _) => {
                let mapping = matches!(event, Event::MappingStart(..));
                let borrowed = anchor_id != 0
                    || merge_into.is_some()
                    || stack.last().is_some_and(|top| top.borrowed);
                stack.push(YamlFrame {
                    slot: if mapping {
                        YamlSlot::Key
                    } else {
                        YamlSlot::Item
                    },
                    role: value,
                    at_anchor: mapping && span.start.byte_offset() == Some(anchor),
                    borrowed,
                    merge_into,
                    found: Vec::new(),
                    merged: Vec::new(),
                });
            }
            Event::MappingEnd | Event::SequenceEnd => {
                let Some(frame) = stack.pop().filter(|frame| frame.slot != YamlSlot::Item) else {
                    continue;
                };
                let own = !frame.borrowed;
                // `serde-saphyr` drops a merged key that the mapping also writes itself.
                let written: HashSet<&str> =
                    frame.found.iter().map(|(_, name)| name.as_str()).collect();
                let merged: Vec<Member> = frame
                    .merged
                    .into_iter()
                    .filter(|m| !written.contains(m.name.as_str()))
                    .collect();
                let mut members: Vec<Member> = frame
                    .found
                    .into_iter()
                    .map(|(at, name)| Member { at, name, own })
                    .collect();
                members.extend(merged);
                if let Some(into) = frame.merge_into.and_then(|i| stack.get_mut(i)) {
                    into.at_anchor |= frame.at_anchor;
                    into.merged
                        .extend(members.into_iter().map(|m| Member { own: false, ..m }));
                } else if frame.role == YamlValue::AtAnchor {
                    if !members.is_empty() {
                        held.push(members);
                    }
                } else if frame.at_anchor && !(members.is_empty() && held.is_empty()) {
                    let mut tables = vec![members];
                    tables.append(&mut held);
                    return Some(tables);
                }
            }
            _ => {}
        }
    }
    None
}

/// Moves the innermost open node of [`find_yaml_member`]'s `stack` past `event`, a node that
/// starts at `at`, and notes it when it is a key that `pick` accepts. Returns what the node is
/// as a value of its mapping, and the stack index of the mapping it adds its keys to when it is
/// merged. The value of the key at `anchor` is read only when `holder` accepts the key.
fn yaml_node(
    stack: &mut [YamlFrame],
    event: &serde_saphyr::granit_parser::Event<'_>,
    at: Option<usize>,
    pick: Pick<'_>,
    holder: Pick<'_>,
    anchor: usize,
) -> (YamlValue, Option<usize>) {
    use serde_saphyr::granit_parser::{Event, ScalarStyle};

    let depth = stack.len();
    let Some(top) = stack.last_mut() else {
        return (YamlValue::Plain, None);
    };
    match top.slot {
        YamlSlot::Item => (YamlValue::Plain, top.merge_into),
        YamlSlot::Key => {
            let mut next = YamlValue::Plain;
            if let Event::Scalar(key, style, ..) = event {
                step(key.len());
                if at == Some(anchor) {
                    top.at_anchor = true;
                    if holder(key) {
                        next = YamlValue::AtAnchor;
                    }
                }
                if key == "<<" && *style == ScalarStyle::Plain {
                    next = YamlValue::Merge;
                } else if let Some(at) = at.filter(|_| pick(key)) {
                    top.found.push((at, key.to_string()));
                }
            }
            top.slot = YamlSlot::Value(next);
            (YamlValue::Plain, None)
        }
        YamlSlot::Value(of_key) => {
            top.slot = YamlSlot::Key;
            (of_key, (of_key == YamlValue::Merge).then(|| depth - 1))
        }
    }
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

/// One open object or array of a JSON text, as [`find_json_member`] reads it.
struct Frame {
    object: bool,
    /// The next string of the object is a member name.
    expects_key: bool,
    /// The offset and name of each member name `pick` accepts.
    found: Vec<(usize, String)>,
}

/// The byte offset and name of each member name `pick` accepts in the object that
/// `serde_json` rejected.
///
/// `serde_json` stops on the closing brace of the object that holds the unknown key. So the
/// object is the one whose brace is at `anchor`, or else, when no brace is there, the one whose
/// brace is at `anchor - 1`. The brace at `anchor` wins even when another object closes right
/// before it, so a nested `x-` object that ends beside its holder never stands for it. One
/// forward pass reads the text as JSON up to the anchor and notes the accepted members of each
/// object. A member of a nested object, such as an `x-` extension, belongs to
/// that object only, so it never stands for a member of the object that holds it.
fn find_json_member(text: &str, pick: Pick<'_>, anchor: usize) -> Option<Vec<(usize, String)>> {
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
                found: Vec::new(),
            }),
            b'}' | b']' => {
                let frame = stack.pop();
                if let Some(frame) = frame.filter(|_| b == b'}') {
                    let found = Some(frame.found).filter(|found| !found.is_empty());
                    if i + 1 == anchor {
                        just_before = found;
                    } else if i == anchor {
                        return found;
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
                    if let Some(name) = text
                        .get(i..end)
                        .and_then(|raw| serde_json::from_str::<String>(raw).ok())
                        .filter(|name| pick(name))
                    {
                        top.found.push((i, name));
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

    fn members(names: &[&str]) -> Vec<Member> {
        names
            .iter()
            .enumerate()
            .map(|(at, n)| Member::own((at, (*n).to_owned())))
            .collect()
    }

    /// The misspelling of a missing field is a key the table's schema object does not define
    /// whose nearest member name is the field, and the nearest such key to the field.
    #[rstest]
    #[case::misspelled(&["sourse", "note"], Some("sourse"))]
    #[case::extension_ignored(&["x-sourse", "sourse"], Some("sourse"))]
    #[case::nearest_wins(&["sourc", "sourse"], Some("sourc"))]
    #[case::nearest_wins_reversed(&["sourse", "sourc"], Some("sourc"))]
    #[case::equally_near(&["sourcx", "sourcy"], None)]
    #[case::one_spelling_twice(&["sourse", "sourse"], None)]
    #[case::unrelated_key(&["sourse", "colour"], None)]
    #[case::absent(&["note"], None)]
    #[case::present(&["source", "sourse"], None)]
    fn a_missing_field_names_its_nearest_misspelling(
        #[case] keys: &[&str],
        #[case] want: Option<&str>,
    ) {
        let m = Missing::of::<crate::Citation>("missing field `source` at line 3 column 9")
            .expect("a missing-field message");
        assert_eq!(m.field, "source");
        let got = m.misspelling(&[members(keys)]);
        assert_eq!(got.as_ref().map(|(_, k)| k.as_str()), want, "{keys:?}");
        assert!(Missing::of::<crate::Citation>("unknown field `source`").is_none());
    }

    fn first_offset(found: Option<Vec<(usize, String)>>) -> Option<usize> {
        found?.first().map(|(at, _)| *at)
    }

    fn first_yaml_offset(found: Option<Vec<Vec<Member>>>) -> Option<usize> {
        found?.into_iter().next()?.first().map(|m| m.at)
    }

    /// The TOML search of `text` for `key`, parsed here, for the cases that start from a text.
    fn find_toml_key_in_text(text: &str, key: &str, anchor: usize) -> Option<usize> {
        let root = parse_toml(text).expect("the case text is valid TOML");
        first_offset(find_toml_member(&root, &|name| name == key, anchor))
    }

    fn find_yaml_key(text: &str, key: &str, anchor: usize) -> Option<usize> {
        first_yaml_offset(find_yaml_member(
            text,
            &|name| name == key,
            &|_| true,
            anchor,
        ))
    }

    fn find_json_key(text: &str, key: &str, anchor: usize) -> Option<usize> {
        first_offset(find_json_member(text, &|name| name == key, anchor))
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
        let located = match syntax {
            "json" => json::<crate::Citation>(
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
        assert!(
            steps <= 4 * text.len(),
            "{steps} steps for {} bytes",
            text.len()
        );
    }

    /// A TOML rule file is parsed once, whether `T` accepts it, rejects one of its keys or the
    /// parser rejects its syntax.
    #[rstest]
    #[case::accepted("source = \"s\"\n", true)]
    #[case::unknown_key("source = \"s\"\nsev = 1\n", false)]
    #[case::malformed("source = = 1\n", false)]
    fn a_toml_rule_file_is_parsed_once(#[case] text: &str, #[case] accepted: bool) {
        PARSES.with(|p| p.set(0));
        assert_eq!(toml::<crate::Citation>(text).is_ok(), accepted);
        assert_eq!(PARSES.with(std::cell::Cell::get), 1, "parses of {text:?}");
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
