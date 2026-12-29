//! A Rust reader that takes, at each byte of code, the decision `rustc_lexer` takes.
//!
//! The table-driven lexer ([`crate::lexer`]) reads Rust well enough to lint it, but a fix needs
//! more: the check that reads a fixed file again uses the same reader, so a form the reader
//! gets wrong is never caught. This reader follows `rustc_lexer` token by token: whitespace is
//! `Pattern_White_Space`, a `//` comment ends at a LF only, block comments nest, a `'` opens a
//! lifetime or a char literal as `lifetime_or_char` decides, a literal takes an identifier
//! suffix, a raw string ends at a `"` and its count of `#`, a number ends where
//! `rustc_lexer` ends it (so `1e+r` is a number with the suffix `r`), a leading `#!` is a
//! shebang unless the first token after it, past whitespace and plain comments, is a `[`, and
//! a `---` that only whitespace comes before, after any shebang, opens a Cargo script's
//! frontmatter, which is code. A line ends at a lone CR too, as in the other readers; a file
//! with one never reads cleanly.
//!
//! Where that decision needs a Unicode table this crate does not carry (whether a non-ASCII
//! character in code starts or continues an identifier), or where `rustc` reports an error
//! (a literal, block comment or frontmatter that does not close, an unknown literal prefix,
//! the guarded string prefix `#"` or `##` that edition 2024 reserves, a raw string with a bad
//! delimiter), the scan is unsure: the comments it returns are its best reading, and
//! [`crate::reads_cleanly`] is false, so no fix edits the file. Every other byte of code is
//! read as `rustc` reads it, so the comments of a file it is sure of are the comments `rustc`
//! sees.
//!
//! It also groups doc comments as `rustdoc` joins them ([`docs`]): the doc comments and
//! attributes of one item make one doc text, whatever plain comments and whitespace lie
//! between them.

use std::ops::Range;

use crate::lexer::{OverBudget, Scan};

/// The doc style of a comment, as `rustc_lexer` reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Doc {
    /// A plain comment.
    None,
    /// `///` or `/**`: it documents the item that follows.
    Outer,
    /// `//!` or `/*!`: it documents the item that holds it.
    Inner,
}

/// What a token is, to the extent a comment reader needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Whitespace,
    Shebang,
    /// A Cargo script's frontmatter, its `---` lines and the TOML between them.
    Frontmatter,
    Line(Doc),
    Block(Doc),
    /// An identifier or keyword. `doc` marks the identifier `doc`.
    Ident {
        doc: bool,
    },
    /// A string, char, byte or number literal, or a lifetime.
    Literal,
    /// One ASCII punctuation character.
    Punct(u8),
}

#[derive(Debug, Clone)]
struct Token {
    kind: Kind,
    range: Range<usize>,
}

/// The tokens of a source, and whether any of them is one `rustc` might read otherwise.
struct Tokens {
    list: Vec<Token>,
    unsure: bool,
    steps: usize,
}

/// A position in the source that charges one step per byte it moves.
struct Cursor<'a> {
    text: &'a str,
    at: usize,
    steps: usize,
    max_steps: usize,
    unsure: bool,
}

impl<'a> Cursor<'a> {
    fn rest(&self) -> &'a str {
        self.text.get(self.at..).unwrap_or_default()
    }

    /// The `n`th character from here, counting from 0.
    fn nth(&self, n: usize) -> Option<char> {
        self.rest().chars().nth(n)
    }

    fn first(&self) -> Option<char> {
        self.nth(0)
    }

    fn second(&self) -> Option<char> {
        self.nth(1)
    }

    fn is_eof(&self) -> bool {
        self.at >= self.text.len()
    }

    /// Move past one character.
    fn bump(&mut self) -> Result<Option<char>, OverBudget> {
        let Some(c) = self.first() else {
            return Ok(None);
        };
        self.at += c.len_utf8();
        self.charge(1)?;
        Ok(Some(c))
    }

    fn charge(&mut self, n: usize) -> Result<(), OverBudget> {
        self.steps += n;
        if self.steps > self.max_steps {
            return Err(OverBudget { steps: self.steps });
        }
        Ok(())
    }

    /// Move past each character for which `keep` holds.
    fn eat_while(&mut self, keep: impl Fn(char) -> bool) -> Result<(), OverBudget> {
        while self.first().is_some_and(&keep) {
            self.bump()?;
        }
        Ok(())
    }

    /// Move past an identifier's continue characters. A non-ASCII character may or may not
    /// continue it, which this reader cannot tell, so it is taken and the scan is unsure.
    fn eat_id_continue(&mut self) -> Result<(), OverBudget> {
        while let Some(c) = self.first() {
            if c.is_ascii_alphanumeric() || c == '_' {
                self.bump()?;
            } else if !c.is_ascii() && !is_whitespace(c) {
                self.unsure = true;
                self.bump()?;
            } else {
                break;
            }
        }
        Ok(())
    }

    /// Whether `c` starts an identifier. A non-ASCII character that is not whitespace may,
    /// which this reader cannot tell: it reads one as a start and the scan is unsure.
    fn id_start(&mut self, c: Option<char>) -> bool {
        match c {
            Some(c) if c.is_ascii() => c.is_ascii_alphabetic() || c == '_',
            Some(c) if !is_whitespace(c) => {
                self.unsure = true;
                true
            }
            _ => false,
        }
    }
}

/// Whether `c` is `Pattern_White_Space`, the whitespace of `rustc_lexer`.
fn is_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\u{b}'
            | '\u{c}'
            | '\r'
            | ' '
            | '\u{85}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{2028}'
            | '\u{2029}'
    )
}

/// Whether `c` is horizontal whitespace to `rustc_lexer`: a tab or a space.
fn is_horizontal_whitespace(c: char) -> bool {
    matches!(c, ' ' | '\t')
}

