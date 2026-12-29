//! What the callout meter of a [`MeteredRegex`](crate::MeteredRegex) charges for the item after
//! each callout, the slow shapes of a pattern, and whether it calls a group or holds a script
//! run, read from the pattern text and the facts that `pcre2_pattern_info` reports.
//!
//! PCRE2 puts an automatic callout before every item of the parsed pattern and at the end of
//! every branch, so an item is the text from one callout's `pattern_position` for
//! `next_item_length` bytes: one literal, class, escape, group parenthesis or `|`, with its
//! quantifier and any whitespace, comment or `\Q`/`\E` up to the next item. [`ItemCharges`]
//! reads an item the first time a callout names it, from the position and length in the
//! callout block, and keeps its charge for that position for every later search. Nothing asks
//! PCRE2 for the whole list: `pcre2_callout_enumerate` of PCRE2 10.46 reads past the compiled
//! pattern of a class that stores character lists (PCRE2 10.47 change log, item 16). Most items do
//! their work by moving the subject position, which the meter charges at the next callout.
//! Three kinds can do work and fail before the next callout without moving it, so the meter
//! charges them in advance:
//!
//! * a backreference compares up to the length of what its group captured (`match_ref`,
//!   `pcre2_match.c`), which the meter reads from the capture offsets of the callout block
//!   ([`backreference_units`]);
//! * a counted repeat `x{m…}` of a single item reads up to `m` characters before it can fail
//!   short of its minimum;
//! * each branch of a lookbehind walks back up to its length before its first item
//!   (`OP_REVERSE` and `OP_VREVERSE`), and fails without a callout near the subject start.
//!
//! A class that lists `k` Unicode properties, two or more, checks them in turn at each
//! character it reads (`PRIV(xclass)`, `pcre2_xclass.c`), so it costs `k` units a character.
//! It pays `k` for each character it can read and fail on ahead: its minimum and one more.
//!
//! A script run and `\X` are not charged: PCRE2 rescans a script run at each exit of its group
//! (`PRIV(script_run)`), which no bound linear in the subject covers, and `\X` reads one
//! grapheme cluster, which has no length limit (`pcre2_extuni.c`), so [`Analysis`] reports
//! both for the host to refuse.
//!
//! A group's repeat needs no charge: PCRE2 copies the group for each counted iteration, and
//! every copy has callouts of its own.
//!
//! The reading of the item text is a scan, not a parse, but it follows PCRE2's grammar where a
//! charge depends on it: the counts of a quantifier (`read_repeat_counts`, `pcre2_compile.c`)
//! and the back reference or octal reading of `\` and digits (`PRIV(check_escape)`). It skips
//! a `(?#…)` comment, which PCRE2 reads as nothing, so no count or backreference in one is
//! charged. Where it cannot tell, it charges more (a `#` comment of extended mode, say), never
//! less.
//!
//! What needs the whole pattern comes from the text at compile time. [`split_items`] cuts it
//! into items as PCRE2 does, and [`analyse`] reads from them the groups of each lookbehind,
//! from its opening item to its closing item, and the nested repeats. A pattern whose text
//! could hide a literal parenthesis from that reading (`\Q`, a `#` comment, a callout string
//! or an extended class), or whose items do not balance, charges every lookbehind spelling of
//! its text for every `|` of it. A group call, a script run and `\X` are looked for in the raw
//! text: any spelling that no backslash escapes counts, inside a class, a comment or `\Q…\E`
//! too, so a host may refuse a pattern for text that PCRE2 reads as a literal, never accept one
//! that holds the construct.

use std::sync::atomic::{AtomicU64, Ordering};

/// What PCRE2 reports about a compiled pattern that the charges depend on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PatternFacts {
    /// The highest group number a backreference names (`PCRE2_INFO_BACKREFMAX`); zero when the
    /// pattern has no backreference.
    pub(crate) backref_max: u32,
    /// The most characters any lookbehind of the pattern inspects (`PCRE2_INFO_MAXLOOKBEHIND`).
    pub(crate) max_lookbehind: u32,
}

/// What the item after a callout costs ahead of the next callout, read from the item's text
/// alone ([`classify_item`]). The parts add up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct NextItem {
    /// The backreferences of the item, which [`backreference_units`] charges from the capture
    /// offsets at the callout.
    pub(crate) references: References,
    /// A fixed number of units: the minimum `m` of a counted repeat `{m…}`.
    pub(crate) fixed: u64,
    /// The Unicode properties that a class of the item lists, when two or more, else zero.
    /// The class reads up to [`Self::fixed`] characters and one more before the next callout.
    pub(crate) class_properties: u64,
}

impl NextItem {
    /// The units of the charge that the item text alone sets, all but its backreferences.
    pub(crate) fn units(self) -> u64 {
        let read = self.fixed.saturating_add(1);
        self.fixed
            .saturating_add(self.class_properties.saturating_mul(read))
    }
}

/// The backreferences that the text of one item spells, read once with the rest of the item
/// ([`scan_item`]), so that a callout charges them from the capture offsets without reading
/// the text again ([`backreference_units`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct References {
    /// How many backreferences the text spells; zero for none.
    pub(crate) count: u64,
    /// The group that they all compare, [`ReferencedGroup::Any`] when they name different
    /// groups.
    pub(crate) group: ReferencedGroup,
    /// The comparisons that they make together before the next callout, the sum of
    /// [`reference_repeats`]; `None` when one of them has no limit.
    pub(crate) repeats: Option<u64>,
}

impl References {
    /// No backreference.
    const NONE: Self = Self {
        count: 0,
        group: ReferencedGroup::Any,
        repeats: Some(0),
    };

    /// These and one more backreference, to `group`, that compares up to `repeats` times.
    fn and(self, group: ReferencedGroup, repeats: Option<u64>) -> Self {
        Self {
            count: self.count.saturating_add(1),
            group: if self.count == 0 || self.group == group {
                group
            } else {
                ReferencedGroup::Any
            },
            repeats: self
                .repeats
                .zip(repeats)
                .map(|(these, more)| these.saturating_add(more)),
        }
    }
}

impl Default for References {
    fn default() -> Self {
        Self::NONE
    }
}

/// The walks back of one lookbehind, charged at the callout of the item that holds its
/// opening.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Lookbehind {
    /// The byte offset of the opening, such as `(?<=`, in the pattern text.
    pub(crate) position: usize,
    /// The branches of the lookbehind, each of which may walk back up to [`Self::length`]
    /// characters, but not past the subject start.
    pub(crate) branches: u64,
    /// The most characters the lookbehind inspects behind its position.
    pub(crate) length: u64,
}

impl Lookbehind {
    /// The walks of the lookbehind entered at `current` that no callout charges. The first
    /// branch's walk is charged by the callout of its first item, as the bytes the position
    /// moved, unless it fails at the subject start, which it can only do within four bytes a
    /// character of it. The walk of each later branch starts from the entry again, which the
    /// last callout of the branch before need not be near.
    pub(crate) fn walks(self, current: u64) -> u64 {
        let Some(later) = self.branches.checked_sub(1) else {
            return 0;
        };
        let behind = self.length.min(current);
        let first = if current < self.length.saturating_mul(4) {
            behind
        } else {
            0
        };
        later.saturating_mul(behind).saturating_add(first)
    }
}

/// The charges of the items of one compiled pattern. A callout names an item by its position
/// and length; the first callout at a position reads the item and keeps its [`NextItem`] there
/// for every later search, of every clone of the pattern and on every thread. No later callout
/// reads item text: its backreferences are kept as [`References`] and its lookbehinds are found
/// by position, so the work of a callout does not grow with its item or the pattern.
#[derive(Debug)]
pub(crate) struct ItemCharges {
    pattern: Box<[u8]>,
    facts: PatternFacts,
    /// One slot for each byte offset of the pattern and one for its end, empty until a callout
    /// names the item there.
    ///
    /// Memory bound: 16 bytes per pattern byte, so a settings group at the cap of 256 patterns
    /// of 8 KiB holds at most 32 MiB of slots, plus 4 KiB for the end slots.
    slots: Box<[Slot]>,
    /// Sorted by position.
    lookbehinds: Box<[Lookbehind]>,
    /// The most branches and the longest walk of any of [`Self::lookbehinds`]: what each of
    /// the lookbehinds that open inside one item pays when there are several.
    widest_lookbehind: Lookbehind,
    /// The bytes of item text that callouts read, for the tests.
    #[cfg(test)]
    text_bytes_read: AtomicU64,
}

