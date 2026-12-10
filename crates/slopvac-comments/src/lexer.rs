//! A pure-Rust comment lexer that ports the 2.x projection.
//!
//! 2.x found comments in `_comment_projection` (`pipeline.py`): one pass over the file
//! that tracks block comments and strings, so a `//` inside a string does not start a
//! comment. This lexer keeps that algorithm and returns the byte extent of each comment
//! instead of a blanked copy of the file. The per-language tables live in
//! [`crate::language`].
//!
//! It runs once over the bytes and never recurses, so its cost is linear. It links no C.
//!
//! Deliberate differences from 2.x, each of which made 2.x skip real comments:
//!
//! - 2.x used `//` for some languages and `#` for the rest, with `/* */` everywhere.
//!   Here every language has its own markers, so Lua, Haskell, Clojure, PHP and the
//!   others are read.
//! - 2.x opened a string at any `'`, which blanked the rest of a Rust file after the
//!   first lifetime. A language marked `char_literal` opens one only for `'x'`.
//! - 2.x let `"` and `'` strings run over line ends. Here they end at the line unless a
//!   backslash escapes the terminator, or the language allows multi-line strings.
//! - Block comments nest in the languages that nest them.

use std::ops::Range;

use crate::language::{Block, Docstrings, Quote, Syntax};

/// The comments in `source` and the number of steps the scan took.
pub(crate) struct Scan {
    pub(crate) comments: Vec<Range<usize>>,
    /// The terminated `"` and `'` strings, from opening to closing delimiter, when the
    /// syntax reads some strings as documentation (`Syntax::docstrings`). Empty otherwise.
    pub(crate) strings: Vec<Range<usize>>,
    pub(crate) steps: usize,
}

/// An open `${`: the template's quote and start, and the count of open `{` inside it.
type Interpolation = (Quote, usize, usize);

enum State {
    Code,
    Block {
        start: usize,
        open: &'static str,
        close: String,
        nested: bool,
        depth: usize,
        line_start: bool,
    },
    Quote {
        quote: Quote,
        start: usize,
    },
    /// A Lua long-bracket string, such as `[==[ ... ]==]`.
    Long {
        close: String,
    },
}

/// The scan used more than its step budget.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct OverBudget {
    /// Steps taken when the scan stopped.
    pub(crate) steps: usize,
}

/// Scan `source` for comments. The scan stops with [`OverBudget`] as soon as it has taken
/// more than `max_steps` steps, so a small budget bounds both time and the comment list.
#[expect(
    clippy::too_many_lines,
    reason = "one state machine whose arms share the cursor, the comment list and the step count"
)]
pub(crate) fn scan(source: &str, syntax: &Syntax, max_steps: usize) -> Result<Scan, OverBudget> {
    let bytes = source.as_bytes();
    let bom = if source.starts_with('\u{feff}') { 3 } else { 0 };
    let mut comments = Vec::new();
    let mut strings = Vec::new();
    let collect = syntax.docstrings != Docstrings::None;
    let mut state = State::Code;
    let mut templates: Vec<Interpolation> = Vec::new();
    let mut at = 0;
    let mut steps = 0;
    while at < bytes.len() {
        steps += 1;
        if steps > max_steps {
            return Err(OverBudget { steps });
        }
        let at_line_start = at == bom || at == 0 || matches!(bytes[at - 1], b'\n' | b'\r');
        state = match state {
            State::Code => {
                let place = (at, bom, at_line_start);
                let strings = collect.then_some(&mut strings);
                let (next, state) = code_step(
                    source,
                    syntax,
                    place,
                    &mut comments,
                    strings,
                    &mut templates,
                );
                at = next;
                state
            }
            State::Block {
                start,
                open,
                close,
                nested,
                mut depth,
                line_start,
            } => {
                let here = &bytes[at..];
                if here.starts_with(close.as_bytes()) && (!line_start || at_line_start) {
                    at += close.len();
                    depth -= 1;
                    if depth == 0 {
                        let end = if line_start { line_end(bytes, at) } else { at };
                        comments.push(start..end);
                        at = end;
                        State::Code
                    } else {
                        State::Block {
                            start,
                            open,
                            close,
                            nested,
                            depth,
                            line_start,
                        }
                    }
                } else if nested && here.starts_with(open.as_bytes()) {
                    at += open.len();
                    State::Block {
                        start,
                        open,
                        close,
                        nested,
                        depth: depth + 1,
                        line_start,
                    }
                } else {
                    at += 1;
                    State::Block {
                        start,
                        open,
                        close,
                        nested,
                        depth,
                        line_start,
                    }
                }
            }
            State::Quote { quote, start }
                if syntax.templates && quote.delim == "`" && bytes[at..].starts_with(b"${") =>
            {
                templates.push((quote, start, 0));
                at += 2;
                State::Code
            }
            State::Quote { quote, start } => in_quote(
                bytes,
                &mut at,
                (quote, start),
                collect.then_some(&mut strings),
            ),
            State::Long { close } => {
                if bytes[at..].starts_with(close.as_bytes()) {
                    at += close.len();
                    State::Code
                } else {
                    at += 1;
                    State::Long { close }
                }
            }
        };
    }
    if let State::Block { start, .. } = state {
        comments.push(start..bytes.len());
    }
    Ok(Scan {
        comments,
        strings,
        steps,
    })
}