/// Scan `source` for comments as `rustc` reads them, within `max_steps` steps. The shebang
/// line is a comment of the scan, so a lint reads its text; [`docs`] holds it from fixes.
pub(crate) fn scan(source: &str, max_steps: usize) -> Result<Scan, OverBudget> {
    let tokens = tokenize(source, max_steps)?;
    let comments = tokens
        .list
        .iter()
        .filter(|t| matches!(t.kind, Kind::Shebang | Kind::Line(_) | Kind::Block(_)))
        .map(|t| t.range.clone())
        .collect();
    Ok(Scan {
        comments,
        strings: Vec::new(),
        steps: tokens.steps,
        open: tokens.unsure,
    })
}

fn tokenize(source: &str, max_steps: usize) -> Result<Tokens, OverBudget> {
    let mut c = Cursor {
        text: source,
        at: 0,
        steps: 0,
        max_steps,
        unsure: false,
    };
    let mut tokens = Vec::new();
    // `rustc` drops a byte order mark before it reads the file.
    if source.starts_with('\u{feff}') {
        c.bump()?;
    }
    if c.rest().starts_with("#!") && !attribute_follows(&mut c)? {
        let start = c.at;
        let end = c
            .rest()
            .find(['\n', '\r'])
            .map_or(source.len(), |at| start + at);
        c.charge(end - start)?;
        c.at = end;
        tokens.push(Token {
            kind: Kind::Shebang,
            range: start..end,
        });
    }
    // A Cargo script's frontmatter may come next, past whitespace only.
    let blank = c.at;
    c.eat_while(is_whitespace)?;
    if c.at > blank {
        tokens.push(Token {
            kind: Kind::Whitespace,
            range: blank..c.at,
        });
    }
    if c.rest().starts_with("---") {
        // `rustc` reports a frontmatter whose line does not start with it.
        c.unsure |= c.at > blank && !source.get(blank..c.at).is_some_and(|w| w.ends_with('\n'));
        let start = c.at;
        frontmatter(&mut c)?;
        tokens.push(Token {
            kind: Kind::Frontmatter,
            range: start..c.at,
        });
    }
    while !c.is_eof() {
        let start = c.at;
        let kind = token(&mut c)?;
        tokens.push(Token {
            kind,
            range: start..c.at,
        });
    }
    Ok(Tokens {
        list: tokens,
        unsure: c.unsure,
        steps: c.steps,
    })
}

/// Whether the `#!` at the cursor opens an inner attribute: the first token after it, past
/// whitespace and comments that are not doc comments, is a `[`, as `strip_shebang` reads it.
/// The cursor does not move; the lookahead is charged to the budget.
fn attribute_follows(c: &mut Cursor<'_>) -> Result<bool, OverBudget> {
    let at = c.at;
    c.at += 2;
    let opens = loop {
        let start = c.at;
        let Some(first) = c.first() else {
            break false;
        };
        if first == '[' {
            break true;
        }
        let trivia = match (first, c.second()) {
            (w, _) if is_whitespace(w) => {
                c.eat_while(is_whitespace)?;
                true
            }
            ('/', Some('/')) => line_comment(c, false)? == Kind::Line(Doc::None),
            ('/', Some('*')) => block_comment(c)? == Kind::Block(Doc::None),
            _ => false,
        };
        if !trivia || c.at == start {
            break false;
        }
    };
    c.at = at;
    Ok(opens)
}

/// A Cargo script's frontmatter at the cursor, which is at a `---`, as
/// `rustc_lexer::Cursor::frontmatter` reads it: the opening run of `-`, an infostring, and
/// the body up to the first line that starts with as many `-`, then the rest of that line.
/// Only a source with no such line is recovered, as [`frontmatter_body`] finds it. An
/// infostring that is not one name, or a recovered frontmatter, is an error `rustc`
/// reports, so it makes the scan unsure.
fn frontmatter(c: &mut Cursor<'_>) -> Result<(), OverBudget> {
    let open = c.at;
    c.eat_while(|ch| ch == '-')?;
    let dashes = c.at - open;
    c.eat_while(is_horizontal_whitespace)?;
    let first = c.first();
    if c.id_start(first) {
        c.bump()?;
        loop {
            c.eat_id_continue()?;
            if !matches!(c.first(), Some('-' | '.')) {
                break;
            }
            c.bump()?;
        }
    }
    c.eat_while(is_horizontal_whitespace)?;
    // `rustc` turns each CRLF into a LF before it lexes.
    c.unsure |= !(c.rest().starts_with('\n') || c.rest().starts_with("\r\n"));
    c.at += frontmatter_body(c, dashes)?;
    c.eat_while(|ch| ch != '\n')
}

/// The length of the frontmatter body at the cursor, through its closing fence of `dashes`
/// `-`. With no such fence, which makes the scan unsure, it is the length to where
/// `rustc_lexer` recovers, else the whole body. One pass looks for both and charges the
/// budget for each byte it reads, so a recovery pays for the search past it.
fn frontmatter_body(c: &mut Cursor<'_>, dashes: usize) -> Result<usize, OverBudget> {
    let body = c.rest();
    let mut recovery = Recovery::default();
    let mut start = 0;
    while start < body.len() {
        let rest = body.get(start..).unwrap_or_default();
        // The first line is the rest of the opening one, so no fence starts it. The probe reads
        // only within the budget left, and pays for the `-` it matched and the byte that ended
        // the match.
        if start > 0 {
            let room = c.max_steps.saturating_sub(c.steps);
            let matched = rest
                .bytes()
                .take(dashes.min(room))
                .take_while(|&byte| byte == b'-')
                .count();
            if matched == dashes {
                c.charge(dashes)?;
                return Ok(start + dashes);
            }
            c.charge(matched + 1)?;
        }
        // Look for the line end only within the budget left: a longer line fails its charge.
        let room = c.max_steps.saturating_sub(c.steps);
        let len = rest
            .bytes()
            .take(room)
            .position(|byte| byte == b'\n')
            .map_or(rest.len(), |at| at + 1);
        c.charge(len)?;
        recovery.read_line(c, start, rest.get(..len).unwrap_or_default())?;
        start += len;
    }
    c.unsure = true;
    Ok(recovery.offset().unwrap_or(body.len()))
}

