//! What the callout meter of a [`MeteredRegex`](crate::MeteredRegex) charges for the item after
//! each callout, the slow shapes of a pattern, and whether it calls a group, all read from the
//! items that `pcre2_callout_enumerate` lists and the facts that `pcre2_pattern_info` reports.
//!
//! PCRE2 puts an automatic callout before every item of the parsed pattern and at the end of
//! every branch, so an item is the text from one callout's `pattern_position` for
//! `next_item_length` bytes: one literal, class, escape, group parenthesis or `|`, with its
//! quantifier and any whitespace, comment or `\Q`/`\E` up to the next item. Most items do
//! their work by moving the subject position, which the meter charges at the next callout.
//! Four kinds can do work and fail before the next callout without moving it, so the meter
//! charges them in advance:
//!
//! * a backreference compares up to the length of its group (`match_ref`, `pcre2_match.c`);
//! * `\X` reads one grapheme cluster, which has no length limit (`pcre2_extuni.c`);
//! * a counted repeat `x{m…}` of a single item reads up to `m` characters before it can fail
//!   short of its minimum;
//! * each branch of a lookbehind walks back up to its length before its first item
//!   (`OP_REVERSE` and `OP_VREVERSE`), and fails without a callout near the subject start.
//!
//! A class that lists `k` Unicode properties, two or more, checks them in turn at each
//! character it reads (`PRIV(xclass)`, `pcre2_xclass.c`), so it costs `k` units a character.
//! It pays `k` for each character it can read and fail on ahead (its minimum and one more),
//! and every byte the subject position of its pattern moves costs the largest such `k` of the
//! pattern ([`Analysis::units_per_byte`]): a lazy repeat reads its next character between two
//! callouts of the item after it.
//!
//! A script run is not charged: PCRE2 rescans the run at each exit of its group
//! (`PRIV(script_run)`), which no bound linear in the subject covers, so [`Analysis`] reports
//! it for the host to refuse.
//!
//! A group's repeat needs no charge: PCRE2 copies the group for each counted iteration, and
//! every copy has callouts of its own.
//!
//! The reading of the item text is a scan, not a parse, but it follows PCRE2's grammar where a
//! charge depends on it: the counts of a quantifier (`read_repeat_counts`, `pcre2_compile.c`)
//! and the back reference or octal reading of `\` and digits (`PRIV(check_escape)`). Where it
//! cannot tell, it charges more (a `{m` inside `\Q…\E`, say), never less. The groups of a
//! lookbehind are read from the opening and closing items; a pattern whose text could hide a
//! literal parenthesis from that reading (`\Q`, a `#` comment or a callout string) charges
//! every lookbehind for every branch of the pattern.

/// What PCRE2 reports about a compiled pattern that the charges depend on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PatternFacts {
    /// The highest group number a backreference names (`PCRE2_INFO_BACKREFMAX`); zero when the
    /// pattern has no backreference.
    pub(crate) backref_max: u32,
    /// The most characters any lookbehind of the pattern inspects (`PCRE2_INFO_MAXLOOKBEHIND`).
    pub(crate) max_lookbehind: u32,
}

