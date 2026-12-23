//! Sentence-level `requirement` and `enforced-invariant` taggers.
//!
//! Evidence: the detector prototype (`slopvac-8l4.2.14`) tagged 9% of sentences with each
//! tagger and lost no observed true positive. The paragraph-level invariant form was too
//! loose, so only the sentence-level form exists here.

use crate::{
    BlockKind, BlockView, DocumentView, Error, Pattern, SentenceView, Tag, TagSink, Tagger,
};

use super::text::clean;

const NORMATIVE: &str = r"\b(?:must(?:\s+not)?|required|requires?|cannot|can['’]t|can\s+not|shall(?:\s+not)?|should\s+not)\b|(?<![\w-])only(?![\w-])|(?:^\W*|[.!?:;]\s+)never\s+(?=[a-z])";
const NEGATED_IMPERATIVE: &str = r"^\W*(?:do not|don['’]t|avoid|never)\b";
const NEGATED_LITERAL: &str = r"\b(?:not|no|never|without|neither|nor)\s+(?:\w+\s+){0,3}(?:`[^`]+`|--?[a-z][\w-]+|(?:\.{0,2}/)[\w./-]+)";
const ENFORCEMENT: &str = r"\b(?:rejects?|rejected|refus(?:es?|ed)|den(?:y|ies|ied)|blocks?|blocked|validat(?:es?|ed)|enforc(?:es?|ed)|prevents?|prevented|requires?|drops?|dropped|ignores?|ignored|fails?|failed|errors?|returns?\s+an?\s+error)\b";
const MECHANISM: &str = r"\b(?:because|since)\b|,\s*so\s|;\s*so\s|\bso that\b";

/// A line that opens with an `Expect` label (`**Expect:**`, `**Expect (negative):**`).
const EXPECT_LABEL: &str = r"^\W*Expect(?:\s*\([^)]*\))?\s*:";

/// How [`sentence_tags`] reads beyond a single sentence.
#[derive(Clone, Copy, Default)]
struct Reach<'a> {
    /// A sentence also tags when the next sentence of its block would.
    next_sentence: bool,
    /// A block that opens with this label tags every sentence.
    label: Option<&'a Pattern>,
    /// A heading tags when the first paragraph of its section would.
    headings: bool,
}

/// The sentences of one block with what the test found in each.
struct Read<'a> {
    sentences: Vec<SentenceView<'a>>,
    found: Vec<Option<String>>,
}

fn sentence_tags(
    doc: &dyn DocumentView,
    kind: &str,
    confidence: f32,
    reach: Reach<'_>,
    test: impl Fn(&str) -> Result<Option<String>, Error>,
    sink: &mut TagSink,
) -> Result<(), Error> {
    let blocks = doc.blocks();
    // Each sentence is tested once, so a heading that looks ahead adds no second read.
    let mut read: Vec<Option<Read<'_>>> = Vec::with_capacity(blocks.len());
    for b in &blocks {
        if matches!(b.kind, BlockKind::Heading | BlockKind::CodeBlock) {
            read.push(None);
            continue;
        }
        let sentences = doc.sentences(b)?;
        let mut found = Vec::with_capacity(sentences.len());
        for s in &sentences {
            found.push(test(s.text)?);
        }
        read.push(Some(Read { sentences, found }));
    }
    for (i, b) in blocks.iter().enumerate() {
        let Some(this) = &read[i] else {
            if b.kind == BlockKind::Heading
                && reach.headings
                && let Some(evidence) = section_evidence(&blocks[i + 1..], &read[i + 1..])
            {
                sink.push_with(|| Tag {
                    kind: kind.to_string(),
                    span: b.span.clone(),
                    confidence,
                    evidence: format!("{evidence} (first paragraph of the section)").into(),
                })?;
            }
            continue;
        };
        let labelled = match reach.label {
            Some(p) => p.is_match(b.text)?,
            None => false,
        };
        for (n, s) in this.sentences.iter().enumerate() {
            let evidence = if labelled {
                Some(format!("{kind}: expectation label"))
            } else if let Some(own) = &this.found[n] {
                Some(own.clone())
            } else if reach.next_sentence {
                this.found
                    .get(n + 1)
                    .and_then(Option::as_ref)
                    .map(|next| format!("{next} (next sentence)"))
            } else {
                None
            };
            if let Some(evidence) = evidence {
                sink.push_with(|| Tag {
                    kind: kind.to_string(),
                    span: s.span.clone(),
                    confidence,
                    evidence: evidence.into(),
                })?;
            }
        }
    }
    Ok(())
}

