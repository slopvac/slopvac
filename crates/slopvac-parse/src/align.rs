//! Prose builder and text alignment.
//!
//! A parser hands over decoded text and the source range it came from. [`align`] walks the
//! two together and emits projection tokens: identity runs, entities, backslash escapes
//! and soft wraps. Source the decoded text does not contain is a gap.

use pulldown_cmark::{Event, Parser};
use slopvac_model::Span;

use crate::mask::Masked;
use crate::{Projection, TokenKind};

/// Collects tokens for one prose block.
#[derive(Debug, Default)]
pub(crate) struct ProseBuilder {
    tokens: Vec<(TokenKind, String, Span)>,
    /// The token count when the space after a comment was last taken as the comment's gap.
    /// A text event that is only that space adds no token, so this keeps a second event,
    /// such as a decoded `&#32;`, from being taken as the same gap.
    gap_taken_at: Option<usize>,
    /// The index of the last token with projected text, so a run of empty comment tokens
    /// is not scanned again on every separator.
    last_text_at: Option<usize>,
}

impl ProseBuilder {
    pub(crate) fn push(&mut self, kind: TokenKind, text: &str, src: Span) {
        if !text.is_empty() {
            self.last_text_at = Some(self.tokens.len());
        }
        self.tokens.push((kind, text.to_owned(), src));
    }

    /// The last non-empty projected text. Masked comments have none.
    fn last_text(&self) -> Option<&str> {
        #[cfg(test)]
        crate::work::add(&crate::work::TOKEN_SCANS, 1);
        self.last_text_at
            .and_then(|at| self.tokens.get(at))
            .map(|(_, text, _)| text.as_str())
    }

    /// A synthetic space after the last token. Skipped when no text came before it and
    /// after whitespace.
    pub(crate) fn wrap(&mut self) {
        if self
            .last_text()
            .is_none_or(|text| text.ends_with(char::is_whitespace))
        {
            return;
        }
        let at = self.tokens.last().map_or(0, |(_, _, src)| src.end());
        self.push(TokenKind::Wrap, " ", Span::empty(at));
    }

    /// Take the space after a comment as the comment's own gap, once: when the last token is
    /// a masked comment, the text before it ends in whitespace and no space after this
    /// comment was taken yet. The space after the comment is then a second space of the
    /// same gap.
    pub(crate) fn take_comment_gap(&mut self) -> bool {
        let gap = matches!(self.tokens.last(), Some((TokenKind::Masked, text, _)) if text.is_empty())
            && self.ends_in_space()
            && self.gap_taken_at != Some(self.tokens.len());
        if gap {
            self.gap_taken_at = Some(self.tokens.len());
        }
        gap
    }

    /// Whether the last projected text ends in whitespace.
    pub(crate) fn ends_in_space(&self) -> bool {
        self.last_text()
            .is_some_and(|text| text.ends_with(char::is_whitespace))
    }

    /// Whether any token has projected text.
    pub(crate) fn has_text(&self) -> bool {
        self.last_text().is_some()
    }

    /// Build the projection. Wraps with no text after them go. With `trim`, trailing
    /// whitespace of the last identity run goes too, which is what is left of a stripped
    /// heading attribute.
    pub(crate) fn finish(mut self, trim: bool) -> Option<Projection> {
        let tail = self
            .tokens
            .iter()
            .rposition(|(kind, text, _)| *kind != TokenKind::Wrap && !text.is_empty())
            .map_or(0, |i| i + 1);
        let mut index = 0;
        self.tokens.retain(|(kind, ..)| {
            index += 1;
            !(index > tail && *kind == TokenKind::Wrap)
        });
        if trim
            && let Some((TokenKind::Identity, text, src)) = self
                .tokens
                .iter_mut()
                .rev()
                .find(|(_, text, _)| !text.is_empty())
        {
            let kept = text.trim_end().len();
            if kept < text.len() {
                text.truncate(kept);
                *src = Span::new(src.start(), src.start() + kept).expect("kept <= len");
            }
        }
        self.tokens
            .retain(|(kind, text, _)| !(text.is_empty() && matches!(kind, TokenKind::Identity)));
        if self.tokens.is_empty() {
            return None;
        }
        let mut projection = Projection::new();
        for (kind, text, src) in &self.tokens {
            projection.push(*kind, text, *src);
        }
        Some(projection)
    }
}

/// One token in masked coordinates. `Wrap` carries no range.
struct Raw {
    kind: TokenKind,
    text: String,
    start: usize,
    end: usize,
}

/// What a literal U+0000 projects as. `CommonMark` section 2.3 replaces it with U+FFFD, and
/// the projection masks inline code as U+0000, so a kept one would read as a code span.
const NUL_REPLACEMENT: &str = "\u{FFFD}";