/// What the meter charges at a callout for the item that follows it. The parts add up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct NextItem {
    /// The rest of the subject after the current position: a backreference or `\X`.
    pub(crate) rest_of_subject: bool,
    /// A fixed number of units: the minimum `m` of a counted repeat `{m…}`.
    pub(crate) fixed: u64,
    /// The branches of a lookbehind, each of which may walk back up to
    /// [`Self::lookbehind_length`] characters, but not past the subject start.
    pub(crate) lookbehind_branches: u64,
    /// The most characters the lookbehind inspects behind its position.
    pub(crate) lookbehind_length: u64,
    /// The Unicode properties that a class of the item lists, when two or more, else zero.
    /// The class reads up to [`Self::fixed`] characters and one more before the next callout.
    pub(crate) class_properties: u64,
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
    /// The walks of a lookbehind entered at `current` that no callout charges. The first
    /// branch's walk is charged by the callout of its first item, as the bytes the position
    /// moved, unless it fails at the subject start, which it can only do within four bytes a
    /// character of it. The walk of each later branch starts from the entry again, which the
    /// last callout of the branch before need not be near.
    fn lookbehind_walks(self, current: u64) -> u64 {
        let Some(later) = self.next.lookbehind_branches.checked_sub(1) else {
            return 0;
        };
        let length = self.next.lookbehind_length;
        let behind = length.min(current);
        let first = if current < length.saturating_mul(4) {
            behind
        } else {
            0
        };
        later.saturating_mul(behind).saturating_add(first)
    }

    /// The units of the charge at `current` in a subject of `subject_length` bytes.
    pub(crate) fn units(self, current: usize, subject_length: usize) -> u64 {
        let mut units = self.next.fixed;
        if self.next.rest_of_subject {
            units = units.saturating_add(subject_length.saturating_sub(current) as u64);
        }
        units = units.saturating_add(self.lookbehind_walks(current as u64));
        let read = self.next.fixed.saturating_add(1);
        units.saturating_add(self.next.class_properties.saturating_mul(read))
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

/// What [`analyse`] reads from the items of a pattern.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Analysis {
    /// The charge of each item that has one, sorted by position.
    pub(crate) charges: Vec<ItemCharge>,
    /// The first slow shape, in pattern order.
    pub(crate) slow: Option<SlowShape>,
    /// Whether an item calls a group: a recursion such as `(?R)` or a subroutine call such as
    /// `(?1)`, `(?&name)` or `\g<name>`.
    pub(crate) calls_group: bool,
    /// Whether an item opens a script run: `(*sr:`, `(*script_run:`, `(*asr:` or
    /// `(*atomic_script_run:`.
    pub(crate) holds_script_run: bool,
    /// The units each byte that the subject position moves costs: the most Unicode properties
    /// that one class of the pattern lists, and at least one.
    pub(crate) units_per_byte: u64,
}

/// How many characters the lookbehind whose text is the argument, from its opening item to its
/// closing `)`, inspects behind its position, as PCRE2 reports it for that text compiled on its
/// own (`PCRE2_INFO_MAXLOOKBEHIND`); `None` when that text does not compile alone.
pub(crate) type LookbehindLength<'a> = &'a dyn Fn(&[u8]) -> Option<u32>;

/// Read the charges, the slow shape and the group calls of `pattern`. `items` are the
/// `(pattern_position, next_item_length)` pairs that `pcre2_callout_enumerate` lists. A
/// lookbehind walks back at most `measure` of its text, and at most the pattern's largest
/// lookbehind when it cannot be measured.
pub(crate) fn analyse(
    pattern: &[u8],
    items: &[(usize, usize)],
    facts: PatternFacts,
    measure: LookbehindLength<'_>,
) -> Analysis {
    let mut sorted = items.to_vec();
    sorted.sort_unstable_by_key(|&(position, _)| position);
    sorted.dedup_by_key(|&mut (position, _)| position);
    let texts: Vec<(usize, &[u8])> = sorted
        .iter()
        .map(|&(position, length)| (position, item_text(pattern, position, length)))
        .collect();
    let mut reader = Reader::new(pattern, facts, measure);
    for &(position, item) in &texts {
        reader.read(position, item);
    }
    let structure_holds = reader.balanced() && !hides_parentheses(pattern);
    let mut charges = reader.charges;
    if !structure_holds {
        conservative_group_charges(&texts, &mut charges, facts);
    }
    let units_per_byte = charges
        .iter()
        .map(|(_, next)| next.class_properties)
        .fold(1, u64::max);
    let mut charges: Vec<ItemCharge> = charges
        .into_iter()
        .filter(|(_, next)| *next != NextItem::default())
        .map(|(position, next)| ItemCharge { position, next })
        .collect();
    charges.sort_unstable_by_key(|c| c.position);
    Analysis {
        charges,
        slow: reader.slow,
        calls_group: texts.iter().any(|&(_, item)| calls_group(item)),
        holds_script_run: texts
            .iter()
            .any(|&(_, item)| SCRIPT_RUN_OPENERS.iter().any(|p| item.starts_with(p))),
        units_per_byte,
    }
}