/// The first place of each kind where `rustc_lexer` may recover in a frontmatter body with
/// no closing fence, in its order of preference: a shorter fence, a line it takes for Rust,
/// and a `---` that only tabs and spaces come before on its line.
#[derive(Default)]
struct Recovery {
    shorter_fence: Option<usize>,
    /// One for each of `use `, `//!` and `#![`, which `rustc_lexer` prefers in that order.
    rust_line: [Option<usize>; 3],
    indented_fence: Option<usize>,
}

impl Recovery {
    /// Note what `line`, which starts at `start` of the body, offers. The search reads the line
    /// again, and pays the budget before it reads: the whole line while an indented fence is
    /// still sought, else the few bytes that the prefix checks read.
    fn read_line(
        &mut self,
        c: &mut Cursor<'_>,
        start: usize,
        line: &str,
    ) -> Result<(), OverBudget> {
        // The first line is the rest of the opening one, so no Rust line starts it.
        let prefixes = start > 0;
        c.charge(if self.indented_fence.is_none() {
            line.len()
        } else if prefixes {
            line.len().min("use ".len())
        } else {
            0
        })?;
        if prefixes {
            if line.starts_with("---") {
                self.shorter_fence.get_or_insert(start);
            }
            for (prefix, found) in ["use ", "//!", "#!["].iter().zip(&mut self.rust_line) {
                if line.starts_with(prefix) {
                    // `rustc_lexer` stops before the line end that comes before the line.
                    found.get_or_insert(start - 1);
                }
            }
        }
        if self.indented_fence.is_none() {
            self.indented_fence = indented_fence(c, line)?.map(|at| start + at);
        }
        Ok(())
    }

    fn offset(&self) -> Option<usize> {
        self.shorter_fence
            .or_else(|| self.rust_line.into_iter().flatten().next())
            .or(self.indented_fence)
    }
}

/// The first `---` in `line` that only tabs and spaces come before, where each search, as in
/// `rustc_lexer`, starts after the last `---` found and reads the text from there.
///
/// The caller pays for the search for each `---`, which reads `line` once. The check of the
/// text before a `---` reads that text again, and pays here before it reads.
fn indented_fence(c: &mut Cursor<'_>, line: &str) -> Result<Option<usize>, OverBudget> {
    let mut from = 0;
    while let Some((before, _)) = line.get(from..).and_then(|rest| rest.split_once("---")) {
        c.charge(before.len())?;
        if before.chars().all(is_horizontal_whitespace) {
            return Ok(Some(from + before.len()));
        }
        from += before.len() + "---".len();
    }
    Ok(None)
}

/// Read one token at the cursor, which is not at the end, and return its kind.
fn token(c: &mut Cursor<'_>) -> Result<Kind, OverBudget> {
    let Some(first) = c.first() else {
        return Ok(Kind::Whitespace);
    };
    let second = c.second();
    let kind = match first {
        w if is_whitespace(w) => {
            c.eat_while(is_whitespace)?;
            Kind::Whitespace
        }
        '/' if second == Some('/') => line_comment(c, true)?,
        '/' if second == Some('*') => block_comment(c)?,
        'r' | 'b' | 'c' => match prefixed(c, first, second)? {
            Some(kind) => kind,
            None => ident(c)?,
        },
        '0'..='9' => {
            number(c, first)?;
            suffix(c)?;
            Kind::Literal
        }
        '\'' => {
            c.bump()?;
            lifetime_or_char(c)?
        }
        '"' => {
            c.bump()?;
            let terminated = double_quoted(c)?;
            literal_end(c, terminated)?
        }
        '#' => {
            // `#"` and `##` are the guarded string prefix of `rustc_lexer`: an error in
            // edition 2024, and a lone `#` before it, which the reader cannot tell apart.
            c.unsure |= matches!(second, Some('#' | '"'));
            c.bump()?;
            Kind::Punct(b'#')
        }
        a if a.is_ascii() && !(a.is_ascii_alphabetic() || a == '_') => {
            c.bump()?;
            Kind::Punct(u8::try_from(a).unwrap_or(b'?'))
        }
        _ => ident(c)?,
    };
    Ok(kind)
}

/// The token that the letter `first` (`r`, `b` or `c`), then `second`, opens when it is a
/// raw identifier or a literal with a prefix. `None`, with the cursor unmoved, when it opens
/// a name.
fn prefixed(
    c: &mut Cursor<'_>,
    first: char,
    second: Option<char>,
) -> Result<Option<Kind>, OverBudget> {
    let third = c.nth(2);
    let kind = match (first, second) {
        ('r', Some('#')) if c.id_start(third) => {
            // A raw identifier, `r#name`.
            c.bump()?;
            c.bump()?;
            c.bump()?;
            c.eat_id_continue()?;
            Kind::Ident { doc: false }
        }
        ('r', Some('#' | '"')) => {
            c.bump()?;
            raw_string(c)?
        }
        ('b' | 'c', Some('r')) if matches!(third, Some('#' | '"')) => {
            c.bump()?;
            c.bump()?;
            raw_string(c)?
        }
        ('b', Some('\'')) => {
            c.bump()?;
            c.bump()?;
            let terminated = single_quoted(c)?;
            literal_end(c, terminated)?
        }
        ('b' | 'c', Some('"')) => {
            c.bump()?;
            c.bump()?;
            let terminated = double_quoted(c)?;
            literal_end(c, terminated)?
        }
        _ => return Ok(None),
    };
    Ok(Some(kind))
}

