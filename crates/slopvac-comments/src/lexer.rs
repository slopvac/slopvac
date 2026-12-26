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
//! - Heredocs, Ruby percent literals, and C++ and Swift raw strings are strings, so a
//!   comment marker inside one is not a comment and a quote inside one opens nothing.

use std::collections::{HashMap, VecDeque};
use std::ops::Range;

use crate::language::{Block, Docstrings, Heredocs, Quote, RawStrings, Syntax};

/// The comments in `source` and the number of steps the scan took.
pub(crate) struct Scan {
    pub(crate) comments: Vec<Range<usize>>,
    /// The terminated `"` and `'` strings, from opening to closing delimiter, when the
    /// syntax reads some strings as documentation (`Syntax::docstrings`). Empty otherwise.
    pub(crate) strings: Vec<Range<usize>>,
    pub(crate) steps: usize,
    /// The scan met a comment or string that does not close: it ended inside one, or a
    /// string that may not span lines met a line end.
    pub(crate) open: bool,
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
    /// A string that ends at a fixed closer, such as a Lua long-bracket string `[==[ ... ]==]`
    /// or a C++ raw string. Only `escape`, when set, escapes the byte after it, as `\#` does in
    /// a Swift `#"..."#` string.
    Long {
        close: String,
        escape: Option<String>,
    },
    /// A heredoc body, read one line per step from the start of a line.
    Heredoc(Heredoc),
    /// A Ruby percent literal. `depth` counts the open `open` delimiters when it pairs with
    /// `close`, such as `(` and `)`.
    Percent {
        open: u8,
        close: u8,
        depth: usize,
    },
}

/// The heredocs opened on the current line, whose bodies start on the next; the depth of the
/// open parentheses of a shell `((`, inside which `<<` is a shift; and the closer lines of the
/// file, built the first time an opener shows.
#[derive(Default)]
struct Pending<'a> {
    docs: VecDeque<Heredoc>,
    arithmetic: usize,
    closers: Option<Closers<'a>>,
}

/// Where each heredoc closer line of a file last starts, so an opener whose closer never
/// follows reads as code instead of hiding the rest of the file. Each line is keyed by the
/// delimiter it would close, by [`closer`], once for a plain heredoc and once for one whose
/// closer may be indented.
struct Closers<'a> {
    plain: HashMap<&'a [u8], usize>,
    indented: HashMap<&'a [u8], usize>,
}

impl<'a> Closers<'a> {
    /// Index the lines of `bytes`, charging one step per byte read to `steps`, so the pass
    /// stops with [`OverBudget`] once `steps` passes `max_steps`, and never reads past it.
    fn new(
        bytes: &'a [u8],
        form: Heredocs,
        steps: &mut usize,
        max_steps: usize,
    ) -> Result<Self, OverBudget> {
        let mut closers = Self {
            plain: HashMap::new(),
            indented: HashMap::new(),
        };
        let mut start = 0;
        while start < bytes.len() {
            // Look for the line end only within the budget left, then charge the line and its
            // terminator.
            let room = max_steps.saturating_sub(*steps);
            let rest = bytes.get(start..).unwrap_or_default();
            let len = rest
                .iter()
                .take(room)
                .position(|&byte| matches!(byte, b'\n' | b'\r'))
                .unwrap_or(rest.len());
            if len >= room {
                return Err(OverBudget {
                    steps: max_steps + 1,
                });
            }
            *steps += len + 1;
            let end = start + len;
            let line = rest.get(..len).unwrap_or_default();
            if let Some((delim, _)) = closer(line, form, false) {
                closers.plain.insert(delim, start);
            }
            if let Some((delim, _)) = closer(line, form, true) {
                closers.indented.insert(delim, start);
            }
            // Reading the byte after a `\r` costs a step: a CRLF takes it, and with no budget
            // left the next line could not be read anyway.
            start = end + 1;
            if rest.get(len) == Some(&b'\r') && start < bytes.len() {
                if *steps >= max_steps {
                    return Err(OverBudget {
                        steps: max_steps + 1,
                    });
                }
                if bytes.get(start) == Some(&b'\n') {
                    *steps += 1;
                    start += 1;
                }
            }
        }
        Ok(closers)
    }

    /// Whether a line that closes `doc` starts after `at`.
    fn follow(&self, doc: &Heredoc, at: usize) -> bool {
        let map = if doc.indented {
            &self.indented
        } else {
            &self.plain
        };
        map.get(&doc.delim[..]).is_some_and(|&start| start > at)
    }
}