/// The kept charge of one item: [`pack`] fills both words, [`Self::charge`] last.
#[derive(Debug, Default)]
struct Slot {
    /// Zero until the item is read, then its charge with [`SLOT_KNOWN`] set.
    charge: AtomicU64,
    /// Its [`References`], valid once [`Self::charge`] is.
    references: AtomicU64,
}

/// The bit of a slot that says it holds a charge.
const SLOT_KNOWN: u64 = 1 << 63;
/// The width of [`NextItem::fixed`] and [`NextItem::class_properties`] in a slot, each
/// saturated to it. A real count is at most 65535, PCRE2's largest repeat, and a class lists at
/// most one property for two bytes of the pattern, so neither is ever cut.
const SLOT_FIELD_BITS: u32 = 31;
/// The largest value of one field of a slot.
const SLOT_FIELD_MAX: u64 = (1 << SLOT_FIELD_BITS) - 1;
/// [`References::repeats`] in the low [`SLOT_FIELD_BITS`] of the references word of a slot:
/// [`SLOT_FIELD_MAX`] stands for no limit, and a larger sum saturates to it, which charges
/// more, never less.
const REFERENCES_UNLIMITED: u64 = SLOT_FIELD_MAX;
/// Where [`References::count`] starts in the references word of a slot.
const REFERENCES_COUNT_SHIFT: u32 = SLOT_FIELD_BITS;
/// The largest [`References::count`] a slot holds. An item spells a backreference in two bytes
/// at least, so no pattern that PCRE2 compiles spells more.
const REFERENCES_COUNT_MAX: u64 = 0xFFFF;
const _: () = assert!((crate::MAX_PATTERN_BYTES / 2) as u64 <= REFERENCES_COUNT_MAX);
/// Where the number of a [`ReferencedGroup::Number`] starts in the references word of a slot.
const REFERENCES_GROUP_SHIFT: u32 = REFERENCES_COUNT_SHIFT + 16;
/// The largest group number a slot holds, PCRE2's most capture groups; a larger number is kept
/// as [`ReferencedGroup::Any`], which pays for the longest group and so never less.
const REFERENCES_GROUP_MAX: u64 = 0xFFFF;
/// The bit of the references word of a slot for [`ReferencedGroup::Any`].
const REFERENCES_ANY: u64 = 1 << 63;

/// Pack `next` into the two words of a [`Slot`]: the charge and the references.
fn pack(next: NextItem) -> (u64, u64) {
    let charge = SLOT_KNOWN
        | next.fixed.min(SLOT_FIELD_MAX)
        | (next.class_properties.min(SLOT_FIELD_MAX) << SLOT_FIELD_BITS);
    let References {
        count,
        group,
        repeats,
    } = next.references;
    let group = match group {
        ReferencedGroup::Number(n) if n <= REFERENCES_GROUP_MAX => n << REFERENCES_GROUP_SHIFT,
        _ => REFERENCES_ANY,
    };
    let repeats = repeats.map_or(REFERENCES_UNLIMITED, |r| r.min(REFERENCES_UNLIMITED));
    let count = count.min(REFERENCES_COUNT_MAX) << REFERENCES_COUNT_SHIFT;
    (charge, group | count | repeats)
}

/// The [`NextItem`] of the two words of a slot that [`pack`] filled.
const fn unpack(charge: u64, references: u64) -> NextItem {
    let repeats = references & SLOT_FIELD_MAX;
    NextItem {
        references: References {
            count: (references >> REFERENCES_COUNT_SHIFT) & REFERENCES_COUNT_MAX,
            group: if references & REFERENCES_ANY != 0 {
                ReferencedGroup::Any
            } else {
                ReferencedGroup::Number(
                    (references >> REFERENCES_GROUP_SHIFT) & REFERENCES_GROUP_MAX,
                )
            },
            repeats: if repeats == REFERENCES_UNLIMITED {
                None
            } else {
                Some(repeats)
            },
        },
        fixed: charge & SLOT_FIELD_MAX,
        class_properties: (charge >> SLOT_FIELD_BITS) & SLOT_FIELD_MAX,
    }
}

impl ItemCharges {
    /// The charges of `pattern`, whose lookbehinds [`analyse`] read, none of its items read yet.
    pub(crate) fn new(pattern: &[u8], facts: PatternFacts, lookbehinds: Vec<Lookbehind>) -> Self {
        let mut lookbehinds = lookbehinds;
        lookbehinds.sort_unstable_by_key(|l| l.position);
        let widest_lookbehind = Lookbehind {
            position: 0,
            branches: lookbehinds.iter().map(|l| l.branches).max().unwrap_or(0),
            length: lookbehinds.iter().map(|l| l.length).max().unwrap_or(0),
        };
        Self {
            pattern: pattern.into(),
            facts,
            slots: (0..=pattern.len()).map(|_| Slot::default()).collect(),
            lookbehinds: lookbehinds.into(),
            widest_lookbehind,
            #[cfg(test)]
            text_bytes_read: AtomicU64::new(0),
        }
    }

    /// The units that the item at `position`, `length` bytes long, costs ahead of the next
    /// callout, at `current` in a subject of `subject_length` bytes, whose groups hold
    /// `captures` at the callout: its own charge, plus the walks of every lookbehind that
    /// opens inside it. It must not panic: PCRE2 calls it through C.
    pub(crate) fn units(
        &self,
        position: usize,
        length: usize,
        at: Position,
        captures: &[usize],
    ) -> u64 {
        let next = self.item(position, length);
        let own = next
            .units()
            .saturating_add(backreference_units(next.references, at, captures));
        let end = position.saturating_add(length.max(1));
        let first = self.lookbehinds.partition_point(|l| l.position < position);
        let last = self.lookbehinds.partition_point(|l| l.position < end);
        let current = at.current as u64;
        // Several openings in one item are spellings in text that the items do not read as
        // groups, such as a comment: each pays the widest walk, so a callout does not visit
        // them one by one.
        let walks = match self.lookbehinds.get(first..last).unwrap_or_default() {
            [] => 0,
            [one] => one.walks(current),
            several => (several.len() as u64).saturating_mul(self.widest_lookbehind.walks(current)),
        };
        own.saturating_add(walks)
    }

    /// The charge of the item at `position`, `length` bytes long, read once per position.
    fn item(&self, position: usize, length: usize) -> NextItem {
        let read = || {
            let text = item_text(&self.pattern, position, length);
            #[cfg(test)]
            self.text_bytes_read
                .fetch_add(text.len() as u64, Ordering::Relaxed);
            classify_item(text, self.facts)
        };
        let Some(slot) = self.slots.get(position) else {
            return read();
        };
        // Every thread that reads the item computes the same charge, so a race only repeats
        // the reading. The charge word is stored last and loaded first, with release and
        // acquire, so a known charge comes with its references.
        let charge = slot.charge.load(Ordering::Acquire);
        if charge & SLOT_KNOWN != 0 {
            return unpack(charge, slot.references.load(Ordering::Relaxed));
        }
        let next = read();
        let (charge, references) = pack(next);
        slot.references.store(references, Ordering::Relaxed);
        slot.charge.store(charge, Ordering::Release);
        next
    }
}

/// The charge of one item from its text: a counted repeat of one item pays its minimum, and a
/// class of two or more Unicode properties each property for every character it can read. Its
/// backreferences, also one spelled in a group parenthesis such as `(?P=name)`, are kept for
/// [`backreference_units`].
pub(crate) fn classify_item(item: &[u8], facts: PatternFacts) -> NextItem {
    let scan = scan_item(item, facts);
    let mut next = NextItem {
        references: scan.references,
        ..NextItem::default()
    };
    let structural = item.starts_with(b")") || opens(item).is_some() || item.starts_with(b"|");
    if !structural {
        next.fixed = scan.min_count;
        if scan.properties >= 2 {
            next.class_properties = scan.properties;
        }
    }
    next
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
    /// The walks of each lookbehind, sorted by position.
    pub(crate) lookbehinds: Vec<Lookbehind>,
    /// The first slow shape, in pattern order.
    pub(crate) slow: Option<SlowShape>,
    /// Whether the text may call a group: a recursion such as `(?R)` or a subroutine call such
    /// as `(?1)`, `(?&name)` or `\g<name>` ([`calls_group_anywhere`]).
    pub(crate) calls_group: bool,
    /// Whether the text may open a script run: `(*sr:`, `(*script_run:`, `(*asr:` or
    /// `(*atomic_script_run:` ([`holds_script_run_anywhere`]).
    pub(crate) holds_script_run: bool,
    /// Whether the text may match an extended grapheme cluster with `\X`
    /// ([`holds_grapheme_cluster_anywhere`]).
    pub(crate) holds_grapheme_cluster: bool,
}