/// Align `value`, the decoded text of the node at masked range `node`, with `masked`.
///
/// When the two do not line up, the whole node becomes one opaque token, which still
/// maps every match back to the node.
pub(crate) fn align(
    builder: &mut ProseBuilder,
    coords: &Masked,
    masked: &str,
    node: (usize, usize),
    value: &str,
) {
    let (node_start, node_end) = node;
    let tokens = walk(&masked[node_start..node_end], node_start, value).unwrap_or_else(|| {
        vec![Raw {
            kind: TokenKind::Opaque,
            text: value.replace('\0', NUL_REPLACEMENT),
            start: node_start,
            end: node_end,
        }]
    });
    for token in tokens {
        if token.kind == TokenKind::Wrap {
            builder.wrap();
        } else {
            let span = coords.span(token.start, token.end);
            builder.push(token.kind, &token.text, span);
        }
    }
}

fn walk(src: &str, base: usize, value: &str) -> Option<Vec<Raw>> {
    let mut tokens: Vec<Raw> = Vec::new();
    let (mut i, mut j) = (0, 0);
    // Start of the open identity run, in `src` and `value`.
    let mut run: Option<(usize, usize)> = None;
    let flush = |tokens: &mut Vec<Raw>, run: &mut Option<(usize, usize)>, i: usize, j: usize| {
        if let Some((si, sj)) = run.take() {
            tokens.push(Raw {
                kind: TokenKind::Identity,
                text: value[sj..j].to_owned(),
                start: base + si,
                end: base + i,
            });
        }
    };
    while j < value.len() {
        let vc = value[j..].chars().next()?;
        let sc = src[i..].chars().next()?;
        if matches!(vc, '\n' | '\r') {
            // A soft wrap, with any of the three line endings. Trailing blanks, the
            // terminator and the next line's quote marker and indentation are gaps.
            flush(&mut tokens, &mut run, i, j);
            j += if value[j..].starts_with("\r\n") { 2 } else { 1 };
            while src[i..].starts_with([' ', '\t']) {
                i += 1;
            }
            i += if src[i..].starts_with("\r\n") {
                2
            } else if src[i..].starts_with(['\n', '\r']) {
                1
            } else {
                return None;
            };
            while src[i..].starts_with([' ', '\t', '>']) {
                i += 1;
            }
            tokens.push(Raw {
                kind: TokenKind::Wrap,
                text: " ".to_owned(),
                start: 0,
                end: 0,
            });
            continue;
        }
        if sc == '&'
            && let Some(len) = entity_len(&src[i..])
            && let Some(decoded) = decode_entity(&src[i..i + len])
            && value[j..].starts_with(&decoded)
        {
            flush(&mut tokens, &mut run, i, j);
            let take = decoded.len();
            tokens.push(Raw {
                kind: TokenKind::Entity,
                text: decoded,
                start: base + i,
                end: base + i + len,
            });
            i += len;
            j += take;
            continue;
        }
        if sc == '\\'
            && let Some(next) = src[i + 1..].chars().next()
            && next.is_ascii_punctuation()
            && next == vc
        {
            flush(&mut tokens, &mut run, i, j);
            let len = 1 + next.len_utf8();
            tokens.push(Raw {
                kind: TokenKind::Backslash,
                text: next.to_string(),
                start: base + i,
                end: base + i + len,
            });
            i += len;
            j += next.len_utf8();
            continue;
        }
        if sc == vc {
            if sc == '\0' {
                flush(&mut tokens, &mut run, i, j);
                // One token per run keeps allocation proportional to the number of runs.
                let count = nul_run(&src[i..], &value[j..]);
                tokens.push(replaced_nuls(base + i, count));
                i += count;
                j += count;
                continue;
            }
            run.get_or_insert((i, j));
            i += sc.len_utf8();
            j += vc.len_utf8();
            continue;
        }
        // Markup around the text, such as the angle brackets of an autolink.
        if matches!(sc, '<' | '>') {
            flush(&mut tokens, &mut run, i, j);
            i += 1;
            continue;
        }
        return None;
    }
    flush(&mut tokens, &mut run, i, j);
    src[i..]
        .chars()
        .all(|c| c.is_whitespace() || c == '>')
        .then_some(tokens)
}

/// Length of the run of literal U+0000 at the start of both `src` and `value`.
fn nul_run(src: &str, value: &str) -> usize {
    src.bytes()
        .zip(value.bytes())
        .take_while(|&(s, v)| s == 0 && v == 0)
        .count()
}

/// The one token for `count` literal U+0000 characters from masked offset `at`.
fn replaced_nuls(at: usize, count: usize) -> Raw {
    Raw {
        kind: TokenKind::Opaque,
        text: NUL_REPLACEMENT.repeat(count),
        start: at,
        end: at + count,
    }
}

