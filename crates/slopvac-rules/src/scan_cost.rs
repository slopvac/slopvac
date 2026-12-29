//! Refuse plugin patterns whose cost per call the PCRE2 match limit does not bound.
//!
//! The match limit counts backtracking steps, and a repeat of one character, class or escape
//! scans its whole run inside one step. A greedy repeat gives the run back one counted step
//! at a time, unless the repeat is possessive or sits inside an atomic group or a lookaround.
//! Those discard the run on success, so each later backtrack scans it again within one step.
//! `^[a-z]*(?=[a-z]*)[!?]`, `^[a-z]*[a-z]*+[!?]` and `^[a-z]*(?>[a-z]*)[!?]` each ran for
//! 27 to 28 s on 256 KiB of letters without reaching the limit (threat-model.md, X1).
//!
//! [`scan_refusal`] finds such a repeat in a pattern as written. It reads the PCRE2 syntax
//! that decides what a quantifier applies to: escapes, `\Q…\E`, classes, groups and their
//! kinds, `(*…)` verbs and callouts. Like PCRE2, it skips `(?#…)`
//! comments, an empty `\Q\E`, a lone `\E` and option settings such as `(?i)` between an item
//! and its quantifier, and between a quantifier and its `+` or `?`. `\X` and a
//! backreference match a run of any length, so a repeat of one counts as long at any count.
//!
//! It refuses the syntax it does not model instead of guessing at it
//! ([`UncheckedSyntax`]): the `x` option, whose white space and `#` comments can hide a
//! quantifier or a parenthesis, the `U` option, which swaps greedy and lazy repeats, and a
//! subroutine call or recursion, which runs a group's repeats where the call stands, a
//! `(?[…])` extended class, and a numeric escape such as `\12`, which PCRE2 reads as a
//! backreference or an octal character by how many groups the whole pattern has. Each is
//! refused anywhere, not only inside a lookaround, so the check needs no group table.
//!
//! Residual: this bounds the scans inside one start offset, not the retries across them.
//! PCRE2 resets the match-limit count at each start offset, so an unanchored pattern whose
//! work at each offset stays under the limit still costs time quadratic in the subject:
//! `[a-z]*[!?]` took 17 s on 64 KiB of letters on the interpreter in a release build. A
//! failing backreference also compares its group inside one step, and a single `\X` scans
//! its whole grapheme cluster inside one step. In 3.0 this load-time refusal is the only
//! guard of a plugin rule pattern, so that gap remains for rule patterns. The patterns of a
//! terms file are metered instead: `slopvac_pcre2::MeteredRegex` charges every search of a
//! document to one work budget.

use crate::LoadErrorKind;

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

/// PCRE2 syntax that the check does not model, so a plugin pattern may not use it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UncheckedSyntax {
    /// The `x` or `xx` option, as in `(?x)` or `(?x:…)`. Its white space and `#` comments
    /// can hide a quantifier or a parenthesis.
    Extended,
    /// The `U` option, as in `(?U)` or `(?U:…)`. It swaps greedy and lazy repeats.
    Ungreedy,
    /// A subroutine call or recursion, such as `(?1)`, `(?-1)`, `(?&name)`, `(?P>name)`,
    /// `(?R)` or `\g<1>`. It runs a group's repeats where the call stands.
    Call,
    /// A `(?[…])` extended class, whose operands and escapes follow rules the check does not
    /// read.
    ExtendedClass,
    /// A numeric escape of two or more digits that does not start with `0`, such as `\12`.
    /// PCRE2 reads it as a backreference or as an octal character by the groups in the whole
    /// pattern.
    NumericEscape,
}

