//! Refuse plugin patterns whose cost per call the PCRE2 match limit does not bound.
//!
//! The match limit counts backtracking steps, and a repeat of one character, class or escape
//! scans its whole run inside one step. A greedy repeat gives the run back one counted step
//! at a time, unless the repeat is possessive or sits inside an atomic group or a lookaround.
//! Those discard the run on success, so each later backtrack scans it again within one step.
//! `^[a-z]*(?=[a-z]*)[!?]`, `^[a-z]*[a-z]*+[!?]` and `^[a-z]*(?>[a-z]*)[!?]` each ran for
//! 27 to 28 s on 256 KiB of letters without reaching the limit (threat-model.md, X1).
//!
//! [`one_step_scan`] finds such a repeat in a pattern as written. It reads the PCRE2 syntax
//! that decides what a quantifier applies to: escapes, `\Q…\E`, classes, groups and their
//! kinds, `(?#…)` comments and `(*…)` verbs. It does not follow `(?x)` comments, so a
//! construct named in such a comment is refused too.
//!
//! Residual: this bounds the scans inside one start offset, not the retries across them.
//! PCRE2 resets the match-limit count at each start offset, so an unanchored pattern whose
//! work at each offset stays under the limit still costs time quadratic in the subject:
//! `[a-z]*[!?]` took 17 s on 64 KiB of letters on the interpreter in a release build. A
//! failing backreference also compares its group inside one step.

/// A repeat is long when it has no upper bound or one above this. A lookbehind is capped at
/// the same length (`slopvac_pcre2::MAX_VAR_LOOKBEHIND`), so a shorter repeat costs at most
/// that many characters per step.
pub(crate) const MAX_SHORT_REPEAT: u32 = 255;

/// The construct that holds a long repeat of one item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanConstruct {
    /// A possessive quantifier, such as `[a-z]*+` or `(?:a|[a-z]*)++`.
    Possessive,
    /// An atomic group, `(?>…)` or `(*atomic:…)`.
    Atomic,
    /// A lookahead or lookbehind, such as `(?=…)` or `(*nla:…)`.
    Lookaround,
}

impl ScanConstruct {
    /// The construct as the refusal names it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Possessive => "a possessive quantifier",
            Self::Atomic => "an atomic group",
            Self::Lookaround => "a lookaround",
        }
    }
}

/// Where a pattern holds a long greedy or possessive repeat of one item that it never gives
/// back step by step: the construct and its byte offset in the pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OneStepScan {
    pub(crate) construct: ScanConstruct,
    pub(crate) offset: usize,
}

/// The kind of an open group.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Plain,
    Atomic,
    Lookaround,
}

/// An open group: its kind, where it starts, and whether it holds a long repeat of one item.
struct Open {
    kind: Group,
    offset: usize,
    holds: bool,
}

/// What the next quantifier applies to.
#[derive(Clone, Copy)]
enum Atom {
    /// Nothing: the start, an alternation, an anchor, an option setting or a verb.
    None,
    /// One character, class or escape.
    Item,
    /// A group that just closed, and whether it holds a long repeat of one item.
    Group { holds: bool },
}

/// The first construct of `pattern` that scans a long run inside one counted step, if any.
pub(crate) fn one_step_scan(pattern: &str) -> Option<OneStepScan> {
    let bytes = pattern.as_bytes();
    let mut stack = vec![Open {
        kind: Group::Plain,
        offset: 0,
        holds: false,
    }];
    let mut atom = Atom::None;
    let mut i = 0;
    while i < bytes.len() {
        let at = i;
        match bytes[i] {
            b'\\' => {
                if bytes.get(i + 1) == Some(&b'Q') {
                    let end = find(bytes, i + 2, b"\\E").unwrap_or(bytes.len());
                    atom = if end > i + 2 { Atom::Item } else { atom };
                    i = (end + 2).min(bytes.len());
                    continue;
                }
                i = skip_escape(bytes, i);
                atom = Atom::Item;
            }
            b'[' => {
                i = skip_class(bytes, i);
                atom = Atom::Item;
            }
            b'(' => {
                let (kind, after) = group_open(bytes, i);
                match kind {
                    Some(kind) => stack.push(Open {
                        kind,
                        offset: at,
                        holds: false,
                    }),
                    None => atom = Atom::None,
                }
                i = after;
                if kind.is_some() {
                    atom = Atom::None;
                }
            }
            b')' => {
                i += 1;
                if stack.len() > 1 {
                    let open = stack.pop()?;
                    if open.holds {
                        match open.kind {
                            Group::Atomic => {
                                return Some(found(ScanConstruct::Atomic, open.offset));
                            }
                            Group::Lookaround => {
                                return Some(found(ScanConstruct::Lookaround, open.offset));
                            }
                            Group::Plain => {}
                        }
                    }
                    // A group hands what it holds to the group around it.
                    if open.holds
                        && let Some(top) = stack.last_mut()
                    {
                        top.holds = true;
                    }
                    atom = Atom::Group { holds: open.holds };
                } else {
                    atom = Atom::None;
                }
            }
            b'|' | b'^' | b'$' => {
                i += 1;
                atom = Atom::None;
            }
            b'*' | b'+' | b'?' | b'{' => {
                if let Some((max, after)) = quantifier(bytes, i) {
                    let possessive = bytes.get(after) == Some(&b'+');
                    let lazy = bytes.get(after) == Some(&b'?');
                    i = after + usize::from(possessive || lazy);
                    let long = max.is_none_or(|m| m > MAX_SHORT_REPEAT);
                    if let Some(scan) = repeat(&mut stack, atom, at, long, possessive, lazy) {
                        return Some(scan);
                    }
                    atom = Atom::None;
                } else {
                    i += 1;
                    atom = Atom::Item;
                }
            }
            _ => {
                i += utf8_len(bytes[i]);
                atom = Atom::Item;
            }
        }
    }
    None
}