/// Whether the text of `pattern` can hold a parenthesis that an item reads as a group although
/// PCRE2 reads it as a literal or a comment: `\Q…\E`, a `#` comment of extended mode or a
/// `(?#…)` comment, or the string of a callout `(?C"…")`.
fn hides_parentheses(pattern: &[u8]) -> bool {
    find(pattern, 0, b"\\Q").is_some()
        || pattern.contains(&b'#')
        || find(pattern, 0, b"(?C").is_some()
}

/// The group charges when the groups cannot be read: every lookbehind pays for every branch of
/// the pattern, each the pattern's largest lookbehind.
fn conservative_group_charges(
    texts: &[(usize, &[u8])],
    charges: &mut [(usize, NextItem)],
    facts: PatternFacts,
) {
    let branches = 1 + texts.iter().filter(|(_, t)| t.starts_with(b"|")).count() as u64;
    // The reader pushed one charge for each item, in the order of `texts`.
    for (&(_, item), (_, next)) in texts.iter().zip(charges.iter_mut()) {
        let lookbehind = opens(item) == Some(Opener::Lookbehind);
        next.lookbehind_branches = if lookbehind { branches } else { 0 };
        next.lookbehind_length = if lookbehind {
            u64::from(facts.max_lookbehind)
        } else {
            0
        };
    }
}

/// The opening items of a lookbehind.
const LOOKBEHIND_OPENERS: [&[u8]; 9] = [
    b"(?<=",
    b"(?<!",
    b"(?<*",
    b"(*plb:",
    b"(*positive_lookbehind:",
    b"(*nlb:",
    b"(*negative_lookbehind:",
    b"(*naplb:",
    b"(*non_atomic_positive_lookbehind:",
];

/// The opening items of a script run, which only PCRE2's lower-case spellings open.
const SCRIPT_RUN_OPENERS: [&[u8]; 4] = [
    b"(*sr:",
    b"(*script_run:",
    b"(*asr:",
    b"(*atomic_script_run:",
];

/// The kind of group an opening item starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opener {
    /// A lookbehind: `(?<=`, `(?<!`, `(?<*` or an alpha form such as `(*plb:`.
    Lookbehind,
    /// Any other group.
    Other,
}

/// The kind of group that the item `item` opens, if it opens one: it starts with `(` and holds
/// one more `(` than `)`. An option setting such as `(?i)` or a verb opens none, a conditional
/// such as `(?(1)` one.
fn opens(item: &[u8]) -> Option<Opener> {
    if !item.starts_with(b"(") || net_opens(item) != 1 {
        return None;
    }
    Some(if LOOKBEHIND_OPENERS.iter().any(|p| item.starts_with(p)) {
        Opener::Lookbehind
    } else {
        Opener::Other
    })
}

/// The `(` of `item` less its `)`.
fn net_opens(item: &[u8]) -> isize {
    item.iter().fold(0, |net, &b| match b {
        b'(' => net + 1,
        b')' => net - 1,
        _ => net,
    })
}

/// Whether the item `item` calls a group: `(?R)`, `(?n)`, `(?+n)`, `(?-n)`, `(?&name)`,
/// `(?P>name)`, `\g<…>` or `\g'…'`. Inside `\Q…\E` every character is an item of its own, so
/// no quoted text starts one of these.
fn calls_group(item: &[u8]) -> bool {
    let signed_number = |rest: &[u8]| {
        let rest = rest
            .strip_prefix(b"+")
            .or_else(|| rest.strip_prefix(b"-"))
            .unwrap_or(rest);
        rest.first().is_some_and(u8::is_ascii_digit)
    };
    if let Some(rest) = item.strip_prefix(b"(?") {
        return rest.starts_with(b"R")
            || rest.starts_with(b"&")
            || rest.starts_with(b"P>")
            || signed_number(rest);
    }
    item.starts_with(b"\\g<") || item.starts_with(b"\\g'")
}

/// One open group as [`Reader`] reads the items in order.
#[derive(Clone, Copy, Debug)]
struct Frame {
    /// Whether the group holds a repeat so far.
    repeat: bool,
    /// The kind of group.
    kind: Opener,
    /// The position of its opening item.
    opener: usize,
    /// The `|` items of the group so far.
    bars: u64,
}