impl UncheckedSyntax {
    /// The syntax as the refusal names it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Extended => "the x option",
            Self::Ungreedy => "the U option",
            Self::Call => "a subroutine call or recursion",
            Self::ExtendedClass => "an extended class",
            Self::NumericEscape => "a numeric escape of more than one digit",
        }
    }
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
    /// Nothing: the start, an alternation, an anchor or a verb.
    None,
    /// One character, class or escape. A wide one, `\X` or a backreference, matches a run of
    /// any length.
    Item { wide: bool },
    /// A group that just closed, and whether it holds a long repeat of one item.
    Group { holds: bool },
}

/// What a `(` starts.
enum Paren {
    /// A group of this kind.
    Group(Group),
    /// One item: a `(?P=name)` backreference.
    Item { wide: bool },
    /// A verb or callout, which a quantifier cannot follow.
    Verb,
    /// A comment or an option setting, which PCRE2 skips.
    Trivia,
    /// Syntax the check refuses.
    Unchecked(UncheckedSyntax),
}

/// What an escape is.
enum Escape {
    /// One item, wide when it matches a run of any length.
    Item { wide: bool },
    /// Syntax the check refuses: a subroutine call, `\g<…>` or `\g'…'`, or a numeric
    /// escape that may be octal.
    Unchecked(UncheckedSyntax),
}

/// The refusal of `pattern`, if any: the first construct that scans a long run inside one
/// counted step ([`LoadErrorKind::UnboundedScan`]), or the first syntax the check does not
/// model ([`LoadErrorKind::UncheckedSyntax`]).
pub(crate) fn scan_refusal(pattern: &str) -> Option<LoadErrorKind> {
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
        if let Some(end) = trivia_end(bytes, i) {
            i = end;
            continue;
        }
        match bytes[i] {
            b'\\' => {
                if bytes.get(i + 1) == Some(&b'Q') {
                    // An empty `\Q\E` is trivia, so this quote holds an item.
                    let end = find(bytes, i + 2, b"\\E").unwrap_or(bytes.len());
                    atom = Atom::Item { wide: false };
                    i = (end + 2).min(bytes.len());
                    continue;
                }
                let (escape, end) = read_escape(bytes, i);
                i = end;
                match escape {
                    Escape::Item { wide } => atom = Atom::Item { wide },
                    Escape::Unchecked(syntax) => return Some(unchecked(syntax, at)),
                }
            }
            b'[' => {
                i = skip_class(bytes, i);
                atom = Atom::Item { wide: false };
            }
            b'(' => {
                let (paren, after) = read_paren(bytes, i);
                i = after;
                match paren {
                    Paren::Group(kind) => {
                        stack.push(Open {
                            kind,
                            offset: at,
                            holds: false,
                        });
                        atom = Atom::None;
                    }
                    Paren::Item { wide } => atom = Atom::Item { wide },
                    Paren::Verb => atom = Atom::None,
                    Paren::Trivia => {}
                    Paren::Unchecked(syntax) => return Some(unchecked(syntax, at)),
                }
            }
            b')' => {
                i += 1;
                match close_group(&mut stack) {
                    Ok(closed) => atom = closed,
                    Err(refusal) => return Some(refusal),
                }
            }
            b'|' | b'^' | b'$' => {
                i += 1;
                atom = Atom::None;
            }
            b'*' | b'+' | b'?' | b'{' => {
                if let Some((max, after)) = quantifier(bytes, i) {
                    // PCRE2 skips trivia between a quantifier and its `+` or `?`.
                    let suffix = skip_trivia(bytes, after);
                    let possessive = bytes.get(suffix) == Some(&b'+');
                    let lazy = bytes.get(suffix) == Some(&b'?');
                    i = if possessive || lazy {
                        suffix + 1
                    } else {
                        after
                    };
                    let wide = matches!(atom, Atom::Item { wide: true });
                    let long = max.is_none_or(|m| m > MAX_SHORT_REPEAT || (wide && m > 1));
                    if let Some(refusal) = repeat(&mut stack, atom, at, long, possessive, lazy) {
                        return Some(refusal);
                    }
                    atom = Atom::None;
                } else {
                    i += 1;
                    atom = Atom::Item { wide: false };
                }
            }
            _ => {
                i += utf8_len(bytes[i]);
                atom = Atom::Item { wide: false };
            }
        }
    }
    None
}