/// An identifier, or a name before a literal, which `rustc` reads as an unknown prefix.
fn ident(c: &mut Cursor<'_>) -> Result<Kind, OverBudget> {
    let start = c.at;
    let first = c.first();
    if !c.id_start(first) {
        // Not reached: every other character is whitespace or punctuation.
        c.unsure = true;
    }
    c.bump()?;
    c.eat_id_continue()?;
    // `name"..."`, `name'x'` and `name#` are reserved prefixes, an error since edition 2021.
    if matches!(c.first(), Some('#' | '"' | '\'')) {
        c.unsure = true;
    }
    let doc = c.text.get(start..c.at) == Some("doc");
    Ok(Kind::Ident { doc })
}

/// A `//` comment: it ends at the next LF, which it does not hold. With `cr_ends`, a CR ends
/// it too, as the other readers of this crate end a line at a lone CR. `rustc` keeps a lone CR
/// inside a comment, but a file with one never reads cleanly ([`crate::reads_cleanly`]), so no
/// fix depends on where such a comment ends.
fn line_comment(c: &mut Cursor<'_>, cr_ends: bool) -> Result<Kind, OverBudget> {
    c.bump()?;
    c.bump()?;
    let doc = match (c.first(), c.second()) {
        (Some('!'), _) => Doc::Inner,
        (Some('/'), second) if second != Some('/') => Doc::Outer,
        _ => Doc::None,
    };
    c.eat_while(|ch| ch != '\n' && !(cr_ends && ch == '\r'))?;
    Ok(Kind::Line(doc))
}

/// A `/* */` comment, which nests. One that does not close makes the scan unsure.
fn block_comment(c: &mut Cursor<'_>) -> Result<Kind, OverBudget> {
    c.bump()?;
    c.bump()?;
    let doc = match (c.first(), c.second()) {
        (Some('!'), _) => Doc::Inner,
        (Some('*'), second) if !matches!(second, Some('*' | '/')) => Doc::Outer,
        _ => Doc::None,
    };
    let mut depth = 1_usize;
    while depth > 0 {
        let Some(ch) = c.bump()? else {
            c.unsure = true;
            break;
        };
        match (ch, c.first()) {
            ('/', Some('*')) => {
                c.bump()?;
                depth += 1;
            }
            ('*', Some('/')) => {
                c.bump()?;
                depth -= 1;
            }
            _ => {}
        }
    }
    Ok(Kind::Block(doc))
}

/// The end of a literal: one that does not close makes the scan unsure, and one that does
/// takes an identifier suffix, as `eat_literal_suffix` does.
fn literal_end(c: &mut Cursor<'_>, terminated: bool) -> Result<Kind, OverBudget> {
    if terminated {
        suffix(c)?;
    } else {
        c.unsure = true;
    }
    Ok(Kind::Literal)
}

fn suffix(c: &mut Cursor<'_>) -> Result<(), OverBudget> {
    let first = c.first();
    if c.id_start(first) {
        c.bump()?;
        c.eat_id_continue()?;
    }
    Ok(())
}

/// The body of a `"` string after its opening quote. Whether it closes.
fn double_quoted(c: &mut Cursor<'_>) -> Result<bool, OverBudget> {
    while let Some(ch) = c.bump()? {
        match ch {
            '"' => return Ok(true),
            '\\' if matches!(c.first(), Some('\\' | '"')) => {
                c.bump()?;
            }
            _ => {}
        }
    }
    Ok(false)
}

/// The body of a `'` literal after its opening quote, as `single_quoted_string` reads it.
/// Whether it closes.
fn single_quoted(c: &mut Cursor<'_>) -> Result<bool, OverBudget> {
    if c.second() == Some('\'') && c.first() != Some('\\') {
        c.bump()?;
        c.bump()?;
        return Ok(true);
    }
    loop {
        match c.first() {
            Some('\'') => {
                c.bump()?;
                return Ok(true);
            }
            Some('/') | None => return Ok(false),
            Some('\n') if c.second() != Some('\'') => return Ok(false),
            Some('\\') => {
                c.bump()?;
                c.bump()?;
            }
            Some(_) => {
                c.bump()?;
            }
        }
    }
}

/// A `'` at the cursor's back: a lifetime or a char literal, as `lifetime_or_char` decides.
fn lifetime_or_char(c: &mut Cursor<'_>) -> Result<Kind, OverBudget> {
    let first = c.first();
    let can_be_lifetime = c.second() != Some('\'')
        && (first.is_some_and(|ch| ch.is_ascii_digit()) || c.id_start(first));
    if !can_be_lifetime {
        let terminated = single_quoted(c)?;
        return literal_end(c, terminated);
    }
    if first == Some('r') && c.second() == Some('#') && {
        let third = c.nth(2);
        c.id_start(third)
    } {
        // A raw lifetime, `'r#name`.
        c.bump()?;
        c.bump()?;
        c.bump()?;
        c.eat_id_continue()?;
        return Ok(Kind::Literal);
    }
    let number = first.is_some_and(|ch| ch.is_ascii_digit());
    c.bump()?;
    c.eat_id_continue()?;
    match c.first() {
        // `rustc` takes no suffix after a char literal of more than one character.
        Some('\'') => {
            c.bump()?;
            Ok(Kind::Literal)
        }
        Some('#') if !number => {
            c.unsure = true;
            Ok(Kind::Literal)
        }
        _ => {
            c.unsure |= number;
            Ok(Kind::Literal)
        }
    }
}