/// A heredoc whose body has not ended: its delimiter, and whether its closer may be indented.
struct Heredoc {
    form: Heredocs,
    delim: Vec<u8>,
    indented: bool,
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
    // Heredocs opened on the current line, whose bodies start on the next.
    let mut heredocs = Pending::default();
    let mut at = 0;
    let mut steps = 0;
    let mut open = false;
    while at < bytes.len() {
        steps += 1;
        if steps > max_steps {
            return Err(OverBudget { steps });
        }
        if heredocs.closers.is_none()
            && syntax.heredocs != Heredocs::None
            && matches!(state, State::Code)
            && bytes.get(at..).is_some_and(|rest| rest.starts_with(b"<<"))
        {
            let closers = Closers::new(bytes, syntax.heredocs, &mut steps, max_steps)?;
            heredocs.closers = Some(closers);
        }
        let at_line_start = at == bom || at == 0 || matches!(bytes[at - 1], b'\n' | b'\r');
        state = match state {
            State::Code
                if let Some((next, state)) = heredoc_step(bytes, at, syntax, &mut heredocs) =>
            {
                at = next;
                state
            }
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
                    (&mut steps, max_steps),
                )?;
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
                (collect.then_some(&mut strings), &mut open),
            ),
            State::Long { close, escape } => {
                let here = bytes.get(at..).unwrap_or_default();
                if here.starts_with(close.as_bytes()) {
                    at += close.len();
                    State::Code
                } else {
                    at += escape
                        .as_ref()
                        .filter(|escape| here.starts_with(escape.as_bytes()))
                        .map_or(1, |escape| escape.len() + 1);
                    State::Long { close, escape }
                }
            }
            State::Heredoc(doc) => {
                let end = line_end(bytes, at);
                if let Some(code) = bytes.get(at..end).and_then(|line| closes(line, &doc)) {
                    at += code;
                    State::Code
                } else {
                    at = after_line_end(bytes, end);
                    State::Heredoc(doc)
                }
            }
            State::Percent { open, close, depth } => {
                let byte = bytes.get(at).copied();
                at += if byte == Some(b'\\') && close != b'\\' {
                    2
                } else {
                    1
                };
                match byte {
                    Some(b) if b == close && depth == 1 => State::Code,
                    Some(b) if b == close => State::Percent {
                        open,
                        close,
                        depth: depth - 1,
                    },
                    Some(b) if b == open => State::Percent {
                        open,
                        close,
                        depth: depth + 1,
                    },
                    _ => State::Percent { open, close, depth },
                }
            }
        };
    }
    open |= unclosed(&state, &templates, &heredocs);
    if let State::Block { start, .. } = state {
        comments.push(start..bytes.len());
    }
    Ok(Scan {
        comments,
        strings,
        steps,
        open,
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
    meter: (&mut usize, usize),
) -> Result<(usize, State), OverBudget> {
    let at = place.0;
    let byte = source.as_bytes()[at];
    if !templates.is_empty() && matches!(byte, b'{' | b'}') {
        return Ok((at + 1, interpolation_brace(templates, byte == b'{')));
    }
    if !templates.is_empty()
        && let Some(end) = regex_end(source.as_bytes(), at)
    {
        return Ok((end, State::Code));
    }
    // Only a leading shebang marker can open an inner attribute, so check it first and
    // charge the lookahead to the meter.
    let here = &source.as_bytes()[at..];
    let attribute = at == place.1
        && syntax.raw_strings == RawStrings::Rust
        && syntax
            .shebang
            .iter()
            .any(|marker| here.starts_with(marker.as_bytes()))
        && opens_attribute(here.get(2..).unwrap_or_default(), meter)?;
    Ok(code(source, syntax, place, comments, strings, attribute).unwrap_or((at + 1, State::Code)))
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

/// Whether a scan that ended in `state`, with `templates` and `heredocs` open, ended inside a
/// comment, a string, a template or a heredoc.
fn unclosed(state: &State, templates: &[Interpolation], heredocs: &Pending<'_>) -> bool {
    !matches!(state, State::Code) || !templates.is_empty() || !heredocs.docs.is_empty()
}

/// One step inside a string that opened at `start`. Returns the state after it and moves
/// `at` forward. A string that closes is recorded in `strings`, when given. A string that may
/// not span lines and meets a line end sets `broken`.
fn in_quote(
    bytes: &[u8],
    at: &mut usize,
    (quote, start): (Quote, usize),
    (strings, broken): (Option<&mut Vec<Range<usize>>>, &mut bool),
) -> State {
    let here = &bytes[*at..];
    if !quote.raw && bytes[*at] == b'\\' {
        // A backslash takes the next byte, and a CRLF as one.
        *at += 2;
        if bytes.get(*at - 1) == Some(&b'\r') && bytes.get(*at) == Some(&b'\n') {
            *at += 1;
        }
        State::Quote { quote, start }
    } else if here.starts_with(quote.delim.as_bytes()) {
        *at += quote.delim.len();
        if quote.raw {
            // `""""` ends with a quote in the string: the closer is the last three.
            *at += bytes.get(*at..).map_or(0, |rest| {
                rest.iter().take_while(|&&byte| byte == b'"').count()
            });
        }
        if let Some(strings) = strings {
            strings.push(start..*at);
        }
        State::Code
    } else if matches!(bytes[*at], b'\n' | b'\r') && !quote.multiline {
        *at += 1;
        *broken = true;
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
                raw: false,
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
    attribute: bool,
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
    // A leading `#![` is a Rust inner attribute, not a shebang. So is `#!` before a `[` that
    // only whitespace or comments separate from it, as `rustc` reads it.
    let shebang = at == bom
        && here.get(2) != Some(&b'[')
        && !attribute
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
    if let Some(next) = special_string(bytes, at, syntax) {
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

/// A string at `at` with its own opener, which no [`Quote`] describes: a Lua long bracket,
/// a raw string, a Ruby percent literal or an Elixir sigil.
fn special_string(bytes: &[u8], at: usize, syntax: &Syntax) -> Option<(usize, State)> {
    let here = bytes.get(at..)?;
    if syntax.long_strings
        && let Some((len, close)) = long_bracket(here)
    {
        return Some((
            at + len,
            State::Long {
                close,
                escape: None,
            },
        ));
    }
    let raw = match syntax.raw_strings {
        RawStrings::None => None,
        RawStrings::Rust => raw_string(bytes, at).map(|(len, close)| (len, close, None)),
        RawStrings::Cpp => cpp_raw_string(bytes, at).map(|(len, close)| (len, close, None)),
        RawStrings::Swift => swift_raw_string(bytes, at),
    };
    if let Some((len, close, escape)) = raw {
        return Some((at + len, State::Long { close, escape }));
    }
    if syntax.percent_strings
        && let Some(next) = percent_string(bytes, at)
    {
        return Some(next);
    }
    if syntax.sigils {
        return sigil_quote(here, at);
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

/// Whether `rest`, the text after a leading `#!`, goes on with `[` once `Pattern_White_Space`
/// and non-doc comments are skipped. `rustc` then reads an inner attribute, not a shebang
/// line. A doc comment is a token, so it is not skipped.
fn opens_attribute(rest: &[u8], meter: (&mut usize, usize)) -> Result<bool, OverBudget> {
    let (steps, max_steps) = meter;
    let mut at = 0;
    loop {
        let here = rest.get(at..).unwrap_or_default();
        let width = if let Some(width) = pattern_white_space(here) {
            width
        } else if here.starts_with(b"//") {
            let doc = here.starts_with(b"//!")
                || (here.starts_with(b"///") && !here.starts_with(b"////"));
            if doc {
                return Ok(false);
            }
            // `rustc` ends a `//` comment at LF only, so a bare CR stays inside it. Look no
            // further than the budget allows.
            let reach = here.len().min(max_steps.saturating_sub(*steps) + 1);
            here.get(..reach)
                .and_then(|head| head.iter().position(|&byte| byte == b'\n'))
                .unwrap_or(reach)
        } else if here.starts_with(b"/*") {
            let doc = here.starts_with(b"/*!")
                || (here.starts_with(b"/**")
                    && !here.starts_with(b"/***")
                    && !here.starts_with(b"/**/"));
            if doc {
                return Ok(false);
            }
            // One pass per token keeps the charge in step with the walk.
            let mut depth = 0_usize;
            let mut end = 0;
            loop {
                *steps += 1;
                if *steps > max_steps {
                    return Err(OverBudget { steps: *steps });
                }
                match here.get(end..) {
                    Some([b'/', b'*', ..]) => {
                        depth += 1;
                        end += 2;
                    }
                    Some([b'*', b'/', ..]) => {
                        depth = depth.saturating_sub(1);
                        end += 2;
                        if depth == 0 {
                            break;
                        }
                    }
                    Some([_, ..]) => end += 1,
                    _ => return Ok(false),
                }
            }
            at += end;
            continue;
        } else {
            return Ok(here.first() == Some(&b'['));
        };
        *steps += width;
        if *steps > max_steps {
            return Err(OverBudget { steps: *steps });
        }
        at += width;
    }
}

/// The byte width of the `Pattern_White_Space` character that starts `text`, if one does.
fn pattern_white_space(text: &[u8]) -> Option<usize> {
    match text {
        [b'\t'..=b'\r' | b' ', ..] => Some(1),
        [0xC2, 0x85, ..] => Some(2),
        // U+200E, U+200F, U+2028 and U+2029.
        [0xE2, 0x80, 0x8E | 0x8F | 0xA8 | 0xA9, ..] => Some(3),
        _ => None,
    }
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

/// The start of the line after the terminator at `end`, taking a CRLF as one.
fn after_line_end(bytes: &[u8], end: usize) -> usize {
    match bytes.get(end..) {
        Some([b'\r', b'\n', ..]) => end + 2,
        Some([_, ..]) => end + 1,
        _ => end,
    }
}

/// A heredoc step in code: at a line end with heredocs pending, the first body starts on the
/// next line; else a heredoc opener at `at` joins the pending ones and the line goes on as code.
fn heredoc_step<'a>(
    bytes: &'a [u8],
    at: usize,
    syntax: &Syntax,
    pending: &mut Pending<'a>,
) -> Option<(usize, State)> {
    match bytes.get(at..)? {
        [b'\n' | b'\r', ..] => {
            let doc = pending.docs.pop_front()?;
            return Some((after_line_end(bytes, at), State::Heredoc(doc)));
        }
        [b'(', b'(', ..] if pending.arithmetic == 0 && syntax.heredocs == Heredocs::Shell => {
            pending.arithmetic = 1;
        }
        [b'(', ..] if pending.arithmetic > 0 => pending.arithmetic += 1,
        [b')', ..] if pending.arithmetic > 0 => pending.arithmetic -= 1,
        _ => {}
    }
    let (len, doc) = heredoc_open(bytes, at, syntax.heredocs, pending.arithmetic > 0)?;
    if !pending.closers.as_ref()?.follow(&doc, at) {
        return None;
    }
    pending.docs.push_back(doc);
    Some((at + len, State::Code))
}

/// A heredoc opener at `at` and its length, through the delimiter word. `arithmetic` says a
/// shell `((` is open.
fn heredoc_open(
    bytes: &[u8],
    at: usize,
    form: Heredocs,
    arithmetic: bool,
) -> Option<(usize, Heredoc)> {
    let here = bytes.get(at..)?;
    let before = at
        .checked_sub(1)
        .and_then(|before| bytes.get(before))
        .copied();
    let (marker, indented) = match form {
        Heredocs::None => return None,
        // `<<<` is a here-string in shell and the PHP opener, never a shell heredoc.
        Heredocs::Shell if before == Some(b'<') || here.starts_with(b"<<<") => return None,
        Heredocs::Shell => (2, here.get(2) == Some(&b'-')),
        Heredocs::Ruby => (2, matches!(here.get(2), Some(b'-' | b'~'))),
        Heredocs::Php => (3, false),
    };
    let opener: &[u8] = if form == Heredocs::Php { b"<<<" } else { b"<<" };
    if !here.starts_with(opener) {
        return None;
    }
    let mut word = marker + usize::from(indented);
    if form != Heredocs::Ruby {
        // Shell and PHP allow blanks before the word; Ruby's `a << b` is a shift.
        word += here
            .get(word..)?
            .iter()
            .take_while(|&&byte| matches!(byte, b' ' | b'\t'))
            .count();
    }
    let (delim, len, quoted) = heredoc_word(here.get(word..)?, form)?;
    let upper = delim.first().is_some_and(u8::is_ascii_uppercase);
    if !heredoc_context_ok(bytes, at, form, quoted || upper, arithmetic) {
        return None;
    }
    let doc = Heredoc {
        form,
        delim: delim.to_vec(),
        indented,
    };
    Some((word + len, doc))
}

/// Whether a heredoc opener at `at` is not an operator. In shell, `<<` inside `((`, such as
/// `$((x << y))`, is a shift. In Ruby, `a<<'item'` right after an operand is a push, and after
/// a name and a blank, as in `a <<-b`, only a quoted or upper-case word (`puts <<~EOS`) reads as
/// a heredoc. `marked` says the word is quoted or starts upper-case.
fn heredoc_context_ok(
    bytes: &[u8],
    at: usize,
    form: Heredocs,
    marked: bool,
    arithmetic: bool,
) -> bool {
    match form {
        Heredocs::Shell => !arithmetic,
        Heredocs::Ruby => match operand_before(bytes, at) {
            Before::Adjacent => false,
            Before::Spaced => marked,
            Before::Other => true,
        },
        Heredocs::None | Heredocs::Php => true,
    }
}

/// What ends right before `at`: an operand touching it, an operand and blanks, or neither.
enum Before {
    Adjacent,
    Spaced,
    Other,
}

/// Whether an operand (a name, a number or a closing bracket) ends right before `at`, or before
/// blanks that end there. The scan back stops at the first byte that is not a blank, so each
/// blank run is read back once per opener after it.
fn operand_before(bytes: &[u8], at: usize) -> Before {
    let head = bytes.get(..at).unwrap_or_default();
    let blanks = head
        .iter()
        .rev()
        .take_while(|&&byte| matches!(byte, b' ' | b'\t'))
        .count();
    let operand = head
        .len()
        .checked_sub(blanks + 1)
        .and_then(|last| head.get(last))
        .is_some_and(|&byte| ends_operand(byte));
    match (operand, blanks) {
        (false, _) => Before::Other,
        (true, 0) => Before::Adjacent,
        (true, _) => Before::Spaced,
    }
}

/// Whether `byte` can end an operand: a name or number byte, or a closing bracket.
const fn ends_operand(byte: u8) -> bool {
    is_word_byte(byte) || matches!(byte, b')' | b']' | b'}')
}

/// The delimiter of a heredoc word at the start of `text`, the word's length, and whether
/// it was quoted: `'EOF'`, `"EOF"`, `\EOF` in shell, or a bare name.
fn heredoc_word(text: &[u8], form: Heredocs) -> Option<(&[u8], usize, bool)> {
    let quotes: &[u8] = match form {
        Heredocs::Ruby => b"'\"`",
        _ => b"'\"",
    };
    if let Some(&quote) = text.first().filter(|byte| quotes.contains(byte)) {
        let inner = text.get(1..)?;
        let len = inner
            .iter()
            .position(|&byte| byte == quote || matches!(byte, b'\n' | b'\r'))?;
        if inner.get(len) != Some(&quote) || len == 0 {
            return None;
        }
        return Some((inner.get(..len)?, len + 2, true));
    }
    let escaped = form == Heredocs::Shell && text.first() == Some(&b'\\');
    let name = text.get(usize::from(escaped)..)?;
    if !name
        .first()
        .is_some_and(|&byte| byte.is_ascii_alphabetic() || byte == b'_')
    {
        return None;
    }
    let len = name.iter().take_while(|&&byte| is_word_byte(byte)).count();
    Some((name.get(..len)?, len + usize::from(escaped), escaped))
}

/// Where code resumes in `line` when it ends the heredoc `doc`: at the line end, or in PHP right
/// after the delimiter.
fn closes(line: &[u8], doc: &Heredoc) -> Option<usize> {
    closer(line, doc.form, doc.indented)
        .filter(|(delim, _)| *delim == &doc.delim[..])
        .map(|(_, resume)| resume)
}

/// The delimiter that `line` would close a heredoc of `form` with, and where code resumes in
/// it. Shell `<<-` strips leading tabs and Ruby `<<-`/`<<~` leading blanks; the rest of the
/// line must equal the delimiter. A PHP closer is the name after any blanks, and code follows.
fn closer(line: &[u8], form: Heredocs, indented: bool) -> Option<(&[u8], usize)> {
    let skip = match form {
        Heredocs::None => return None,
        Heredocs::Shell if indented => line.iter().take_while(|&&byte| byte == b'\t').count(),
        Heredocs::Ruby if indented => line
            .iter()
            .take_while(|&&byte| matches!(byte, b' ' | b'\t'))
            .count(),
        Heredocs::Shell | Heredocs::Ruby => 0,
        Heredocs::Php => {
            let skip = line
                .iter()
                .take_while(|&&byte| matches!(byte, b' ' | b'\t'))
                .count();
            let rest = line.get(skip..)?;
            let word = rest.iter().take_while(|&&byte| is_word_byte(byte)).count();
            return Some((rest.get(..word)?, skip + word)).filter(|(word, _)| !word.is_empty());
        }
    };
    Some((line.get(skip..)?, line.len()))
}

/// A byte of a name: an ASCII letter, digit or `_`, or part of a non-ASCII character.
const fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

/// A Ruby percent literal opener at `at`, such as `%q(`, `%w[` or `%(`. A letter form takes
/// any punctuation delimiter; a bare `%` takes only an opening bracket, so `a % b` stays an
/// operator. Right after an operand `%` is a modulo, and after an operand and a blank only a
/// letter form (`puts %w[a b]`) opens a literal, so `a %(b)` stays a modulo.
fn percent_string(bytes: &[u8], at: usize) -> Option<(usize, State)> {
    let rest = bytes.get(at..)?.strip_prefix(b"%")?;
    let letter = rest.first().is_some_and(|byte| b"qQwWiIrsx".contains(byte));
    match operand_before(bytes, at) {
        Before::Adjacent => return None,
        Before::Spaced if !letter => return None,
        Before::Spaced | Before::Other => {}
    }
    let open = *rest.get(usize::from(letter))?;
    let close = match open {
        b'(' => b')',
        b'[' => b']',
        b'{' => b'}',
        b'<' => b'>',
        _ if letter && open.is_ascii_punctuation() => open,
        _ => return None,
    };
    Some((
        at + 2 + usize::from(letter),
        State::Percent {
            open,
            close,
            depth: 1,
        },
    ))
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

/// A C++ raw string opener at `at` and its closer: `R"x(` and `)x"`, with an optional `u8`,
/// `u`, `U` or `L` prefix. The prefix must start a token, and the delimiter is at most 16
/// bytes with no blank, parenthesis or backslash.
fn cpp_raw_string(bytes: &[u8], at: usize) -> Option<(usize, String)> {
    if at
        .checked_sub(1)
        .and_then(|before| bytes.get(before))
        .is_some_and(|&byte| is_word_byte(byte))
    {
        return None;
    }
    let here = bytes.get(at..)?;
    let prefix = [&b"u8R\""[..], b"uR\"", b"UR\"", b"LR\"", b"R\""]
        .into_iter()
        .find(|prefix| here.starts_with(prefix))?
        .len();
    let rest = here.get(prefix..)?;
    let delim = rest.iter().take(17).position(|&byte| byte == b'(')?;
    let name = rest.get(..delim)?;
    if name
        .iter()
        .any(|byte| byte.is_ascii_whitespace() || matches!(byte, b')' | b'\\' | b'"'))
    {
        return None;
    }
    // The slice sits between ASCII bytes, so it is whole UTF-8 whenever the source is.
    let name = std::str::from_utf8(name).ok()?;
    Some((prefix + delim + 1, format!("){name}\"")))
}

/// A Swift raw string opener at `at` and its closer: `#"` and `"#`, `##"` and `"##`, or
/// `#"""` and `"""#`, and its escape, `\#` with as many hashes. Only the start of a `#` run
/// opens one, so each run is counted once.
fn swift_raw_string(bytes: &[u8], at: usize) -> Option<(usize, String, Option<String>)> {
    if at.checked_sub(1).and_then(|before| bytes.get(before)) == Some(&b'#') {
        return None;
    }
    let here = bytes.get(at..)?;
    let hashes = here.iter().take_while(|&&byte| byte == b'#').count();
    let rest = here.get(hashes..).filter(|_| hashes > 0)?;
    let quotes = if rest.starts_with(b"\"\"\"") {
        3
    } else if rest.starts_with(b"\"") {
        1
    } else {
        return None;
    };
    Some((
        hashes + quotes,
        format!("{}{}", "\"".repeat(quotes), "#".repeat(hashes)),
        Some(format!("\\{}", "#".repeat(hashes))),
    ))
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
    fn the_attribute_lookahead_stops_one_step_past_the_budget() {
        let block = format!(" /*{}*/ [", " x".repeat(100_000));
        let line = format!(" //{}\n[", " x".repeat(100_000));
        let space = format!("{}[", " ".repeat(100_000));
        for rest in [block, line, space] {
            let mut steps = 0;
            let result = opens_attribute(rest.as_bytes(), (&mut steps, 1));
            assert_eq!(result, Err(OverBudget { steps: 2 }), "{}", &rest[..8]);
            assert_eq!(steps, 2);
        }
    }

    #[test]
    fn the_scan_with_a_one_step_budget_stops_on_a_shebang_line_and_a_big_comment() {
        let source = format!("#! /*{}*/ [cfg(a)]\n", " x".repeat(100_000));
        let result = scan(&source, Language::Rust.syntax(), 1);
        assert_eq!(result.err(), Some(OverBudget { steps: 2 }));
    }

    #[test]
    fn the_scan_keeps_its_comments_within_the_budget() {
        let source = "// a\n// b\n// c\n";
        let scan = scan(source, Language::Rust.syntax(), 1_000).expect("within budget");
        assert_eq!(scan.comments.len(), 3);
    }

    const NONE: [&str; 0] = [];

    /// The text of each comment `source` holds when read as `language`.
    fn comments(source: &str, language: Language) -> Vec<&str> {
        let scan = scan(source, language.syntax(), 100_000).expect("within budget");
        scan.comments
            .into_iter()
            .map(|range| source.get(range).expect("comment on a char boundary"))
            .collect()
    }

    #[test]
    fn a_shell_heredoc_body_is_a_string_and_the_opener_line_is_code() {
        let source = "cat <<EOF # opener\n# body\nEOF\n# after\n";
        assert_eq!(comments(source, Language::Shell), ["# opener", "# after"]);
    }

    #[test]
    fn quoted_and_escaped_shell_heredoc_words_lose_their_quotes() {
        for opener in ["<<'EOF'", "<<\"EOF\"", "<<\\EOF", "<< EOF"] {
            let source = format!("cat {opener}\n# body\nEOF\n# after\n");
            assert_eq!(comments(&source, Language::Shell), ["# after"], "{opener}");
        }
    }

    #[test]
    fn a_heredoc_whose_closer_never_follows_reads_as_code() {
        assert_eq!(
            comments("cat <<EOF\n# a\n# b\n", Language::Shell),
            ["# a", "# b"]
        );
        assert_eq!(comments("x = <<~TXT\n# a\n", Language::Ruby), ["# a"]);
        assert_eq!(comments("$s = <<<EOT\n// a\n", Language::Php), ["// a"]);
        assert_eq!(comments("EOF\ncat <<EOF\n# a\n", Language::Shell), ["# a"]);
    }

    #[test]
    fn a_php_heredoc_closer_line_goes_on_as_code() {
        let source = "$s = <<<EOT\nx\nEOT; $t = \"\n// in\n\";\n// after\n";
        assert_eq!(comments(source, Language::Php), ["// after"]);
    }

    #[test]
    fn shell_arithmetic_holds_no_heredoc_until_its_parentheses_close() {
        let split = "x=$((1\n<< y))\n# c\ny\n";
        assert_eq!(comments(split, Language::Shell), ["# c"]);
        let after = "cat $((1)) <<EOF\n# body\nEOF\n# after\n";
        assert_eq!(comments(after, Language::Shell), ["# after"]);
    }

    #[test]
    fn a_ruby_push_or_shift_of_locals_is_not_a_heredoc() {
        assert_eq!(comments("a<<'item'\n# c\nitem\n", Language::Ruby), ["# c"]);
        let locals = "a = 1; b = 2\na <<-b\n# c\nb\n";
        assert_eq!(comments(locals, Language::Ruby), ["# c"]);
        let call = "puts <<~EOS\n# body\nEOS\n# after\n";
        assert_eq!(comments(call, Language::Ruby), ["# after"]);
    }

    #[test]
    fn a_backslash_delimited_ruby_percent_string_ends_at_its_second_backslash() {
        assert_eq!(comments("x = %q\\hi\\# keep\n", Language::Ruby), ["# keep"]);
    }

    #[test]
    fn a_ruby_modulo_after_an_operand_opens_no_percent_string() {
        assert_eq!(comments("x = a %(b # c\n)\n", Language::Ruby), ["# c"]);
        assert_eq!(comments("puts %w(a #b) # c\n", Language::Ruby), ["# c"]);
    }

    #[test]
    fn a_swift_raw_string_skips_its_hash_escapes() {
        let source = "#\"a\"b\\#\"# // inside\"# // after\n";
        assert_eq!(comments(source, Language::Swift), ["// after"]);
    }

    #[test]
    fn a_dash_heredoc_closer_may_follow_tabs_but_not_spaces() {
        let tabs = "cat <<-EOF\n# body\n\t\tEOF\n# after\n";
        assert_eq!(comments(tabs, Language::Shell), ["# after"]);
        // With no line that closes it, the opener reads as code.
        let spaces = "cat <<-EOF\n# body\n  EOF\n# after\n";
        assert_eq!(comments(spaces, Language::Shell), ["# body", "# after"]);
        let plain = "cat <<EOF\n# body\n\tEOF\n# after\n";
        assert_eq!(comments(plain, Language::Shell), ["# body", "# after"]);
    }

    #[test]
    fn a_quoted_shell_delimiter_keeps_its_outer_blanks() {
        let source = "cat <<' EOF '\n# body\n EOF \n# after\n";
        assert_eq!(comments(source, Language::Shell), ["# after"]);
    }

    #[test]
    fn a_ruby_heredoc_closer_takes_no_trailing_blank() {
        let source = "x = <<~EOF\nEOF \n# body\nEOF\n# after\n";
        assert_eq!(comments(source, Language::Ruby), ["# after"]);
    }

    #[test]
    fn the_closer_index_charges_the_lines_it_reads() {
        let source = format!("cat <<A\n{}A\n", "x\n".repeat(1_000));
        let steps = scan(&source, Language::Shell.syntax(), 100_000)
            .expect("within budget")
            .steps;
        assert!(steps > 2_000, "{steps}");
        assert!(scan(&source, Language::Shell.syntax(), 1_500).is_err());
    }

    #[test]
    fn the_closer_index_charges_both_bytes_of_a_crlf() {
        let index = |source: &str, max_steps| {
            let mut steps = 0;
            let result = Closers::new(source.as_bytes(), Heredocs::Shell, &mut steps, max_steps);
            (result.err(), steps)
        };
        // `A\r` fits in two steps, the `\n` does not.
        assert_eq!(index("A\r\n", 2).0, Some(OverBudget { steps: 3 }));
        assert_eq!(index("A\r\n", 3), (None, 3));
        assert_eq!(index(&"A\r\n".repeat(3), 100), (None, 9));
        assert_eq!(index("A\rB\n", 100), (None, 4));
        assert_eq!(index("A\nB\n", 100), (None, 4));
    }

    #[test]
    fn the_closer_index_stops_at_the_budget_inside_one_long_line() {
        // The main scan reads the heredoc and the comment line in a few steps; only the index
        // reads the long line byte by byte.
        let source = format!("cat <<A\nA\n# {}\n", "x".repeat(1_000_000));
        let result = scan(&source, Language::Shell.syntax(), 100);
        assert_eq!(result.err(), Some(OverBudget { steps: 101 }));
    }

    #[test]
    fn two_heredocs_on_one_line_read_their_bodies_in_turn() {
        let source = "cat <<A <<B\n# a\nA\n# b\nB\n# after\n";
        assert_eq!(comments(source, Language::Shell), ["# after"]);
    }

    #[test]
    fn a_shell_here_string_and_an_arithmetic_shift_are_not_heredocs() {
        assert_eq!(comments("cat <<< EOF\n# c\n", Language::Shell), ["# c"]);
        assert_eq!(
            comments("echo $((x << y))\n# c\n", Language::Shell),
            ["# c"]
        );
        let next_line = "echo $((1))\ncat <<EOF\n# body\nEOF\n";
        assert_eq!(comments(next_line, Language::Shell), NONE);
    }

    #[test]
    fn a_ruby_squiggly_or_dash_heredoc_closer_may_be_indented() {
        for opener in ["<<~TXT", "<<-TXT", "<<~'TXT'", "<<-\"TXT\""] {
            let source = format!("x = {opener}\n# body\n    TXT\n# after\n");
            assert_eq!(comments(&source, Language::Ruby), ["# after"], "{opener}");
        }
        let bare = "x = <<TXT\n# body\n  TXT\nTXT\n# after\n";
        assert_eq!(comments(bare, Language::Ruby), ["# after"]);
    }

    #[test]
    fn a_ruby_shift_is_not_a_heredoc() {
        assert_eq!(comments("a<<b\n# c\n", Language::Ruby), ["# c"]);
        assert_eq!(comments("a << b\n# c\n", Language::Ruby), ["# c"]);
    }

    #[test]
    fn a_php_heredoc_closer_may_be_indented_and_followed_by_code() {
        let source = "f(<<<'EOT'\n  // body\n  EOT);\n// after\n";
        assert_eq!(comments(source, Language::Php), ["// after"]);
        let longer = "$s = <<<EOT\n// body\nEOTX\nEOT;\n// after\n";
        assert_eq!(comments(longer, Language::Php), ["// after"]);
    }

    #[test]
    fn ruby_percent_strings_nest_their_paired_delimiters() {
        let nested = "x = %q(a(b)c # in) # after\n";
        assert_eq!(comments(nested, Language::Ruby), ["# after"]);
        for source in [
            "%w[# a] # b\n",
            "%Q{# a} # b\n",
            "%<# a> # b\n",
            "%q|# a| # b\n",
        ] {
            assert_eq!(comments(source, Language::Ruby), ["# b"], "{source}");
        }
        assert_eq!(comments("%q(a\\)# in) # b\n", Language::Ruby), ["# b"]);
    }

    #[test]
    fn a_ruby_modulo_is_not_a_percent_string() {
        assert_eq!(comments("a % b # c\n", Language::Ruby), ["# c"]);
        assert_eq!(comments("a %= 2 # c\n", Language::Ruby), ["# c"]);
    }

    #[test]
    fn a_cpp_raw_string_ends_at_its_delimiter() {
        assert_eq!(comments("R\"x()x\" // c\n", Language::Cpp), ["// c"]);
        let source = "s = R\"x(a)\" // in\n)x\"; // c\n";
        assert_eq!(comments(source, Language::Cpp), ["// c"]);
        for prefix in ["u8R", "uR", "UR", "LR"] {
            let source = format!("s = {prefix}\"(// in)\"; // c\n");
            assert_eq!(comments(&source, Language::Cpp), ["// c"], "{prefix}");
        }
    }

    #[test]
    fn a_name_ending_in_r_does_not_open_a_cpp_raw_string() {
        assert_eq!(comments("nameR\"(\" // c\n", Language::Cpp), ["// c"]);
        assert_eq!(comments("R\"x(\" // c\n", Language::C), ["// c"]);
    }

    #[test]
    fn a_swift_raw_string_ends_at_its_hashes() {
        assert_eq!(
            comments("#\"a\"b // in\"# // c\n", Language::Swift),
            ["// c"]
        );
        assert_eq!(
            comments("##\"\"#// in\"## // c\n", Language::Swift),
            ["// c"]
        );
        let multi = "#\"\"\"\n\"\"\"\n// in\n\"\"\"# // c\n";
        assert_eq!(comments(multi, Language::Swift), ["// c"]);
    }

    #[test]
    fn a_kotlin_raw_string_ends_at_the_last_quote_of_its_closing_run() {
        assert_eq!(
            comments("\"\"\"a\\\"\"\" // c\n", Language::Kotlin),
            ["// c"]
        );
        assert_eq!(
            comments("\"\"\"a\"\"\"\" // c\n", Language::Kotlin),
            ["// c"]
        );
    }
}
