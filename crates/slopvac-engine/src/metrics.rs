//! The metric rules: a counted measurement compared with a threshold.
//!
//! A port of `engine._run_metric` and `metrics` in the Python reference. A sentence metric
//! reports one hit per sentence over the threshold, a paragraph metric one per paragraph,
//! and a document metric at most one. Each hit gives the byte offset whose line the
//! finding carries; a metric finding has a line and no source range, as in 2.x.

use std::cell::OnceCell;
use std::ops::Range;

use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use slopvac_model::Span;
use slopvac_parse::{BlockKind, Document as Parsed, Projection, TokenKind};
use slopvac_rules::{Comparison, LexicalMatcher, MetricMatch, PennTag};
use slopvac_text::{
    PartOfSpeech, TaggedWord, TextError, TextType, adjectives_and_nouns, bold_spans,
    clause_boundaries, coordinated_items, count_words, dashes_as_aside, is_bold_colon_bullet,
    longest_noun_stack, plain_words, without_code_and_comments,
};

use crate::directives::Lines;
use crate::lint::EngineError;
use crate::pos::DocumentTags;
use crate::prepare::Prepared;

/// The tags of the document, tagged on the first call. Only a metric that reads tags calls
/// it, so a run whose metrics read none never tags.
pub(crate) type Tags<'t> = dyn Fn() -> Result<&'t DocumentTags, EngineError> + 't;

/// The part of speech of a Penn tag, as the metrics tell the tags apart. A tag outside
/// [`PennTag`] is none of the classes.
const fn part_of_speech(tag: Option<PennTag>) -> PartOfSpeech {
    match tag {
        Some(PennTag::Nn) => PartOfSpeech::Noun,
        Some(PennTag::Nns) => PartOfSpeech::PluralNoun,
        Some(PennTag::Nnp | PennTag::Nnps) => PartOfSpeech::ProperNoun,
        Some(PennTag::Jj | PennTag::Jjr | PennTag::Jjs) => PartOfSpeech::Adjective,
        Some(PennTag::Vbd | PennTag::Vbp | PennTag::Vbz | PennTag::Md) => PartOfSpeech::FiniteVerb,
        Some(PennTag::Prp) => PartOfSpeech::Pronoun,
        Some(PennTag::Dt) => PartOfSpeech::Determiner,
        Some(PennTag::Rb | PennTag::Rbr | PennTag::Rbs | PennTag::Wrb) => PartOfSpeech::Adverb,
        Some(PennTag::In) => PartOfSpeech::Preposition,
        Some(PennTag::PrpPossessive | PennTag::Pos) => PartOfSpeech::Possessive,
        Some(PennTag::Cd) => PartOfSpeech::Numeral,
        _ => PartOfSpeech::Other,
    }
}

/// The tagged words of the prose block at `block` that lie in `range` of its text, with
/// offsets from `range.start`.
fn words_in(tags: &DocumentTags, block: usize, range: Range<usize>) -> Vec<TaggedWord> {
    let tokens = tags.unit(block);
    let from = tokens.partition_point(|t| t.range.start < range.start);
    tokens[from..]
        .iter()
        .take_while(|t| t.range.end <= range.end)
        .map(|t| TaggedWord {
            range: t.range.start - range.start..t.range.end - range.start,
            pos: part_of_speech(t.tag),
        })
        .collect()
}

