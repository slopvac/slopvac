//! Elixir docstrings: the string value of a `@moduledoc`, `@doc` or `@typedoc` attribute.
//!
//! The attribute starts a statement, at the start of a line or after `;`, outside any
//! bracket. Its value is one string literal, written plain or as a `~s` or `~S` sigil with
//! a quote delimiter, and nothing but blanks or a comment follows it on its line. Any other
//! value (`@doc false`, `@doc since: "1.0"`, `@doc "a" <> "b"`) leaves the string as code.
//! So does a value that the next line continues with an operator, as in `|> trim()`.

use std::ops::Range;

use super::{Visitor, is_word, line_end_len};

/// Where the walker is in a doc attribute.
enum State {
    /// Not in a doc attribute.
    Idle,
    /// After the attribute name, before its value.
    Attribute,
    /// After the string value, on its line.
    Value(Range<usize>),
    /// After the line that holds the value: the next code decides whether it continues.
    Ended(Range<usize>),
}

pub(super) struct Walker {
    /// Bracket nesting. A line end starts a statement only at depth zero.
    depth: usize,
    /// Nothing but blanks and comments precede this point in its statement.
    statement_start: bool,
    state: State,
    found: Vec<Range<usize>>,
}

impl Walker {
    pub(super) const fn new() -> Self {
        Self {
            depth: 0,
            statement_start: true,
            state: State::Idle,
            found: Vec::new(),
        }
    }

    /// Something other than a blank, a comment or a line end follows in the code.
    fn token(&mut self, byte: u8) {
        match std::mem::replace(&mut self.state, State::Idle) {
            State::Ended(value) if !continues(byte) => self.found.push(value),
            State::Value(value) if byte == b';' => self.found.push(value),
            _ => {}
        }
    }

    fn newline(&mut self) {
        self.state = match std::mem::replace(&mut self.state, State::Idle) {
            State::Value(value) | State::Ended(value) => State::Ended(value),
            State::Idle | State::Attribute => State::Idle,
        };
        if self.depth == 0 {
            self.statement_start = true;
        }
    }
}

/// Whether a line that starts with `byte` continues the expression on the line before.
const fn continues(byte: u8) -> bool {
    matches!(
        byte,
        b'|' | b'.' | b'<' | b'>' | b'=' | b'+' | b'-' | b'*' | b'/' | b'&' | b'^' | b'\\'
    )
}

/// The doc attribute names.
fn is_doc_attribute(name: &[u8]) -> bool {
    matches!(name, b"moduledoc" | b"doc" | b"typedoc")
}

/// Whether a literal the lexer shields can be documentation: a string, a charlist, or a
/// `~s` or `~S` sigil with a quote delimiter. Other sigils, such as `~r/.../` or
/// `~S(...)`, are code.
fn is_doc_literal(literal: &[u8]) -> bool {
    matches!(
        literal,
        [b'"' | b'\'', ..] | [b'~', b's' | b'S', b'"' | b'\'', ..]
    )
}

impl Visitor for Walker {
    fn code(&mut self, bytes: &[u8], range: Range<usize>, _before_string: bool) {
        let end = range.end;
        let mut at = range.start;
        while at < end {
            let byte = bytes[at];
            match byte {
                b' ' | b'\t' | b'\x0c' => at += 1,
                b'\n' | b'\r' => {
                    at += line_end_len(bytes, at);
                    self.newline();
                }
                _ => {
                    let start_attribute = byte == b'@' && self.statement_start && self.depth == 0;
                    self.token(byte);
                    self.statement_start = false;
                    at += 1;
                    match byte {
                        b'(' | b'[' | b'{' => self.depth += 1,
                        b')' | b']' | b'}' => self.depth = self.depth.saturating_sub(1),
                        b';' if self.depth == 0 => self.statement_start = true,
                        _ => {}
                    }
                    if start_attribute {
                        let name_end =
                            at + bytes[at..end].iter().take_while(|&&b| is_word(b)).count();
                        let name = &bytes[at..name_end];
                        let glued = matches!(bytes.get(name_end), Some(b'?' | b'!'));
                        if is_doc_attribute(name) && !glued {
                            self.state = State::Attribute;
                        }
                        at = name_end;
                    } else if is_word(byte) {
                        // The rest of a word is one token.
                        at += bytes[at..end].iter().take_while(|&&b| is_word(b)).count();
                    }
                }
            }
        }
    }

    fn comment(&mut self) {}

    fn string(&mut self, bytes: &[u8], range: Range<usize>) {
        self.state = match std::mem::replace(&mut self.state, State::Idle) {
            State::Attribute if is_doc_literal(&bytes[range.start..range.end]) => {
                State::Value(range)
            }
            State::Ended(value) => {
                self.found.push(value);
                State::Idle
            }
            State::Attribute | State::Idle | State::Value(_) => State::Idle,
        };
        self.statement_start = false;
    }

    fn finish(mut self) -> Vec<Range<usize>> {
        if let State::Value(value) | State::Ended(value) = self.state {
            self.found.push(value);
        }
        self.found
    }
}
