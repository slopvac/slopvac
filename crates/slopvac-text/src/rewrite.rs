//! Rewrite the word-class escapes of a PCRE2 pattern to the Python `regex` meaning.
//!
//! Rule data is written for Python's `regex` module, where `\w` follows UTS #18. PCRE2's own
//! `\w` differs (see [`WORD`]), so the pattern is tokenised first and the escapes are
//! rewritten on tokens. Tokenising comes first because the escapes mean nothing inside a
//! `\Q..\E` quote, a `(?#..)` or extended-mode comment, or after `\c`, and because a class
//! changes what `\b` and `\W` are.

/// The Python `regex` module's `\w`, which follows UTS #18: Alphabetic, marks (M), decimal
/// digits (Nd), connector punctuation (Pc) and `Join_Control`. PCRE2's UCP `\w` is L, N,
/// Mn and Pc, so the pattern spells the class out. The last member is a class escape so a
/// `-` that follows cannot read as a range.
pub(crate) const WORD: &str = r"\p{Alphabetic}\p{M}\p{Nd}\x{200C}\x{200D}\p{Pc}";

/// A member of a character class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClassItem<'a> {
    /// Text kept as written: a literal, a range, a POSIX class, a quote or another escape.
    Raw(&'a str),
    /// `\w`.
    Word,
    /// `\W`.
    NonWord,
    /// A `-` that follows a class escape: a literal, never a range.
    Hyphen,
    /// A numeric escape or a bare `[`, normalised so it stays one member when its
    /// neighbours move: `\0`, `\101`, `\x4` and `\x{41}` all become `\x{..}`.
    Codepoint(u32),
}

/// A piece of a pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Token<'a> {
    /// Text kept as written.
    Raw(&'a str),
    /// `\w` outside a class.
    Word,
    /// `\W` outside a class.
    NonWord,
    /// `\b` outside a class.
    Boundary,
    /// `\B` outside a class.
    NotBoundary,
    /// A character class.
    Class {
        /// Whether it starts with `^`.
        negated: bool,
        /// Its members.
        items: Vec<ClassItem<'a>>,
    },
}

struct Tokenizer<'a> {
    src: &'a str,
    pos: usize,
    /// Pending text not yet pushed as [`Token::Raw`].
    raw_start: usize,
    tokens: Vec<Token<'a>>,
    /// Whether `x` (extended) mode is on, per open group.
    extended: Vec<bool>,
    /// Whether the pattern ends outside any quote, comment, class or escape, so text
    /// appended to it is read as pattern syntax.
    clean: bool,
}

/// Split `pattern` into tokens.
#[cfg(test)]
pub(crate) fn tokenize(pattern: &str) -> Vec<Token<'_>> {
    scan(pattern).0
}

/// Split `pattern` into tokens, and say whether it ends cleanly (see [`Tokenizer::clean`]).
fn scan(pattern: &str) -> (Vec<Token<'_>>, bool) {
    let mut t = Tokenizer {
        src: pattern,
        pos: 0,
        raw_start: 0,
        tokens: Vec::new(),
        extended: vec![false],
        clean: true,
    };
    t.run();
    (t.tokens, t.clean)
}

impl<'a> Tokenizer<'a> {
    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    /// Move past one character.
    fn bump(&mut self) {
        if let Some(c) = self.peek() {
            self.pos += c.len_utf8();
        }
    }

    /// Move to just past the next `needle`, or to the end.
    fn skip_past(&mut self, needle: &str) {
        if let Some(i) = self.rest().find(needle) {
            self.pos += i + needle.len();
        } else {
            self.pos = self.src.len();
            self.clean = false;
        }
    }

    fn flush(&mut self) {
        if self.raw_start < self.pos {
            self.tokens
                .push(Token::Raw(&self.src[self.raw_start..self.pos]));
        }
    }

    /// Push a special token for the text since `start`, after the pending raw text.
    fn special(&mut self, start: usize, token: Token<'a>) {
        let end = self.pos;
        self.pos = start;
        self.flush();
        self.pos = end;
        self.raw_start = end;
        self.tokens.push(token);
    }

    fn extended(&self) -> bool {
        self.extended.last().copied().unwrap_or(false)
    }