/// Close the innermost open group: a refusal when it is an atomic group or a lookaround that
/// holds a long repeat of one item, and otherwise the atom it leaves for a quantifier. A `)`
/// with no open group leaves nothing.
fn close_group(stack: &mut Vec<Open>) -> Result<Atom, LoadErrorKind> {
    if stack.len() < 2 {
        return Ok(Atom::None);
    }
    let Some(open) = stack.pop() else {
        return Ok(Atom::None);
    };
    if open.holds {
        match open.kind {
            Group::Atomic => return Err(scan(ScanConstruct::Atomic, open.offset)),
            Group::Lookaround => return Err(scan(ScanConstruct::Lookaround, open.offset)),
            Group::Plain => {}
        }
        // A group hands what it holds to the group around it.
        if let Some(top) = stack.last_mut() {
            top.holds = true;
        }
    }
    Ok(Atom::Group { holds: open.holds })
}

const fn scan(construct: ScanConstruct, offset: usize) -> LoadErrorKind {
    LoadErrorKind::UnboundedScan { construct, offset }
}

const fn unchecked(syntax: UncheckedSyntax, offset: usize) -> LoadErrorKind {
    LoadErrorKind::UncheckedSyntax { syntax, offset }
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
) -> Option<LoadErrorKind> {
    match atom {
        Atom::Item { .. } if long && possessive => Some(scan(ScanConstruct::Possessive, at)),
        Atom::Item { .. } if long && !lazy => {
            if let Some(top) = stack.last_mut() {
                top.holds = true;
            }
            None
        }
        Atom::Group { holds: true } if possessive => Some(scan(ScanConstruct::Possessive, at)),
        _ => None,
    }
}

/// The offset after the token at `i` when PCRE2 skips it: a `(?#…)` comment, an option
/// setting such as `(?i)`, an empty `\Q\E` or a lone `\E`.
fn trivia_end(bytes: &[u8], i: usize) -> Option<usize> {
    let rest = &bytes[i..];
    if rest.starts_with(b"\\Q\\E") {
        return Some(i + 4);
    }
    if rest.starts_with(b"\\E") {
        return Some(i + 2);
    }
    if rest.first() == Some(&b'(')
        && let (Paren::Trivia, end) = read_paren(bytes, i)
    {
        return Some(end);
    }
    None
}