/// A number literal before its suffix, as `rustc_lexer::Cursor::number` reads it, from its
/// first digit `first`: a base prefix and digits, then a `.` that is not followed by a `.` or
/// a name and the digits after it, then an exponent whose sign it takes. Where it ends
/// matters: after `1e+`, a name is the suffix and a quote after it opens a plain string.
fn number(c: &mut Cursor<'_>, first: char) -> Result<(), OverBudget> {
    c.bump()?;
    if !integer_part(c, first)? {
        return Ok(());
    }
    match c.first() {
        Some('.') if c.second() != Some('.') && !name_start(c.second()) => {
            c.bump()?;
            if c.first().is_some_and(|ch| ch.is_ascii_digit()) {
                digits(c, |ch| ch.is_ascii_digit())?;
                exponent(c)?;
            }
        }
        _ => exponent(c)?,
    }
    Ok(())
}

/// The base prefix and digits of a number after its first digit `first`. Whether a fraction
/// or an exponent may follow: not after a lone `0` or a base prefix with no digits.
fn integer_part(c: &mut Cursor<'_>, first: char) -> Result<bool, OverBudget> {
    if first != '0' {
        digits(c, |ch| ch.is_ascii_digit())?;
        return Ok(true);
    }
    match c.first() {
        Some(base @ ('b' | 'o' | 'x')) => {
            c.bump()?;
            let hex = base == 'x';
            digits(c, |ch| {
                ch.is_ascii_digit() || (hex && ch.is_ascii_hexdigit())
            })
        }
        Some('0'..='9' | '_') => {
            digits(c, |ch| ch.is_ascii_digit())?;
            Ok(true)
        }
        Some('.' | 'e' | 'E') => Ok(true),
        _ => Ok(false),
    }
}

/// Whether `c` may start a name, as the `.` of a number reads it: a non-ASCII character that
/// is not whitespace may, so the reader reads it as one.
fn name_start(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || (!c.is_ascii() && !is_whitespace(c)))
}

/// The digits and `_` of a number, where `digit` says which characters are digits. Whether
/// there was a digit.
fn digits(c: &mut Cursor<'_>, digit: impl Fn(char) -> bool) -> Result<bool, OverBudget> {
    let mut any = false;
    while let Some(ch) = c.first() {
        match ch {
            '_' => {}
            d if digit(d) => any = true,
            _ => break,
        }
        c.bump()?;
    }
    Ok(any)
}

/// An exponent at the cursor, if one is there: an `e` or `E`, a sign, then decimal digits.
fn exponent(c: &mut Cursor<'_>) -> Result<(), OverBudget> {
    if !matches!(c.first(), Some('e' | 'E')) {
        return Ok(());
    }
    c.bump()?;
    if matches!(c.first(), Some('-' | '+')) {
        c.bump()?;
    }
    digits(c, |ch| ch.is_ascii_digit())?;
    Ok(())
}

/// A raw string after its prefix (`r`, `br` or `cr`): `#` marks, a `"`, and a body that ends
/// at a `"` and as many `#`. A bad opener or a body that does not close makes the scan unsure;
/// a bad opener takes the character in place of the `"`, as `rustc_lexer` does.
fn raw_string(c: &mut Cursor<'_>) -> Result<Kind, OverBudget> {
    let mut hashes = 0_usize;
    while c.first() == Some('#') {
        c.bump()?;
        hashes += 1;
    }
    if c.first() != Some('"') || hashes > 255 {
        c.unsure = true;
        if c.first() != Some('"') {
            c.bump()?;
            return Ok(Kind::Literal);
        }
    }
    c.bump()?;
    loop {
        let Some(at) = c.rest().find('"') else {
            let left = c.text.len() - c.at;
            c.charge(left)?;
            c.at = c.text.len();
            c.unsure = true;
            return Ok(Kind::Literal);
        };
        c.charge(at)?;
        c.at += at;
        c.bump()?;
        let mut closing = 0;
        while closing < hashes && c.first() == Some('#') {
            c.bump()?;
            closing += 1;
        }
        if closing == hashes {
            suffix(c)?;
            return Ok(Kind::Literal);
        }
    }
}

/// The doc comments of a Rust file that a fix must read as `rustdoc` reads them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RustDocs {
    /// Comment byte ranges that a fix leaves alone whole: the shebang line, every doc comment
    /// of an item whose doc text also comes from a `doc` attribute (`#[doc = ...]`, or `doc =`
    /// inside `cfg_attr`), whose value this reader does not evaluate, every doc comment of an
    /// item with a block doc comment and a code fence, and every doc comment after an item
    /// whose code fences do not pair up, since `rustdoc` can join it with the next one.
    pub held: Vec<Range<usize>>,
    /// The doc texts made of line doc comments only (`///` or `//!`), one per item: for each
    /// line, the byte range of its text after the marker, up to the line end. `rustdoc` joins
    /// them with line breaks and reads the result as one Markdown text, so a code fence on one
    /// line opens a doc test on the lines after it.
    pub groups: Vec<Vec<Range<usize>>>,
}

/// An attribute or doc comment that is part of one item's doc text.
struct Member {
    style: Doc,
    /// The comment, when the member is a doc comment.
    comment: Option<Token>,
    /// An attribute that adds doc text.
    doc_attr: bool,
}

/// Group the doc comments of `source` as `rustdoc` joins them. See [`RustDocs`].
pub(crate) fn docs(source: &str, max_steps: usize) -> Result<RustDocs, OverBudget> {
    group(source, max_steps).map(|(docs, _)| docs)
}