    fn run(&mut self) {
        while let Some(c) = self.peek() {
            let start = self.pos;
            match c {
                '\\' => self.escape(start),
                '[' => self.class(start),
                '(' => self.group(),
                ')' => {
                    if self.extended.len() > 1 {
                        self.extended.pop();
                    }
                    self.bump();
                }
                '#' if self.extended() => {
                    self.skip_past("\n");
                }
                _ => self.bump(),
            }
        }
        self.flush();
    }

    /// An escape outside a class. `start` is at the backslash.
    fn escape(&mut self, start: usize) {
        self.bump();
        let Some(n) = self.peek() else {
            self.clean = false;
            return;
        };
        self.bump();
        match n {
            'w' => self.special(start, Token::Word),
            'W' => self.special(start, Token::NonWord),
            'b' => self.special(start, Token::Boundary),
            'B' => self.special(start, Token::NotBoundary),
            _ => self.escape_tail(n),
        }
    }

    /// What follows an escape letter that is not a word-class escape.
    fn escape_tail(&mut self, letter: char) {
        match letter {
            'Q' => self.skip_past("\\E"),
            'c' => {
                if self.peek().is_none() {
                    self.clean = false;
                }
                self.bump();
            }
            'x' | 'p' | 'P' | 'N' | 'o' | 'g' | 'k' if self.peek() == Some('{') => {
                self.skip_past("}");
            }
            _ => {}
        }
    }

    /// A group opener, or a comment, a verb or an inline option.
    fn group(&mut self) {
        let rest = self.rest();
        if rest.starts_with("(?#") {
            self.skip_past(")");
        } else if let Some(verb) = rest.strip_prefix("(*") {
            // `(*pla:` and the other lower-case names open a group. Every other
            // `(*NAME)` or `(*NAME:argument)` is a verb whose argument, which may hold `#`,
            // `[` or `\`, runs to the first `)`.
            let name = verb.split([':', ')']).next().unwrap_or("");
            let opens_group = verb[name.len()..].starts_with(':')
                && !name.is_empty()
                && name.chars().all(|c| c.is_ascii_lowercase() || c == '_');
            if opens_group {
                self.extended.push(self.extended());
                self.skip_past(":");
            } else {
                self.skip_past(")");
            }
        } else if let Some(options) = rest.strip_prefix("(?") {
            let len = options
                .find(|c: char| !(c.is_ascii_alphabetic() || c == '^' || c == '-'))
                .unwrap_or(options.len());
            let (flags, after) = options.split_at(len);
            let parent = self.extended();
            let set = apply_flags(flags, parent);
            if after.starts_with(')') {
                // `(?x)` lasts to the end of the enclosing group.
                if let Some(top) = self.extended.last_mut() {
                    *top = set;
                }
                self.pos += 2 + len + 1;
            } else if after.starts_with(':') {
                self.extended.push(set);
                self.pos += 2 + len + 1;
            } else {
                self.extended.push(parent);
                self.pos += 2;
            }
        } else {
            self.extended.push(self.extended());
            self.bump();
        }
    }

    /// A class. `start` is at the `[`.
    fn class(&mut self, start: usize) {
        self.bump();
        let negated = self.peek() == Some('^');
        if negated {
            self.bump();
        }
        let mut items = Vec::new();
        let mut item_start = self.pos;
        let mut first = true;
        loop {
            let Some(c) = self.peek() else {
                // Unterminated: leave it to PCRE2 to report.
                self.clean = false;
                return;
            };
            let here = self.pos;
            match c {
                ']' if !first => {
                    push_raw(&mut items, self.src, item_start, here);
                    self.bump();
                    self.special(start, Token::Class { negated, items });
                    return;
                }
                '\\' => {
                    self.bump();
                    let Some(n) = self.peek() else {
                        self.clean = false;
                        return;
                    };
                    self.bump();
                    let item = match n {
                        'w' => Some(ClassItem::Word),
                        'W' => Some(ClassItem::NonWord),
                        '0'..='7' => Some(ClassItem::Codepoint(self.digits(
                            n.to_digit(8).unwrap_or(0),
                            1,
                            8,
                            3,
                        ))),
                        '8' | '9' => Some(ClassItem::Codepoint(u32::from(n))),
                        'x' if self.peek() != Some('{') => {
                            Some(ClassItem::Codepoint(self.digits(0, 0, 16, 2)))
                        }
                        _ => {
                            self.escape_tail(n);
                            None
                        }
                    };
                    if let Some(item) = item {
                        push_raw(&mut items, self.src, item_start, here);
                        items.push(item);
                        if matches!(item, ClassItem::Word | ClassItem::NonWord)
                            && self.peek() == Some('-')
                        {
                            self.bump();
                            items.push(ClassItem::Hyphen);
                        }
                        item_start = self.pos;
                    }
                }
                '[' => {
                    if let Some(len) = self.posix_class_len() {
                        self.pos += len;
                    } else {
                        // A lone `[` becomes a code point, so a neighbour that is removed
                        // cannot leave it next to `:` and form a POSIX class.
                        push_raw(&mut items, self.src, item_start, here);
                        items.push(ClassItem::Codepoint(u32::from('[')));
                        self.bump();
                        item_start = self.pos;
                    }
                }
                _ => self.bump(),
            }
            first = false;
        }
    }