/// The offset after the trivia, if any, that starts at `i`.
fn skip_trivia(bytes: &[u8], mut i: usize) -> usize {
    while let Some(end) = trivia_end(bytes, i) {
        i = end;
    }
    i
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

/// The offset after the first `)` at or after `from`.
fn after_close(bytes: &[u8], from: usize) -> usize {
    find(bytes, from, b")").map_or(bytes.len(), |p| p + 1)
}

/// The offset after the digits, if any, that start at `j`.
fn digits_end(bytes: &[u8], mut j: usize) -> usize {
    while bytes.get(j).is_some_and(u8::is_ascii_digit) {
        j += 1;
    }
    j
}

/// Read the escape at `i`: what it is and the offset after it. `\X`, `\1` to `\9`, `\g1`,
/// `\g{…}` and `\k…` match a run of any length; `\g<…>` and `\g'…'` call a group. `\12`,
/// or any other escape of two or more digits that does not start with `0`, is a backreference
/// or an octal character by how many groups the whole pattern has, so it is refused.
fn read_escape(bytes: &[u8], i: usize) -> (Escape, usize) {
    let end = skip_escape(bytes, i);
    match bytes.get(i + 1) {
        Some(b'g') => match bytes.get(i + 2) {
            Some(b'<' | b'\'') => (Escape::Unchecked(UncheckedSyntax::Call), end),
            Some(b'{') => (Escape::Item { wide: true }, end),
            Some(b'+' | b'-') => (Escape::Item { wide: true }, digits_end(bytes, i + 3)),
            _ => (Escape::Item { wide: true }, digits_end(bytes, i + 2)),
        },
        Some(b'1'..=b'9') if bytes.get(i + 2).is_some_and(u8::is_ascii_digit) => (
            Escape::Unchecked(UncheckedSyntax::NumericEscape),
            digits_end(bytes, i + 2),
        ),
        Some(b'1'..=b'9') => (Escape::Item { wide: true }, i + 2),
        Some(b'k' | b'X') => (Escape::Item { wide: true }, end),
        _ => (Escape::Item { wide: false }, end),
    }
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

/// The offset after the escape at `i` inside a class. Only `\x`, `\o`, `\p`, `\P` and `\N`
/// take a braced argument there; `\k` and `\g` are one character, and `\c` takes the next.
fn skip_class_escape(bytes: &[u8], i: usize) -> usize {
    let Some(&letter) = bytes.get(i + 1) else {
        return bytes.len();
    };
    let end = i + 1 + utf8_len(letter);
    match bytes.get(end) {
        Some(b'{') if matches!(letter, b'x' | b'o' | b'p' | b'P' | b'N') => {
            find(bytes, end + 1, b"}").map_or(bytes.len(), |p| p + 1)
        }
        _ if letter == b'c' => (end + 1).min(bytes.len()),
        _ => end,
    }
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
                    j = skip_class_escape(bytes, j);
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

/// The letters of an option setting such as `(?i)`, `(?^s)` or `(?-m:…)`.
const OPTION_LETTERS: &[u8] = b"aiJmnrsUxDPSTW^-";

/// The refusal for option letters that turn on `x` or `U`, which the check does not model.
/// Turning them off after a `-` is the default and changes nothing.
fn option_refusal(letters: &[u8]) -> Option<UncheckedSyntax> {
    let set = letters.split(|b| *b == b'-').next().unwrap_or_default();
    if set.contains(&b'x') {
        Some(UncheckedSyntax::Extended)
    } else if set.contains(&b'U') {
        Some(UncheckedSyntax::Ungreedy)
    } else {
        None
    }
}

/// Read the `(` at `i`: what it starts and the offset after what it read.
fn read_paren(bytes: &[u8], i: usize) -> (Paren, usize) {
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
                return (Paren::Group(Group::Atomic), after);
            }
            if LOOKAROUND_VERBS.contains(&name) {
                return (Paren::Group(Group::Lookaround), after);
            }
            if GROUP_VERBS.contains(&name) {
                return (Paren::Group(Group::Plain), after);
            }
        }
        // Any other verb, such as `(*SKIP)` or `(*MARK:name)`, ends at its `)`.
        return (Paren::Verb, after_close(bytes, i));
    }
    if rest.first() != Some(&b'?') {
        return (Paren::Group(Group::Plain), i + 1);
    }
    let call = (
        Paren::Unchecked(UncheckedSyntax::Call),
        after_close(bytes, i),
    );
    match rest.get(1) {
        Some(b'#') => (Paren::Trivia, after_close(bytes, i)),
        Some(b'=' | b'!' | b'*') => (Paren::Group(Group::Lookaround), i + 3),
        Some(b'>') => (Paren::Group(Group::Atomic), i + 3),
        Some(b'<') if matches!(rest.get(2), Some(b'=' | b'!' | b'*')) => {
            (Paren::Group(Group::Lookaround), i + 4)
        }
        // `(?(` opens a conditional; its condition is the next `(`, read as its own group.
        Some(b'(') => (Paren::Group(Group::Plain), i + 2),
        Some(b'[') => (
            Paren::Unchecked(UncheckedSyntax::ExtendedClass),
            bytes.len(),
        ),
        Some(b'R' | b'&' | b'0'..=b'9') => call,
        Some(b'+' | b'-') if rest.get(2).is_some_and(u8::is_ascii_digit) => call,
        Some(b'P') => match rest.get(2) {
            Some(b'>') => call,
            Some(b'=') => (Paren::Item { wide: true }, after_close(bytes, i)),
            // `(?P<name>`.
            _ => (Paren::Group(Group::Plain), close_name(bytes, i + 3, b'>')),
        },
        Some(b'<') => (Paren::Group(Group::Plain), close_name(bytes, i + 3, b'>')),
        Some(b'\'') => (Paren::Group(Group::Plain), close_name(bytes, i + 3, b'\'')),
        Some(b'|') => (Paren::Group(Group::Plain), i + 3),
        // A callout; no callout function is set, so it matches nothing.
        Some(b'C') => (Paren::Verb, callout_end(bytes, i + 3)),
        _ => {
            // `(?i)` sets options and `(?i:` and `(?:` open a group.
            let letters = rest[1..]
                .iter()
                .take_while(|b| OPTION_LETTERS.contains(b))
                .count();
            let end = i + 2 + letters;
            let refusal = option_refusal(&bytes[i + 2..end]);
            match (bytes.get(end), refusal) {
                (Some(b')' | b':'), Some(syntax)) => (Paren::Unchecked(syntax), end + 1),
                (Some(b')'), None) => (Paren::Trivia, end + 1),
                (Some(b':'), None) => (Paren::Group(Group::Plain), end + 1),
                _ => (Paren::Group(Group::Plain), i + 2),
            }
        }
    }
}