/// Where the bold label and its colon that open a paragraph end, as `**Expect:**` ends before
/// ` text` in `**Expect:** text`. The label is the paragraph's first inline, a strong span
/// whose text ends with a colon before it closes or that a colon follows. The parser finds
/// the span, so mismatched delimiters open none and emphasis nested inside it stays part of
/// it. `None` when the paragraph opens with no label.
fn bold_label_end(markup: &str) -> Option<usize> {
    let mut events = Parser::new(markup).into_offset_iter().filter(|(event, _)| {
        !matches!(
            event,
            Event::Start(Tag::Paragraph | Tag::List(_) | Tag::Item)
        )
    });
    let (Event::Start(Tag::Strong), strong) = events.next()? else {
        return None;
    };
    let (mut depth, mut colon_inside) = (1_usize, false);
    for (event, _) in events.by_ref() {
        match event {
            Event::Start(Tag::Strong) => depth += 1,
            Event::End(TagEnd::Strong) => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        colon_inside = matches!(&event, Event::Text(text) if text.ends_with(':'))
            || (colon_inside && matches!(event, Event::End(_)));
    }
    if colon_inside {
        return Some(strong.end);
    }
    match events.next()? {
        (Event::Text(text), after) if after.start == strong.end => {
            let gap = text.len() - text.trim_start().len();
            text[gap..].starts_with(':').then_some(strong.end + gap + 1)
        }
        _ => None,
    }
}

/// The sentence or paragraph that a hit measured.
#[derive(Debug, PartialEq)]
pub(crate) struct Unit<'t> {
    /// Where it sits in the source.
    pub(crate) span: Span,
    /// The projected text that holds it: its block.
    pub(crate) text: &'t str,
    /// The part of `text` that the measurement covers, without the quotation marks and the
    /// closing punctuation that wrap a quoted unit, so that a quotation detector sees a
    /// range inside the marks.
    pub(crate) range: Range<usize>,
}

/// `range` in `text` without the opening quotation marks and the closing marks and
/// sentence punctuation around it.
fn interior(text: &str, range: Range<usize>) -> Range<usize> {
    let inner = &text[range.clone()];
    let head = inner.len() - inner.trim_start_matches(['"', '“', '‘', '\'']).len();
    let tail = inner
        .trim_end_matches(['"', '”', '’', '\'', '.', '!', '?', ',', ';', ':'])
        .len();
    if head < tail {
        range.start + head..range.start + tail
    } else {
        range
    }
}

/// A measurement over the threshold.
#[derive(Debug, PartialEq)]
pub(crate) struct Hit<'t> {
    /// The measured unit, for the guards that read a source range. A document-wide
    /// measurement has none.
    pub(crate) unit: Option<Unit<'t>>,
    /// The byte offset whose line the finding reports.
    pub(crate) at: usize,
    /// The source span the finding reports, when it is not the span of the unit: the noun
    /// stack inside a sentence.
    pub(crate) focus: Option<Span>,
    /// The measured value, as `{match}` shows it.
    pub(crate) shown: String,
    /// The threshold, as `{replacement}` shows it.
    pub(crate) limit: String,
    /// The lines of the counted matches, for `{lines}`: set for a `pattern_per_1000_words`
    /// metric whose message shows them, `None` for every other metric.
    pub(crate) lines: Option<MatchLines>,
}

/// How many distinct lines `{lines}` names before it counts the rest.
pub(crate) const SHOWN_LINES: usize = 20;

/// The distinct lines that hold a counted match, in ascending order. Only the first
/// [`SHOWN_LINES`] are kept; the others are counted, so a document of any size keeps a fixed
/// number of lines.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct MatchLines {
    /// The first lines, 1-based.
    pub(crate) shown: Vec<usize>,
    /// How many further distinct lines hold a match.
    pub(crate) more: usize,
    /// The last line added.
    last: usize,
}

impl MatchLines {
    /// Add `line`, which is no lower than any line added before.
    fn add(&mut self, line: usize) {
        if line == self.last {
            return;
        }
        if self.shown.len() < SHOWN_LINES {
            self.shown.push(line);
        } else {
            self.more += 1;
        }
        self.last = line;
    }
}

/// What a `pattern_per_1000_words` metric counts: the compiled `pattern`, and whether its
/// message shows the lines of the matches (`{lines}`).
#[derive(Clone, Copy)]
pub(crate) struct Counted<'m> {
    pub(crate) pattern: &'m LexicalMatcher,
    pub(crate) lines: bool,
}

/// The common nouns `adjectives_per_noun` needs before it gives a ratio. Below it a single
/// adjective sets the value (`Plain words here.` would be 1.00), so the document measures 0.
const MIN_NOUNS: usize = 10;

/// What the rule reference says of a metric, by the metric's name.
pub trait MetricFacts {
    /// Whether the metric reads the part-of-speech tags of a document. A metric reads none
    /// unless the implementation says that it does.
    fn reads_tags(&self, _metric: &str) -> bool {
        false
    }
}

/// The metrics this engine measures.
#[derive(Debug, Clone, Copy, Default)]
pub struct BuiltInMetrics;