    /// Read digits in `radix` after `taken` of at most `max` have made `value`.
    fn digits(&mut self, mut value: u32, mut taken: usize, radix: u32, max: usize) -> u32 {
        while taken < max {
            let Some(d) = self.peek().and_then(|c| c.to_digit(radix)) else {
                break;
            };
            value = value * radix + d;
            self.bump();
            taken += 1;
        }
        value
    }

    /// The length of a `[:name:]` or `[:^name:]` at the cursor.
    fn posix_class_len(&self) -> Option<usize> {
        let body = self.rest().strip_prefix("[:")?;
        let name = body.strip_prefix('^').unwrap_or(body);
        let letters = name.find(|c: char| !c.is_ascii_alphabetic())?;
        name[letters..]
            .starts_with(":]")
            .then(|| self.rest().len() - name.len() + letters + 2)
    }
}

fn push_raw<'a>(items: &mut Vec<ClassItem<'a>>, src: &'a str, from: usize, to: usize) {
    if from < to {
        items.push(ClassItem::Raw(&src[from..to]));
    }
}

/// The `x` state after the option letters of `(?flags)`. `^` unsets every option first.
fn apply_flags(flags: &str, current: bool) -> bool {
    let mut on = current;
    let mut setting = true;
    for c in flags.chars() {
        match c {
            '^' => on = false,
            '-' => setting = false,
            'x' => on = setting,
            _ => {}
        }
    }
    on
}

/// The name of the group that holds the word class in a pattern from [`compat_shared`].
const SHARED: &str = "sv_w";