/// One step in code: a brace or a regex literal in a template interpolation, else whatever
/// [`code`] finds, else the next byte.
fn code_step(
    source: &str,
    syntax: &Syntax,
    place: (usize, usize, bool),
    comments: &mut Vec<Range<usize>>,
    strings: Option<&mut Vec<Range<usize>>>,
    templates: &mut Vec<Interpolation>,
) -> (usize, State) {
    let at = place.0;
    let byte = source.as_bytes()[at];
    if !templates.is_empty() && matches!(byte, b'{' | b'}') {
        return (at + 1, interpolation_brace(templates, byte == b'{'));
    }
    if !templates.is_empty()
        && let Some(end) = regex_end(source.as_bytes(), at)
    {
        return (end, State::Code);
    }
    code(source, syntax, place, comments, strings).unwrap_or((at + 1, State::Code))
}

/// The end of a regex literal that opens at `at`, such as `/[{]/`, so its braces and quotes
/// stay out of the interpolation. A `/` opens one only where [`opens_regex`] says an operand
/// starts. A literal ends at its first `/` outside a character class, or before the line end
/// when it never closes, as a quote does, so each byte is read once. Top-level code keeps
/// reading `/` as code.
fn regex_end(bytes: &[u8], at: usize) -> Option<usize> {
    if bytes[at] != b'/'
        || matches!(bytes.get(at + 1), Some(b'/' | b'*'))
        || !opens_regex(bytes, at)
    {
        return None;
    }
    let mut class = false;
    let mut i = at + 1;
    while let Some(&byte) = bytes.get(i) {
        match byte {
            b'\\' => i += 1,
            b'[' => class = true,
            b']' => class = false,
            b'/' if !class => return Some(i + 1),
            b'\n' | b'\r' => return Some(i),
            _ => {}
        }
        i += 1;
    }
    Some(bytes.len())
}

/// Whether a `/` at `at` starts an operand, so it opens a regex rather than dividing. The
/// token before it decides, as in JavaScript: an operator or an opening bracket comes before
/// an operand, and a name, a number, a string, `)`, `]`, `}` or a postfix `++`/`--` ends one.
/// A run of `+` or `-` reads as pairs first, so it ends in an operator only when its length is
/// odd: `a+++/x/` is `a++ + /x/`. Keywords such as `return` read as names. The scan back stops
/// at the first byte that is neither white space nor the sign, so it never reaches the `/`
/// before, and each byte is read back at most once.
fn opens_regex(bytes: &[u8], at: usize) -> bool {
    let Some(last) = bytes[..at].iter().rposition(|b| !b.is_ascii_whitespace()) else {
        return true;
    };
    match bytes[last] {
        sign @ (b'+' | b'-') => {
            let run = bytes[..=last]
                .iter()
                .rev()
                .take_while(|&&b| b == sign)
                .count();
            run % 2 == 1
        }
        byte => b"{([,;:=!&|?*%<>~^".contains(&byte),
    }
}

/// A `{` or `}` in the code of the innermost `${ ... }`. A `}` that matches no `{` ends the
/// interpolation and returns to the template string.
fn interpolation_brace(templates: &mut Vec<Interpolation>, open: bool) -> State {
    let Some((quote, start, depth)) = templates.last_mut() else {
        return State::Code;
    };
    if open {
        *depth += 1;
    } else if *depth > 0 {
        *depth -= 1;
    } else {
        let (quote, start) = (*quote, *start);
        templates.pop();
        return State::Quote { quote, start };
    }
    State::Code
}

/// One step inside a string that opened at `start`. Returns the state after it and moves
/// `at` forward. A string that closes is recorded in `strings`, when given.
fn in_quote(
    bytes: &[u8],
    at: &mut usize,
    (quote, start): (Quote, usize),
    strings: Option<&mut Vec<Range<usize>>>,
) -> State {
    let here = &bytes[*at..];
    if bytes[*at] == b'\\' {
        // A backslash takes the next byte, and a CRLF as one.
        *at += 2;
        if bytes.get(*at - 1) == Some(&b'\r') && bytes.get(*at) == Some(&b'\n') {
            *at += 1;
        }
        State::Quote { quote, start }
    } else if here.starts_with(quote.delim.as_bytes()) {
        *at += quote.delim.len();
        if let Some(strings) = strings {
            strings.push(start..*at);
        }
        State::Code
    } else if matches!(bytes[*at], b'\n' | b'\r') && !quote.multiline {
        *at += 1;
        State::Code
    } else {
        *at += 1;
        State::Quote { quote, start }
    }
}