/// Longest named reference: 31 letters and digits. Numeric ones are shorter.
const MAX_REFERENCE: usize = 33;

/// Length in bytes of a character reference at the start of `s`, `;` included.
///
/// Looks at no more than `MAX_REFERENCE + 1` bytes, so a run of `&` costs constant time
/// per character.
fn entity_len(s: &str) -> Option<usize> {
    let body = s.strip_prefix('&')?.as_bytes();
    let mut end = None;
    for (k, &b) in body.iter().take(MAX_REFERENCE + 1).enumerate() {
        #[cfg(test)]
        crate::work::add(&crate::work::ENTITY_BYTES, 1);
        match b {
            b';' => {
                end = Some(k);
                break;
            }
            b'#' if k == 0 => {}
            _ if b.is_ascii_alphanumeric() => {}
            _ => return None,
        }
    }
    let name = &body[..end?];
    let valid = match name.strip_prefix(b"#") {
        Some(digits) => match digits
            .strip_prefix(b"x")
            .or_else(|| digits.strip_prefix(b"X"))
        {
            Some(hex) => (1..=6).contains(&hex.len()) && hex.iter().all(u8::is_ascii_hexdigit),
            None => (1..=7).contains(&digits.len()) && digits.iter().all(u8::is_ascii_digit),
        },
        None => (1..=31).contains(&name.len()) && name[0].is_ascii_alphabetic(),
    };
    valid.then_some(name.len() + 2)
}

/// What a character reference decodes to, or `None` when the parser leaves it as text.
///
/// pulldown-cmark owns the entity table, so ask it.
fn decode_entity(reference: &str) -> Option<String> {
    let decoded: String = Parser::new(reference)
        .filter_map(|event| match event {
            Event::Text(text) => Some(text.into_string()),
            _ => None,
        })
        .collect();
    (decoded != reference).then_some(decoded)
}

#[cfg(test)]
mod tests {
    use super::{Raw, walk};
    use crate::work::{ENTITY_BYTES, TOKEN_SCANS, take};
    use slopvac_model::Span;

    /// Bytes examined for references while aligning `n` ampersands.
    fn entity_work(n: usize) -> usize {
        let text = "&".repeat(n);
        take(&ENTITY_BYTES);
        assert!(walk(&text, 0, &text).is_some());
        take(&ENTITY_BYTES)
    }

    #[test]
    fn a_run_of_nuls_is_one_token() {
        let text = "\0".repeat(1 << 20);
        let tokens: Vec<Raw> = walk(&text, 0, &text).expect("aligned");
        assert_eq!(tokens.len(), 1);
        assert_eq!((tokens[0].start, tokens[0].end), (0, text.len()));
        assert_eq!(tokens[0].text.chars().count(), text.len());
        assert!(tokens[0].text.chars().all(|c| c == '\u{FFFD}'));
    }

    #[test]
    fn a_run_of_ampersands_costs_constant_work_per_character() {
        // A search for `;` over the rest of the text would cost n * n / 2.
        for n in [1_000, 8_000, 64_000] {
            let work = entity_work(n);
            assert!(work <= 2 * n, "{work} bytes examined for {n} ampersands");
        }
    }

    #[test]
    fn a_long_name_costs_at_most_the_reference_limit_per_ampersand() {
        let text = format!("&{}", "a".repeat(50_000));
        take(&ENTITY_BYTES);
        let _ = walk(&text, 0, &text);
        assert!(take(&ENTITY_BYTES) <= 40);
    }

    /// Prose tokens read for `A. `, `n` comments each followed by a space, and `B.`.
    fn comment_run_scans(n: usize) -> usize {
        let source = format!("A. {}B.", "<!-- c --> ".repeat(n));
        take(&TOKEN_SCANS);
        let document = crate::parse_markdown(&source, Span::new(0, source.len()).expect("span"))
            .expect("parsed");
        let scans = take(&TOKEN_SCANS);
        let text = document.blocks[0]
            .projection
            .as_ref()
            .map(|p| p.text().to_owned());
        assert_eq!(text.as_deref(), Some("A. B."), "{n} comments");
        scans
    }

    #[test]
    fn a_run_of_comments_reads_each_token_a_bounded_number_of_times() {
        // A backward scan over the empty comment tokens on each separator would cost n * n / 2.
        let (small, big) = (comment_run_scans(1_000), comment_run_scans(2_000));
        assert!(small <= 8 * 1_000, "{small} token reads for 1000 comments");
        assert!(
            big <= 2 * small + 16,
            "{big} token reads for 2000, {small} for 1000"
        );
    }
}