impl MetricFacts for BuiltInMetrics {
    fn reads_tags(&self, metric: &str) -> bool {
        matches!(
            metric,
            "multiword_noun_words"
                | "coordinated_items"
                | "enumerating_paragraph_words"
                | "adjectives_per_noun"
        )
    }
}

/// Whether the engine measures `metric`.
pub(crate) fn supported(metric: &str) -> bool {
    matches!(
        metric,
        "sentence_words"
            | "clause_boundaries"
            | "lead_in_words"
            | "paragraph_sentences"
            | "enumerating_paragraph_words"
            | "multiword_noun_words"
            | "coordinated_items"
            | "adjectives_per_noun"
            | "consecutive_bold_colon_bullets"
            | "bold_spans_per_1000_words"
            | "dash_per_1000_words"
            | "pattern_per_1000_words"
    )
}

fn exceeds(value: f64, comparison: Comparison, threshold: f64) -> bool {
    match comparison {
        Comparison::Gt => value > threshold,
        Comparison::Gte => value >= threshold,
        Comparison::Lt => value < threshold,
        Comparison::Lte => value <= threshold,
    }
}

/// STE 5.1, 6.3 and 5.5: the word cap that stands in for a threshold of 0.
const fn word_cap(text_type: TextType) -> f64 {
    match text_type {
        TextType::Procedural | TextType::Safety => 20.0,
        TextType::Descriptive | TextType::Any => 25.0,
    }
}

/// A threshold as a whole number, as 2.x shows it, plus `offset`. It works on the float, so
/// a threshold beyond the integer range shows in full.
fn whole(threshold: f64, offset: usize) -> String {
    // `+ 0.0` turns -0.0, the truncation of -0.5, into 0.0.
    format!("{:.0}", threshold.trunc() + float(offset) + 0.0)
}

#[allow(clippy::cast_precision_loss)]
const fn float(count: usize) -> f64 {
    count as f64
}

/// The offset in the projected text where the source from `end` on starts. A token that
/// straddles `end`, as `: text` after the label `**Note**` does, is cut inside when it copies
/// its source; any other straddling token goes whole.
fn projected_offset(projection: &Projection, end: usize) -> usize {
    let mut cut = 0;
    for t in projection.tokens() {
        if t.src.end() <= end {
            cut += t.text.len();
        } else {
            if t.src.start() < end {
                cut += if t.kind == TokenKind::Identity {
                    end - t.src.start()
                } else {
                    t.text.len()
                };
            }
            break;
        }
    }
    cut
}

/// A parsed document as the metrics read it.
pub(crate) struct Subject<'a> {
    prepared: &'a Prepared<'a>,
    parsed: &'a Parsed,
    lines: &'a Lines<'a>,
    front_matter: Option<Span>,
    prose: OnceCell<String>,
    markup: OnceCell<Result<String, TextError>>,
}

impl<'a> Subject<'a> {
    pub(crate) const fn new(
        prepared: &'a Prepared<'a>,
        parsed: &'a Parsed,
        lines: &'a Lines<'a>,
        front_matter: Option<Span>,
    ) -> Self {
        Self {
            prepared,
            parsed,
            lines,
            front_matter,
            prose: OnceCell::new(),
            markup: OnceCell::new(),
        }
    }

    /// The projected prose of every block, one block to a line.
    fn prose(&self) -> &str {
        self.prose.get_or_init(|| {
            let texts: Vec<&str> = self
                .prepared
                .blocks()
                .iter()
                .map(|b| b.projection.text())
                .collect();
            texts.join("\n")
        })
    }

    /// The running prose of the document, without labels: a heading, a table cell and the bold
    /// label that opens a paragraph or a list item, such as `**Expect:**`, are left out. A
    /// label names a part; it is not a noun with a modifier. Each entry is the index of a prose
    /// block and the range of its text that is running prose.
    fn running_prose(&self) -> Vec<(usize, Range<usize>)> {
        let source = self.lines.source();
        let mut ranges = Vec::new();
        for (index, b) in self.prepared.blocks().iter().enumerate() {
            if matches!(
                b.kind,
                BlockKind::Heading { .. } | BlockKind::TableCell { .. }
            ) {
                continue;
            }
            let len = b.projection.text().len();
            let label_end = if matches!(b.kind, BlockKind::Paragraph) {
                bold_label_end(&source[b.span().start()..b.span().end()])
            } else {
                None
            };
            let cut = label_end.map_or(0, |end| {
                projected_offset(b.projection, b.span().start() + end).min(len)
            });
            ranges.push((index, cut..len));
        }
        ranges
    }

