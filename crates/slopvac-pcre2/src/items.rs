//! What the callout meter of a [`MeteredRegex`](crate::MeteredRegex) charges for the item after
//! each callout, and the slow shapes of a pattern, both read from the items that
//! `pcre2_callout_enumerate` lists.
//!
//! PCRE2 puts an automatic callout before every item of the parsed pattern, so an item is the
//! text from one callout's `pattern_position` for `next_item_length` bytes: one literal, class,
//! escape or group parenthesis with its quantifier. Most items do their work by moving the
//! subject position, which the meter charges at the next callout. Three kinds can do work and
//! fail before the next callout without moving it, so the meter charges them in advance:
//!
//! * a backreference compares up to the length of its group (`match_ref`, `pcre2_match.c`);
//! * `\X` reads one grapheme cluster, which has no length limit (`pcre2_extuni.c`);
//! * a counted repeat `x{m…}` of a single item reads up to `m` characters before it can fail
//!   short of its minimum.
//!
//! A group's repeat needs no charge: PCRE2 copies the group for each counted iteration, and
//! every copy has callouts of its own.
//!
//! The reading of the item text is a scan, not a parse. Where it cannot tell, it charges more
//! (a `{m` inside `\Q…\E`, say), never less.

/// What the meter charges at a callout for the item that follows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NextItem {
    /// The rest of the subject after the current position: a backreference or `\X`.
    RestOfSubject,
    /// A fixed number of units: the minimum `m` of a counted repeat `{m…}`.
    Fixed(u64),
}

/// The charge of the item at one pattern position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ItemCharge {
    /// The byte offset of the item in the compiled pattern text.
    pub(crate) position: usize,
    /// What the item costs ahead of the next callout.
    pub(crate) next: NextItem,
}

impl ItemCharge {
    /// The units of the charge at `current` in a subject of `subject_length` bytes.
    pub(crate) const fn units(self, current: usize, subject_length: usize) -> u64 {
        match self.next {
            NextItem::RestOfSubject => subject_length.saturating_sub(current) as u64,
            NextItem::Fixed(units) => units,
        }
    }
}

/// A pattern shape whose search work can grow fast with the subject, so that a document may
/// run out of its work budget. The meter bounds it either way; the shape is only worth a
/// warning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SlowShape {
    /// A repeated group that holds a repeat, such as `(a+)+`.
    NestedRepeat,
    /// A backreference, such as `\1` or `\k<name>`.
    Backreference,
}

/// The charge of each item of `pattern` that has one, sorted by position. `items` are the
/// `(pattern_position, next_item_length)` pairs that `pcre2_callout_enumerate` lists.
pub(crate) fn charges(pattern: &[u8], items: &[(usize, usize)]) -> Vec<ItemCharge> {
    let mut out: Vec<ItemCharge> = items
        .iter()
        .filter_map(|&(position, length)| {
            let item = item_text(pattern, position, length);
            let scan = scan_item(item);
            let next = if scan.backreference || scan.grapheme {
                NextItem::RestOfSubject
            } else if scan.min_count > 0 && !item.starts_with(b")") {
                NextItem::Fixed(scan.min_count)
            } else {
                return None;
            };
            Some(ItemCharge { position, next })
        })
        .collect();
    out.sort_unstable_by_key(|c| c.position);
    out.dedup_by_key(|c| c.position);
    out
}

/// The first slow shape of `pattern`, in pattern order, read from its `items`.
pub(crate) fn slow_shape(pattern: &[u8], items: &[(usize, usize)]) -> Option<SlowShape> {
    let mut sorted = items.to_vec();
    sorted.sort_unstable_by_key(|&(position, _)| position);
    let mut groups = Groups::default();
    sorted
        .into_iter()
        .find_map(|(position, length)| groups.read(item_text(pattern, position, length)))
}

/// Whether each open group, innermost last, holds a repeat so far, as [`slow_shape`] reads
/// the items in order. The first entry is the top level, which is never closed.
struct Groups(Vec<bool>);

impl Default for Groups {
    fn default() -> Self {
        Self(vec![false])
    }
}

impl Groups {
    /// Read one item; the slow shape it completes, if any.
    fn read(&mut self, item: &[u8]) -> Option<SlowShape> {
        if scan_item(item).backreference {
            return Some(SlowShape::Backreference);
        }
        if let Some(rest) = item.strip_prefix(b")") {
            return self.close(quantifier_repeats(rest));
        }
        if item.starts_with(b"(") {
            self.open(item);
        } else if quantifier_repeats(&item[atom_end(item)..]) {
            self.mark(true);
        }
        None
    }

    /// Open the groups that the opening item `item` leaves open: an option setting such as
    /// `(?i)` or a verb opens none, a conditional such as `(?(1)` one.
    fn open(&mut self, item: &[u8]) {
        let (mut opens, mut closes) = (0_usize, 0_usize);
        for &b in item {
            opens += usize::from(b == b'(');
            closes += usize::from(b == b')');
        }
        self.0
            .extend(std::iter::repeat_n(false, opens.saturating_sub(closes)));
    }