/// How many characters the lookbehind whose text is the argument, from its opening item to its
/// closing `)`, inspects behind its position, as PCRE2 reports it for that text compiled on its
/// own (`PCRE2_INFO_MAXLOOKBEHIND`); `None` when that text does not compile alone.
pub(crate) type LookbehindLength<'a> = &'a dyn Fn(&[u8]) -> Option<u32>;

/// Read the lookbehinds, the slow shape, the group calls, the script runs and the `\X` of
/// `pattern`.
/// `items` are `(position, length)` pairs that cut it into items, as [`split_items`] does. A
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
    let mut lookbehinds = if structure_holds {
        reader.lookbehinds
    } else {
        Vec::new()
    };
    // A lookbehind spelling that the items did not read as one, inside a class say, still pays
    // for every branch of the pattern, unless the items know the bounds of the class that holds
    // it: there it is literal text.
    let in_class = |at: usize| {
        texts.iter().any(|&(position, item)| {
            item.starts_with(b"[") && position < at && at < position + item.len()
        })
    };
    for conservative in conservative_lookbehinds(pattern, facts) {
        if structure_holds && in_class(conservative.position) {
            continue;
        }
        if !lookbehinds
            .iter()
            .any(|l| l.position == conservative.position)
        {
            lookbehinds.push(conservative);
        }
    }
    lookbehinds.sort_unstable_by_key(|l| l.position);
    Analysis {
        lookbehinds,
        slow: reader.slow,
        calls_group: calls_group_anywhere(pattern),
        holds_script_run: holds_script_run_anywhere(pattern),
        holds_grapheme_cluster: holds_grapheme_cluster_anywhere(pattern),
    }
}

/// Whether the text of `pattern` can hold a parenthesis that an item reads as a group although
/// PCRE2 reads it as a literal or a comment: `\Q…\E`, a `#` comment of extended mode or a
/// `(?#…)` comment, or the string of a callout `(?C"…")`.
fn hides_parentheses(pattern: &[u8]) -> bool {
    find(pattern, 0, b"\\Q").is_some()
        || pattern.contains(&b'#')
        || find(pattern, 0, b"(?C").is_some()
        || find(pattern, 0, b"(?[").is_some()
}

/// The lookbehinds when the groups cannot be read: every lookbehind spelling of the text, with
/// or without a backslash before it, pays for one branch more than the `|` of the text, each
/// the pattern's largest lookbehind.
fn conservative_lookbehinds(pattern: &[u8], facts: PatternFacts) -> Vec<Lookbehind> {
    // One more piece than `|` bytes.
    let branches = pattern.split(|&b| b == b'|').count() as u64;
    (0..pattern.len())
        .filter(|&at| {
            LOOKBEHIND_OPENERS
                .iter()
                .any(|opener| pattern[at..].starts_with(opener))
        })
        .map(|position| Lookbehind {
            position,
            branches,
            length: u64::from(facts.max_lookbehind),
        })
        .collect()
}

/// Whether the byte at `at` is preceded by an odd run of backslashes, which makes it a literal.
fn escaped(pattern: &[u8], at: usize) -> bool {
    let run = pattern[..at]
        .iter()
        .rev()
        .take_while(|&&b| b == b'\\')
        .count();
    run % 2 == 1
}

/// Whether any `(` or `\` of the text that no backslash escapes starts a group call
/// ([`calls_group`]), wherever it stands.
pub(crate) fn calls_group_anywhere(pattern: &[u8]) -> bool {
    (0..pattern.len()).any(|at| {
        matches!(pattern[at], b'(' | b'\\') && !escaped(pattern, at) && calls_group(&pattern[at..])
    })
}

/// Whether any `(` of the text that no backslash escapes opens a script run, wherever it
/// stands.
pub(crate) fn holds_script_run_anywhere(pattern: &[u8]) -> bool {
    (0..pattern.len()).any(|at| {
        pattern[at] == b'('
            && !escaped(pattern, at)
            && SCRIPT_RUN_OPENERS
                .iter()
                .any(|opener| pattern[at..].starts_with(opener))
    })
}