/// A sigil at `at` opens a quote that runs to its closer whatever it holds, so nothing inside
/// it is a comment.
fn sigil_quote(here: &[u8], at: usize) -> Option<(usize, State)> {
    let (len, delim) = sigil(here)?;
    Some((
        at + len,
        State::Quote {
            quote: Quote {
                delim,
                multiline: true,
                char_literal: false,
            },
            start: at,
        },
    ))
}

/// Look for something that starts at `at` in code. Returns the next offset and state. A
/// char literal is recorded in `strings`, when given, so a docstring pass can skip it.
fn code(
    source: &str,
    syntax: &Syntax,
    (at, bom, at_line_start): (usize, usize, bool),
    comments: &mut Vec<Range<usize>>,
    strings: Option<&mut Vec<Range<usize>>>,
) -> Option<(usize, State)> {
    let bytes = source.as_bytes();
    let here = &bytes[at..];
    for block in syntax.blocks {
        let (open, close, nested, line_start) = match *block {
            Block::Fixed {
                open,
                close,
                nested,
                line_start,
                ..
            } => (open, close.to_owned(), nested, line_start),
            Block::Lua => match lua_open(here) {
                Some((open, close)) => (open, close, false, false),
                None => continue,
            },
        };
        if here.starts_with(open.as_bytes()) && (!line_start || at_line_start) {
            return Some((
                at + open.len(),
                State::Block {
                    start: at,
                    open,
                    close,
                    nested,
                    depth: 1,
                    line_start,
                },
            ));
        }
    }
    if syntax.backslash_char && here.first() == Some(&b'\\') {
        // One character, then any letters or digits (`\newline`, `\u0041`).
        let first = source.get(at + 1..)?.chars().next()?;
        let mut end = at + 1 + first.len_utf8();
        while bytes.get(end).is_some_and(u8::is_ascii_alphanumeric) {
            end += 1;
        }
        return Some((end, State::Code));
    }
    // A leading `#![` is a Rust inner attribute, not a shebang.
    let shebang = at == bom
        && here.get(2) != Some(&b'[')
        && syntax
            .shebang
            .iter()
            .any(|marker| here.starts_with(marker.as_bytes()));
    let marker = syntax
        .line
        .iter()
        .any(|marker| here.starts_with(marker.as_bytes()))
        || shebang;
    if marker {
        let end = comment_end(bytes, at, syntax.continuation);
        comments.push(at..end);
        return Some((end, State::Code));
    }
    if syntax.long_strings
        && let Some((len, close)) = long_bracket(here)
    {
        return Some((at + len, State::Long { close }));
    }
    if syntax.raw_strings
        && let Some((len, close)) = raw_string(bytes, at)
    {
        return Some((at + len, State::Long { close }));
    }
    if syntax.sigils
        && let Some(next) = sigil_quote(here, at)
    {
        return Some(next);
    }
    for quote in syntax.strings {
        if !here.starts_with(quote.delim.as_bytes()) {
            continue;
        }
        if quote.char_literal {
            // `x'` and `(x)'` are adjoints, not the start of a char literal.
            if syntax.adjoint && at > bom && is_adjoint_base(bytes[at - 1]) {
                continue;
            }
            // The delimiter is ASCII, so `at` is a code point boundary.
            if let Some(len) = source.get(at..).and_then(char_literal) {
                if let Some(strings) = strings {
                    strings.push(at..at + len);
                }
                return Some((at + len, State::Code));
            }
            continue;
        }
        return Some((
            at + quote.delim.len(),
            State::Quote {
                quote: *quote,
                start: at,
            },
        ));
    }
    None
}

/// Whether a `'` after `byte` is Julia's adjoint operator: it follows a name, a number, a
/// closing bracket or another `'`.
const fn is_adjoint_base(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || byte >= 0x80
        || matches!(byte, b'_' | b')' | b']' | b'}' | b'\'')
}