    /// The source without code blocks and front matter, with markup intact. The hidden lines
    /// and the line breaks keep their bytes as spaces and `\n`, so an offset in the markup is
    /// the same offset in the source.
    fn markup(&self) -> Result<&str, TextError> {
        self.markup
            .get_or_init(|| {
                let mut skip = std::collections::HashSet::new();
                let mut hide = |span: Span| {
                    let last = span.end().saturating_sub(1).max(span.start());
                    skip.extend(self.lines.line_of(span.start())..=self.lines.line_of(last));
                };
                for block in &self.parsed.blocks {
                    if matches!(block.kind, BlockKind::CodeBlock { .. }) {
                        hide(block.span);
                    }
                }
                if let Some(front) = self.front_matter {
                    hide(front);
                }
                let source = self.lines.source();
                let mut kept = String::with_capacity(source.len());
                for (n, text) in self.lines.iter() {
                    // The line break before this line: `\r\n` is two bytes.
                    let gap = self.lines.start(n) - kept.len();
                    kept.extend(std::iter::repeat_n(' ', gap.saturating_sub(1)));
                    if gap > 0 {
                        kept.push('\n');
                    }
                    if skip.contains(&n) {
                        kept.extend(std::iter::repeat_n(' ', text.len()));
                    } else {
                        kept.push_str(text);
                    }
                }
                // The line break that ends the file, which no line follows.
                let gap = source.len() - kept.len();
                kept.extend(std::iter::repeat_n(' ', gap.saturating_sub(1)));
                if gap > 0 {
                    kept.push('\n');
                }
                without_code_and_comments(&kept)
            })
            .as_ref()
            .map(String::as_str)
            .map_err(Clone::clone)
    }

    /// The source offset where each table cell's content starts, in source order.
    fn cell_starts(&self) -> Vec<usize> {
        let source = self.lines.source();
        let mut starts: Vec<usize> = self
            .parsed
            .blocks
            .iter()
            .filter(|b| matches!(b.kind, BlockKind::TableCell { .. }))
            .map(|b| {
                let cell = &source[b.span.start()..b.span.end()];
                b.span.start() + (cell.len() - cell.trim_start_matches(['|', ' ', '\t']).len())
            })
            .collect();
        starts.sort_unstable();
        starts
    }