/// The evidence of the first sentence of the first paragraph of a section that the test
/// accepted. `blocks` starts right behind the heading; the section ends at the next heading.
fn section_evidence(blocks: &[BlockView<'_>], read: &[Option<Read<'_>>]) -> Option<String> {
    for (b, r) in blocks.iter().zip(read) {
        match b.kind {
            BlockKind::Heading => break,
            BlockKind::Paragraph => return r.as_ref()?.found.iter().flatten().next().cloned(),
            _ => {}
        }
    }
    None
}

/// Tags sentences that state a requirement.
pub struct RequirementTagger {
    normative: Pattern,
    negated_imperative: Pattern,
    negated_literal: Pattern,
    expect_label: Pattern,
}

impl RequirementTagger {
    /// Compile the patterns.
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            normative: Pattern::new_caseless(NORMATIVE)?,
            negated_imperative: Pattern::new_caseless(NEGATED_IMPERATIVE)?,
            negated_literal: Pattern::new_caseless(NEGATED_LITERAL)?,
            expect_label: Pattern::new(EXPECT_LABEL)?,
        })
    }
}

impl Tagger for RequirementTagger {
    fn id(&self) -> &'static str {
        "requirement"
    }

    fn emitted_tags(&self) -> Vec<&str> {
        vec!["requirement"]
    }

    fn tag(&self, doc: &dyn DocumentView) -> Result<Vec<Tag>, Error> {
        let mut sink = TagSink::unbounded();
        self.tag_into(doc, &mut sink)?;
        Ok(sink.into_tags())
    }

    fn tag_into(&self, doc: &dyn DocumentView, sink: &mut TagSink) -> Result<(), Error> {
        sentence_tags(
            doc,
            "requirement",
            0.8,
            Reach {
                label: Some(&self.expect_label),
                ..Reach::default()
            },
            |s| {
                let cleaned = clean(s);
                if let Some(m) = self.normative.find(&cleaned)? {
                    let word = cleaned[m]
                        .trim_matches(|c: char| !c.is_alphanumeric())
                        .to_lowercase();
                    return Ok(Some(format!("requirement: normative marker `{word}`")));
                }
                if self.negated_imperative.is_match(&cleaned)? {
                    return Ok(Some("requirement: negated imperative".to_string()));
                }
                Ok(self
                    .negated_literal
                    .find(s)?
                    .map(|m| format!("requirement: negated literal `{}`", &s[m])))
            },
            sink,
        )
    }
}

/// Tags sentences that say how a guarantee is enforced.
pub struct EnforcedInvariantTagger {
    enforcement: Pattern,
    mechanism: Pattern,
    noun_forms: Pattern,
    verb_cues: Pattern,
}

impl EnforcedInvariantTagger {
    /// Compile the patterns.
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            enforcement: Pattern::new_caseless(ENFORCEMENT)?,
            mechanism: Pattern::new_caseless(MECHANISM)?,
            noun_forms: Pattern::new_caseless(NOUN_FORMS)?,
            verb_cues: Pattern::new_caseless(VERB_CUES)?,
        })
    }

    /// An enforcement verb that is not itself negated ("never rejects", "does not block").
    fn enforcement_verb(&self, text: &str) -> Result<Option<String>, Error> {
        let mut from = 0;
        let mut preceding = Preceding::new(text);
        while let Some(m) = self.enforcement.find(&text[from..])? {
            let start = from + m.start;
            let end = from + m.end;
            preceding.advance_to(start);
            if !preceding.negated() && self.cue_allows(&text[start..end], preceding.previous())? {
                return Ok(Some(text[start..end].to_lowercase()));
            }
            from = end;
        }
        Ok(None)
    }

    /// Whether a match may tag, given the token right before it. Forms outside [`NOUN_FORMS`]
    /// always may. Both reads are charged to the negation work counter by the bytes read. That
    /// counter is test instrumentation: it is a no-op without the `work-counters` feature,
    /// and the charge bounds nothing at run time. The bytes read are bounded by
    /// [`FOLD_BYTES`] for each; a token longer than that cannot be a cue.
    fn cue_allows(&self, matched: &str, previous: &str) -> Result<bool, Error> {
        crate::work::negation(matched.len().min(FOLD_BYTES));
        if !self.noun_forms.is_match(matched)? {
            return Ok(true);
        }
        crate::work::negation(previous.len().min(FOLD_BYTES) + 1);
        Ok(previous.len() <= FOLD_BYTES && self.verb_cues.is_match(previous)?)
    }
}

/// Enforcement forms that are mostly nouns in prose ("the error message", "a deny", "code
/// blocks"), as a whole-token pattern. It is compiled caseless with the same flags as
/// [`ENFORCEMENT`], so a spelling the enforcement pattern matches by Unicode case folding
/// (`blocKs` with U+212A KELVIN SIGN) is a noun form too. `error-prone` and `drop-in` match
/// as `error` and `drop`.
const NOUN_FORMS: &str = r"\A(?:errors?|deny|blocks?|drop)\z";