    /// Close the innermost group, which `repeated` repeats: a nested repeat when it holds a
    /// repeat too.
    fn close(&mut self, repeated: bool) -> Option<SlowShape> {
        let inner = if self.0.len() > 1 {
            self.0.pop().unwrap_or(false)
        } else {
            false
        };
        if repeated && inner {
            return Some(SlowShape::NestedRepeat);
        }
        self.mark(repeated || inner);
        None
    }

    /// Record in the innermost open group whether it now holds a repeat.
    fn mark(&mut self, repeat: bool) {
        if let Some(top) = self.0.last_mut() {
            *top |= repeat;
        }
    }
}

/// The bytes of the item at `position`, cut to the pattern.
fn item_text(pattern: &[u8], position: usize, length: usize) -> &[u8] {
    let end = position.saturating_add(length).min(pattern.len());
    pattern.get(position..end).unwrap_or_default()
}

/// What [`scan_item`] found in the text of one item.
#[derive(Default)]
struct ItemScan {
    /// A backreference: `\1` to `\9`, `\g` other than a subroutine call, `\k` or `(?P=`.
    backreference: bool,
    /// A `\X` outside a class.
    grapheme: bool,
    /// The largest `m` of a `{m…}` outside a class and an escape.
    min_count: u64,
}

/// Scan the text of one item for backreferences, `\X` and counted repeats, skipping classes,
/// `\Q…\E` and the braces of escapes such as `\x{…}` and `\p{…}`.
fn scan_item(item: &[u8]) -> ItemScan {
    let mut scan = ItemScan::default();
    let mut i = 0;
    while i < item.len() {
        match item[i] {
            b'\\' => {
                let escape = item.get(i + 1).copied().unwrap_or(0);
                match escape {
                    b'1'..=b'9' | b'k' => scan.backreference = true,
                    b'g' => {
                        scan.backreference |= !matches!(item.get(i + 2), Some(b'<' | b'\''));
                    }
                    b'X' => scan.grapheme = true,
                    b'Q' => {
                        i = find(item, i + 2, b"\\E").map_or(item.len(), |at| at + 2);
                        continue;
                    }
                    _ => {}
                }
                i = escape_end(item, i);
            }
            b'[' => i = class_end(item, i),
            b'(' if item[i..].starts_with(b"(?P=") => {
                scan.backreference = true;
                i += 4;
            }
            b'{' => {
                if let Some((min, _, end)) = counts(item, i) {
                    scan.min_count = scan.min_count.max(min);
                    i = end;
                } else {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    scan
}

/// Whether `rest`, the text after an atom or a closing parenthesis, starts with a quantifier
/// that can repeat: `*`, `+` or a count whose maximum is above one or absent.
fn quantifier_repeats(rest: &[u8]) -> bool {
    match rest.first() {
        Some(b'*' | b'+') => true,
        Some(b'{') => counts(rest, 0).is_some_and(|(_, max, _)| max.is_none_or(|max| max > 1)),
        _ => false,
    }
}

/// The end of the atom that starts `item`: an escape, a class or one character.
fn atom_end(item: &[u8]) -> usize {
    match item.first() {
        Some(b'\\') => escape_end(item, 0),
        Some(b'[') => class_end(item, 0),
        Some(&lead) => utf8_len(lead).min(item.len()),
        None => 0,
    }
}

/// The end of the escape at `i`, a backslash: past its braces for `\x{…}`, `\o{…}`, `\p{…}`,
/// `\P{…}`, `\N{…}`, `\g{…}` and `\k{…}`, else past the escaped character.
fn escape_end(item: &[u8], i: usize) -> usize {
    let Some(&escape) = item.get(i + 1) else {
        return item.len();
    };
    if matches!(escape, b'x' | b'o' | b'p' | b'P' | b'N' | b'g' | b'k')
        && item.get(i + 2) == Some(&b'{')
    {
        return find(item, i + 3, b"}").map_or(item.len(), |at| at + 1);
    }
    (i + 1 + utf8_len(escape)).min(item.len())
}

/// The end of the class that opens at `i`, past its `]`. A `]` right after `[` or `[^` is a
/// member, as are escaped characters and POSIX names such as `[:alpha:]`.
fn class_end(item: &[u8], i: usize) -> usize {
    let mut j = i + 1;
    if item.get(j) == Some(&b'^') {
        j += 1;
    }
    if item.get(j) == Some(&b']') {
        j += 1;
    }
    while j < item.len() {
        match item[j] {
            b'\\' => j = escape_end(item, j),
            b'[' if item.get(j + 1) == Some(&b':') => {
                j = find(item, j + 2, b":]").map_or(item.len(), |at| at + 2);
            }
            b']' => return j + 1,
            _ => j += 1,
        }
    }
    item.len()
}

/// The counts of a quantifier `{m}`, `{m,}`, `{m,n}` or `{,n}` at `i`, as
/// `(minimum, maximum, end)`, or `None` when the brace opens no quantifier.
fn counts(text: &[u8], i: usize) -> Option<(u64, Option<u64>, usize)> {
    let (min, j) = number(text, i + 1);
    match text.get(j) {
        Some(b'}') => min.map(|m| (m, Some(m), j + 1)),
        Some(b',') => {
            let (max, k) = number(text, j + 1);
            (text.get(k) == Some(&b'}') && (min.is_some() || max.is_some()))
                .then(|| (min.unwrap_or(0), max, k + 1))
        }
        _ => None,
    }
}

/// The decimal number at `i`, saturated, and the index after its digits; `None` without one.
fn number(text: &[u8], i: usize) -> (Option<u64>, usize) {
    let mut j = i;
    let mut value: Option<u64> = None;
    while let Some(&digit) = text.get(j).filter(|b| b.is_ascii_digit()) {
        let next = value
            .unwrap_or(0)
            .saturating_mul(10)
            .saturating_add(u64::from(digit - b'0'));
        value = Some(next);
        j += 1;
    }
    (value, j)
}

/// The first index at or after `from` where `needle` starts.
fn find(text: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    text.get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|at| at + from)
}

/// The byte length of the UTF-8 character that `lead` starts, one for a byte that starts none.
const fn utf8_len(lead: u8) -> usize {
    match lead {
        0xF0..=0xF7 => 4,
        0xE0..=0xEF => 3,
        0xC0..=0xDF => 2,
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One item that spans the whole of `text`.
    fn whole(text: &str) -> Vec<(usize, usize)> {
        vec![(0, text.len())]
    }

    #[test]
    fn a_backreference_and_a_grapheme_charge_the_rest_of_the_subject() {
        for item in [
            r"\1", r"\g{1}", r"\g-1", r"\k<n>", "(?P=n)", r"\X", r"\X{2}", r"\1*",
        ] {
            let charged = charges(item.as_bytes(), &whole(item));
            assert_eq!(
                charged,
                [ItemCharge {
                    position: 0,
                    next: NextItem::RestOfSubject
                }],
                "{item}"
            );
        }
    }

    #[test]
    fn a_counted_repeat_of_one_item_charges_its_minimum() {
        for (item, m) in [
            ("a{1000}", 1000),
            ("[a-z]{3,9}", 3),
            (r"\p{L}{5,}", 5),
            (r"\x{41}{7}", 7),
        ] {
            let charged = charges(item.as_bytes(), &whole(item));
            assert_eq!(
                charged,
                [ItemCharge {
                    position: 0,
                    next: NextItem::Fixed(m)
                }],
                "{item}"
            );
        }
    }

    #[test]
    fn items_that_move_the_position_charge_nothing_ahead() {
        for item in [
            "a", "[a-z]*", r"\p{L}", r"\x{41}", "a{,5}", "){1000}", r"\g<1>", "[{5}]", r"\{5}",
            r"\Q{5}\E",
        ] {
            assert_eq!(charges(item.as_bytes(), &whole(item)), [], "{item}");
        }
    }

    /// The items of `pattern` as PCRE2 splits it, written out by hand.
    fn split(pattern: &str, items: &[&str]) -> Vec<(usize, usize)> {
        let mut at = 0;
        items
            .iter()
            .map(|item| {
                let position = pattern[at..].find(item).expect("item in pattern") + at;
                at = position + item.len();
                (position, item.len())
            })
            .collect()
    }

    #[test]
    fn a_repeated_group_that_holds_a_repeat_is_a_nested_repeat() {
        let pattern = "(a+)+$";
        let items = split(pattern, &["(", "a+", ")+", "$"]);
        assert_eq!(
            slow_shape(pattern.as_bytes(), &items),
            Some(SlowShape::NestedRepeat)
        );
        let pattern = "(?:x(?:[a-z]*y))*z";
        let items = split(pattern, &["(?:", "x", "(?:", "[a-z]*", "y", ")", ")*", "z"]);
        assert_eq!(
            slow_shape(pattern.as_bytes(), &items),
            Some(SlowShape::NestedRepeat)
        );
    }

    #[test]
    fn a_group_repeated_once_or_holding_no_repeat_is_not_slow() {
        for (pattern, items) in [
            ("(a+)?b", vec!["(", "a+", ")?", "b"]),
            ("(ab)+", vec!["(", "a", "b", ")+"]),
            ("(a+){1}", vec!["(", "a+", "){1}"]),
            (
                r"(?i)\bACME-\d+\b",
                vec!["(?i)", r"\b", "A", "C", "M", "E", "-", r"\d+", r"\b"],
            ),
        ] {
            let items = split(pattern, &items);
            assert_eq!(slow_shape(pattern.as_bytes(), &items), None, "{pattern}");
        }
    }

    #[test]
    fn a_backreference_is_a_slow_shape() {
        let pattern = r"(a)\1";
        let items = split(pattern, &["(", "a", ")", r"\1"]);
        assert_eq!(
            slow_shape(pattern.as_bytes(), &items),
            Some(SlowShape::Backreference)
        );
    }
}
