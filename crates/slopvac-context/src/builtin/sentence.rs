//! Sentence-level `requirement` and `enforced-invariant` taggers.
//!
//! Evidence: the detector prototype (`slopvac-8l4.2.14`) tagged 9% of sentences with each
//! tagger and lost no observed true positive. The paragraph-level invariant form was too
//! loose, so only the sentence-level form exists here.

use std::collections::HashSet;

use crate::{
    BlockKind, BlockView, DocumentView, Error, Pattern, SentenceView, Tag, TagSink, Tagger,
};

use super::text::clean;
use crate::messages::ContextMessage;

const NORMATIVE: &str = r"\b(?:must(?:\s+not)?|required|requires?|cannot|can['’]t|can\s+not|shall(?:\s+not)?|should\s+not)\b|(?<![\w-])only(?![\w-])|(?:^\W*|[.!?:;]\s+)never\s+(?=[a-z])";
const NEGATED_IMPERATIVE: &str = r"^\W*(?:do not|don['’]t|avoid|never)\b";
const NEGATED_LITERAL: &str = r"\b(?:not|no|never|without|neither|nor)\s+(?:\w+\s+){0,3}(?:`[^`]+`|--?[a-z][\w-]+|(?:\.{0,2}/)[\w./-]+)";
const ENFORCEMENT: &str = r"\b(?:rejects?|rejected|refus(?:es?|ed)|den(?:y|ies|ied)|blocks?|blocked|validat(?:es?|ed)|enforc(?:es?|ed)|prevents?|prevented|requires?|drops?|dropped|ignores?|ignored|fails?|failed|errors?|returns?\s+an?\s+error)\b";
const MECHANISM: &str = r"\b(?:because|since)\b|,\s*so\s|;\s*so\s|\bso that\b";

/// A line that opens with an `Expect` label (`**Expect:**`, `**Expect (negative):**`).
const EXPECT_LABEL: &str = r"^\W*Expect(?:\s*\([^)]*\))?\s*:";

/// Whether the evidence sentence (the second argument) is about the guarantee (the first).
type Addresses<'a> = &'a dyn Fn(&str, &str) -> Result<bool, Error>;

/// How [`sentence_tags`] reads beyond a single sentence.
#[derive(Clone, Copy, Default)]
struct Reach<'a> {
    /// A sentence also tags when the next sentence of its block would and is about it.
    next_sentence: Option<Addresses<'a>>,
    /// A sentence also tags when the sentence before it in its block would and its enforcement
    /// covers what this sentence guarantees.
    previous_sentence: Option<Addresses<'a>>,
    /// A block that opens with this label gets the second tag kind on every sentence.
    label: Option<(&'a Pattern, &'a str)>,
    /// A heading tags when a sentence of the first paragraph of its section would and is about
    /// the heading.
    headings: Option<Addresses<'a>>,
}

/// The sentences of one block with what the test found in each.
struct Read<'a> {
    sentences: Vec<SentenceView<'a>>,
    found: Vec<Option<String>>,
}

/// Tests every sentence of every block once, so a heading that looks ahead adds no second read.
/// Headings and code blocks are not read.
fn read_blocks<'a>(
    doc: &'a dyn DocumentView,
    blocks: &[BlockView<'a>],
    test: &impl Fn(&str) -> Result<Option<String>, Error>,
) -> Result<Vec<Option<Read<'a>>>, Error> {
    let mut read = Vec::with_capacity(blocks.len());
    for b in blocks {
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
    Ok(read)
}