/// [`docs`], and the steps it took: one per byte the tokens take and one per token the walk
/// visits.
fn group(source: &str, max_steps: usize) -> Result<(RustDocs, usize), OverBudget> {
    let tokens = tokenize(source, max_steps)?;
    let mut steps = Steps {
        taken: tokens.steps,
        max: max_steps,
    };
    let mut out = RustDocs::default();
    let mut members: Vec<Member> = Vec::new();
    let mut tainted = false;
    // The tokens that are neither whitespace nor plain comments.
    let significant: Vec<&Token> = tokens
        .list
        .iter()
        .filter(|t| {
            if t.kind == Kind::Shebang {
                out.held.push(t.range.clone());
            }
            !matches!(
                t.kind,
                Kind::Whitespace | Kind::Shebang | Kind::Line(Doc::None) | Kind::Block(Doc::None)
            )
        })
        .collect();
    let closes = closing_brackets(&significant, &mut steps)?;
    let mut at = 0;
    while let Some(token) = significant.get(at) {
        steps.charge(1)?;
        let member = match token.kind {
            Kind::Line(style) | Kind::Block(style) => {
                at += 1;
                Some(Member {
                    style,
                    comment: Some((*token).clone()),
                    doc_attr: false,
                })
            }
            Kind::Punct(b'#') => attribute(&significant, &closes, &mut at, &mut steps)?,
            _ => {
                at += 1;
                None
            }
        };
        match member {
            Some(m) if members.last().is_none_or(|last| last.style == m.style) => members.push(m),
            Some(m) => {
                close(
                    source,
                    &std::mem::take(&mut members),
                    &mut tainted,
                    &mut out,
                );
                members.push(m);
            }
            None => close(
                source,
                &std::mem::take(&mut members),
                &mut tainted,
                &mut out,
            ),
        }
    }
    close(source, &members, &mut tainted, &mut out);
    Ok((out, steps.taken))
}

/// The steps a walk has taken, and the most it may take.
struct Steps {
    taken: usize,
    max: usize,
}

impl Steps {
    fn charge(&mut self, n: usize) -> Result<(), OverBudget> {
        self.taken += n;
        if self.taken > self.max {
            return Err(OverBudget { steps: self.taken });
        }
        Ok(())
    }
}

/// For each of `tokens`, the index of the `]` that closes it when it is a `[` that closes,
/// found in one pass.
fn closing_brackets(
    tokens: &[&Token],
    steps: &mut Steps,
) -> Result<Vec<Option<usize>>, OverBudget> {
    let mut closes = vec![None; tokens.len()];
    let mut open = Vec::new();
    for (at, token) in tokens.iter().enumerate() {
        steps.charge(1)?;
        match token.kind {
            Kind::Punct(b'[') => open.push(at),
            Kind::Punct(b']') => {
                if let Some(start) = open.pop()
                    && let Some(close) = closes.get_mut(start)
                {
                    *close = Some(at);
                }
            }
            _ => {}
        }
    }
    Ok(closes)
}

/// The attribute that starts with the `#` at `at` in `tokens`, and move `at` past it. `None`,
/// with `at` past the `#`, when no `[` follows or its `]` never comes. `closes` is
/// [`closing_brackets`] of `tokens`.
fn attribute(
    tokens: &[&Token],
    closes: &[Option<usize>],
    at: &mut usize,
    steps: &mut Steps,
) -> Result<Option<Member>, OverBudget> {
    let start = *at;
    *at += 1;
    let style = if tokens.get(*at).map(|t| t.kind) == Some(Kind::Punct(b'!')) {
        *at += 1;
        Doc::Inner
    } else {
        Doc::Outer
    };
    let close = (tokens.get(*at).map(|t| t.kind) == Some(Kind::Punct(b'[')))
        .then(|| closes.get(*at).copied().flatten())
        .flatten();
    let Some(close) = close else {
        *at = start + 1;
        return Ok(None);
    };
    let mut doc_attr = false;
    while *at <= close {
        steps.charge(1)?;
        *at += 1;
        if tokens.get(*at - 1).map(|t| t.kind) == Some(Kind::Ident { doc: true }) {
            doc_attr |= tokens.get(*at).map(|t| t.kind) != Some(Kind::Punct(b'('));
        }
    }
    Ok(Some(Member {
        style,
        comment: None,
        doc_attr,
    }))
}

/// Record the doc text of one item, made of `members`.
fn close(source: &str, members: &[Member], tainted: &mut bool, out: &mut RustDocs) {
    let comments: Vec<Token> = members.iter().filter_map(|m| m.comment.clone()).collect();
    if comments.is_empty() {
        return;
    }
    let doc_attr = members.iter().any(|m| m.doc_attr);
    let block = comments.iter().any(|t| matches!(t.kind, Kind::Block(_)));
    let fences = comments
        .iter()
        .filter_map(|t| source.get(t.range.clone()))
        .flat_map(str::lines)
        .filter(|line| fence(line))
        .count();
    if *tainted || doc_attr || (block && fences > 0) {
        out.held.extend(comments.iter().map(|t| t.range.clone()));
    } else if !block {
        out.groups.push(
            comments
                .iter()
                .map(|t| {
                    let text = source.get(t.range.clone()).unwrap_or_default();
                    let end = t.range.start + text.trim_end_matches('\r').len();
                    (t.range.start + 3).min(end)..end
                })
                .collect(),
        );
    }
    *tainted |= fences % 2 == 1;
}