/// Whether any `\` of the text that no backslash escapes starts `\X`, wherever it stands.
pub(crate) fn holds_grapheme_cluster_anywhere(pattern: &[u8]) -> bool {
    (0..pattern.len()).any(|at| pattern[at..].starts_with(b"\\X") && !escaped(pattern, at))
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

/// The reading of the items in pattern order: the lookbehinds so far, the open groups,
/// innermost last, and the first slow shape. The first frame is the top level, which is never closed.
struct Reader<'a> {
    pattern: &'a [u8],
    facts: PatternFacts,
    measure: LookbehindLength<'a>,
    lookbehinds: Vec<Lookbehind>,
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
            lookbehinds: Vec::new(),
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
        if scan_item(item, self.facts).references.count > 0 {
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
        } else if !item.starts_with(b"(") && quantifier_repeats(&item[atom_end(item)..]) {
            self.mark(true);
        }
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
    /// a nested repeat when it holds a repeat too. Records the walks of a lookbehind at its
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
            self.lookbehinds.push(Lookbehind {
                position: frame.opener,
                branches: frame.bars + 1,
                length: u64::from(length),
            });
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

/// Cut `pattern` into items as PCRE2's automatic callouts do, for [`analyse`]: each literal,
/// escape or class with its quantifier, each `|`, each closing `)` with its quantifier, and
/// each opening of a group up to its first item, such as `(`, `(?:`, `(?<name>`, `(?<=` or
/// `(*pla:`. An option setting, a verb, a comment, a callout, a group call or `(?P=name)` is
/// one item up to its `)`. A conditional opens with `(?`, and its condition reads as a group.
/// `\Q…\E` is one item here, though PCRE2 makes one of each character in it; a pattern that
/// holds it is read conservatively anyway ([`hides_parentheses`]).
pub(crate) fn split_items(pattern: &[u8]) -> Vec<(usize, usize)> {
    let mut items = Vec::new();
    let mut at = 0;
    while at < pattern.len() {
        let end = match pattern[at] {
            b'(' => group_item_end(pattern, at),
            b')' => quantifier_end(pattern, at + 1),
            b'|' => at + 1,
            b'\\' => find_quote_end(pattern, at)
                .unwrap_or_else(|| quantifier_end(pattern, escape_end(pattern, at))),
            b'[' => quantifier_end(pattern, class_end(pattern, at)),
            lead => quantifier_end(pattern, at + utf8_len(lead)),
        };
        let end = end.clamp(at + 1, pattern.len());
        items.push((at, end - at));
        at = end;
    }
    items
}

/// The end of the item that the `(` at `at` starts ([`split_items`]).
fn group_item_end(pattern: &[u8], at: usize) -> usize {
    // The end of a construct that runs to its first `)`, with any quantifier after it.
    let to_close = |from: usize| {
        quantifier_end(
            pattern,
            find(pattern, from, b")").map_or(pattern.len(), |c| c + 1),
        )
    };
    let past = |needle: &[u8], from: usize| {
        find(pattern, from, needle).map_or(pattern.len(), |c| c + needle.len())
    };
    match pattern.get(at + 1) {
        // An alpha group such as `(*pla:` or `(*sr:` is lower case; a verb or a leading option
        // such as `(*MARK:a)` or `(*UTF)` is not, and its name runs to the first `)`.
        Some(b'*') if pattern.get(at + 2).is_some_and(u8::is_ascii_lowercase) => past(b":", at + 2),
        Some(b'*') => to_close(at + 2),
        Some(b'?') => match pattern.get(at + 2) {
            Some(b'(') => at + 2,
            Some(b':' | b'|' | b'>' | b'=' | b'!' | b'*' | b'[') => at + 3,
            Some(b'<') if matches!(pattern.get(at + 3), Some(b'=' | b'!' | b'*')) => at + 4,
            Some(b'<') => past(b">", at + 3),
            Some(b'\'') => past(b"'", at + 3),
            Some(b'P') if pattern.get(at + 3) == Some(&b'<') => past(b">", at + 4),
            Some(b'#' | b'C' | b'P') => to_close(at + 2),
            // An option setting such as `(?i)` or `(?i:`, a recursion or a subroutine call
            // such as `(?R)`, `(?-1)` or `(?&name)`: to its `:` or `)`.
            _ => {
                let colon = find(pattern, at + 2, b":");
                let close = find(pattern, at + 2, b")");
                match (colon, close) {
                    (Some(colon), Some(close)) if colon < close => colon + 1,
                    _ => to_close(at + 2),
                }
            }
        },
        _ => at + 1,
    }
}

/// The end of the quantifier at `at`, with its lazy or possessive suffix, or `at` when none
/// starts there.
fn quantifier_end(pattern: &[u8], at: usize) -> usize {
    let end = match pattern.get(at) {
        Some(b'*' | b'+' | b'?') => at + 1,
        Some(b'{') => match counts(pattern, at) {
            Some((_, _, end)) => end,
            None => return at,
        },
        _ => return at,
    };
    if matches!(pattern.get(end), Some(b'+' | b'?')) {
        end + 1
    } else {
        end
    }
}

/// What [`scan_item`] found in the text of one item.
#[derive(Default)]
struct ItemScan {
    /// The backreferences: `\` and a number PCRE2 reads as one, `\g` other than a subroutine
    /// call, `\k` or `(?P=`.
    references: References,
    /// The largest `m` of a `{m…}` outside a class and an escape.
    min_count: u64,
    /// The Unicode properties the item lists ([`unicode_properties`]).
    properties: u64,
}

/// Scan the text of one item for backreferences and counted repeats, skipping classes,
/// `\Q…\E`, `(?#…)` comments ([`comment_end`]) and the braces of escapes such as `\x{…}` and
/// `\p{…}`. A pattern without a backreference (`facts.backref_max` zero) has none to find.
fn scan_item(item: &[u8], facts: PatternFacts) -> ItemScan {
    let mut scan = ItemScan::default();
    let mut i = 0;
    while i < item.len() {
        if let Some((group, end)) = reference_at(item, i, facts) {
            scan.references = scan.references.and(group, reference_repeats(item, end));
            i = end;
            continue;
        }
        match item[i] {
            b'\\' => {
                if let Some(end) = find_quote_end(item, i) {
                    i = end;
                    continue;
                }
                i = escape_end(item, i);
            }
            b'[' => i = class_end(item, i),
            b'(' => i = comment_end(item, i).unwrap_or(i + 1),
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

/// The end of the `(?#…)` comment that starts at `i`, past its `)`, which PCRE2 reads as
/// nothing, or `None` when no comment starts there or the scan cannot tell that it is one.
///
/// PCRE2 ends the comment at the first `)`. A `(?#` inside a `#` comment of extended mode is
/// no comment, and the text after the newline that ends that comment counts again, so a body
/// that holds a newline is not skipped: a line feed, a carriage return, a vertical tab, a form
/// feed, or a byte of U+0085, U+2028 or U+2029. Nor is a body cut off by the end of the item.
fn comment_end(item: &[u8], i: usize) -> Option<usize> {
    if !item.get(i..)?.starts_with(b"(?#") {
        return None;
    }
    let close = find(item, i + 3, b")")?;
    let newline = |b: &u8| matches!(b, b'\n' | b'\r' | 0x0b | 0x0c | 0x85 | 0xa8 | 0xa9);
    (!item[i + 3..close].iter().any(newline)).then_some(close + 1)
}

/// The group that a backreference compares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReferencedGroup {
    /// The group of this number: `\1`, `\g1` or `\g{1}`.
    Number(u64),
    /// Any group: a name, which duplicate groups can share, or a relative number such as
    /// `\g{-1}`, which the text of the item alone cannot resolve.
    Any,
}

/// The backreference that starts at `i` in `item`, if one does, and the index after its
/// spelling: `\` and a number that PCRE2 reads as a backreference
/// ([`escape_is_backreference`]), `\g` and a number, a signed number or a name, bare or in
/// braces, `\k<name>`, `\k'name'`, `\k{name}`, or `(?P=name)`. A spelling cut short reads as
/// [`ReferencedGroup::Any`].
fn reference_at(item: &[u8], i: usize, facts: PatternFacts) -> Option<(ReferencedGroup, usize)> {
    if item[i..].starts_with(b"(?P=") {
        return (facts.backref_max > 0)
            .then(|| (ReferencedGroup::Any, name_end(item, i + 4, b")")));
    }
    if item[i] != b'\\' || !escape_is_backreference(item, i, facts) {
        return None;
    }
    Some(match item.get(i + 1) {
        Some(b'k') => (ReferencedGroup::Any, k_reference_end(item, i)),
        Some(b'g') => g_reference(item, i),
        _ => match number(item, i + 1) {
            (Some(n), end) => (ReferencedGroup::Number(n), end),
            (None, _) => (ReferencedGroup::Any, escape_end(item, i)),
        },
    })
}

/// The index after the `close` that ends a name searched from `from`, or the end of `item`.
fn name_end(item: &[u8], from: usize, close: &[u8]) -> usize {
    find(item, from, close).map_or(item.len(), |at| at + close.len())
}

/// The index after the `\k` reference at `i`: `\k<name>`, `\k'name'` or `\k{name}`.
fn k_reference_end(item: &[u8], i: usize) -> usize {
    match item.get(i + 2) {
        Some(b'<') => name_end(item, i + 3, b">"),
        Some(b'\'') => name_end(item, i + 3, b"'"),
        Some(b'{') => name_end(item, i + 3, b"}"),
        _ => i + 2,
    }
}

/// The group and the index after the `\g` reference at `i`: a number, bare or in braces,
/// names its group; a signed number or a name is [`ReferencedGroup::Any`].
fn g_reference(item: &[u8], i: usize) -> (ReferencedGroup, usize) {
    use ReferencedGroup::{Any, Number};
    if item.get(i + 2) == Some(&b'{') {
        let end = name_end(item, i + 3, b"}");
        let inner = item.get(i + 3..end.saturating_sub(1)).unwrap_or_default();
        return match number(inner, 0) {
            (Some(n), digits) if digits == inner.len() => (Number(n), end),
            _ => (Any, end),
        };
    }
    match (number(item, i + 2), item.get(i + 2)) {
        ((Some(n), end), _) => (Number(n), end),
        (_, Some(b'+' | b'-')) => (Any, number(item, i + 3).1),
        _ => (Any, i + 2),
    }
}

/// How many times the backreference whose spelling ends at `end` of `item` can compare before
/// the next callout: once bare or under `?`, the maximum of a count `{…,n}`, and `None`, no
/// limit, under `*`, `+`, a count without a maximum, or any other text that follows it in the
/// item, such as a comment of extended mode.
fn reference_repeats(item: &[u8], end: usize) -> Option<u64> {
    let rest = item.get(end..).unwrap_or_default();
    let rest = &rest[rest.iter().take_while(|b| b.is_ascii_whitespace()).count()..];
    match rest.first() {
        None | Some(b'?') => Some(1),
        Some(b'{') => counts(rest, 0).and_then(|(_, max, _)| max),
        _ => None,
    }
}

/// The most subject bytes that a backreference compares for each byte its group captured. A
/// comparison reads one subject character for each character of the group (`match_ref`, and
/// `compile_ref_matchingpath` of `pcre2_jit_compile.c`). A case-sensitive one reads the bytes
/// of the group, but a caseless one in UTF mode can pair a character of the group of one byte
/// with one of the subject of up to four: `k` matches U+212A KELVIN SIGN, of three. The meter
/// does not track where `(?i)` applies, so every backreference pays four bytes for each.
const SUBJECT_BYTES_PER_CAPTURED_BYTE: u64 = 4;

/// Where a callout stands in the subject.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Position {
    /// The subject position of the callout.
    pub(crate) current: usize,
    /// The length of the subject in bytes.
    pub(crate) subject_length: usize,
}

impl Position {
    /// The bytes of the subject after the position.
    fn rest(self) -> u64 {
        self.subject_length.saturating_sub(self.current) as u64
    }
}

/// The units that the backreferences `references` of an item compare before the next callout,
/// at `at`, with the capture offsets `captures` of the callout block: the start and the end of
/// each group from group 0 up to the block's `capture_top`, `PCRE2_UNSET` for an unset group.
///
/// A backreference pays [`SUBJECT_BYTES_PER_CAPTURED_BYTE`] for each byte that its group
/// captured, times the most comparisons it makes before the next callout
/// ([`reference_repeats`]), and never more than the rest of the subject, which no comparison
/// reads past. One that may compare without limit pays the rest of the subject. The
/// backreferences of one item pay together: for the group they all name, or the longest, times
/// all their comparisons, and never more than the rest of the subject for each. That is at
/// least what they pay one by one, and takes no reading of the item text.
///
/// A group number at or past `capture_top` is unset: the interpreter reads none of them
/// (`offset >= Foffset_top` in `match_ref`), and the JIT's block sets `capture_top` past its
/// last set group (`do_callout_jit`), so it compares nothing. A name or a relative number pays
/// for the longest group set at the callout, which covers every group that duplicate names
/// share; finding it reads each group below `capture_top`, which the cost of every callout
/// pays for (`per_callout` of [`MeteredRegex`](crate::MeteredRegex)). A group whose offsets
/// are not a span of the subject pays the rest of the subject. A recursion or a subroutine
/// call would reset the offsets at each call; the host refuses them
/// ([`calls_group_anywhere`]).
pub(crate) fn backreference_units(references: References, at: Position, captures: &[usize]) -> u64 {
    if references.count == 0 {
        return 0;
    }
    let length = match references.group {
        ReferencedGroup::Number(n) => captured_bytes(captures, n, at),
        ReferencedGroup::Any => (1..(captures.len() / 2) as u64)
            .map(|n| captured_bytes(captures, n, at))
            .max()
            .unwrap_or(0),
    };
    if length == 0 {
        return 0;
    }
    let unlimited = references.count.saturating_mul(at.rest());
    references.repeats.map_or(unlimited, |repeats| {
        length
            .saturating_mul(SUBJECT_BYTES_PER_CAPTURED_BYTE)
            .saturating_mul(repeats)
            .min(unlimited)
    })
}

/// The bytes that group `n` captured, from the capture offsets `captures` of a callout at
/// `at` ([`backreference_units`]): none for a group that is unset or at or past
/// `capture_top`, and the rest of the subject for offsets that are not a span of it.
fn captured_bytes(captures: &[usize], n: u64, at: Position) -> u64 {
    let pair = usize::try_from(n)
        .ok()
        .and_then(|n| n.checked_mul(2))
        .and_then(|start| captures.get(start..start.checked_add(2)?));
    match pair {
        Some(&[start, _]) if start == pcre2_sys::PCRE2_UNSET => 0,
        Some(&[start, end]) if start <= end && end <= at.subject_length => (end - start) as u64,
        Some(_) => at.rest(),
        None => 0,
    }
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
/// `\P{…}`, `\N{…}`, `\g{…}` and `\k{…}`, past the letter of `\pL` and the character of
/// `\cX`, else past the escaped character.
fn escape_end(item: &[u8], i: usize) -> usize {
    let Some(&escape) = item.get(i + 1) else {
        return item.len();
    };
    if matches!(escape, b'x' | b'o' | b'p' | b'P' | b'N' | b'g' | b'k')
        && item.get(i + 2) == Some(&b'{')
    {
        return find(item, i + 3, b"}").map_or(item.len(), |at| at + 1);
    }
    if let (b'p' | b'P' | b'c', Some(&next)) = (escape, item.get(i + 2)) {
        return (i + 2 + utf8_len(next)).min(item.len());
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

    /// The charges of the items of `pattern` split into `items`, as `(position, what)`, for
    /// each item that has one.
    fn charged(pattern: &str, items: &[&str], facts: PatternFacts) -> Vec<(usize, NextItem)> {
        split(pattern, items)
            .into_iter()
            .map(|(at, length)| {
                (
                    at,
                    classify_item(&pattern.as_bytes()[at..at + length], facts),
                )
            })
            .filter(|(_, next)| *next != NextItem::default())
            .collect()
    }

    /// The charges of the one item `item`.
    fn charged_alone(item: &str, facts: PatternFacts) -> Vec<(usize, NextItem)> {
        charged(item, &[item], facts)
    }

    /// The lookbehinds of `pattern` split into `items`.
    fn lookbehinds(pattern: &str, items: &[&str]) -> Vec<Lookbehind> {
        analyse(
            pattern.as_bytes(),
            &split(pattern, items),
            FACTS,
            &unmeasured,
        )
        .lookbehinds
    }

    /// How many backreferences the one item `item` spells.
    fn references(item: &str, facts: PatternFacts) -> u64 {
        classify_item(item.as_bytes(), facts).references.count
    }

    /// A measure that knows no lookbehind, so each walks back the pattern's largest.
    fn unmeasured(_: &[u8]) -> Option<u32> {
        None
    }

    const fn fixed(units: u64) -> NextItem {
        NextItem {
            fixed: units,
            references: References::NONE,
            class_properties: 0,
        }
    }

    #[test]
    fn every_backreference_spelling_is_a_backreference_and_x_is_not() {
        for item in [
            r"\1", r"\g{1}", r"\g-1", r"\g{-1}", r"\g1", r"\k<n>", r"\k'n'", r"\k{n}", r"\g{n}",
            "(?P=n)", r"\1*", r"\8",
        ] {
            let next = classify_item(item.as_bytes(), FACTS);
            assert_eq!(next.references.count, 1, "{item}");
            assert_eq!(next.units(), 0, "{item}");
        }
        let counted = classify_item(br"\1{2}", FACTS);
        assert_eq!((counted.references.count, counted.fixed), (1, 2));
        assert_eq!(charged_alone(r"\X", FACTS), []);
    }

    /// A comment `(?#…)` inside an item is text PCRE2 reads as nothing: no count or
    /// backreference in it is charged.
    #[test]
    fn the_text_of_a_comment_is_no_count_and_no_backreference() {
        for item in [
            "a(?#a{ 4004000 })",
            r"a(?#\1{9})",
            "a(?#{9})(?#{8})",
            r"a(?#\Q)",
        ] {
            assert_eq!(charged_alone(item, FACTS), [], "{item}");
        }
        assert_eq!(references(r"\1(?#\1\1)?", FACTS), 1);
        assert_eq!(charged_alone(r"a{3}(?#\1)", FACTS), [(0, fixed(3))]);
    }

    /// A body that could be the end of a `#` comment of extended mode and more text, or that
    /// the item cuts off, is read as text: it charges more, never less.
    #[test]
    fn a_comment_the_scan_cannot_bound_is_read_as_text() {
        for (item, count) in [
            ("a(?#{9}", 9),
            ("a(?#\n{9})", 9),
            ("a(?#\r{9})", 9),
            ("a(?#\u{2028}{9})", 9),
        ] {
            assert_eq!(charged_alone(item, FACTS), [(0, fixed(count))], "{item:?}");
        }
        assert_eq!(references("a(?#\n\\1)", FACTS), 1);
    }

    /// A subject of 1000 bytes at position 100, whose group 1 captured `0..5` and group 2
    /// `10..13`, group 3 unset: the capture offsets of a callout block with `capture_top` 4.
    const AT: Position = Position {
        current: 100,
        subject_length: 1_000,
    };
    const UNSET: usize = pcre2_sys::PCRE2_UNSET;
    const CAPTURES: [usize; 8] = [UNSET, UNSET, 0, 5, 10, 13, UNSET, UNSET];

    /// The units of the backreferences of `item` at [`AT`] with `captures`.
    fn compared(item: &str, captures: &[usize]) -> u64 {
        let references = classify_item(item.as_bytes(), BIG_FACTS).references;
        backreference_units(references, AT, captures)
    }

    /// Facts for a pattern with backreferences up to group 99.
    const BIG_FACTS: PatternFacts = PatternFacts {
        backref_max: 99,
        max_lookbehind: 4,
    };

    /// A numbered backreference pays four subject bytes for each byte its group captured, the
    /// most a caseless comparison in UTF mode reads.
    #[rstest::rstest]
    #[case::digit(r"\1", 20)]
    #[case::g_digit(r"\g1", 20)]
    #[case::g_braces(r"\g{2}", 12)]
    #[case::two_digits(r"\12", 0)]
    #[case::optional(r"\2?", 12)]
    #[case::counted(r"\1{3}", 60)]
    #[case::counted_range(r"\1{1,2}+", 40)]
    #[case::extended_space(r"\1 ", 20)]
    #[case::unset(r"\3", 0)]
    #[case::unset_repeated(r"\3*", 0)]
    #[case::not_a_backreference(r"\d+", 0)]
    fn a_numbered_backreference_pays_for_what_its_group_captured(
        #[case] item: &str,
        #[case] units: u64,
    ) {
        assert_eq!(compared(item, &CAPTURES), units, "{item}");
    }

    /// A backreference that may compare without limit, or whose comparisons the item does not
    /// bound, pays the rest of the subject; no backreference pays more.
    #[test]
    fn an_unbounded_backreference_pays_the_rest_of_the_subject() {
        for item in [r"\1*", r"\1+", r"\2{2,}", r"\1 # c", r"\1{9999}"] {
            assert_eq!(compared(item, &CAPTURES), 900, "{item}");
        }
        let near_end = Position { current: 998, ..AT };
        let references = classify_item(br"\1", BIG_FACTS).references;
        assert_eq!(backreference_units(references, near_end, &CAPTURES), 2);
    }

    /// The backreferences that the text of one item spells pay together, at least what each
    /// pays alone, and never more than the rest of the subject for each.
    #[test]
    fn the_backreferences_of_one_item_pay_at_least_each_alone() {
        // An extended-mode comment holds `\2`, which the scan cannot tell from text.
        let alone = compared(r"\1 ", &CAPTURES) + compared(r"\2", &CAPTURES);
        let together = compared(r"\1 # \2", &CAPTURES);
        assert!(together >= alone, "{together} against {alone}");
        assert_eq!(together, 1_800, "two unbounded references, the rest each");
        assert_eq!(
            compared(r"\1{2}\1{3}", &CAPTURES),
            100,
            "one group, five comparisons"
        );
        assert_eq!(
            compared(r"\1?\2?", &CAPTURES),
            40,
            "the longest group, twice"
        );
    }

    /// A name or a relative number pays for the longest group set at the callout, which covers
    /// a name that duplicate groups share; a group at or past `capture_top` is unset.
    #[test]
    fn a_named_or_relative_backreference_pays_for_the_longest_set_group() {
        for item in [
            r"\k<n>", r"\k'n'", r"\k{n}", r"\g{n}", "(?P=n)", r"\g{-1}", r"\g-2", r"\g{ 1 }",
        ] {
            assert_eq!(compared(item, &CAPTURES), 20, "{item}");
        }
        assert_eq!(compared(r"\k<n>", &CAPTURES[..4]), 20, "capture_top 2");
        assert_eq!(compared(r"\k<n>", &CAPTURES[..2]), 0, "no group set");
        assert_eq!(compared(r"\2", &CAPTURES[..4]), 0, "past capture_top");
    }

    /// Offsets that are not a span of the subject cannot be trusted, so the group pays the rest
    /// of the subject.
    #[test]
    fn a_group_with_offsets_outside_the_subject_pays_the_rest_of_the_subject() {
        for pair in [[7, 3], [0, 2_000], [5, UNSET]] {
            let captures = [UNSET, UNSET, pair[0], pair[1]];
            assert_eq!(compared(r"\1", &captures), 900, "{pair:?}");
        }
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
        assert_eq!(references(r"\12", twelve), 1);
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
        let lookbehind = Lookbehind {
            position: 0,
            branches: 2,
            length: 4,
        };
        assert_eq!(lookbehinds(pattern, &items), [lookbehind]);
        assert_eq!(charged(pattern, &items, FACTS), [], "no item pays ahead");
        let pattern = "(*nlb:a)(?<!b|c|d)x";
        let items = [
            "(*nlb:", "a", ")", "(?<!", "b", "|", "c", "|", "d", ")", "x",
        ];
        let one = Lookbehind {
            position: 0,
            branches: 1,
            length: 4,
        };
        let three = Lookbehind {
            position: 8,
            branches: 3,
            length: 4,
        };
        assert_eq!(lookbehinds(pattern, &items), [one, three]);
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
        assert_eq!(analysis.lookbehinds[0].length, 3);
        let too_long = |_: &[u8]| Some(99);
        let analysis = analyse(
            pattern.as_bytes(),
            &split(pattern, &items),
            FACTS,
            &too_long,
        );
        assert_eq!(analysis.lookbehinds[0].length, 4, "capped at the pattern's");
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
            assert_eq!(charged(pattern, &items, FACTS), [], "{pattern}");
        }
        let pattern = "(*pla:a)";
        let items = split(pattern, &["(*pla:", "a", ")"]);
        assert!(!analyse(pattern.as_bytes(), &items, FACTS, &unmeasured).holds_script_run);
    }

    /// A class pays each of its Unicode properties, when it lists two or more, for each
    /// character it reads ahead.
    #[test]
    fn a_class_of_several_unicode_properties_charges_each_property() {
        for (item, properties) in [
            (r"[\p{Latin}\p{Greek}\p{Cyrillic}]+", 3),
            (r"[^\pL\P{Greek}]", 2),
            (r"[\w\s-]*", 2),
            ("[[:alpha:][:^digit:]]", 2),
        ] {
            let class = NextItem {
                class_properties: properties,
                ..NextItem::default()
            };
            assert_eq!(charged_alone(item, FACTS), [(0, class)], "{item}");
        }
        for item in [r"[\p{Latin}]+", r"\p{Lu}", r"[a-zé\w]", r"\w+"] {
            assert_eq!(charged_alone(item, FACTS), [], "{item}");
        }
        let counted = NextItem {
            fixed: 4,
            class_properties: 2,
            ..NextItem::default()
        };
        assert_eq!(
            counted.units(),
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
            .lookbehinds
            .iter()
            .map(|l| (l.position, l.branches))
            .collect();
        assert_eq!(walks, [(13, 2)], "every branch of the pattern");
    }

    #[test]
    fn a_lookbehind_walk_is_bounded_by_the_subject_start() {
        let walk = Lookbehind {
            position: 0,
            branches: 3,
            length: 255,
        };
        assert_eq!(walk.walks(10), 30, "no walk past the subject start");
        assert_eq!(walk.walks(1_000), 765);
        assert_eq!(
            walk.walks(5_000),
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

    /// The items of `pattern` as [`split_items`] cuts it, as text.
    fn cut(pattern: &str) -> Vec<&str> {
        split_items(pattern.as_bytes())
            .into_iter()
            .map(|(at, length)| &pattern[at..at + length])
            .collect()
    }

    /// The text cuts into the items that PCRE2's automatic callouts name.
    #[test]
    fn the_text_is_cut_into_the_items_of_the_callouts() {
        for (pattern, items) in [
            (
                "(?<=ab|cde)x",
                vec!["(?<=", "a", "b", "|", "c", "d", "e", ")", "x"],
            ),
            (r"(a+)+$", vec!["(", "a+", ")+", "$"]),
            (
                r"(?i)\bACME-\d+\b",
                vec!["(?i)", r"\b", "A", "C", "M", "E", "-", r"\d+", r"\b"],
            ),
            (
                r"(?<n>[a-z]{2,}?)\k<n>",
                vec!["(?<n>", "[a-z]{2,}?", ")", r"\k", "<", "n", ">"],
            ),
            ("(*nlb:a)(?i:b)", vec!["(*nlb:", "a", ")", "(?i:", "b", ")"]),
            ("(*MARK:a(b)c", vec!["(*MARK:a(b)", "c"]),
            (r"\c(\pL+\p{Lu}", vec![r"\c(", r"\pL+", r"\p{Lu}"]),
            ("(?(1)a|b)", vec!["(?", "(", "1", ")", "a", "|", "b", ")"]),
            ("(?1)*a{,2}+", vec!["(?1)*", "a{,2}+"]),
            ("a{x}", vec!["a", "{", "x", "}"]),
        ] {
            assert_eq!(cut(pattern), items, "{pattern}");
        }
    }

    /// A group call or a script run counts wherever its spelling stands, unless a backslash
    /// escapes it: inside a class or `\Q…\E` it still refuses the pattern.
    #[test]
    fn a_group_call_or_a_script_run_counts_anywhere_in_the_text() {
        for pattern in [
            "a(?R)",
            r"[(?1)]",
            r"\Q(?&n)\E",
            "(?#(?R))",
            r"\\(?R)",
            r"x\g<1>",
        ] {
            assert!(calls_group_anywhere(pattern.as_bytes()), "{pattern}");
        }
        for pattern in [r"\(?1", r"\\g<1>", "(?(R)a)", "(?-i)a", r"\g{1}"] {
            assert!(!calls_group_anywhere(pattern.as_bytes()), "{pattern}");
        }
        for pattern in ["(*sr:a)", r"[(*asr:]", r"\Q(*script_run:\E"] {
            assert!(holds_script_run_anywhere(pattern.as_bytes()), "{pattern}");
        }
        for pattern in [r"\(*sr:", "(*pla:a)", "(*SR:a)"] {
            assert!(!holds_script_run_anywhere(pattern.as_bytes()), "{pattern}");
        }
        for pattern in [r"\X", r"a\X{2}", r"\Q\X\E", r"(?#\X)", r"\\\X"] {
            assert!(
                holds_grapheme_cluster_anywhere(pattern.as_bytes()),
                "{pattern}"
            );
        }
        for pattern in [r"\\X", "X", r"\x{58}", r"\N"] {
            assert!(
                !holds_grapheme_cluster_anywhere(pattern.as_bytes()),
                "{pattern}"
            );
        }
    }

    /// A lookbehind spelling that the items do not read as one pays for every branch of the
    /// pattern, unless it stands inside a class whose bounds the items know: `[(?<=]` is three
    /// literals. Where the text can hide a parenthesis, as after a `#`, no bound is known.
    #[test]
    fn a_lookbehind_spelling_outside_the_groups_pays_unless_a_class_holds_it() {
        let read = |pattern: &str| {
            analyse(
                pattern.as_bytes(),
                &split_items(pattern.as_bytes()),
                FACTS,
                &unmeasured,
            )
            .lookbehinds
        };
        assert_eq!(read("[(?<=]|a"), []);
        let positions: Vec<usize> = read("[(?<=|](?<=.{4})Z")
            .iter()
            .map(|l| l.position)
            .collect();
        assert_eq!(positions, [7], "only the real lookbehind");
        let conservative = Lookbehind {
            position: 2,
            branches: 2,
            length: 4,
        };
        assert_eq!(read("#[(?<=]|a"), [conservative]);
    }

    /// The first callout at a position reads the item and keeps its charge; a lookbehind pays
    /// at the item that holds its opening.
    #[test]
    fn the_item_charges_are_read_once_and_kept() {
        let pattern = r"a{3}(?<=bc|d)\1";
        let lookbehind = Lookbehind {
            position: 4,
            branches: 2,
            length: 4,
        };
        let charges = ItemCharges::new(pattern.as_bytes(), FACTS, vec![lookbehind]);
        let at = |current: usize| Position {
            current,
            subject_length: 100,
        };
        let none: &[usize] = &[UNSET, UNSET];
        assert_eq!(charges.units(0, 4, at(0), none), 3, "the minimum of a{{3}}");
        assert_eq!(
            unpack(
                charges.slots[0].charge.load(Ordering::Relaxed),
                charges.slots[0].references.load(Ordering::Relaxed)
            )
            .fixed,
            3
        );
        assert_eq!(charges.units(0, 4, at(50), none), 3, "kept");
        assert_eq!(charges.units(4, 4, at(50), none), lookbehind.walks(50));
        let five = [UNSET, UNSET, 30, 35];
        assert_eq!(
            charges.units(13, 2, at(40), &five),
            20,
            "four for each captured byte"
        );
        assert_eq!(
            charges.units(13, 2, at(90), &five),
            10,
            "the rest of the subject"
        );
        assert_eq!(charges.units(13, 2, at(40), none), 0, "an unset group");
        assert_eq!(
            charges.units(pattern.len(), 0, at(0), none),
            0,
            "the end of the pattern"
        );
        assert_eq!(
            charges.units(usize::MAX, 9, at(0), none),
            0,
            "past the pattern"
        );
    }

    /// The fuzz timeout family (`fuzz/seeds/term_pattern_work/backreference-comment`): a
    /// backreference item that holds a comment of 8 KiB. The first search reads each item
    /// once, and no callout after it reads item text, so the work of a callout does not grow
    /// with the item.
    #[test]
    fn a_callout_reads_no_item_text_once_its_item_is_read() {
        let (head, tail) = (r"(a+)+\1(?#", ")?[!?]");
        let comment = "d".repeat(8192 - head.len() - tail.len());
        let pattern = format!("{head}{comment}{tail}");
        let regex = crate::MeteredRegex::new(&pattern, crate::Options::new()).unwrap();
        let text = "aa".repeat(98);
        let search = || {
            let mut meter = crate::WorkMeter::new(20_000);
            let searched = regex.try_for_each_match(&text, &mut meter, |_| {
                std::ops::ControlFlow::<()>::Continue(())
            });
            assert!(searched.is_err(), "the search spends the budget");
        };
        let read = || regex.items.text_bytes_read.load(Ordering::Relaxed);
        search();
        let loaded = read();
        assert!(
            loaded <= pattern.len() as u64,
            "the first search reads each item once: {loaded} bytes of {}",
            pattern.len()
        );
        search();
        assert_eq!(read() - loaded, 0, "bytes of item text read after the load");
    }

    /// Lookbehind spellings in a comment pay at the item that holds the comment, each the
    /// widest walk of the pattern, found by position, not read one by one.
    #[test]
    fn several_lookbehinds_in_one_item_pay_the_widest_walk_each() {
        let pattern = "a(?#(?<=(?<=)(?<=b|c)";
        let spelling = |position, branches, length| Lookbehind {
            position,
            branches,
            length,
        };
        let narrow = spelling(4, 1, 4);
        let widest = spelling(0, 2, 4);
        let lookbehinds = vec![narrow, spelling(8, 1, 2), spelling(13, 2, 1)];
        let charges = ItemCharges::new(pattern.as_bytes(), FACTS, lookbehinds);
        let at = Position {
            current: 50,
            subject_length: 100,
        };
        let none: &[usize] = &[UNSET, UNSET];
        assert_eq!(charges.units(0, 13, at, none), 2 * widest.walks(50));
        assert_eq!(charges.units(13, 4, at, none), spelling(13, 2, 1).walks(50));
        let near = Position { current: 3, ..at };
        assert_eq!(charges.units(0, 13, near, none), 2 * widest.walks(3));
        assert!(widest.walks(3) >= narrow.walks(3));
    }

    #[test]
    fn a_slot_keeps_every_charge_it_packs() {
        let reference = |count, group, repeats| References {
            count,
            group,
            repeats,
        };
        for references in [
            References::NONE,
            reference(1, ReferencedGroup::Number(1), Some(1)),
            reference(2, ReferencedGroup::Any, None),
            reference(
                0xFFFF,
                ReferencedGroup::Number(0xFFFF),
                Some(SLOT_FIELD_MAX - 1),
            ),
        ] {
            let next = NextItem {
                references,
                fixed: 65_535,
                class_properties: 32_768,
            };
            for next in [
                next,
                NextItem {
                    references,
                    ..NextItem::default()
                },
            ] {
                let (charge, packed) = pack(next);
                assert_eq!(unpack(charge, packed), next);
            }
        }
        let huge = NextItem {
            fixed: u64::MAX,
            references: reference(1, ReferencedGroup::Number(1 << 20), Some(u64::MAX)),
            ..NextItem::default()
        };
        let (charge, packed) = pack(huge);
        let kept = unpack(charge, packed);
        assert_eq!(kept.fixed, SLOT_FIELD_MAX);
        assert_eq!(
            kept.references,
            reference(1, ReferencedGroup::Any, None),
            "a group past the field pays for the longest, a sum past it has no limit"
        );
    }

    /// One pattern read from its text and from PCRE2's callout list.
    struct Readings {
        /// [`analyse`] of the items that [`split_items`] cuts.
        ours: Analysis,
        /// [`analyse`] of the items that `pcre2_callout_enumerate` lists.
        theirs: Analysis,
        /// Those listed items.
        listed: Vec<(usize, usize)>,
    }

    /// Why [`both_readings`] has no readings to compare.
    #[derive(Debug)]
    enum ReadingFailure {
        /// PCRE2 does not compile the pattern: a generated input to skip.
        CompileRejected,
        /// PCRE2 compiled the pattern but reported no callout list or no fact.
        MissingOracle,
    }

    /// What the meter reads from `pattern` cut by [`split_items`] and by PCRE2's own callout
    /// list. Only for ASCII patterns: `pcre2_callout_enumerate` of PCRE2 10.46 reads past a
    /// class that lists characters above U+00FF.
    fn both_readings(pattern: &str) -> Result<Readings, ReadingFailure> {
        use crate::ffi::{Code, CompileBounds};
        use ReadingFailure::{CompileRejected, MissingOracle};
        assert!(pattern.is_ascii());
        let bounds = CompileBounds {
            max_pattern_bytes: crate::MAX_PATTERN_BYTES,
            parens_nest_limit: crate::PARENS_NEST_LIMIT,
            max_var_lookbehind: crate::MAX_VAR_LOOKBEHIND,
        };
        let options = crate::Options::new().ucp(true).bits();
        let bits = options | pcre2_sys::PCRE2_AUTO_CALLOUT | pcre2_sys::PCRE2_NO_START_OPTIMIZE;
        let code = Code::compile(pattern, bits, bounds, false).map_err(|_| CompileRejected)?;
        // Automatic callouts put one at the end of the pattern at least.
        let listed = code
            .callout_items()
            .filter(|listed| !listed.is_empty())
            .ok_or(MissingOracle)?;
        let facts = PatternFacts {
            backref_max: code
                .info_u32(pcre2_sys::PCRE2_INFO_BACKREFMAX)
                .ok_or(MissingOracle)?,
            max_lookbehind: code
                .info_u32(pcre2_sys::PCRE2_INFO_MAXLOOKBEHIND)
                .ok_or(MissingOracle)?,
        };
        let measure = |text: &[u8]| {
            let text = std::str::from_utf8(text).ok()?;
            let code = Code::compile(text, options, bounds, false).ok()?;
            code.info_u32(pcre2_sys::PCRE2_INFO_MAXLOOKBEHIND)
        };
        let bytes = pattern.as_bytes();
        let ours = analyse(bytes, &split_items(bytes), facts, &measure);
        let theirs = analyse(bytes, &listed, facts, &measure);
        Ok(Readings {
            ours,
            theirs,
            listed,
        })
    }

    /// The reading of the named `pattern` is at least as strict as the one of PCRE2's callout
    /// list; a pattern that does not compile or reports no callout list fails.
    fn assert_named_as_strict(pattern: &str) {
        match both_readings(pattern) {
            Ok(readings) => assert_as_strict(pattern, &readings),
            Err(failure) => panic!("{pattern}: no readings to compare: {failure:?}"),
        }
    }

    /// The reading of the text is at least as strict as the one of PCRE2's callout list.
    fn assert_as_strict(pattern: &str, readings: &Readings) {
        let Readings {
            ours,
            theirs,
            listed,
        } = readings;
        let bytes = pattern.as_bytes();
        let items: Vec<&[u8]> = listed
            .iter()
            .map(|&(at, length)| item_text(bytes, at, length))
            .collect();
        if items.iter().any(|item| calls_group(item)) {
            assert!(ours.calls_group, "{pattern}: a group call");
        }
        if items
            .iter()
            .any(|item| SCRIPT_RUN_OPENERS.iter().any(|p| item.starts_with(p)))
        {
            assert!(ours.holds_script_run, "{pattern}: a script run");
        }
        if items.iter().any(|item| item.starts_with(br"\X")) {
            assert!(ours.holds_grapheme_cluster, "{pattern}: a \\X");
        }
        // The slow shape is only a warning, and neither reading of the groups holds where the
        // text can hide a parenthesis.
        if theirs.slow.is_some() && !hides_parentheses(bytes) {
            assert!(ours.slow.is_some(), "{pattern}: {:?}", theirs.slow);
        }
        for listed in &theirs.lookbehinds {
            assert!(
                ours.lookbehinds
                    .iter()
                    .any(|l| l.position == listed.position
                        && l.branches >= listed.branches
                        && l.length >= listed.length),
                "{pattern}: {listed:?} against {:?}",
                ours.lookbehinds
            );
        }
        // The meter keeps one charge for each position, so a position names one item.
        for &(at, length) in listed {
            assert!(
                listed.iter().all(|&(other, l)| other != at || l == length),
                "{pattern}: two items at {at}"
            );
        }
    }

    /// The constructs that could hide or fake a group from the text: comments, `(?#…)`,
    /// `\Q…\E`, classes, escapes, callout strings, verb names and conditionals.
    #[rstest::rstest]
    #[case(r"(?<=a|bc)x(?<!d)")]
    #[case("(?x)(?<=a # ) | ( \n|b)c")]
    #[case(r"(?#(?<=)(?<=a|b)c")]
    #[case(r"\Q(?<=\E(?<=a|b)c")]
    #[case(r"[(?<=](?<=a|b)c")]
    #[case(r"\((?<=a|b)\)")]
    #[case(r#"(?C"(?<=")(?<=a|b)c"#)]
    #[case(r"(*MARK:(?<=)(?<=a|b)c")]
    #[case(r"(?(?<=a)b|c)")]
    #[case(r"(?(1)(?<=a|b)|c)(d)")]
    #[case(r"(*plb:a|b(?<=c|d))e")]
    #[case(r"(?<=a(?:b|c))d")]
    #[case(r"(?<n>a)(?<=\k<n>|b)c")]
    #[case(r"(a)(?R)?|(?1)")]
    #[case(r"(?&n)(?<n>a)")]
    #[case(r"(*sr:\d+)")]
    #[case(r"(?:a+)+b")]
    #[case(r"(a)\1+")]
    #[case(r"(?|(a)|(b))\1")]
    #[case(r"\c(a(?<=a)")]
    fn the_text_reading_is_as_strict_as_the_callout_list(#[case] pattern: &str) {
        assert_named_as_strict(pattern);
    }

    /// A named case that does not compile fails rather than passing with nothing compared.
    #[test]
    #[should_panic(expected = "CompileRejected")]
    fn a_named_case_that_does_not_compile_fails() {
        assert_named_as_strict("(");
    }

    /// The extended-mode comment ends at a real newline, so the case compiles and PCRE2 lists
    /// the lookbehind after it for the comparison.
    #[test]
    fn the_extended_comment_case_reaches_the_comparison() {
        let readings = both_readings("(?x)(?<=a # ) | ( \n|b)c").unwrap();
        assert_eq!(readings.theirs.lookbehinds.len(), 1);
    }

    /// ASCII patterns built from atoms and balanced groups, so that most compile: lookbehinds,
    /// lookaheads, atomic groups, script runs and conditionals, with and without `|`, holding
    /// the constructs that can hide a parenthesis or fake a group.
    fn ascii_pattern() -> impl proptest::strategy::Strategy<Value = String> {
        use proptest::prelude::*;
        let atom = prop_oneof![
            Just("a"),
            Just("b"),
            Just(r"\d"),
            Just(r"\pL"),
            Just("[a-z]"),
            Just("[(]"),
            Just("[)|]"),
            Just(r"\("),
            Just(r"\)"),
            Just("(?R)"),
            Just("(?1)"),
            Just(r"\g<1>"),
            Just(r"\1"),
            Just("(?i)"),
            Just("(?#c)"),
            Just(r"\Qx)\E"),
            Just("(?C1)"),
            Just("(*:n)"),
            Just(r"\c("),
            Just(" "),
            Just("a{2}"),
            Just("b?"),
            Just("a+"),
        ]
        .prop_map(str::to_owned);
        let pattern = atom.prop_recursive(4, 32, 4, |inner| {
            let opener = prop_oneof![
                Just("("),
                Just("(?:"),
                Just("(?<="),
                Just("(?<!"),
                Just("(*plb:"),
                Just("(*nlb:"),
                Just("(?="),
                Just("(?>"),
                Just("(*sr:"),
                Just("(?(1)"),
            ];
            let quantifier = prop_oneof![Just(""), Just("+"), Just("*"), Just("?"), Just("{2,}")];
            (
                opener,
                proptest::collection::vec(inner, 1..4),
                any::<bool>(),
                quantifier,
            )
                .prop_map(|(opener, parts, alternate, quantifier)| {
                    let separator = if alternate { "|" } else { "" };
                    format!("{opener}{}){quantifier}", parts.join(separator))
                })
        });
        proptest::collection::vec(pattern, 1..4).prop_map(|parts| parts.concat())
    }

    proptest::proptest! {
        #[test]
        fn every_compiled_pattern_is_read_as_strictly_as_its_callout_list(
            pattern in ascii_pattern()
        ) {
            match both_readings(&pattern) {
                Ok(readings) => assert_as_strict(&pattern, &readings),
                // A generated pattern PCRE2 rejects has nothing to compare.
                Err(ReadingFailure::CompileRejected) => {}
                Err(failure) => panic!("{pattern}: compiled, but {failure:?}"),
            }
        }
    }
}