/// An Elixir sigil opener at the start of `text` and its closer: `~` and a lower-case
/// letter or an upper-case name, then a delimiter. A heredoc delimiter comes first.
fn sigil(text: &[u8]) -> Option<(usize, &'static str)> {
    let rest = text.strip_prefix(b"~")?;
    let name = match rest.first()? {
        b'a'..=b'z' => 1,
        b'A'..=b'Z' => rest
            .iter()
            .take_while(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
            .count(),
        _ => return None,
    };
    let open = rest.get(name..)?;
    let close = if open.starts_with(b"\"\"\"") {
        "\"\"\""
    } else if open.starts_with(b"'''") {
        "'''"
    } else {
        match open.first()? {
            b'"' => "\"",
            b'\'' => "'",
            b'(' => ")",
            b'[' => "]",
            b'{' => "}",
            b'<' => ">",
            b'|' => "|",
            b'/' => "/",
            _ => return None,
        }
    };
    Some((1 + name + close.len(), close))
}

/// The end of a line comment that starts at `from`. With `continuation`, a backslash
/// right before a line terminator carries the comment onto the next line.
fn comment_end(bytes: &[u8], from: usize, continuation: bool) -> usize {
    let mut end = line_end(bytes, from);
    while continuation && end > from && bytes[end - 1] == b'\\' && end < bytes.len() {
        let next = if bytes[end] == b'\r' && bytes.get(end + 1) == Some(&b'\n') {
            end + 2
        } else {
            end + 1
        };
        end = line_end(bytes, next);
    }
    end
}

/// The index of the line terminator at or after `from`, or the end of the source.
fn line_end(bytes: &[u8], from: usize) -> usize {
    bytes[from..]
        .iter()
        .position(|&byte| matches!(byte, b'\n' | b'\r'))
        .map_or(bytes.len(), |offset| from + offset)
}

/// The length of a character literal at the start of `text`, which begins with `'`.
fn char_literal(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.get(1) == Some(&b'\\') {
        // An escape such as `\n`, `\'` or `\u{1F600}`: skip the escaped character, then
        // the literal closes at the next `'` within 12 bytes. The search is over bytes, and
        // `'` is ASCII, so a multi-byte character in the window cannot hide it.
        let escaped = text.get(2..)?.chars().next()?;
        let start = 2 + escaped.len_utf8();
        let close = bytes
            .get(start..)?
            .iter()
            .take(12)
            .position(|&byte| byte == b'\'')?;
        return Some(start + close + 1);
    }
    let first = text.get(1..)?.chars().next()?;
    if matches!(first, '\'' | '\n' | '\r') {
        return None;
    }
    let end = 1 + first.len_utf8();
    (bytes.get(end) == Some(&b'\'')).then_some(end + 1)
}

/// A Rust raw string opener at `at` and its closer: `r"` and `"`, or `br##"` and `"##`.
/// The prefix must start a token, so `bar"` is an identifier and a plain string.
fn raw_string(bytes: &[u8], at: usize) -> Option<(usize, String)> {
    if at > 0 && (bytes[at - 1].is_ascii_alphanumeric() || matches!(bytes[at - 1], b'_' | 0x80..)) {
        return None;
    }
    let here = &bytes[at..];
    let prefix = match here {
        [b'r', ..] => 1,
        [b'b' | b'c', b'r', ..] => 2,
        _ => return None,
    };
    let hashes = here[prefix..].iter().take_while(|&&b| b == b'#').count();
    (here.get(prefix + hashes) == Some(&b'"'))
        .then(|| (prefix + hashes + 1, format!("\"{}", "#".repeat(hashes))))
}

/// A Lua long-bracket string opener and its closer: `[[` and `]]`, or `[==[` and `]==]`.
fn long_bracket(text: &[u8]) -> Option<(usize, String)> {
    let rest = text.strip_prefix(b"[")?;
    let level = rest.iter().take_while(|&&byte| byte == b'=').count();
    if rest.get(level) != Some(&b'[') {
        return None;
    }
    Some((level + 2, format!("]{}]", "=".repeat(level))))
}

/// A Lua long-bracket comment opener and its closer, such as `--[==[` and `]==]`.
fn lua_open(text: &[u8]) -> Option<(&'static str, String)> {
    let rest = text.strip_prefix(b"--[")?;
    let level = rest.iter().take_while(|&&byte| byte == b'=').count();
    if rest.get(level) != Some(&b'[') {
        return None;
    }
    // The opener varies with the level, so state keeps the closer and a fixed opener
    // that never matches a nested form: Lua comments do not nest.
    Some(("--[", format!("]{}]", "=".repeat(level))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Language;

    #[test]
    fn the_scan_stops_one_step_past_the_budget_on_a_large_input() {
        let source = "// word\n".repeat(500_000);
        let result = scan(&source, Language::Rust.syntax(), 100);
        assert_eq!(result.err(), Some(OverBudget { steps: 101 }));
    }

    #[test]
    fn the_scan_keeps_its_comments_within_the_budget() {
        let source = "// a\n// b\n// c\n";
        let scan = scan(source, Language::Rust.syntax(), 1_000).expect("within budget");
        assert_eq!(scan.comments.len(), 3);
    }
}