/// Render tokens as a pattern with every word-class escape spelled out.
pub(crate) fn render(tokens: &[Token<'_>]) -> String {
    render_with(tokens, &format!("[{WORD}]"))
}

/// Render tokens, spelling the word class in a boundary as `w`.
fn render_with(tokens: &[Token<'_>], w: &str) -> String {
    let word = format!("[{WORD}]");
    let non_word = format!("[^{WORD}]");
    let boundary = format!("(?:(?<!{w})(?={w})|(?<={w})(?!{w}))");
    let not_boundary = format!("(?:(?<!{w})(?!{w})|(?<={w})(?={w}))");
    let mut out = String::new();
    for token in tokens {
        match token {
            Token::Raw(text) => out.push_str(text),
            Token::Word => out.push_str(&word),
            Token::NonWord => out.push_str(&non_word),
            Token::Boundary => out.push_str(&boundary),
            Token::NotBoundary => out.push_str(&not_boundary),
            Token::Class { negated, items } => render_class(&mut out, *negated, items),
        }
    }
    out
}

/// A class with `\W` has no single-class spelling, because PCRE2 cannot complement a
/// union. `[\W x]` is the word complement or `[ x]`; `[^\W x]` is a word character that
/// is not in `[ x]`.
fn render_class(out: &mut String, negated: bool, items: &[ClassItem<'_>]) {
    use std::fmt::Write as _;
    let mut rest = String::new();
    let mut non_word = false;
    for item in items {
        match item {
            ClassItem::Raw(text) => rest.push_str(text),
            ClassItem::Word => rest.push_str(WORD),
            ClassItem::NonWord => non_word = true,
            ClassItem::Hyphen => rest.push_str(r"\-"),
            ClassItem::Codepoint(c) => {
                let _ = write!(rest, "\\x{{{c:X}}}");
            }
        }
    }
    if rest.starts_with('^') {
        rest.insert(0, '\\');
    }
    let _ = match (non_word, negated, rest.is_empty()) {
        (false, _, _) => {
            out.push('[');
            if negated {
                out.push('^');
            }
            if rest.starts_with(']') {
                rest.insert(0, '\\');
            }
            out.push_str(&rest);
            out.push(']');
            Ok(())
        }
        (true, false, true) => write!(out, "[^{WORD}]"),
        (true, false, false) => write!(out, "(?:[^{WORD}]|[{rest}])"),
        (true, true, true) => write!(out, "[{WORD}]"),
        (true, true, false) => write!(out, "(?:(?![{rest}])[{WORD}])"),
    };
}

/// Rewrite `\w`, `\W`, `\b` and `\B` in `pattern` to the Python meaning.
#[cfg(test)]
pub(crate) fn compat(pattern: &str) -> String {
    render(&scan(pattern).0)
}

/// Like the plain spelling, but a pattern with `\b` or `\B` defines the word class once, in a
/// named group at its end, and each boundary calls it. Every `\b` would otherwise spell out
/// four classes, and PCRE2 compiles each property in a class slowly. The match is the same.
///
/// The plain spelling is kept when the appended group could change the pattern: it does not
/// end cleanly (an open class, quote, comment or escape would swallow the group), it uses the
/// group name, or [`reads_group_numbers_or_verbs`] holds.
pub(crate) fn compat_shared(pattern: &str) -> String {
    let (tokens, clean) = scan(pattern);
    let boundary = tokens
        .iter()
        .any(|t| matches!(t, Token::Boundary | Token::NotBoundary));
    let shareable =
        boundary && clean && !pattern.contains(SHARED) && !reads_group_numbers_or_verbs(pattern);
    // The wrapper caps the pattern it is given. Sharing is shorter, so a pattern the plain
    // spelling pushes over the cap would compile only with it: keep the plain spelling.
    let plain = render(&tokens);
    if shareable && plain.len() <= slopvac_pcre2::MAX_PATTERN_BYTES {
        let mut out = render_with(&tokens, &format!("(?&{SHARED})"));
        // Appended, not prepended, so the numbers of the pattern's own groups do not move.
        out.push_str("(?(DEFINE)(?<");
        out.push_str(SHARED);
        out.push_str(">[");
        out.push_str(WORD);
        out.push_str("]))");
        out
    } else {
        plain
    }
}

/// Whether the pattern has anything an extra group or an extra call could change: a verb
/// (`(*..)` sets limits and the newline convention), a branch reset, a recursion or
/// subroutine call, a numbered or relative reference, a condition, a callout, or an `x`
/// option with a `#` (a comment the scanner may misread). It over-matches, which only costs compile
/// time.
fn reads_group_numbers_or_verbs(pattern: &str) -> bool {
    const MARKS: [&str; 11] = [
        "(*", "(?|", "(?R", "(?&", "(?P=", "(?P>", "(?P&", "(?(", "\\g", "(?J", "(?C",
    ];
    if MARKS.iter().any(|m| pattern.contains(m))
        || (pattern.contains('#') && sets_extended(pattern))
    {
        return true;
    }
    let bytes = pattern.as_bytes();
    (0..bytes.len()).any(|i| match bytes[i..] {
        [b'\\', d, ..] => (b'1'..=b'9').contains(&d),
        [b'(', b'?', d, ..] if d.is_ascii_digit() || d == b'+' => true,
        [b'(', b'?', b'-', d, ..] => d.is_ascii_digit(),
        _ => false,
    })
}

/// Whether an inline option group such as `(?x)`, `(?xx:` or `(?i-x)` names the `x` letter,
/// the only way `#` starts a comment in a pattern compiled without extended mode.
fn sets_extended(pattern: &str) -> bool {
    pattern.match_indices("(?").any(|(i, _)| {
        pattern[i + 2..]
            .chars()
            .take_while(|c| c.is_ascii_alphabetic() || matches!(c, '^' | '-'))
            .any(|c| c == 'x')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quote_is_one_raw_token() {
        assert_eq!(tokenize(r"a\Q\w[\Eb"), [Token::Raw(r"a\Q\w[\Eb")]);
    }

    #[test]
    fn a_class_member_escape_is_split_out() {
        assert_eq!(
            tokenize(r"[a\w-]"),
            [Token::Class {
                negated: false,
                items: vec![ClassItem::Raw("a"), ClassItem::Word, ClassItem::Hyphen],
            }]
        );
    }

    #[test]
    fn a_leading_bracket_in_a_class_is_a_member() {
        assert_eq!(
            tokenize(r"[^]a]"),
            [Token::Class {
                negated: true,
                items: vec![ClassItem::Raw("]a")],
            }]
        );
    }

    #[test]
    fn a_comment_is_raw() {
        assert_eq!(
            tokenize(r"(?#\w[)\b"),
            [Token::Raw("(?#\\w[)"), Token::Boundary]
        );
    }

    mod shared {
        use super::super::{compat, compat_shared};
        use proptest::prelude::*;
        use slopvac_pcre2::{Options, Regex};

        fn spans(pattern: &str, caseless: bool, jit: bool, text: &str) -> Vec<(usize, usize)> {
            let re = Regex::new(
                pattern,
                Options::new().caseless(caseless).ucp(true).jit(jit),
            )
            .unwrap_or_else(|e| panic!("{pattern:?} must compile: {e}"));
            re.find_all(text)
                .unwrap_or_else(|e| panic!("{pattern:?} on {text:?}: {e}"))
                .into_iter()
                .map(|m| (m.start, m.end))
                .collect()
        }

        /// ASCII, Latin-1, a combining mark, ZWNJ, ZWJ, `Nl`, `No`, `Pc`, CJK and spacing.
        const ALPHABET: &[char] = &[
            'a', 'b', 'x', 'A', 'Z', '7', '_', '-', ' ', '.', '\u{e9}', '\u{b2}', '\u{2167}',
            '\u{301}', '\u{200c}', '\u{200d}', '\u{203f}', '\u{4e2d}', '\u{3042}', '\u{a0}', '\n',
        ];

        /// A pattern and whether it shares the word class.
        const PATTERNS: &[(&str, bool)] = &[
            (r"\b", true),
            (r"\B", true),
            (r"\bab", true),
            (r"x\b", true),
            (r"\w+\b", true),
            (r"\W\b", true),
            (r"(?<![\w-])\bx", true),
            (r"(a)\b\1", false),
            (r"(?<n>\w)\B(?P=n)", false),
            (r"(?:(?<!\w)|\b)7", true),
            (r"[\w-]\B", true),
            (r"\b(?i:a)", true),
            (r"(?i)\bx\b(?-i)a\b", true),
            (r"(?i)\bé\b", true),
            (r"a\b(?x) # note", false),
        ];

        #[test]
        fn the_patterns_share_exactly_when_marked() {
            for (p, shares) in PATTERNS {
                assert_eq!(compat_shared(p).contains("(?&sv_w)"), *shares, "{p:?}");
            }
        }

        #[test]
        fn pattern_without_a_boundary_is_unchanged() {
            assert_eq!(compat_shared(r"a\w[\W]"), compat(r"a\w[\W]"));
        }

        #[test]
        fn a_boundary_defines_the_word_class_once_at_the_end() {
            let out = compat_shared(r"\bx\b");
            assert_eq!(out.matches("\\p{Alphabetic}").count(), 1, "{out}");
            assert!(out.starts_with("(?:(?<!(?&sv_w))"), "{out}");
            assert!(out.ends_with(
                "(?(DEFINE)(?<sv_w>[\\p{Alphabetic}\\p{M}\\p{Nd}\\x{200C}\\x{200D}\\p{Pc}]))"
            ));
        }

        #[test]
        fn a_pattern_that_cannot_take_a_suffix_keeps_the_plain_spelling() {
            for p in [
                r"\ba\",
                r"\b[a",
                r"\b\Qa",
                r"\ba(?#c",
                r"(?x)\ba # c",
                r"\b(?<sv_w>a)",
            ] {
                assert_eq!(compat_shared(p), compat(p), "{p:?}");
            }
        }

        #[test]
        fn the_pattern_own_groups_keep_their_numbers() {
            let re = Regex::new(&compat_shared(r"(a)\b(b)?"), Options::new().ucp(true)).unwrap();
            let caps = re.captures("a b").unwrap().unwrap();
            assert_eq!(caps.get(1), Some(0..1));
            assert_eq!(caps.get(2), None);
        }

        /// The new spelling must compile and match like the plain one, or fail the same way.
        fn same_outcome(pattern: &str, text: &str) {
            // `None` is a compile or match failure of any kind.
            let shared = crate::Pattern::new(pattern, false)
                .ok()
                .and_then(|p| p.find_all(text).ok())
                .map(|v| v.into_iter().map(|r| (r.start, r.end)).collect::<Vec<_>>());
            let plain = Regex::new(&compat(pattern), Options::new().ucp(true))
                .ok()
                .and_then(|r| r.find_all(text).ok())
                .map(|v| v.into_iter().map(|m| (m.start, m.end)).collect::<Vec<_>>());
            assert_eq!(shared, plain, "{pattern:?}");
        }

        #[test]
        fn a_newline_verb_before_a_comment_keeps_the_define_out_of_the_comment() {
            same_outcome("(*CR)(?x)a\\b # note\n", "a b");
        }

        #[test]
        fn a_numeric_or_relative_call_never_reaches_the_added_group() {
            for p in [
                r"\b(?+1)",
                r"\b(?1)",
                r"(a)\b(?-1)",
                r"\b(?R)?",
                r"(?:\b|(?R))",
                r"(a)\b\g{-1}",
                r"\b(?(1)a|b)",
            ] {
                same_outcome(p, "a a ab");
            }
        }

        #[test]
        fn a_depth_limit_verb_keeps_its_budget() {
            same_outcome("(*LIMIT_DEPTH=4)\\ba", "a");
        }

        #[test]
        fn scoped_flags_and_group_modes_keep_their_meaning() {
            for p in [
                r"(?i:\bA)b",
                r"(?i)\bA(?-i)\bb",
                r"(?J)(?<n>a)\b(?<n>b)",
                r"(?|(a)|(b))\b\1",
                r"(?|(?<n>a)|(?<n>b))\b",
            ] {
                same_outcome(p, "a Ab ab bb");
            }
        }

        #[test]
        fn a_comment_the_scanner_could_misread_keeps_the_plain_spelling() {
            for p in [r"\b(?xx)[ ](?-x)] # tail", "\\b(?x)(?C\")(?-x)\")a # tail"] {
                assert_eq!(compat_shared(p), compat(p), "{p:?}");
                assert_eq!(
                    crate::Pattern::new(p, false).is_ok(),
                    Regex::new(&compat(p), Options::new().ucp(true)).is_ok(),
                    "{p:?}"
                );
            }
        }

        #[test]
        fn a_pattern_over_the_cap_when_plain_stays_over_the_cap() {
            let source = format!(r"\b(?#{})", "x".repeat(65_314));
            assert!(compat(&source).len() > slopvac_pcre2::MAX_PATTERN_BYTES);
            assert!(crate::Pattern::new(&source, false).is_err());
            assert_eq!(compat_shared(&source), compat(&source));
        }

        /// Accepted limit: each shared boundary call costs interpreter steps, so this
        /// pattern reaches the match limit where the plain spelling finds no match. It must
        /// be an error, never a silent no match, on the interpreter and on the JIT path.
        #[test]
        fn nightly_a_pattern_that_reaches_the_match_limit_through_the_shared_class_is_an_error() {
            let source = r"^(?:a\B\B|a){20}$";
            let text = "a".repeat(21);
            assert!(compat_shared(source).contains("(?&sv_w)"));
            assert_eq!(
                spans(&compat(source), false, false, &text),
                Vec::<(usize, usize)>::new()
            );
            for jit in [false, true] {
                let pattern = crate::Pattern::with_jit(source, false, jit).unwrap();
                let err = pattern.find_all(&text).unwrap_err();
                assert!(err.reason().contains("match limit"), "jit={jit}: {err}");
                assert!(pattern.is_match(&text).is_err(), "jit={jit}");
            }
        }

        proptest! {
            #[test]
            fn shared_and_plain_spellings_find_the_same_spans(
                chars in proptest::collection::vec(proptest::sample::select(ALPHABET), 0..24),
                index in 0..PATTERNS.len(),
                caseless in any::<bool>(),
                jit in any::<bool>(),
            ) {
                let text: String = chars.into_iter().collect();
                let (pattern, shares) = PATTERNS[index];
                prop_assert_eq!(compat_shared(pattern).contains("(?&sv_w)"), shares, "{:?}", pattern);
                prop_assert_eq!(
                    spans(&compat_shared(pattern), caseless, jit, &text),
                    spans(&compat(pattern), caseless, jit, &text),
                    "{:?} on {:?}", pattern, text
                );
            }
        }
    }
}
