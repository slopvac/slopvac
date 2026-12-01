//! Julia docstrings: a string right before the definition it documents.
//!
//! The string starts a statement at the top level or directly inside a `module`: at the
//! start of a line, or after `;`, outside any bracket and any other block, and not where
//! the line before leaves an expression open (`x =`). It is plain, or has a `raw` or `doc`
//! prefix; other string macros such as `r"..."` are code. Nothing but blanks or a comment
//! follows it on its line, and the next line starts what it documents: a name, a
//! definition keyword such as `function`, `struct` or `const`, or a macro call. A blank
//! line or a comment line in between, or a keyword such as `end` or `return`, leaves the
//! string as code. A string right after `@doc` at the start of a statement is
//! documentation too.

use std::ops::Range;

use super::{Visitor, is_word, line_end_len};

/// Where the walker is around a docstring candidate.
enum State {
    Idle,
    /// After `@doc`, before its string.
    DocMacro,
    /// After a candidate string, on its line.
    Value(Range<usize>),
    /// At the start of the line after a candidate: the first code on it decides.
    Next(Range<usize>),
}

pub(super) struct Walker {
    /// Bracket nesting.
    depth: usize,
    /// One entry for each open `end` block at depth zero: whether it is a module.
    blocks: Vec<bool>,
    /// How many of `blocks` are not modules, so the check takes constant time.
    non_module: usize,
    /// Nothing but blanks and comments precede this point in its statement.
    statement_start: bool,
    /// The last code token leaves the expression open, so the next line continues it.
    open: bool,
    state: State,
    /// The start of a word glued to the next string, and whether it is `raw` or `doc`.
    prefix: Option<(usize, bool)>,
    found: Vec<Range<usize>>,
}

/// Keywords that open a block closed by `end`. `abstract` and `primitive` open one only
/// before `type`.
fn opens_block(word: &[u8]) -> bool {
    matches!(
        word,
        b"function"
            | b"macro"
            | b"struct"
            | b"begin"
            | b"let"
            | b"if"
            | b"for"
            | b"while"
            | b"try"
            | b"quote"
            | b"do"
    )
}

/// Words that cannot start what a docstring documents.
fn ends_candidate(word: &[u8]) -> bool {
    matches!(
        word,
        b"end"
            | b"else"
            | b"elseif"
            | b"catch"
            | b"finally"
            | b"return"
            | b"break"
            | b"continue"
            | b"using"
            | b"import"
            | b"export"
            | b"public"
            | b"if"
            | b"for"
            | b"while"
            | b"begin"
            | b"let"
            | b"try"
            | b"quote"
            | b"do"
            | b"in"
            | b"isa"
            | b"where"
            | b"true"
            | b"false"
    )
}

/// Whether a code byte leaves the expression open at the end of a line.
const fn is_operator(byte: u8) -> bool {
    matches!(
        byte,
        b'=' | b'+'
            | b'-'
            | b'*'
            | b'/'
            | b'\\'
            | b'^'
            | b'%'
            | b'&'
            | b'|'
            | b'<'
            | b'>'
            | b'!'
            | b'~'
            | b','
            | b':'
            | b'?'
            | b'$'
            | b'.'
            | b'('
            | b'['
            | b'{'
    )
}

/// A Julia identifier byte. `!` may end a name, as in `push!`.
const fn is_name(byte: u8) -> bool {
    is_word(byte) || byte == b'!'
}

impl Walker {
    pub(super) const fn new() -> Self {
        Self {
            depth: 0,
            blocks: Vec::new(),
            non_module: 0,
            statement_start: true,
            open: false,
            state: State::Idle,
            prefix: None,
            found: Vec::new(),
        }
    }

    /// A docstring may start here.
    fn may_document(&self) -> bool {
        self.statement_start && self.depth == 0 && self.non_module == 0
    }

    fn open_block(&mut self, module: bool) {
        self.blocks.push(module);
        if !module {
            self.non_module += 1;
        }
    }

    /// Code that is not a name or `@` follows: no candidate survives it.
    fn other(&mut self, byte: u8) {
        self.state = State::Idle;
        self.statement_start = false;
        self.open = is_operator(byte);
    }

    fn newline(&mut self) {
        self.state = match std::mem::replace(&mut self.state, State::Idle) {
            State::Value(value) => State::Next(value),
            State::Idle | State::DocMacro | State::Next(_) => State::Idle,
        };
        if self.depth == 0 && !self.open {
            self.statement_start = true;
        }
    }