/// The reading of the items in pattern order: the charges so far, the open groups, innermost
/// last, and the first slow shape. The first frame is the top level, which is never closed.
struct Reader<'a> {
    pattern: &'a [u8],
    facts: PatternFacts,
    measure: LookbehindLength<'a>,
    charges: Vec<(usize, NextItem)>,
    frames: Vec<Frame>,
    /// A closing item found no open group.
    underflow: bool,
    slow: Option<SlowShape>,
}

impl<'a> Reader<'a> {
    fn new(pattern: &'a [u8], facts: PatternFacts, measure: LookbehindLength<'a>) -> Self {
        Self {
            pattern,
            facts,
            measure,
            charges: Vec::new(),
            frames: vec![Frame {
                repeat: false,
                kind: Opener::Other,
                opener: 0,
                bars: 0,
            }],
            underflow: false,
            slow: None,
        }
    }

    /// Whether every group the items opened was closed, and no closing item was spare.
    fn balanced(&self) -> bool {
        !self.underflow && self.frames.len() == 1
    }

    /// Read the item `item` at `position`.
    fn read(&mut self, position: usize, item: &[u8]) {
        let scan = scan_item(item, self.facts);
        let mut next = NextItem {
            rest_of_subject: scan.backreference || scan.grapheme,
            ..NextItem::default()
        };
        if scan.backreference {
            self.note(SlowShape::Backreference);
        }
        if let Some(rest) = item.strip_prefix(b")") {
            self.close(position, quantifier_repeats(rest));
        } else if let Some(kind) = opens(item) {
            self.open(kind, position);
        } else if item.starts_with(b"|") {
            if let Some(top) = self.frames.last_mut() {
                top.bars += 1;
            }
        } else {
            next.fixed = scan.min_count;
            if scan.properties >= 2 {
                next.class_properties = scan.properties;
            }
            if !item.starts_with(b"(") && quantifier_repeats(&item[atom_end(item)..]) {
                self.mark(true);
            }
        }
        self.charges.push((position, next));
    }

    /// Note a slow shape, unless an earlier one is noted.
    fn note(&mut self, shape: SlowShape) {
        self.slow.get_or_insert(shape);
    }

    /// Open a group of `kind` whose opening item is at `position`.
    fn open(&mut self, kind: Opener, position: usize) {
        self.frames.push(Frame {
            repeat: false,
            kind,
            opener: position,
            bars: 0,
        });
    }

    /// Close the innermost group at the closing item at `position`, which `repeated` repeats:
    /// a nested repeat when it holds a repeat too. Charges the walks of a lookbehind to its
    /// opening item.
    fn close(&mut self, position: usize, repeated: bool) {
        if self.frames.len() < 2 {
            self.underflow = true;
            return;
        }
        let Some(frame) = self.frames.pop() else {
            return;
        };
        if repeated && frame.repeat {
            self.note(SlowShape::NestedRepeat);
        }
        self.mark(repeated || frame.repeat);
        if frame.kind == Opener::Lookbehind {
            let largest = self.facts.max_lookbehind;
            let length = self
                .pattern
                .get(frame.opener..=position)
                .and_then(|text| (self.measure)(text))
                .map_or(largest, |length| length.min(largest));
            if let Some((_, next)) = self.charges.iter_mut().find(|(at, _)| *at == frame.opener) {
                next.lookbehind_branches = frame.bars + 1;
                next.lookbehind_length = u64::from(length);
            }
        }
    }