const fn found(construct: ScanConstruct, offset: usize) -> OneStepScan {
    OneStepScan { construct, offset }
}

/// Apply a quantifier at `at` to `atom`: a refusal for a long possessive repeat, and otherwise
/// mark the open group when the repeat is long and greedy.
fn repeat(
    stack: &mut [Open],
    atom: Atom,
    at: usize,
    long: bool,
    possessive: bool,
    lazy: bool,
) -> Option<OneStepScan> {
    match atom {
        Atom::Item if long && possessive => Some(found(ScanConstruct::Possessive, at)),
        Atom::Item if long && !lazy => {
            if let Some(top) = stack.last_mut() {
                top.holds = true;
            }
            None
        }
        Atom::Group { holds: true } if possessive => Some(found(ScanConstruct::Possessive, at)),
        _ => None,
    }
}

/// Bytes in the UTF-8 sequence that starts with `lead`.
const fn utf8_len(lead: u8) -> usize {
    match lead {
        0xF0.. => 4,
        0xE0.. => 3,
        0xC0.. => 2,
        _ => 1,
    }
}

/// The offset of the first `needle` at or after `from`.
fn find(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    bytes
        .get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

/// The offset after the escape at `i`, with a braced or bracketed argument such as `\x{41}`,
/// `\p{L}` or `\k<name>`.
fn skip_escape(bytes: &[u8], i: usize) -> usize {
    let Some(&letter) = bytes.get(i + 1) else {
        return bytes.len();
    };
    let mut end = i + 1 + utf8_len(letter);
    let closing = match bytes.get(end) {
        Some(b'{') if b"xopPNgk".contains(&letter) => Some(b'}'),
        Some(b'<') if b"gk".contains(&letter) => Some(b'>'),
        Some(b'\'') if b"gk".contains(&letter) => Some(b'\''),
        _ => None,
    };
    if let Some(closing) = closing {
        end = find(bytes, end + 1, &[closing]).map_or(bytes.len(), |p| p + 1);
    } else if letter == b'c' {
        // `\cX` takes the next character.
        end = (end + 1).min(bytes.len());
    }
    end
}

/// The offset after the class that opens at `i`. A `]` first in the class, after an optional
/// `^`, is a member; `[:alpha:]` and escapes are read whole.
fn skip_class(bytes: &[u8], i: usize) -> usize {
    let mut j = i + 1;
    if bytes.get(j) == Some(&b'^') {
        j += 1;
    }
    if bytes.get(j) == Some(&b']') {
        j += 1;
    }
    while j < bytes.len() {
        match bytes[j] {
            b']' => return j + 1,
            b'\\' => {
                if bytes.get(j + 1) == Some(&b'Q') {
                    j = find(bytes, j + 2, b"\\E").map_or(bytes.len(), |p| p + 2);
                } else {
                    j = skip_escape(bytes, j);
                }
            }
            b'[' if bytes.get(j + 1) == Some(&b':') => {
                j = find(bytes, j + 2, b":]").map_or(j + 1, |p| p + 2);
            }
            _ => j += 1,
        }
    }
    bytes.len()
}

/// Verb names that open a group of a given kind, as in `(*pla:…)`.
const ATOMIC_VERBS: &[&str] = &["atomic", "asr", "atomic_script_run"];
const LOOKAROUND_VERBS: &[&str] = &[
    "pla",
    "positive_lookahead",
    "nla",
    "negative_lookahead",
    "plb",
    "positive_lookbehind",
    "nlb",
    "negative_lookbehind",
    "napla",
    "non_atomic_positive_lookahead",
    "naplb",
    "non_atomic_positive_lookbehind",
];
const GROUP_VERBS: &[&str] = &["sr", "script_run"];

/// Read the `(` at `i`: the kind of group it opens, or `None` for a comment, an option
/// setting or a verb, and the offset after what it read.
fn group_open(bytes: &[u8], i: usize) -> (Option<Group>, usize) {
    let rest = &bytes[i + 1..];
    if rest.first() == Some(&b'*') {
        let name_end = rest
            .iter()
            .position(|&b| b == b':' || b == b')')
            .unwrap_or(rest.len());
        let name = std::str::from_utf8(&rest[1..name_end]).unwrap_or("");
        let after = i + 1 + name_end + 1;
        if rest.get(name_end) == Some(&b':') {
            if ATOMIC_VERBS.contains(&name) {
                return (Some(Group::Atomic), after);
            }
            if LOOKAROUND_VERBS.contains(&name) {
                return (Some(Group::Lookaround), after);
            }
            if GROUP_VERBS.contains(&name) {
                return (Some(Group::Plain), after);
            }
        }
        // Any other verb, such as `(*SKIP)` or `(*MARK:name)`, ends at its `)`.
        let end = find(bytes, i, b")").map_or(bytes.len(), |p| p + 1);
        return (None, end);
    }
    if rest.first() != Some(&b'?') {
        return (Some(Group::Plain), i + 1);
    }
    match rest.get(1) {
        Some(b'#') => {
            let end = find(bytes, i, b")").map_or(bytes.len(), |p| p + 1);
            (None, end)
        }
        Some(b'=' | b'!' | b'*') => (Some(Group::Lookaround), i + 3),
        Some(b'>') => (Some(Group::Atomic), i + 3),
        Some(b'<') if matches!(rest.get(2), Some(b'=' | b'!' | b'*')) => {
            (Some(Group::Lookaround), i + 4)
        }
        // `(?(` opens a conditional; its condition is the next `(`, read as its own group.
        Some(b'(') => (Some(Group::Plain), i + 2),
        _ => {
            // `(?i)` sets options and opens nothing; `(?i:`, `(?:`, `(?|`, `(?<name>`,
            // `(?P<name>` and `(?'name'` open a group, as do `(?R)`, `(?1)` and `(?&name)`,
            // which call one and end at their `)`: those read as an item.
            let end = rest
                .iter()
                .position(|&b| b == b')' || b == b':' || b == b'>' || b == b'\'' || b == b'|')
                .map_or(bytes.len(), |p| i + 1 + p);
            match bytes.get(end) {
                Some(b')') => {
                    let options = rest[1..end - i - 1]
                        .iter()
                        .all(|b| b.is_ascii_alphabetic() || *b == b'-' || *b == b'^');
                    if options {
                        (None, end + 1)
                    } else {
                        // A recursion or subroutine call: an item, as for a closed group.
                        (Some(Group::Plain), i + 2)
                    }
                }
                Some(b'\'') if rest.get(1) == Some(&b'\'') => {
                    let close = find(bytes, end + 1, b"'").map_or(bytes.len(), |p| p + 1);
                    (Some(Group::Plain), close)
                }
                Some(_) => (Some(Group::Plain), end + 1),
                None => (Some(Group::Plain), bytes.len()),
            }
        }
    }
}

/// Read a quantifier at `i`: its upper bound (`None` for no bound) and the offset after it.
/// `None` when `{` does not start a quantifier and so is a literal.
fn quantifier(bytes: &[u8], i: usize) -> Option<(Option<u32>, usize)> {
    match bytes[i] {
        b'*' | b'+' => Some((None, i + 1)),
        b'?' => Some((Some(1), i + 1)),
        _ => {
            let close = find(bytes, i + 1, b"}")?;
            let body = std::str::from_utf8(&bytes[i + 1..close]).ok()?;
            let body: String = body.chars().filter(|c| *c != ' ').collect();
            let (low, high) = match body.split_once(',') {
                Some((low, high)) => (low, Some(high)),
                None => (body.as_str(), None),
            };
            let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
            if !digits(low)
                || !high.is_none_or(digits)
                || (low.is_empty() && high.is_none_or(str::is_empty))
            {
                return None;
            }
            let max = match high {
                None => Some(low.parse().unwrap_or(u32::MAX)),
                Some("") => None,
                Some(high) => Some(high.parse().unwrap_or(u32::MAX)),
            };
            Some((max, close + 1))
        }
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    fn construct(pattern: &str) -> Option<ScanConstruct> {
        one_step_scan(pattern).map(|s| s.construct)
    }

    #[rstest]
    #[case::bead_lookahead(
        r"(*NO_AUTO_POSSESS)^[a-z]*(?=[a-z]*)[!?]",
        ScanConstruct::Lookaround,
        25
    )]
    #[case::bead_possessive(r"^[a-z]*[a-z]*+[!?]", ScanConstruct::Possessive, 12)]
    #[case::bead_atomic(r"^[a-z]*(?>[a-z]*)[!?]", ScanConstruct::Atomic, 7)]
    #[case::negative_lookahead(r"\bfoo(?!\s+that\b)", ScanConstruct::Lookaround, 5)]
    #[case::dot_star(r"^(?=.*x)", ScanConstruct::Lookaround, 1)]
    #[case::plus_possessive(r"a++", ScanConstruct::Possessive, 1)]
    #[case::open_bound(r"(?=a{2,})", ScanConstruct::Lookaround, 0)]
    #[case::large_bound(r"(?=[a-z]{0,65535})", ScanConstruct::Lookaround, 0)]
    #[case::nested_group(r"(?=(?:x|[a-z]*)y)", ScanConstruct::Lookaround, 0)]
    #[case::lookbehind_with_lookahead(r"(?<=(?=\w+)a)", ScanConstruct::Lookaround, 4)]
    #[case::escape_repeat(r"(?>\p{L}+)", ScanConstruct::Atomic, 0)]
    #[case::verb_lookahead(r"(*pla:\d+)", ScanConstruct::Lookaround, 0)]
    #[case::verb_atomic(r"(*atomic:x*)", ScanConstruct::Atomic, 0)]
    #[case::non_atomic_lookahead(r"(?*\s*x)", ScanConstruct::Lookaround, 0)]
    #[case::possessive_group(r"(?:ab|c*)*+", ScanConstruct::Possessive, 9)]
    #[case::quoted_item(r"(?=\Qab\E*)", ScanConstruct::Lookaround, 0)]
    #[case::conditional_assertion(r"(?(?=a*)b|c)", ScanConstruct::Lookaround, 2)]
    #[case::possessive_braces(r"x{3,}+", ScanConstruct::Possessive, 1)]
    fn a_long_repeat_that_is_never_given_back_is_found(
        #[case] pattern: &str,
        #[case] construct: ScanConstruct,
        #[case] offset: usize,
    ) {
        assert_eq!(
            one_step_scan(pattern),
            Some(OneStepScan { construct, offset })
        );
    }

    #[rstest]
    #[case::plain_repeat(r"^[a-z]*[a-z]*[!?]")]
    #[case::lazy_in_lookahead(r"(?=[a-z]*?!)")]
    #[case::short_bound_in_lookahead(r"(?!\s{1,3}that\b)")]
    #[case::group_repeat_in_lookahead(r"(?=(?:ab)*c)")]
    #[case::bounded_lookbehind(r"(?<=\bthat\s{1,3})")]
    #[case::short_possessive(r"a?+b{2}+")]
    #[case::atomic_without_repeat(r"(?>foo|bar)")]
    #[case::escaped_quantifier(r"(?=a\*)")]
    #[case::star_in_class(r"(?=[*+]x)")]
    #[case::bracket_first_in_class(r"(?=[]*]x)")]
    #[case::posix_class(r"(?=[[:alpha:]*]x)")]
    #[case::literal_brace(r"(?=a{x})")]
    #[case::comment(r"(?#(?=a*))b")]
    #[case::option_setting(r"(?i)a*")]
    #[case::verb(r"(*NO_AUTO_POSSESS)(*MARK:a*)b+")]
    #[case::quoted_repeat_after_lookahead(r"(?=\Qa*\E)b")]
    #[case::named_group(r"(?<word>\w+)(?P<n>\d+)")]
    #[case::repeat_after_lookahead(r"(?=a)\w+")]
    #[case::escaped_paren(r"\((?=x)\w*")]
    fn a_repeat_given_back_step_by_step_is_allowed(#[case] pattern: &str) {
        assert_eq!(construct(pattern), None, "{pattern:?}");
    }
}