    /// The word at `start..end` of `bytes`.
    fn word(&mut self, bytes: &[u8], start: usize, end: usize) {
        let word = &bytes[start..end];
        if let State::Next(value) = std::mem::replace(&mut self.state, State::Idle)
            && !ends_candidate(word)
        {
            self.found.push(value);
        }
        // `x.end` and `:end` are a field and a symbol, not keywords.
        let keyword = self.depth == 0 && (start == 0 || !matches!(bytes[start - 1], b'.' | b':'));
        if keyword {
            match word {
                b"end" => {
                    if self.blocks.pop() == Some(false) {
                        self.non_module -= 1;
                    }
                }
                b"module" | b"baremodule" => self.open_block(true),
                b"abstract" | b"primitive" if next_word(bytes, end) == b"type" => {
                    self.open_block(false);
                }
                _ if opens_block(word) => self.open_block(false),
                _ => {}
            }
        }
        self.statement_start = false;
        self.open = false;
    }
}

/// The word that follows `at` after blanks on the same line.
fn next_word(bytes: &[u8], at: usize) -> &[u8] {
    let start = at
        + bytes[at..]
            .iter()
            .take_while(|&&byte| matches!(byte, b' ' | b'\t'))
            .count();
    let end = start
        + bytes[start..]
            .iter()
            .take_while(|&&byte| is_name(byte))
            .count();
    &bytes[start..end]
}

impl Visitor for Walker {
    fn code(&mut self, bytes: &[u8], range: Range<usize>, before_string: bool) {
        let mut end = range.end;
        if before_string {
            let glued = bytes[range.start..end]
                .iter()
                .rev()
                .take_while(|&&byte| is_name(byte))
                .count();
            if glued > 0 {
                end -= glued;
                let ok = matches!(&bytes[end..range.end], b"raw" | b"doc");
                self.prefix = Some((end, ok));
            }
        }
        let mut at = range.start;
        while at < end {
            let byte = bytes[at];
            match byte {
                b' ' | b'\t' | b'\x0c' => at += 1,
                b'\n' | b'\r' => {
                    at += line_end_len(bytes, at);
                    self.newline();
                }
                b'@' => {
                    if let State::Next(value) = std::mem::replace(&mut self.state, State::Idle) {
                        self.found.push(value);
                    }
                    let name_start = at + 1;
                    let name_end = name_start
                        + bytes[name_start..end]
                            .iter()
                            .take_while(|&&byte| is_name(byte))
                            .count();
                    let doc = &bytes[name_start..name_end] == b"doc" && self.may_document();
                    self.statement_start = false;
                    self.open = false;
                    if doc {
                        self.state = State::DocMacro;
                    }
                    // The macro name is not a keyword.
                    at = name_end;
                }
                byte if is_word(byte) => {
                    let word_end = at + bytes[at..end].iter().take_while(|&&b| is_name(b)).count();
                    self.word(bytes, at, word_end);
                    at = word_end;
                }
                _ => {
                    match byte {
                        b'(' | b'[' | b'{' => self.depth += 1,
                        b')' | b']' | b'}' => self.depth = self.depth.saturating_sub(1),
                        _ => {}
                    }
                    self.other(byte);
                    if byte == b';' && self.depth == 0 {
                        self.statement_start = true;
                        self.open = false;
                    }
                    at += 1;
                }
            }
        }
    }

    fn comment(&mut self) {
        // A comment line between a candidate and its definition breaks the pair.
        if matches!(self.state, State::Next(_)) {
            self.state = State::Idle;
        }
    }

    fn string(&mut self, bytes: &[u8], range: Range<usize>) {
        let (start, prefix_ok) = self.prefix.take().unwrap_or((range.start, true));
        // A char literal, such as `'('`, is a value like any other, never documentation.
        let plain = prefix_ok && bytes[range.start] == b'"';
        let candidate = plain && self.may_document();
        match std::mem::replace(&mut self.state, State::Idle) {
            State::DocMacro if plain => self.found.push(start..range.end),
            State::Idle | State::Next(_) if candidate => {
                self.state = State::Value(start..range.end);
            }
            _ => {}
        }
        self.statement_start = false;
        self.open = false;
    }

    fn finish(self) -> Vec<Range<usize>> {
        self.found
    }
}