    /// Record in the innermost open group whether it now holds a repeat.
    fn mark(&mut self, repeat: bool) {
        if let Some(top) = self.frames.last_mut() {
            top.repeat |= repeat;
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
    /// A backreference: `\` and a number PCRE2 reads as one, `\g` other than a subroutine
    /// call, `\k` or `(?P=`.
    backreference: bool,
    /// A `\X` outside a class.
    grapheme: bool,
    /// The largest `m` of a `{m…}` outside a class and an escape.
    min_count: u64,
    /// The Unicode properties the item lists ([`unicode_properties`]).
    properties: u64,
}

/// Scan the text of one item for backreferences, `\X` and counted repeats, skipping classes,
/// `\Q…\E` and the braces of escapes such as `\x{…}` and `\p{…}`. A pattern without a
/// backreference (`facts.backref_max` zero) has none to find.
fn scan_item(item: &[u8], facts: PatternFacts) -> ItemScan {
    let mut scan = ItemScan::default();
    let mut i = 0;
    while i < item.len() {
        match item[i] {
            b'\\' => {
                if let Some(end) = find_quote_end(item, i) {
                    i = end;
                    continue;
                }
                scan.backreference |= escape_is_backreference(item, i, facts);
                scan.grapheme |= item.get(i + 1) == Some(&b'X');
                i = escape_end(item, i);
            }
            b'[' => i = class_end(item, i),
            b'(' if item[i..].starts_with(b"(?P=") => {
                scan.backreference |= facts.backref_max > 0;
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
    scan.properties = unicode_properties(item);
    scan
}

/// How many Unicode properties the text of one item lists, as an upper bound of the properties
/// that PCRE2 checks in turn for one character of a class (`XCL_PROP` and `XCL_NOTPROP`): each
/// `\p` and `\P`, each `\d`, `\D`, `\s`, `\S`, `\w` and `\W`, which are properties under
/// `PCRE2_UCP`, and each POSIX name such as `[:alpha:]`, wherever the item holds it.
fn unicode_properties(item: &[u8]) -> u64 {
    let mut properties = 0;
    let mut i = 0;
    while i < item.len() {
        match item[i] {
            b'\\' => {
                if matches!(
                    item.get(i + 1),
                    Some(b'p' | b'P' | b'd' | b'D' | b's' | b'S' | b'w' | b'W')
                ) {
                    properties += 1;
                }
                i = escape_end(item, i);
            }
            b'[' if item.get(i + 1) == Some(&b':') => {
                properties += 1;
                i += 2;
            }
            _ => i += 1,
        }
    }
    properties
}

/// The end of the `\Q…\E` that starts at `i`, past its `\E`, or `None` when the escape at `i`
/// is not `\Q`.
fn find_quote_end(item: &[u8], i: usize) -> Option<usize> {
    (item.get(i + 1) == Some(&b'Q'))
        .then(|| find(item, i + 2, b"\\E").map_or(item.len(), |at| at + 2))
}

/// Whether the escape at `i`, a backslash outside a class, is a backreference.
///
/// `\k` is one, and `\g` is one unless `\g<` or `\g'` makes it a subroutine call. For `\` and
/// a digit PCRE2 reads the decimal number `s`: `\1` to `\9`, and any number that starts with
/// `8` or `9`, are backreferences, and so is any other number no greater than the captures
/// before it; the rest is an octal escape (`PRIV(check_escape)`, "Perl-style
/// disambiguation"). A backreference names a group no higher than `PCRE2_INFO_BACKREFMAX`, so
/// a number above it is octal; one at or below it is charged as a backreference.
fn escape_is_backreference(item: &[u8], i: usize, facts: PatternFacts) -> bool {
    if facts.backref_max == 0 {
        return false;
    }
    match item.get(i + 1).copied() {
        Some(b'k') => true,
        Some(b'g') => !matches!(item.get(i + 2), Some(b'<' | b'\'')),
        Some(first @ b'1'..=b'9') => {
            let (number, _) = number(item, i + 1);
            let number = number.unwrap_or(u64::MAX);
            number < 10 || first >= b'8' || number <= u64::from(facts.backref_max)
        }
        _ => false,
    }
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

/// The counts of a quantifier at the `{` at `i`, as `(minimum, maximum, end)`, or `None` when
/// the brace opens no quantifier. The grammar is PCRE2's (`read_repeat_counts`): `{m}`,
/// `{m,}`, `{m,n}` or `{,n}`, with spaces and tabs allowed after `{`, around the comma and
/// before `}`.
fn counts(text: &[u8], i: usize) -> Option<(u64, Option<u64>, usize)> {
    let (min, j) = number(text, blanks_end(text, i + 1));
    let j = blanks_end(text, j);
    match text.get(j) {
        Some(b'}') => min.map(|m| (m, Some(m), j + 1)),
        Some(b',') => {
            let (max, k) = number(text, blanks_end(text, j + 1));
            let k = blanks_end(text, k);
            (text.get(k) == Some(&b'}') && (min.is_some() || max.is_some()))
                .then(|| (min.unwrap_or(0), max, k + 1))
        }
        _ => None,
    }
}

/// The index of the first byte at or after `i` that is not a space or a tab.
fn blanks_end(text: &[u8], i: usize) -> usize {
    let mut j = i;
    while matches!(text.get(j), Some(b' ' | b'\t')) {
        j += 1;
    }
    j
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

    /// A pattern with one backreference to group 1 and lookbehinds of up to 4 characters.
    const FACTS: PatternFacts = PatternFacts {
        backref_max: 1,
        max_lookbehind: 4,
    };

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

    /// The charges of `pattern` split into `items`, as `(position, what)`.
    fn charged(pattern: &str, items: &[&str], facts: PatternFacts) -> Vec<(usize, NextItem)> {
        analyse(
            pattern.as_bytes(),
            &split(pattern, items),
            facts,
            &unmeasured,
        )
        .charges
        .into_iter()
        .map(|c| (c.position, c.next))
        .collect()
    }

    /// The charges of the one item `item`.
    fn charged_alone(item: &str, facts: PatternFacts) -> Vec<(usize, NextItem)> {
        charged(item, &[item], facts)
    }

    const REST: NextItem = NextItem {
        rest_of_subject: true,
        fixed: 0,
        lookbehind_branches: 0,
        lookbehind_length: 0,
        class_properties: 0,
    };

    /// A measure that knows no lookbehind, so each walks back the pattern's largest.
    fn unmeasured(_: &[u8]) -> Option<u32> {
        None
    }

    const fn fixed(units: u64) -> NextItem {
        NextItem {
            fixed: units,
            rest_of_subject: false,
            ..REST
        }
    }

    #[test]
    fn a_backreference_and_a_grapheme_charge_the_rest_of_the_subject() {
        for item in [
            r"\1", r"\g{1}", r"\g-1", r"\k<n>", "(?P=n)", r"\X", r"\1*", r"\8",
        ] {
            assert_eq!(charged_alone(item, FACTS), [(0, REST)], "{item}");
        }
        let counted = NextItem { fixed: 2, ..REST };
        assert_eq!(charged_alone(r"\X{2}", FACTS), [(0, counted)]);
    }

    /// `\` and a number of two or more digits is a backreference only if that many groups
    /// can be named, else an octal escape (PCRE2's Perl-style disambiguation).
    #[test]
    fn a_number_past_the_backreferences_is_an_octal_escape() {
        let none = PatternFacts {
            backref_max: 0,
            ..FACTS
        };
        for item in [r"\141", r"\1", r"\k<n>", r"\g1"] {
            assert_eq!(
                charged_alone(item, none),
                [],
                "{item} with no backreference"
            );
        }
        assert_eq!(charged_alone(r"\12", FACTS), [], r"\12 past group 1");
        let twelve = PatternFacts {
            backref_max: 12,
            ..FACTS
        };
        assert_eq!(charged_alone(r"\12", twelve), [(0, REST)]);
    }

    #[test]
    fn a_counted_repeat_of_one_item_charges_its_minimum() {
        for (item, m) in [
            ("a{1000}", 1000),
            ("[a-z]{3,9}", 3),
            (r"\p{L}{5,}", 5),
            (r"\x{41}{7}", 7),
            ("a{ 4000 }", 4000),
            ("a{\t3 ,\t9 }", 3),
            ("a{3, }", 3),
        ] {
            assert_eq!(charged_alone(item, FACTS), [(0, fixed(m))], "{item}");
        }
    }

    #[test]
    fn items_that_move_the_position_charge_nothing_ahead() {
        for item in [
            "a", "[a-z]*", r"\p{L}", r"\x{41}", "a{,5}", "a{ ,5}", "a{ }", "a{4 4}", r"\g<1>",
            "[{5}]", r"\{5}", r"\Q{5}\E",
        ] {
            assert_eq!(charged_alone(item, FACTS), [], "{item}");
        }
    }

    #[test]
    fn a_group_repeat_is_charged_by_its_copies_not_ahead() {
        let pattern = "(a){1000}";
        assert_eq!(charged(pattern, &["(", "a", "){1000}"], FACTS), []);
    }

    /// Each branch of a lookbehind walks back before its first item, so the opening item pays
    /// for every branch.
    #[test]
    fn a_lookbehind_charges_a_walk_for_each_branch_at_its_opening() {
        let pattern = "(?<=ab|cde)x";
        let items = ["(?<=", "a", "b", "|", "c", "d", "e", ")", "x"];
        let lookbehind = NextItem {
            lookbehind_branches: 2,
            lookbehind_length: 4,
            ..NextItem::default()
        };
        assert_eq!(charged(pattern, &items, FACTS), [(0, lookbehind)]);
        let pattern = "(*nlb:a)(?<!b|c|d)x";
        let items = [
            "(*nlb:", "a", ")", "(?<!", "b", "|", "c", "|", "d", ")", "x",
        ];
        let one = NextItem {
            lookbehind_branches: 1,
            lookbehind_length: 4,
            ..NextItem::default()
        };
        let three = NextItem {
            lookbehind_branches: 3,
            lookbehind_length: 4,
            ..NextItem::default()
        };
        assert_eq!(charged(pattern, &items, FACTS), [(0, one), (8, three)]);
    }

    /// A lookbehind walks back what PCRE2 measures of its own text, never more than the
    /// pattern's largest lookbehind.
    #[test]
    fn a_lookbehind_walks_back_its_own_measured_length() {
        let pattern = "(?<=ab|cde)x";
        let items = ["(?<=", "a", "b", "|", "c", "d", "e", ")", "x"];
        let measure = |text: &[u8]| {
            assert_eq!(text, b"(?<=ab|cde)", "the text of the lookbehind alone");
            Some(3)
        };
        let analysis = analyse(pattern.as_bytes(), &split(pattern, &items), FACTS, &measure);
        assert_eq!(analysis.charges[0].next.lookbehind_length, 3);
        let too_long = |_: &[u8]| Some(99);
        let analysis = analyse(
            pattern.as_bytes(),
            &split(pattern, &items),
            FACTS,
            &too_long,
        );
        assert_eq!(
            analysis.charges[0].next.lookbehind_length, 4,
            "capped at the pattern's"
        );
    }

    /// A script run is reported, not charged: no item of it pays ahead.
    #[test]
    fn a_script_run_is_reported_and_charges_nothing_ahead() {
        for (pattern, items) in [
            ("(*sr:.+)(a)", vec!["(*sr:", ".+", ")", "(", "a", ")"]),
            (
                "x(*atomic_script_run:a)",
                vec!["x", "(*atomic_script_run:", "a", ")"],
            ),
        ] {
            let analysis = analyse(
                pattern.as_bytes(),
                &split(pattern, &items),
                FACTS,
                &unmeasured,
            );
            assert!(analysis.holds_script_run, "{pattern}");
            assert_eq!(analysis.charges, [], "{pattern}");
        }
        let pattern = "(*pla:a)";
        let items = split(pattern, &["(*pla:", "a", ")"]);
        assert!(!analyse(pattern.as_bytes(), &items, FACTS, &unmeasured).holds_script_run);
    }

    /// A class pays each of its Unicode properties, when it lists two or more, for each
    /// character it reads ahead, and the pattern pays the most properties of one class for
    /// each byte its position moves.
    #[test]
    fn a_class_of_several_unicode_properties_charges_each_property() {
        for (item, properties) in [
            (r"[\p{Latin}\p{Greek}\p{Cyrillic}]+", 3),
            (r"[^\pL\P{Greek}]", 2),
            (r"[\w\s-]*", 2),
            ("[[:alpha:][:^digit:]]", 2),
        ] {
            let analysis = analyse(item.as_bytes(), &[(0, item.len())], FACTS, &unmeasured);
            let class = NextItem {
                class_properties: properties,
                ..NextItem::default()
            };
            assert_eq!(
                analysis.charges,
                [ItemCharge {
                    position: 0,
                    next: class
                }],
                "{item}"
            );
            assert_eq!(analysis.units_per_byte, properties, "{item}");
        }
        for item in [r"[\p{Latin}]+", r"\p{Lu}", r"[a-zé\w]", r"\w+"] {
            let analysis = analyse(item.as_bytes(), &[(0, item.len())], FACTS, &unmeasured);
            assert_eq!(analysis.charges, [], "{item}");
            assert_eq!(analysis.units_per_byte, 1, "{item}");
        }
        let counted = ItemCharge {
            position: 0,
            next: NextItem {
                fixed: 4,
                class_properties: 2,
                ..NextItem::default()
            },
        };
        assert_eq!(
            counted.units(0, 100),
            14,
            "the minimum, and 2 for each of 5 reads"
        );
    }

    /// Behind `\Q`, a literal parenthesis is an item of its own, so the groups cannot be
    /// read: every lookbehind pays for every branch.
    #[test]
    fn a_pattern_that_can_hide_a_parenthesis_charges_every_group_conservatively() {
        let pattern = r"(?:\Q)\E.+|b)(?<=a)";
        let items = ["(?:", r"\Q", r")\E", ".+", "|", "b", ")", "(?<=", "a", ")"];
        let analysis = analyse(
            pattern.as_bytes(),
            &split(pattern, &items),
            FACTS,
            &unmeasured,
        );
        let walks: Vec<(usize, u64)> = analysis
            .charges
            .iter()
            .filter(|c| c.next.lookbehind_branches > 0)
            .map(|c| (c.position, c.next.lookbehind_branches))
            .collect();
        assert_eq!(walks, [(13, 2)], "every branch of the pattern");
    }

    #[test]
    fn a_lookbehind_walk_is_bounded_by_the_subject_start() {
        let walk = ItemCharge {
            position: 0,
            next: NextItem {
                lookbehind_branches: 3,
                lookbehind_length: 255,
                ..NextItem::default()
            },
        };
        assert_eq!(walk.units(10, 100), 30, "no walk past the subject start");
        assert_eq!(walk.units(1_000, 2_000), 765);
        assert_eq!(
            walk.units(5_000, 6_000),
            510,
            "the first walk moves to its first callout, which charges it"
        );
    }

    #[test]
    fn a_repeated_group_that_holds_a_repeat_is_a_nested_repeat() {
        let pattern = "(a+)+$";
        let items = split(pattern, &["(", "a+", ")+", "$"]);
        assert_eq!(
            analyse(pattern.as_bytes(), &items, FACTS, &unmeasured).slow,
            Some(SlowShape::NestedRepeat)
        );
        let pattern = "(?:x(?:[a-z]*y))*z";
        let items = split(pattern, &["(?:", "x", "(?:", "[a-z]*", "y", ")", ")*", "z"]);
        assert_eq!(
            analyse(pattern.as_bytes(), &items, FACTS, &unmeasured).slow,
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
            assert_eq!(
                analyse(pattern.as_bytes(), &items, FACTS, &unmeasured).slow,
                None,
                "{pattern}"
            );
        }
    }

    #[test]
    fn a_backreference_is_a_slow_shape_and_an_octal_escape_is_not() {
        let pattern = r"(a)\1";
        let items = split(pattern, &["(", "a", ")", r"\1"]);
        assert_eq!(
            analyse(pattern.as_bytes(), &items, FACTS, &unmeasured).slow,
            Some(SlowShape::Backreference)
        );
        let none = PatternFacts {
            backref_max: 0,
            ..FACTS
        };
        assert_eq!(analyse(br"\141", &[(0, 4)], none, &unmeasured).slow, None);
    }

    #[test]
    fn a_recursion_or_a_subroutine_call_calls_a_group() {
        for item in [
            "(?R)",
            "(?0)",
            "(?1)",
            "(?+1)",
            "(?-1)",
            "(?&name)",
            "(?P>name)",
            r"\g<name>",
            r"\g'1'",
            r"\g<-1>",
            "(?&A)?",
        ] {
            assert!(calls_group(item.as_bytes()), "{item}");
        }
        for item in [
            "(?-i)", "(?i)", r"\g{1}", r"\g1", r"\g-1", "(?(R)", "(?(1)", "(?P=n)", r"\k<n>", "(",
        ] {
            assert!(!calls_group(item.as_bytes()), "{item}");
        }
    }
}