    /// Every hit of `m`. `text_type` is the rule's: a sentence-length rule skips sentences
    /// of another type. `counted` is what a `pattern_per_1000_words` metric counts; without it
    /// that metric measures nothing. `tags` gives the document's tags to the metrics that
    /// [`BuiltInMetrics`] says read them.
    pub(crate) fn measure(
        &'a self,
        m: &MetricMatch,
        text_type: TextType,
        counted: Option<Counted<'_>>,
        tags: &Tags<'_>,
    ) -> Result<Vec<Hit<'a>>, EngineError> {
        let (cmp, limit) = (m.comparison, m.threshold);
        Ok(match m.metric.as_str() {
            "sentence_words" => {
                self.sentences(
                    cmp,
                    // A threshold of 0 means the cap of the sentence's own text type.
                    |s| {
                        if limit == 0.0 {
                            word_cap(s.text_type)
                        } else {
                            limit
                        }
                    },
                    0,
                    |s| {
                        Ok((text_type == TextType::Any || s.text_type == text_type)
                            .then_some(s.word_count))
                    },
                )?
            }
            "clause_boundaries" => {
                self.sentences(cmp, |_| limit, 1, |s| clause_boundaries(&s.text).map(Some))?
            }
            "lead_in_words" => self.sentences(
                cmp,
                |_| limit,
                0,
                |s| {
                    s.text
                        .split_once(':')
                        .map(|(head, _)| count_words(head))
                        .transpose()
                },
            )?,
            name if BuiltInMetrics.reads_tags(name) => self.tagged(name, cmp, limit, tags()?)?,
            "paragraph_sentences" => {
                self.paragraphs(cmp, limit, |_, b| Ok(Some(b.sentences.len())))?
            }
            "consecutive_bold_colon_bullets" => {
                let (mut longest, mut run) = (0, 0);
                for (_, line) in self.lines.iter() {
                    if is_bold_colon_bullet(line)? {
                        run += 1;
                        longest = longest.max(run);
                    } else if !line.chars().all(char::is_whitespace) {
                        run = 0;
                    }
                }
                Self::document_hit(float(longest), cmp, limit)
            }
            "bold_spans_per_1000_words" => {
                let count = bold_spans(self.markup()?, &self.cell_starts())?;
                self.density(count, cmp, limit)
            }
            "dash_per_1000_words" => {
                let count = dashes_as_aside(self.markup()?)?;
                self.density(count, cmp, limit)
            }
            "pattern_per_1000_words" => counted.map_or_else(
                || Ok(Vec::new()),
                |counted| self.pattern_density(counted, cmp, limit),
            )?,
            _ => Vec::new(),
        })
    }

    /// Every hit of the metric `name`, one of the metrics that read the part-of-speech
    /// `tags` of the document.
    fn tagged(
        &'a self,
        name: &str,
        cmp: Comparison,
        limit: f64,
        tags: &DocumentTags,
    ) -> Result<Vec<Hit<'a>>, TextError> {
        match name {
            "multiword_noun_words" => self.sentences_focused(
                cmp,
                |_| limit,
                0,
                |block, s| {
                    let words = words_in(tags, block, s.start..s.end);
                    Ok(Some(longest_noun_stack(&s.text, &words)))
                },
            ),
            "coordinated_items" => self.sentences_focused(
                cmp,
                |_| limit,
                0,
                |block, s| {
                    let words = words_in(tags, block, s.start..s.end);
                    Ok(Some((coordinated_items(&s.text, &words)?, None)))
                },
            ),
            "enumerating_paragraph_words" => self.paragraphs(cmp, limit, |index, b| {
                let mut lists = 0;
                for s in &b.sentences {
                    let words = words_in(tags, index, s.start..s.end);
                    if coordinated_items(&s.text, &words)? >= 3 {
                        lists += 1;
                    }
                }
                if lists < 3 {
                    return Ok(None);
                }
                count_words(b.projection.text()).map(Some)
            }),
            "adjectives_per_noun" => {
                let (mut adjectives, mut nouns) = (0, 0);
                for (block, range) in self.running_prose() {
                    let (a, n) = adjectives_and_nouns(&words_in(tags, block, range));
                    adjectives += a;
                    nouns += n;
                }
                let value = if nouns < MIN_NOUNS {
                    0.0
                } else {
                    float(adjectives) / float(nouns)
                };
                Ok(Self::document_hit(value, cmp, limit))
            }
            _ => Ok(Vec::new()),
        }
    }

    /// One hit per sentence whose count `count` gives and which exceeds the threshold.
    /// `offset` shifts the numbers shown, for a count of boundaries that reads as clauses.
    fn sentences(
        &self,
        cmp: Comparison,
        limit: impl Fn(&slopvac_text::Sentence) -> f64,
        offset: usize,
        count: impl Fn(&slopvac_text::Sentence) -> Result<Option<usize>, TextError>,
    ) -> Result<Vec<Hit<'a>>, TextError> {
        self.sentences_focused(cmp, limit, offset, |_, s| Ok(count(s)?.map(|n| (n, None))))
    }

    /// [`Self::sentences`] where `count` also gives the byte range inside the sentence that
    /// the finding reports in place of the whole sentence. `count` gets the index of the
    /// sentence's prose block too.
    fn sentences_focused(
        &self,
        cmp: Comparison,
        limit: impl Fn(&slopvac_text::Sentence) -> f64,
        offset: usize,
        count: impl Fn(
            usize,
            &slopvac_text::Sentence,
        ) -> Result<Option<(usize, Option<Range<usize>>)>, TextError>,
    ) -> Result<Vec<Hit<'a>>, TextError> {
        let mut hits = Vec::new();
        for (index, block) in self.prepared.blocks().iter().enumerate() {
            for sentence in &block.sentences {
                let Some((n, focus)) = count(index, sentence)? else {
                    continue;
                };
                let limit = limit(sentence);
                if exceeds(float(n), cmp, limit) {
                    let span = block
                        .projection
                        .span_for_bytes(sentence.start, sentence.end);
                    let focus = focus.map(|r| {
                        block
                            .projection
                            .span_for_bytes(sentence.start + r.start, sentence.start + r.end)
                    });
                    hits.push(Hit {
                        unit: Some(Unit {
                            span,
                            text: block.projection.text(),
                            range: interior(block.projection.text(), sentence.start..sentence.end),
                        }),
                        at: span.start(),
                        focus,
                        shown: n.saturating_add(offset).to_string(),
                        limit: whole(limit, offset),
                        lines: None,
                    });
                }
            }
        }
        Ok(hits)
    }

    /// One hit per paragraph (not a list item or a quote) whose count exceeds the threshold.
    /// `count` gets the index of the prose block and the block.
    fn paragraphs(
        &self,
        cmp: Comparison,
        limit: f64,
        count: impl Fn(usize, &crate::prepare::ProseBlock<'_>) -> Result<Option<usize>, TextError>,
    ) -> Result<Vec<Hit<'a>>, TextError> {
        let mut hits = Vec::new();
        for (index, block) in self.prepared.blocks().iter().enumerate() {
            if !matches!(block.kind, BlockKind::Paragraph) || block.contained {
                continue;
            }
            let Some(n) = count(index, block)? else {
                continue;
            };
            if exceeds(float(n), cmp, limit) {
                let span = block
                    .projection
                    .span_for_bytes(0, block.projection.text().len());
                hits.push(Hit {
                    unit: Some(Unit {
                        span,
                        text: block.projection.text(),
                        range: interior(block.projection.text(), 0..block.projection.text().len()),
                    }),
                    at: span.start(),
                    focus: None,
                    shown: n.to_string(),
                    limit: whole(limit, 0),
                    lines: None,
                });
            }
        }
        Ok(hits)
    }

    /// A hit at the top of the file when a document-wide value exceeds the threshold.
    fn document_hit(value: f64, cmp: Comparison, limit: f64) -> Vec<Hit<'a>> {
        if exceeds(value, cmp, limit) {
            vec![Hit {
                unit: None,
                at: 0,
                focus: None,
                shown: format!("{value:.2}"),
                limit: format!("{limit:.2}"),
                lines: None,
            }]
        } else {
            Vec::new()
        }
    }

    /// The matches of `counted` in the markup per 1000 words of prose, with their lines when
    /// the message shows them.
    ///
    /// The scan counts each match as it is found and keeps none, so its memory does not grow
    /// with the number of matches. Masking turns each byte of inline code into a space, so a
    /// match can start inside a character of the source: its line is read from the byte
    /// offset alone, never through a column.
    fn pattern_density(
        &self,
        counted: Counted<'_>,
        cmp: Comparison,
        limit: f64,
    ) -> Result<Vec<Hit<'a>>, TextError> {
        let markup = self.markup()?;
        let mut count = 0_usize;
        let mut lines = counted.lines.then(MatchLines::default);
        counted.pattern.for_each_match(markup, |found| {
            count += 1;
            if let Some(lines) = &mut lines {
                lines.add(self.lines.line_of(found.start));
            }
        })?;
        let mut hits = self.density(count, cmp, limit);
        if let Some(hit) = hits.first_mut() {
            hit.lines = lines;
        }
        Ok(hits)
    }

    /// A markup count per 1000 words of prose.
    fn density(&self, count: usize, cmp: Comparison, limit: f64) -> Vec<Hit<'a>> {
        let words = plain_words(self.prose());
        let value = if words == 0 {
            0.0
        } else {
            float(count) / float(words) * 1000.0
        };
        Self::document_hit(value, cmp, limit)
    }
}
#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    /// The tags for a metric that reads none: a call fails the test.
    fn no_tags() -> Result<&'static DocumentTags, EngineError> {
        panic!("a metric that reads no tags asked for them")
    }

    #[rstest]
    #[case::star("**Expect:** text", Some(11))]
    #[case::list_item("- **Expect (negative):** text", Some(24))]
    #[case::underscore("__Note__: text", Some(9))]
    #[case::ordered_item("1. **Step**: text", Some(12))]
    #[case::inner_colon("**Build: a, b:** text", Some(16))]
    #[case::nested_emphasis("**Build: _a_ b:** text", Some(17))]
    #[case::nested_emphasis_before_the_close("**Build _b:_** text", Some(14))]
    #[case::mismatched_delimiters("**a:__ text", None)]
    #[case::bold_without_a_colon("**bold** text: more", None)]
    #[case::bold_after_text("Text **Expect:** more", None)]
    #[case::no_bold("Expect: text", None)]
    fn a_bold_label_is_the_strong_span_that_opens_the_paragraph(
        #[case] markup: &str,
        #[case] end: Option<usize>,
    ) {
        assert_eq!(bold_label_end(markup), end);
    }

    #[test]
    fn every_unit_of_a_block_reads_the_one_text_of_that_block() {
        let source = "One two. Three four. Five six. Seven eight.\n\nNine ten. Eleven twelve.\n";
        let body = Span::new(0, source.len()).unwrap();
        let parsed = slopvac_parse::parse_markdown(source, body).unwrap();
        let prepared = Prepared::new(source, &parsed).unwrap();
        let lines = Lines::new(source);
        let subject = Subject::new(&prepared, &parsed, &lines, None);
        let m: MetricMatch = serde_json::from_value(serde_json::json!(
            {"metric": "sentence_words", "threshold": 1, "comparison": "gt"}
        ))
        .unwrap();
        let hits = subject.measure(&m, TextType::Any, None, &no_tags).unwrap();
        assert_eq!(hits.len(), 6);
        let starts: Vec<*const u8> = prepared
            .blocks()
            .iter()
            .map(|b| b.projection.text().as_ptr())
            .collect();
        let texts: Vec<*const u8> = hits
            .iter()
            .map(|h| h.unit.as_ref().unwrap().text.as_ptr())
            .collect();
        // Four hits read the first block's text and two the second's, with no copy.
        assert_eq!(texts[..4], [starts[0]; 4]);
        assert_eq!(texts[4..], [starts[1]; 2]);
    }

    /// A pattern metric keeps no line of a match unless its message shows `{lines}`, and then
    /// keeps the first 20 lines and counts the rest, so the lines it keeps do not grow with the
    /// matches.
    #[rstest]
    #[case::without_lines(false, None)]
    #[case::with_lines(true, Some(((1..=20).collect(), 5)))]
    fn a_pattern_metric_keeps_lines_only_for_a_message_that_shows_them(
        #[case] shows_lines: bool,
        #[case] kept: Option<(Vec<usize>, usize)>,
    ) {
        let category = serde_json::json!({
            "schema_version": 3, "id": "cat", "title": "t", "description": "d",
            "rules": [{
                "id": "m", "name": "n", "message": "m", "severity": "suggestion",
                "scope": "document", "citation": {"source": "s"},
                "match": {"kind": "metric", "metric": "pattern_per_1000_words",
                          "threshold": 1, "pattern": "every"}
            }]
        });
        let set = slopvac_rules::RuleSet::from_sources(
            &slopvac_model::PluginId::new("core").unwrap(),
            vec![(std::path::PathBuf::from("cat.json"), category.to_string())],
            &slopvac_rules::CompileOptions::default(),
        )
        .unwrap();
        let loaded = &set.categories()[0].rules()[0];
        let slopvac_rules::Match::Metric(m) = &loaded.rule().match_ else {
            panic!("a metric rule");
        };
        let source = "every word here.\n".repeat(25);
        let body = Span::new(0, source.len()).unwrap();
        let parsed = slopvac_parse::parse_markdown(&source, body).unwrap();
        let prepared = Prepared::new(&source, &parsed).unwrap();
        let lines = Lines::new(&source);
        let subject = Subject::new(&prepared, &parsed, &lines, None);
        let counted = Counted {
            pattern: loaded.matcher().unwrap(),
            lines: shows_lines,
        };
        let hits = subject
            .measure(m, TextType::Any, Some(counted), &no_tags)
            .unwrap();
        assert_eq!(hits.len(), 1);
        let got = hits[0].lines.as_ref().map(|l| (l.shown.clone(), l.more));
        assert_eq!(got, kept);
    }

    /// The bold spans the bold-spray metric counts in a Markdown `source`.
    fn bold_count(source: &str) -> usize {
        let body = Span::new(0, source.len()).unwrap();
        let parsed = slopvac_parse::parse_markdown(source, body).unwrap();
        let prepared = Prepared::new(source, &parsed).unwrap();
        let lines = Lines::new(source);
        let subject = Subject::new(&prepared, &parsed, &lines, None);
        bold_spans(subject.markup().unwrap(), &subject.cell_starts()).unwrap()
    }

    #[rstest]
    #[case::pipe_in_prose("Use | **fast** for this mode.", 1)]
    #[case::pipes_without_a_table("A | B **c** |", 1)]
    #[case::two_spans_in_a_sentence("**one** and **two**.", 2)]
    #[case::bold_inside_a_cell("| a | b |\n|---|---|\n| x **y** | z |\n", 1)]
    #[case::bold_after_code_in_a_cell("| `code` **b** | z |\n|---|---|\n", 1)]
    #[case::pipe_in_a_code_span("Text with `|` then **b**.", 1)]
    #[case::list_item_with_a_pipe("- **Item** text | **more**", 2)]
    #[case::quoted_pipe_line("> | **q** |", 1)]
    #[case::bold_after_a_table("| a |\n|---|\n\n**after** the table.", 1)]
    #[case::crlf_pipe_line("Line one\r\n| **k** |", 1)]
    #[case::table_inside_a_fence("```\n| **k** |\n|---|\n```\n\n**b** here.", 1)]
    #[case::comment_before_a_cell_key("| <!-- c --> **k** | v |\n|---|---|\n", 1)]
    #[case::second_span_in_a_cell("| **k** a **b** |\n|---|\n", 1)]
    #[case::multibyte_comment_before_a_table("<!-- 中 -->\n| A | x **B** |\n|---|---|\n", 1)]
    #[case::multibyte_comment_inside_a_cell("| <!-- 中 --> x **B** | v |\n|---|---|\n", 1)]
    #[case::header_key("| **Mapping.** | text |\n|---|---|\n", 0)]
    #[case::body_row_keys("| a | b |\n|---|---|\n| **K** | **V** |\n", 0)]
    #[case::tight_key("|**tight**|x|\n|---|---|\n", 0)]
    #[case::key_after_a_code_cell("| `c` | **k** |\n|---|---|\n", 0)]
    #[case::quoted_table_key("> | **q** | r |\n> |---|---|\n", 0)]
    #[case::list_table_key("- | **k** | v |\n  |---|---|\n", 0)]
    #[case::crlf_table_key("Intro\r\n\r\n| **k** | v |\r\n|---|---|\r\n", 0)]
    #[case::key_after_a_fence("```\nx\n```\n\n| **k** | v |\n|---|---|\n", 0)]
    #[case::key_after_a_multibyte_cell("| é | **k** |\n|---|---|\n", 0)]
    #[case::keys_in_one_column("| **a** |\n|---|\n| **b** |\n| **c** |\n", 0)]
    #[case::key_after_a_multibyte_comment("<!-- 中 -->\n| **A** | v |\n|---|---|\n", 0)]
    #[case::key_after_a_comment_only_cell("| a | b |\n|---|---|\n| <!-- 中 --> | **K** |\n", 0)]
    fn a_bold_key_counts_only_where_the_parser_opens_a_table_cell_with_it(
        #[case] source: &str,
        #[case] counted: usize,
    ) {
        assert_eq!(bold_count(source), counted);
    }

    #[rstest]
    #[case("multiword_noun_words", true)]
    #[case("coordinated_items", true)]
    #[case("enumerating_paragraph_words", true)]
    #[case("adjectives_per_noun", true)]
    #[case("sentence_words", false)]
    fn built_in_metrics_say_which_metrics_read_tags(#[case] metric: &str, #[case] reads: bool) {
        assert_eq!(BuiltInMetrics.reads_tags(metric), reads, "{metric}");
    }
}