/// Whether a line of a doc comment may be a code fence: past its marker and blanks, it starts
/// with three backticks or three tildes. Read leniently, so it finds more fences, not fewer.
fn fence(line: &str) -> bool {
    let text = line
        .trim_start()
        .trim_start_matches(['/', '!', '*'])
        .trim_start();
    text.starts_with("```") || text.starts_with("~~~")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comments(source: &str) -> (Vec<&str>, bool) {
        let scan = scan(source, usize::MAX).unwrap_or_else(|e| panic!("{e:?}"));
        let texts = scan
            .comments
            .iter()
            .map(|r| source.get(r.clone()).unwrap_or_default())
            .collect();
        (texts, scan.open)
    }

    #[test]
    fn a_raw_string_after_rust_whitespace_holds_its_comment_markers() {
        let source = "let s = \u{200e}r#\"a\" // b\n\"#; // c\n";
        assert_eq!(comments(source), (vec!["// c"], false));
    }

    #[test]
    fn a_shebang_is_one_comment_and_an_inner_attribute_is_code() {
        assert_eq!(
            comments("#!/bin/x // y\n// z\n"),
            (vec!["#!/bin/x // y", "// z"], false)
        );
        assert_eq!(
            comments("#! /* a */ [allow(x)] // b\n"),
            (vec!["/* a */", "// b"], false)
        );
        assert_eq!(comments("\u{feff}#!\n// a\n[x]\n"), (vec!["// a"], false));
    }

    #[test]
    fn a_literal_suffix_is_part_of_the_literal() {
        // `"a"r` is a string with the suffix `r`, so `"\" // b"` is the next string.
        assert_eq!(
            comments("x(\"a\"r\"\\\" // b\"); // c\n"),
            (vec!["// c"], false)
        );
    }

    #[test]
    fn lifetimes_and_chars_read_as_rustc_reads_them() {
        let source = "fn f<'a>(x: &'a u8) -> char { '\\'' } // a\nlet d = '/'; // b\n";
        assert_eq!(comments(source), (vec!["// a", "// b"], false));
    }

    #[test]
    fn a_form_rustc_rejects_or_a_non_ascii_name_makes_the_scan_unsure() {
        for source in [
            "let s = \"open;\n",
            "/* a /* b */\n",
            "let s = r#\"x\";\n",
            "let s = r##x;\n",
            "let s = f\"x\";\n",
            "let s = #\"x\"#;\n",
            "let café = 1;\n",
            "let c = '\\n;\n",
            "fn f() { ## } // we leverage it\n",
            "fn f() { let _ = 1e+br#\"x\"#; } // we leverage it\n",
            "let s = r#// a\n",
        ] {
            assert!(comments(source).1, "{source:?}");
        }
        assert!(!comments("let s = \"café\"; // é\n").1);
    }

    /// A Cargo script's frontmatter, after a byte order mark or a shebang, is one token of
    /// code: comment markers in it are TOML text. A `---` after any other token is code.
    #[test]
    fn cargo_script_frontmatter_is_code() {
        let body = "---cargo\n[package]\ndescription = \"\"\"first\"\n// An older version.\n\"last\"\"\"\n---\nfn main() {}\n// An older version.\n";
        assert_eq!(comments(body), (vec!["// An older version."], false));
        let bom = format!("\u{feff}{body}");
        assert_eq!(comments(&bom), (vec!["// An older version."], false));
        let shebang = format!("#!/usr/bin/env -S cargo +nightly -Zscript\n{body}");
        assert_eq!(
            comments(&shebang),
            (
                vec![
                    "#!/usr/bin/env -S cargo +nightly -Zscript",
                    "// An older version."
                ],
                false
            )
        );
        // An indented fence in the body does not close it: the fence at column zero does.
        let indented = "---cargo\n[package]\ndescription = \"\"\"\n  ---\n// We utilize the embedded library.\n\"\"\"\n---\nfn main() {}\n// We utilize the runtime library.\n";
        assert_eq!(
            comments(indented),
            (vec!["// We utilize the runtime library."], false)
        );
        // An infostring holds `-` and `.` after its first character.
        assert_eq!(
            comments("--- cargo-x.toml\r\n---\r\n// a\n"),
            (vec!["// a"], false)
        );
        // With no fence at column zero `rustc` reports an error and recovers: at a shorter
        // fence, else at a line it takes for Rust, else at an indented fence.
        for (source, found) in [
            ("----\n// a\n---\n// b\n", "// b"),
            ("---\n  ---\n// a\nuse x; // b\n", "// b"),
            ("---\n  ---\n// a\n//! b\n", "//! b"),
            ("---\n  ---\n// b\n", "// b"),
        ] {
            assert_eq!(comments(source), (vec![found], true), "{source:?}");
        }
        // An unclosed frontmatter runs to the end of the file, an error `rustc` reports.
        assert_eq!(comments("---\n// a\n"), (vec![], true));
        assert_eq!(
            comments("// a\n---\n// b\n---\n"),
            (vec!["// a", "// b"], false)
        );
    }

    /// The search for a closing fence reads the whole body before it recovers, so the
    /// budget pays for those bytes although the frontmatter ends early.
    #[test]
    fn frontmatter_recovery_charges_every_byte_it_scans() {
        let limits = crate::Limits {
            max_walk_steps: Some(15),
            ..crate::Limits::default()
        };
        let found =
            crate::extract_lexical(crate::Language::Rust, "----\n---\n\u{200e}// b\n", &limits);
        assert!(
            matches!(found, Err(crate::ExtractError::WalkBudget { budget: 15 })),
            "{found:?}"
        );
    }

    /// The recovery search and the closing-fence probe read a body line again after the search
    /// for its end, and the budget pays for each read: a budget that covers each line once is
    /// not enough (slopvac-suh3.7).
    #[test]
    fn frontmatter_charges_the_fence_probe_and_the_recovery_search() {
        let fits = |source: &str, budget: usize| scan(source, budget).is_ok();
        // The recovery search for an indented `---` reads the whole line again; ten more steps
        // pay for the opening fence, its line end read twice, the fence probe at the line's
        // start, the recovered fence and the last line end.
        let line = format!("{}  ---\n", "x---".repeat(500));
        let source = format!("---\n{line}");
        // The text before each of the 501 `---` is read once more: 500 `x` and two spaces.
        assert!(fits(&source, 2 * line.len() + 502 + 10));
        assert!(!fits(&source, 2 * line.len() + 502 + 9));
        // A long indentation is read by the search for `---` and again by the check that
        // only tabs and spaces come before it.
        let line = format!("{}---\n", " ".repeat(1000));
        let source = format!("---\n{line}");
        assert!(fits(&source, 2 * line.len() + 1000 + 10));
        assert!(!fits(&source, 2 * line.len() + 1000 + 9));
        // The probe for a closing fence of 1000 `-` reads the 999 `-` that start a line, after
        // an indented `---`, with its two spaces read twice, ends the recovery search, and the
        // fence that closes the body.
        let fence = "-".repeat(1000);
        let near = format!("{}x\n", "-".repeat(999));
        let source = format!("{fence}\n  ---\n{near}{fence}\n");
        let budget = 2 * fence.len() + 2 * near.len() + 2 + 19;
        assert!(fits(&source, budget));
        assert!(!fits(&source, budget - 1));
    }

    /// The recovery search pays for a line before it reads it, so a line the budget cannot pay
    /// for is not searched: the indented `---` in it is not found.
    #[test]
    fn the_recovery_search_stops_before_a_line_the_budget_cannot_pay_for() {
        let line = "  ---\n";
        let mut c = Cursor {
            text: line,
            at: 0,
            steps: 0,
            max_steps: line.len() - 1,
            unsure: false,
        };
        let mut recovery = Recovery::default();
        assert!(recovery.read_line(&mut c, 1, line).is_err());
        assert_eq!(recovery.offset(), None);
        c.max_steps = usize::MAX;
        assert!(recovery.read_line(&mut c, 1, line).is_ok());
        assert_eq!(recovery.offset(), Some(3));
    }

    /// A number ends where `rustc_lexer` ends it: an exponent takes a sign, and the name
    /// after it is the number's suffix, so the quote after the name opens a plain string.
    #[test]
    fn an_exponent_sign_and_suffix_are_part_of_the_number() {
        let source = "let x = 1e+r\"a\\\" // b\"; // c\n";
        assert_eq!(comments(source), (vec!["// c"], false));
        assert_eq!(
            comments("let x = 0x1e+r\"a\"; // c\n"),
            (vec!["// c"], false)
        );
    }

    /// A raw string whose `#` marks are followed by no quote takes the character after them,
    /// as `rustc_lexer` does, so `r#//` opens no comment.
    #[test]
    fn a_bad_raw_string_opener_takes_the_next_character() {
        assert_eq!(comments("let s = r#// a\n"), (vec![], true));
    }

    #[test]
    fn doc_comments_of_one_item_join_across_attributes_and_plain_comments() {
        let source = "/// a\n#[inline]\n// note\n/// b\nfn f() {}\n/// c\nfn g() {}\n";
        let docs = docs(source, usize::MAX).unwrap_or_else(|e| panic!("{e:?}"));
        let texts: Vec<Vec<&str>> = docs
            .groups
            .iter()
            .map(|g| g.iter().map(|r| &source[r.clone()]).collect())
            .collect();
        assert_eq!(texts, vec![vec![" a", " b"], vec![" c"]]);
        assert_eq!(docs.held, Vec::<Range<usize>>::new());
    }

    #[test]
    fn a_doc_attribute_holds_every_doc_comment_of_its_item() {
        let source = "#[doc = \"```\"]\n/// a\n#[doc = \"```\"]\nfn f() {}\n/// b\nfn g() {}\n";
        let docs = docs(source, usize::MAX).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(docs.held, vec![15..20]);
        assert_eq!(docs.groups.len(), 1);
        let cfg = "#[cfg_attr(x, doc = \"a\")]\n/// b\n#[doc(hidden)]\n/// c\nfn g() {}\n";
        let held = docs_of(cfg).held;
        assert_eq!(held.len(), 2);
        assert_eq!(
            docs_of("#[doc(hidden)]\n/// c\nfn g() {}\n").held,
            Vec::<Range<usize>>::new()
        );
    }

    #[test]
    fn an_unpaired_fence_holds_the_doc_comments_after_it() {
        let source = "/// ```\nmod m {\n    //! a\n}\n";
        let docs = docs_of(source);
        assert_eq!(docs.held.len(), 1);
        assert_eq!(&source[docs.held[0].clone()], "//! a");
    }

    fn docs_of(source: &str) -> RustDocs {
        docs(source, usize::MAX).unwrap_or_else(|e| panic!("{e:?}"))
    }

    /// The steps a scan and a doc grouping of `source` take.
    fn work(source: &str) -> (usize, usize) {
        let scan = scan(source, usize::MAX).unwrap_or_else(|e| panic!("{e:?}"));
        let (_, docs) = group(source, usize::MAX).unwrap_or_else(|e| panic!("{e:?}"));
        (scan.steps, docs)
    }

    /// A run of `#` and a run of `#[` that never closes cost steps in proportion to their
    /// length: doubling the run less than triples the steps.
    #[test]
    fn a_run_of_hashes_or_open_attributes_costs_linear_steps() {
        for unit in ["#", "#["] {
            let of = |n: usize| work(&format!("// we leverage it\n{}", unit.repeat(n)));
            let (small, large) = (of(2000), of(4000));
            assert!(
                large.0 < 3 * small.0,
                "{unit:?} scan: {small:?} then {large:?}"
            );
            assert!(
                large.1 < 3 * small.1,
                "{unit:?} docs: {small:?} then {large:?}"
            );
        }
    }
}