/// Words that make the next word a verb. A noun-dominant form counts only right after one.
/// `to`, `just` and `only` are left out on purpose ("writes to block devices", "just error
/// messages"). Compared as a whole token with the same caseless Unicode folding as
/// [`ENFORCEMENT`].
const VERB_CUES: &str =
    r"\A(?:will|would|can|could|may|might|must|shall|should|do|does|did|also|always|still)\z";

/// The most bytes a token can have and still fold to a six-letter word: three bytes per letter.
/// A longer token is not read.
const FOLD_BYTES: usize = 18;

const SEPARATORS: [char; 3] = [',', ';', ':'];

/// The last two whitespace-separated tokens before a position that only moves forward.
/// Asking about each of many positions in one text reads the text once in total, where
/// splitting the prefix again for each position reads a long token again every time.
struct Preceding<'a> {
    text: &'a str,
    /// Everything before this byte has been read.
    pos: usize,
    /// A token ends at `pos` without whitespace after it.
    in_token: bool,
    /// Where the open token's text starts after its leading separators. `None` while it has
    /// only separators.
    lead: Option<usize>,
    /// The last two finished tokens without surrounding separators, latest first.
    done: [&'a str; 2],
}

impl<'a> Preceding<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            pos: 0,
            in_token: false,
            lead: None,
            done: [""; 2],
        }
    }

    fn advance_to(&mut self, to: usize) {
        for (i, c) in self.text[self.pos..to].char_indices() {
            crate::work::negation(1);
            let at = self.pos + i;
            if c.is_whitespace() {
                if self.in_token {
                    let token = self.open_token(at);
                    self.done = [token, self.done[0]];
                    self.in_token = false;
                    self.lead = None;
                }
            } else {
                self.in_token = true;
                if self.lead.is_none() && !SEPARATORS.contains(&c) {
                    self.lead = Some(at);
                }
            }
        }
        self.pos = to;
    }

    /// The open token up to `end`, without separators.
    fn open_token(&self, end: usize) -> &'a str {
        let token = self.lead.map_or("", |l| &self.text[l..end]);
        let trimmed = token.trim_end_matches(SEPARATORS);
        crate::work::negation(token.len() - trimmed.len());
        trimmed
    }

    /// The token right before the position, without separators. Reading it is charged to the
    /// negation work counter like any other token (test instrumentation, a no-op without the
    /// `work-counters` feature).
    fn previous(&self) -> &'a str {
        if self.in_token {
            self.open_token(self.pos)
        } else {
            self.done[0]
        }
    }

    /// Whether one of the last two tokens negates what follows.
    fn negated(&self) -> bool {
        let (first, second) = if self.in_token {
            (self.open_token(self.pos), self.done[0])
        } else {
            (self.done[0], self.done[1])
        };
        is_negator(first) || is_negator(second)
    }
}

/// A negating word, ignoring case, or a word that ends in `n't`.
fn is_negator(token: &str) -> bool {
    const WORDS: [&str; 7] = ["never", "not", "no", "without", "cannot", "neither", "nor"];
    let ends = |suffix: &str| {
        let (t, s) = (token.as_bytes(), suffix.as_bytes());
        t.len() >= s.len() && t[t.len() - s.len()..].eq_ignore_ascii_case(s)
    };
    WORDS.iter().any(|w| token.eq_ignore_ascii_case(w)) || ends("n't") || ends("n’t")
}

impl Tagger for EnforcedInvariantTagger {
    fn id(&self) -> &'static str {
        "enforced-invariant"
    }

    fn emitted_tags(&self) -> Vec<&str> {
        vec!["enforced-invariant"]
    }

    fn tag(&self, doc: &dyn DocumentView) -> Result<Vec<Tag>, Error> {
        let mut sink = TagSink::unbounded();
        self.tag_into(doc, &mut sink)?;
        Ok(sink.into_tags())
    }

    fn tag_into(&self, doc: &dyn DocumentView, sink: &mut TagSink) -> Result<(), Error> {
        sentence_tags(
            doc,
            "enforced-invariant",
            0.7,
            Reach {
                next_sentence: true,
                headings: true,
                ..Reach::default()
            },
            |s| {
                let text = clean(s);
                if let Some(v) = self.enforcement_verb(&text)? {
                    return Ok(Some(format!("enforced-invariant: enforcement verb `{v}`")));
                }
                Ok(self
                    .mechanism
                    .find(s)?
                    .map(|m| format!("enforced-invariant: mechanism clause `{}`", s[m].trim())))
            },
            sink,
        )
    }
}