/// The evidence a heading tags with: a sentence of the first paragraph of its section that the
/// test accepted and that is about the heading. `rest` and `rest_read` start behind the heading.
fn heading_evidence(
    heading: &BlockView<'_>,
    reach: &Reach<'_>,
    rest: &[BlockView<'_>],
    rest_read: &[Option<Read<'_>>],
) -> Result<Option<String>, Error> {
    if heading.kind != BlockKind::Heading {
        return Ok(None);
    }
    let Some(addresses) = reach.headings else {
        return Ok(None);
    };
    Ok(
        section_evidence(heading.text, addresses, rest, rest_read)?.map(|evidence| {
            ContextMessage::EvidenceFirstParagraph {
                evidence: evidence.clone(),
            }
            .to_string()
        }),
    )
}

/// The second tag kind when the block opens with the reach's label.
fn block_label<'a>(reach: &Reach<'a>, block: &BlockView<'_>) -> Result<Option<&'a str>, Error> {
    match reach.label {
        Some((p, label_kind)) if p.is_match(block.text)? => Ok(Some(label_kind)),
        _ => Ok(None),
    }
}

/// The evidence of sentence `n`: its own, else the next sentence's when that is about it, else
/// the previous sentence's when the reach allows it and that sentence covers this one.
fn sentence_evidence(
    this: &Read<'_>,
    n: usize,
    reach: &Reach<'_>,
) -> Result<Option<String>, Error> {
    if let Some(own) = &this.found[n] {
        return Ok(Some(own.clone()));
    }
    if let Some(next) = next_evidence(this, n, reach)? {
        return Ok(Some(next));
    }
    previous_evidence(this, n, reach)
}

/// The next sentence's evidence, when the reach reads it and it is about sentence `n`.
fn next_evidence(this: &Read<'_>, n: usize, reach: &Reach<'_>) -> Result<Option<String>, Error> {
    let Some(addresses) = reach.next_sentence else {
        return Ok(None);
    };
    let Some((next, found)) = this
        .sentences
        .get(n + 1)
        .zip(this.found.get(n + 1).and_then(Option::as_ref))
    else {
        return Ok(None);
    };
    Ok(addresses(this.sentences[n].text, next.text)?.then(|| {
        ContextMessage::EvidenceNextSentence {
            found: found.clone(),
        }
        .to_string()
    }))
}

/// The previous sentence's evidence, when the reach reads it and that sentence covers sentence
/// `n`.
fn previous_evidence(
    this: &Read<'_>,
    n: usize,
    reach: &Reach<'_>,
) -> Result<Option<String>, Error> {
    let Some(covers) = reach.previous_sentence else {
        return Ok(None);
    };
    let Some(before) = n.checked_sub(1) else {
        return Ok(None);
    };
    let Some(found) = &this.found[before] else {
        return Ok(None);
    };
    Ok(covers(this.sentences[n].text, this.sentences[before].text)?
        .then(|| format!("{found} (previous sentence)")))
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
    let read = read_blocks(doc, &blocks, &test)?;
    for (i, b) in blocks.iter().enumerate() {
        let Some(this) = &read[i] else {
            if let Some(evidence) = heading_evidence(b, &reach, &blocks[i + 1..], &read[i + 1..])? {
                sink.push_with(|| Tag {
                    kind: kind.to_string(),
                    span: b.span.clone(),
                    confidence,
                    evidence: evidence.into(),
                })?;
            }
            continue;
        };
        let label = block_label(&reach, b)?;
        for (n, s) in this.sentences.iter().enumerate() {
            if let Some(label_kind) = label {
                sink.push_with(|| Tag {
                    kind: label_kind.to_string(),
                    span: s.span.clone(),
                    confidence,
                    evidence: ContextMessage::EvidenceLabel {
                        kind: label_kind.to_string(),
                    }
                    .to_string()
                    .into(),
                })?;
            }
            if let Some(evidence) = sentence_evidence(this, n, &reach)? {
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
/// accepted and that is about the heading. `blocks` starts right behind the heading; the
/// section ends at the next heading.
fn section_evidence(
    heading: &str,
    addresses: Addresses<'_>,
    blocks: &[BlockView<'_>],
    read: &[Option<Read<'_>>],
) -> Result<Option<String>, Error> {
    for (b, r) in blocks.iter().zip(read) {
        match b.kind {
            BlockKind::Heading => break,
            BlockKind::Paragraph => {
                let Some(r) = r.as_ref() else {
                    return Ok(None);
                };
                for (s, found) in r.sentences.iter().zip(&r.found) {
                    if let Some(found) = found
                        && addresses(heading, s.text)?
                    {
                        return Ok(Some(found.clone()));
                    }
                }
                return Ok(None);
            }
            _ => {}
        }
    }
    Ok(None)
}

/// Words that a guarantee and its enforcement share without being about the same thing.
const COMMON_WORDS: [&str; 52] = [
    "never", "does", "that", "this", "with", "from", "have", "will", "would", "could", "should",
    "must", "shall", "only", "also", "always", "every", "each", "when", "then", "than", "their",
    "there", "they", "them", "these", "those", "which", "what", "into", "onto", "over", "under",
    "after", "before", "about", "because", "since", "while", "where", "your", "other", "same",
    "some", "such", "more", "most", "just", "been", "being", "were", "even",
];

/// The word without a plural, tense or final `e`, so `edits`, `edited` and `edit`, and `file`
/// and `files`, compare equal.
fn stem(word: &str) -> &str {
    for suffix in ["ing", "ed", "es", "s", "e"] {
        if let Some(rest) = word.strip_suffix(suffix)
            && rest.chars().count() >= 3
            && !(suffix == "s" && rest.ends_with('s'))
        {
            return rest;
        }
    }
    word
}

/// The stems of the content words of a sentence: four letters or more, none of the
/// [`COMMON_WORDS`].
fn content_stems(text: &str) -> Vec<String> {
    clean(text)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 4)
        .map(str::to_lowercase)
        .filter(|w| !COMMON_WORDS.contains(&w.as_str()))
        .map(|w| stem(&w).to_owned())
        .collect()
}

/// Words after a leading demonstrative that make it a pronoun (`This is checked`, `That
/// always fails`) rather than the determiner of a new noun (`This validator rejects`).
const PRONOUN_FOLLOWERS: [&str; 8] = ["is", "are", "was", "were", "will", "can", "also", "always"];

/// Whether `content_stems(evidence)` shares a stem with `content_stems(guarantee)`. The
/// guarantee's stems are indexed once, so the check is linear in the two sentences. Each
/// stem stored or looked up is charged to the membership work counter (test instrumentation,
/// a no-op without the `work-counters` feature).
fn shares_content_word(guarantee: &str, evidence: &str) -> bool {
    let own: HashSet<String> = content_stems(guarantee).into_iter().collect();
    crate::work::membership(own.len());
    content_stems(evidence).iter().any(|w| {
        crate::work::membership(1);
        own.contains(w)
    })
}

/// Words that name no action or object of their own: articles, quantifiers, prepositions,
/// possessives, demonstratives and auxiliaries.
const FILLER: [&str; 58] = [
    "a", "an", "the", "any", "every", "each", "all", "some", "its", "their", "our", "his", "her",
    "my", "your", "to", "of", "on", "in", "by", "for", "from", "into", "onto", "with", "at", "and",
    "or", "that", "which", "who", "this", "these", "those", "be", "is", "are", "was", "were",
    "been", "will", "would", "can", "could", "may", "might", "must", "shall", "should", "do",
    "does", "did", "also", "always", "still", "ever", "only", "other",
];

/// Words that open a new clause, so the scope of the action before them ends there.
const CLAUSE_BREAKS: [&str; 15] = [
    "because", "since", "when", "whenever", "unless", "if", "while", "but", "so", "until",
    "although", "though", "whereas", "before", "after",
];

/// Object pronouns. In the sentence before a guarantee they cannot point ahead to it; as the
/// guarantee's object they refer back to the enforced one.
const PRONOUNS: [&str; 2] = ["it", "them"];

/// Words between a negation and the verb it negates (`never directly edits`, `does not ever
/// edit`, `will never be`).
const NEGATED_VERB_LEAD: [&str; 26] = [
    "be", "been", "ever", "even", "once", "again", "also", "will", "would", "can", "could", "may",
    "might", "must", "shall", "should", "do", "does", "did", "is", "are", "was", "were", "has",
    "have", "had",
];

/// One word of a sentence: lowercased without surrounding punctuation, and whether a clause
/// ends right after it.
struct Word {
    raw: String,
    ends_clause: bool,
}

/// The words of `text` in order.
fn words(text: &str) -> Vec<Word> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let mut out = Vec::with_capacity(tokens.len());
    for (i, token) in tokens.iter().enumerate() {
        let raw = token
            .trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '’')
            .trim_matches(['\'', '’'])
            .to_lowercase();
        if raw.is_empty() {
            continue;
        }
        let next_opens = tokens.get(i + 1).is_some_and(|t| t.starts_with(['(', '[']));
        let ends_clause = next_opens
            || token
                .trim_end_matches(['"', '\'', '’', '”', '*', '_'])
                .ends_with([',', ';', ':', '.', '!', '?', ')', ']', '—']);
        out.push(Word { raw, ends_clause });
    }
    out
}

/// The root of a word for comparing an action with its noun and a plural with its singular:
/// `edits`, `edited`, `editing` and `edit`, `logging` and `logs`, `deletion` and `deletes`,
/// `connections` and `connects`, `caches` and `cache` share one. Unlike [`stem`] it keeps
/// short words, so `IPs` and `IP` match.
fn root(raw: &str) -> String {
    let mut w = raw.to_string();
    let n = w.chars().count();
    if n > 4 && w.ends_with("ies") {
        w.truncate(w.len() - 3);
        w.push('y');
    } else if ["sses", "shes", "ches", "xes", "zes"]
        .iter()
        .any(|s| w.ends_with(s))
    {
        w.truncate(w.len() - 2);
    } else if n >= 3 && w.ends_with('s') && !["ss", "us", "is"].iter().any(|s| w.ends_with(s)) {
        w.pop();
    }
    for suffix in ["ing", "ion", "ed"] {
        if w.ends_with(suffix) && w.chars().count() >= suffix.len() + 3 {
            w.truncate(w.len() - suffix.len());
            break;
        }
    }
    if w.chars().count() >= 4 && w.ends_with('e') {
        w.pop();
    }
    let mut tail = w.chars().rev();
    if let (Some(last), Some(before)) = (tail.next(), tail.next())
        && last == before
        && last.is_alphabetic()
        && !"slz".contains(last)
        && w.chars().count() >= 3
    {
        w.pop();
    }
    w
}

/// The roots of the words that carry meaning: no [`FILLER`].
fn roots<'w>(words: impl Iterator<Item = &'w Word>) -> Vec<String> {
    words
        .filter(|w| !FILLER.contains(&w.raw.as_str()))
        .map(|w| root(&w.raw))
        .collect()
}

/// The first clause of `words`: up to the first clause end or clause break.
fn clause_head_words(words: &[Word]) -> &[Word] {
    let mut end = words.len();
    for (i, w) in words.iter().enumerate() {
        if CLAUSE_BREAKS.contains(&w.raw.as_str()) {
            end = i;
            break;
        }
        if w.ends_clause {
            end = i + 1;
            break;
        }
    }
    &words[..end]
}

/// The roots of the first clause of `words`.
fn clause_head(words: &[Word]) -> Vec<String> {
    roots(clause_head_words(words).iter())
}

/// The last clause of `words`: after the last clause end or clause break.
fn clause_tail_words(words: &[Word]) -> &[Word] {
    let start = words
        .iter()
        .rposition(|w| w.ends_clause || CLAUSE_BREAKS.contains(&w.raw.as_str()))
        .map_or(0, |i| i + 1);
    &words[start..]
}

/// The roots of the last clause of `words`.
fn clause_tail(words: &[Word]) -> Vec<String> {
    roots(clause_tail_words(words).iter())
}

/// The roots of each phrase of `words` that `and` or `or` joins: `the lockfile and the
/// cache` names two targets, `the staging manifest` one.
fn conjuncts(words: &[Word]) -> Vec<Vec<String>> {
    words
        .split(|w| w.raw == "and" || w.raw == "or")
        .map(|phrase| roots(phrase.iter()))
        .collect()
}

/// What a negative guarantee promises: the action it rules out, who does not do it and what
/// it is not done to.
struct Promise {
    action: String,
    subject: Vec<String>,
    object: Vec<String>,
    object_is_pronoun: bool,
}

impl Promise {
    /// Reads `never <verb> <object>`, `does not <verb> <object>`, `cannot <verb> <object>`
    /// and `<verb> no <object>`. Another sentence promises nothing this can read.
    fn read(text: &str) -> Option<Self> {
        let words = words(text);
        let negation = words.iter().position(|w| {
            let raw = w.raw.as_str();
            ["never", "not", "cannot"].contains(&raw)
                || raw.ends_with("n't")
                || raw.ends_with("n’t")
        });
        let no_form = words.iter().enumerate().position(|(i, w)| {
            w.raw == "no"
                && i > 0
                && !words[i - 1].ends_clause
                && !FILLER.contains(&words[i - 1].raw.as_str())
        });
        let (verb, subject_end, object_start) = match (negation, no_form) {
            (Some(n), no) if no.is_none_or(|no| n < no) => {
                if words[n].ends_clause {
                    return None;
                }
                let lead = words[n + 1..].iter().take_while(|w| {
                    !w.ends_clause
                        && (NEGATED_VERB_LEAD.contains(&w.raw.as_str()) || w.raw.ends_with("ly"))
                });
                let verb = n + 1 + lead.count();
                (verb, n, verb + 1)
            }
            (_, Some(no)) => (no - 1, no - 1, no + 1),
            _ => return None,
        };
        let verb_word = words.get(verb)?;
        let object_words = if verb_word.ends_clause {
            &words[..0]
        } else {
            &words[object_start.min(words.len())..]
        };
        let object = clause_head(object_words);
        Some(Self {
            action: root(&verb_word.raw),
            subject: clause_tail(&words[..subject_end]),
            object_is_pronoun: object
                .first()
                .is_some_and(|w| PRONOUNS.contains(&w.as_str())),
            object,
        })
    }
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
        vec!["requirement", "expectation"]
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
                label: Some((&self.expect_label, "expectation")),
                ..Reach::default()
            },
            |s| {
                let cleaned = clean(s);
                if let Some(m) = self.normative.find(&cleaned)? {
                    let word = cleaned[m]
                        .trim_matches(|c: char| !c.is_alphanumeric())
                        .to_lowercase();
                    return Ok(Some(
                        ContextMessage::EvidenceNormativeMarker { word }.to_string(),
                    ));
                }
                if self.negated_imperative.is_match(&cleaned)? {
                    return Ok(Some(ContextMessage::EvidenceNegatedImperative.to_string()));
                }
                Ok(self.negated_literal.find(s)?.map(|m| {
                    ContextMessage::EvidenceNegatedLiteral {
                        text: s[m].to_string(),
                    }
                    .to_string()
                }))
            },
            sink,
        )
    }
}

/// Tags sentences that say how a guarantee is enforced.
pub struct EnforcedInvariantTagger {
    enforcement: Pattern,
    enforcement_word: Pattern,
    mechanism: Pattern,
    noun_forms: Pattern,
    verb_cues: Pattern,
}

impl EnforcedInvariantTagger {
    /// Compile the patterns.
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            enforcement: Pattern::new_caseless(ENFORCEMENT)?,
            enforcement_word: Pattern::new_caseless(&format!(r"\A(?:{ENFORCEMENT})\z"))?,
            mechanism: Pattern::new_caseless(MECHANISM)?,
            noun_forms: Pattern::new_caseless(NOUN_FORMS)?,
            verb_cues: Pattern::new_caseless(VERB_CUES)?,
        })
    }

    /// Whether `evidence` is about what `guarantee` promises: it names the same subject or
    /// object (a content word they share), or it refers back to the guarantee with a pronoun
    /// (`It rejects the edit`, `A hook checks it`, `They fail`, `This is rejected`). A leading
    /// `this`, `that`, `these` or `those` refers back only when no new noun follows it: the
    /// next word is an enforcement verb other than a [`NOUN_FORMS`] spelling, or one of the
    /// [`PRONOUN_FOLLOWERS`]. `This validator rejects themes` is about the validator.
    /// Enforcement of something else does not count.
    fn addresses_guarantee(&self, guarantee: &str, evidence: &str) -> Result<bool, Error> {
        let cleaned = clean(evidence);
        let mut words = cleaned
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty());
        let is = |w: &str, set: &[&str]| set.iter().any(|p| w.eq_ignore_ascii_case(p));
        let refers_back = match (words.next(), words.next()) {
            (Some(first), _) if is(first, &["it", "they"]) => true,
            (Some(first), None) => is(first, &["this", "that", "these", "those"]),
            (Some(first), Some(next)) if is(first, &["this", "that", "these", "those"]) => {
                is(next, &PRONOUN_FOLLOWERS)
                    || (self.enforcement_word.is_match(next)? && !self.noun_forms.is_match(next)?)
            }
            _ => false,
        };
        if refers_back
            || cleaned
                .split(|c: char| !c.is_alphanumeric())
                .any(|w| w.eq_ignore_ascii_case("it") || w.eq_ignore_ascii_case("them"))
        {
            return Ok(true);
        }
        Ok(shares_content_word(guarantee, evidence))
    }

    /// An enforcement verb that is not itself negated ("never rejects", "does not block").
    fn enforcement_verb(&self, text: &str) -> Result<Option<String>, Error> {
        Ok(self
            .enforcement_at(text)?
            .map(|(start, end)| text[start..end].to_lowercase()))
    }

    /// The byte span of the first enforcement verb in `text` that is not itself negated.
    fn enforcement_at(&self, text: &str) -> Result<Option<(usize, usize)>, Error> {
        let mut from = 0;
        let mut preceding = Preceding::new(text);
        while let Some(m) = self.enforcement.find(&text[from..])? {
            let start = from + m.start;
            let end = from + m.end;
            preceding.advance_to(start);
            if !preceding.negated() && self.cue_allows(&text[start..end], preceding.previous())? {
                return Ok(Some((start, end)));
            }
            from = end;
        }
        Ok(None)
    }

    /// Whether the enforcement verb of `evidence`, the sentence before the guarantee, covers
    /// what `guarantee` promises. Its clause must name the guaranteed action (`rejects edits`,
    /// `prevents logging`, `every edit ... fails`), and the scope it gives that action must be
    /// the guarantee's: no other noun, or one target, of those `and` or `or` joins, whose
    /// every word is a word of the guarantee. A shared noun under a conflicting qualifier
    /// (`the staging manifest`, `the release manifest`) names another target.
    /// A pronoun in the sentence before cannot point ahead, so it names no object; a pronoun
    /// object in the guarantee refers back to the enforced one.
    ///
    /// The guarantee's roots are indexed once, so the check is linear in the two sentences.
    /// Each root stored or looked up is charged to the membership work counter (test
    /// instrumentation, a no-op without the `work-counters` feature).
    fn covers_guarantee(&self, guarantee: &str, evidence: &str) -> Result<bool, Error> {
        let Some(promise) = Promise::read(&clean(guarantee)) else {
            return Ok(false);
        };
        let cleaned = clean(evidence);
        let Some((start, end)) = self.enforcement_at(&cleaned)? else {
            return Ok(false);
        };
        let before = words(&cleaned[..start]);
        let after = words(&cleaned[end..]);
        let enforcer = clause_tail_words(&before);
        let target = clause_head_words(&after);
        let names_action = |phrase: &[Word]| roots(phrase.iter()).contains(&promise.action);
        let scope = if names_action(target) {
            target
        } else if names_action(enforcer) {
            enforcer
        } else {
            return Ok(false);
        };
        if promise.object_is_pronoun {
            return Ok(true);
        }
        let targets: Vec<Vec<String>> = conjuncts(scope)
            .into_iter()
            .map(|phrase| {
                phrase
                    .into_iter()
                    .filter(|w| *w != promise.action)
                    .collect()
            })
            .filter(|phrase: &Vec<String>| !phrase.is_empty())
            .collect();
        if targets
            .iter()
            .flatten()
            .any(|w| PRONOUNS.contains(&w.as_str()))
        {
            return Ok(false);
        }
        let own: HashSet<&str> = promise
            .subject
            .iter()
            .chain(promise.object.iter())
            .map(String::as_str)
            .collect();
        crate::work::membership(own.len());
        let in_guarantee = |w: &String| {
            crate::work::membership(1);
            own.contains(w.as_str())
        };
        Ok(targets.is_empty() || targets.iter().any(|phrase| phrase.iter().all(in_guarantee)))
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
        let addresses =
            |guarantee: &str, evidence: &str| self.addresses_guarantee(guarantee, evidence);
        let covers = |guarantee: &str, evidence: &str| self.covers_guarantee(guarantee, evidence);
        sentence_tags(
            doc,
            "enforced-invariant",
            0.7,
            Reach {
                next_sentence: Some(&addresses),
                previous_sentence: Some(&covers),
                headings: Some(&addresses),
                ..Reach::default()
            },
            |s| {
                let text = clean(s);
                if let Some(v) = self.enforcement_verb(&text)? {
                    return Ok(Some(
                        ContextMessage::EvidenceEnforcementVerb { verb: v.clone() }.to_string(),
                    ));
                }
                Ok(self.mechanism.find(s)?.map(|m| {
                    ContextMessage::EvidenceMechanismClause {
                        clause: s[m].trim().to_string(),
                    }
                    .to_string()
                }))
            },
            sink,
        )
    }
}