/// The offset after the callout whose argument starts at `j`, after `(?C`. A string argument
/// opens with one of `` ` ' " ^ % # $ { `` and closes with the same character, or `}` for `{`;
/// a doubled closing character is part of the string, and the string may hold a `)`.
fn callout_end(bytes: &[u8], j: usize) -> usize {
    let closing = match bytes.get(j) {
        Some(b'{') => b'}',
        Some(&open) if b"`'\"^%#$".contains(&open) => open,
        _ => return after_close(bytes, j),
    };
    let mut k = j + 1;
    while let Some(p) = find(bytes, k, &[closing]) {
        if bytes.get(p + 1) == Some(&closing) {
            k = p + 2;
        } else {
            return after_close(bytes, p + 1);
        }
    }
    bytes.len()
}

/// The offset after the `closing` that ends a group name starting at `from`.
fn close_name(bytes: &[u8], from: usize, closing: u8) -> usize {
    find(bytes, from, &[closing]).map_or(bytes.len(), |p| p + 1)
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
    #[case::grapheme(r"(?=\X{2})", ScanConstruct::Lookaround, 0)]
    #[case::backreference(r"(a)(?>\1{2,9})", ScanConstruct::Atomic, 3)]
    #[case::named_backreference(r"(?<n>a)(?=(?P=n)*)", ScanConstruct::Lookaround, 7)]
    #[case::comment_before_possessive(r"a*(?#c)+", ScanConstruct::Possessive, 1)]
    #[case::option_before_quantifier(r"(?=a(?i)*)", ScanConstruct::Lookaround, 0)]
    #[case::empty_quote_before_possessive(r"a*\Q\E+", ScanConstruct::Possessive, 1)]
    #[case::class_k_angle(r"(?=[\k<][a-z]*)>", ScanConstruct::Lookaround, 0)]
    #[case::class_k_quote(r"(?=[\k'][a-z]*)'", ScanConstruct::Lookaround, 0)]
    #[case::class_g_brace(r"(?=[\g{][a-z]*)}", ScanConstruct::Lookaround, 0)]
    #[case::after_string_callout(r#"(?C"x")(?=a*)"#, ScanConstruct::Lookaround, 7)]
    fn a_long_repeat_that_is_never_given_back_is_found(
        #[case] pattern: &str,
        #[case] construct: ScanConstruct,
        #[case] offset: usize,
    ) {
        assert_eq!(
            scan_refusal(pattern),
            Some(LoadErrorKind::UnboundedScan { construct, offset })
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
    #[case::comment(r"(?#(?=a*)b")]
    #[case::option_setting(r"(?i)a*")]
    #[case::verb(r"(*NO_AUTO_POSSESS)(*MARK:a*)b+")]
    #[case::quoted_repeat_after_lookahead(r"(?=\Qa*\E)b")]
    #[case::named_group(r"(?<word>\w+)(?P<n>\d+)")]
    #[case::repeat_after_lookahead(r"(?=a)\w+")]
    #[case::escaped_paren(r"\((?=x)\w*")]
    #[case::grapheme_once(r"(?=\X?)")]
    #[case::option_unset(r"(?-xU)a*")]
    #[case::callout_double_quote(r#"(?C")(?x)")a*"#)]
    #[case::callout_brace(r"(?C{)(?x)})a*")]
    #[case::callout_doubled_delimiter(r"(?C'it'')(?x)')a*")]
    #[case::callout_backtick(r"(?C`)(?U)`)a*")]
    #[case::callout_number(r"(?C1)a*")]
    #[case::octal_leading_zero(r"(?=\012{2})")]
    #[case::octal_in_class(r"(?=[\123]{2})")]
    #[case::conditional_reference(r"(a)?(?(1)b|c)")]
    fn a_repeat_given_back_step_by_step_is_allowed(#[case] pattern: &str) {
        assert_eq!(scan_refusal(pattern), None, "{pattern:?}");
    }

    #[rstest]
    #[case::extended(r"a(?x)b", UncheckedSyntax::Extended, 1)]
    #[case::extended_more(r"(?^xx:a)", UncheckedSyntax::Extended, 0)]
    #[case::ungreedy_scoped(r"(?i)(?sU:a*?)", UncheckedSyntax::Ungreedy, 4)]
    #[case::numbered_call(r"(a)(?1)", UncheckedSyntax::Call, 3)]
    #[case::relative_call(r"(a)(?-1)", UncheckedSyntax::Call, 3)]
    #[case::forward_call(r"(?+1)(a)", UncheckedSyntax::Call, 0)]
    #[case::recursion(r"a(?R)?", UncheckedSyntax::Call, 1)]
    #[case::whole_pattern_call(r"a(?0)?", UncheckedSyntax::Call, 1)]
    #[case::named_call(r"(?<n>a)(?&n)", UncheckedSyntax::Call, 7)]
    #[case::python_call(r"(?P<n>a)(?P>n)", UncheckedSyntax::Call, 8)]
    #[case::oniguruma_call(r"(a)\g<1>", UncheckedSyntax::Call, 3)]
    #[case::oniguruma_quote_call(r"(a)\g'-1'", UncheckedSyntax::Call, 3)]
    #[case::extended_class(r"(?=(?[ [a-z] - [aeiou] ])*)", UncheckedSyntax::ExtendedClass, 3)]
    #[case::extended_class_alone(r"(?[\p{L}])", UncheckedSyntax::ExtendedClass, 0)]
    #[case::extended_class_k(r"(?[[\k]])+", UncheckedSyntax::ExtendedClass, 0)]
    #[case::extended_class_k_angle(r"(?=(?[[\k<]])[a-z]*)>", UncheckedSyntax::ExtendedClass, 3)]
    #[case::two_digit_escape(r"(?=\12{2})", UncheckedSyntax::NumericEscape, 3)]
    #[case::three_digit_escape(r"(?=\123{2})", UncheckedSyntax::NumericEscape, 3)]
    #[case::eight_led_escape(r"\81", UncheckedSyntax::NumericEscape, 0)]
    fn syntax_the_check_does_not_model_is_refused(
        #[case] pattern: &str,
        #[case] syntax: UncheckedSyntax,
        #[case] offset: usize,
    ) {
        assert_eq!(
            scan_refusal(pattern),
            Some(LoadErrorKind::UncheckedSyntax { syntax, offset })
        );
    }
}
