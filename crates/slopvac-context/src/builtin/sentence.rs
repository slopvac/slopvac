//! Sentence-level `requirement` and `enforced-invariant` taggers.
//!
//! Evidence: the detector prototype (`slopvac-8l4.2.14`) tagged 9% of sentences with each
//! tagger and lost no observed true positive. The paragraph-level invariant form was too
//! loose, so only the sentence-level form exists here.

use crate::{BlockKind, DocumentView, Error, Pattern, Tag, TagSink, Tagger};

use super::text::clean;

const NORMATIVE: &str = r"\b(?:must(?:\s+not)?|required|requires?|cannot|can['’]t|can\s+not|shall(?:\s+not)?|should\s+not)\b|(?<![\w-])only(?![\w-])|(?:^\W*|[.!?:;]\s+)never\s+(?=[a-z])";
const NEGATED_IMPERATIVE: &str = r"^\W*(?:do not|don['’]t|avoid|never)\b";
const NEGATED_LITERAL: &str = r"\b(?:not|no|never|without|neither|nor)\s+(?:\w+\s+){0,3}(?:`[^`]+`|--?[a-z][\w-]+|(?:\.{0,2}/)[\w./-]+)";
const ENFORCEMENT: &str = r"\b(?:rejects?|rejected|refus(?:es?|ed)|den(?:y|ies|ied)|blocks?|blocked|validat(?:es?|ed)|enforc(?:es?|ed)|prevents?|prevented|requires?|drops?|dropped|ignores?|ignored|fails?|failed|errors?|returns?\s+an?\s+error)\b";
const MECHANISM: &str = r"\b(?:because|since)\b|,\s*so\s|;\s*so\s|\bso that\b";

fn sentence_tags(
    doc: &dyn DocumentView,
    kind: &str,
    confidence: f32,
    test: impl Fn(&str) -> Result<Option<String>, Error>,
    sink: &mut TagSink,
) -> Result<(), Error> {
    for b in doc.blocks() {
        if matches!(b.kind, BlockKind::Heading | BlockKind::CodeBlock) {
            continue;
        }
        for s in doc.sentences(&b)? {
            if let Some(evidence) = test(s.text)? {
                sink.push_with(|| Tag {
                    kind: kind.to_string(),
                    span: s.span,
                    confidence,
                    evidence: evidence.into(),
                })?;
            }
        }
    }
    Ok(())
}

/// Tags sentences that state a requirement.
pub struct RequirementTagger {
    normative: Pattern,
    negated_imperative: Pattern,
    negated_literal: Pattern,
}

impl RequirementTagger {
    /// Compile the patterns.
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            normative: Pattern::new_caseless(NORMATIVE)?,
            negated_imperative: Pattern::new_caseless(NEGATED_IMPERATIVE)?,
            negated_literal: Pattern::new_caseless(NEGATED_LITERAL)?,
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
}

impl EnforcedInvariantTagger {
    /// Compile the patterns.
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            enforcement: Pattern::new_caseless(ENFORCEMENT)?,
            mechanism: Pattern::new_caseless(MECHANISM)?,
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
            let last = preceding.last_two();
            let word = &text[start..end];
            if !is_negated(last) && !is_noun_use(&text[..start], last.0, word, &text[end..]) {
                return Ok(Some(word.to_lowercase()));
            }
            from = end;
        }
        Ok(None)
    }
}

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

    /// The last two tokens before the position, nearest first.
    fn last_two(&self) -> (&'a str, &'a str) {
        if self.in_token {
            (self.open_token(self.pos), self.done[0])
        } else {
            (self.done[0], self.done[1])
        }
    }
}

/// Whether one of the last two tokens negates what follows.
fn is_negated((first, second): (&str, &str)) -> bool {
    is_negator(first) || is_negator(second)
}

/// Words that open a noun phrase, so an enforcement word right after one is a noun
/// ("a deny", "the error"). Words that also stand for a subject ("that", "this") are left out.
const DETERMINERS: [&str; 19] = [
    "a", "an", "the", "each", "every", "any", "some", "another", "its", "their", "our", "your",
    "my", "his", "her", "these", "those", "such", "which",
];

/// Enforcement nouns that modify the noun after them ("error message", "block size").
const MODIFIERS: [&str; 3] = ["error", "deny", "block"];

/// Nouns that an enforcement noun modifies. Nouns that also take an object of the verb
/// ("files", "requests", "rules") are left out, since "blocks requests" is a verb use.
const HEADS: [&str; 14] = [
    "message", "messages", "list", "lists", "size", "code", "codes", "handler", "handling", "page",
    "log", "logs", "path", "count",
];

/// Words right before an enforcement word that mark a verb ("will block path traversal"), so
/// the modifier rule does not apply after them.
const VERB_MARKERS: [&str; 13] = [
    "will", "would", "can", "could", "must", "should", "may", "might", "shall", "to", "does", "do",
    "did",
];

/// Words that start an object after a verb ("Each rejects the request").
const OBJECT_STARTS: [&str; 12] = [
    "a", "an", "the", "it", "them", "any", "all", "this", "that", "its", "their", "no",
];

/// Relative markers that follow a noun ("Each block that loads") and so never show a verb.
const RELATIVES: [&str; 1] = ["that"];

/// Auxiliaries that follow a noun subject ("Some error is logged").
const AUXILIARIES: [&str; 12] = [
    "is", "are", "was", "were", "has", "have", "had", "will", "can", "may", "must", "should",
];

/// Words that join two clauses, so a quantifier after one starts a clause.
const CONJUNCTIONS: [&str; 6] = ["and", "but", "or", "so", "then", "while"];

/// The most characters read after an enforcement word: the whitespace, the next word and its
/// terminator. Every character read is charged, and the read stops early once no listed word
/// can still match, so one enforcement word costs at most this many steps.
const WINDOW: usize = 32;

/// What follows an enforcement word.
enum Peek {
    /// A listed word, in lower case.
    Listed(&'static str),
    /// Some other word.
    Other,
    /// No word: the text ends, or punctuation or a long gap comes first.
    None,
}

/// Reads the next word of `after` and reports it when it is one of `lists`, stopping at the
/// first character where no listed word can match. Charges every character it reads. A word
/// matches only when the character after it was read inside the window and is not a word
/// character, or the text ends there; a word cut off by the window is `Other`.
fn peek(after: &str, lists: &[&[&'static str]]) -> Peek {
    let mut read = 0;
    let mut chars = after.char_indices().peekable();
    while let Some(&(_, c)) = chars.peek() {
        if !c.is_whitespace() {
            break;
        }
        crate::work::negation(1);
        read += 1;
        chars.next();
        if read >= WINDOW {
            return Peek::None;
        }
    }
    let start = chars.peek().map_or(after.len(), |&(i, _)| i);
    let mut end = start;
    let mut letters = 0;
    let mut closed = true;
    let alive = |word: &str| {
        lists.iter().flat_map(|l| l.iter()).any(|w| {
            w.len() >= word.len()
                && w.as_bytes()[..word.len()].eq_ignore_ascii_case(word.as_bytes())
        })
    };
    for (i, c) in chars {
        crate::work::negation(1);
        read += 1;
        if read > WINDOW {
            closed = false;
            break;
        }
        if !c.is_alphabetic() {
            closed = !(c.is_alphanumeric() || c == '_' || c == '-');
            break;
        }
        end = i + c.len_utf8();
        letters += 1;
        if !alive(&after[start..end]) {
            return Peek::Other;
        }
    }
    let word = &after[start..end];
    let listed = lists
        .iter()
        .flat_map(|l| l.iter())
        .find(|w| w.eq_ignore_ascii_case(word));
    match (listed, letters) {
        (Some(w), _) if closed => Peek::Listed(w),
        (None, 0) => Peek::None,
        _ => Peek::Other,
    }
}

/// Whether the quantifier that is the last token of `prefix` opens a clause: it comes first,
/// or after `; : , . ! ?` or a conjunction. Reads at most the whitespace before the
/// quantifier and one short word, and charges each character.
fn opens_clause(prefix: &str, quantifier: &str) -> bool {
    let trimmed = prefix.trim_end();
    crate::work::negation(prefix.len() - trimmed.len());
    let Some(rest) = trimmed.strip_suffix(quantifier) else {
        return false;
    };
    let head = rest.trim_end();
    crate::work::negation(rest.len() - head.len());
    let Some(last) = head.chars().next_back() else {
        return true;
    };
    if matches!(last, ';' | ':' | ',' | '.' | '!' | '?') {
        return true;
    }
    let mut bytes = 0;
    for c in head.chars().rev().take(8) {
        crate::work::negation(1);
        if !c.is_alphabetic() {
            break;
        }
        bytes += c.len_utf8();
    }
    let word = &head[head.len() - bytes..];
    CONJUNCTIONS.iter().any(|w| word.eq_ignore_ascii_case(w))
}

/// Whether a quantifier that opens the clause is the subject on its own, so the enforcement
/// word after it is the verb ("Each rejects unsigned requests", "Some deny unsigned requests").
/// The rule is narrow and rests on number agreement. After `each` a verb takes an `-s`
/// ("Each rejects"), where a noun stays bare ("Each block holds"). After `some`, `these` or
/// `those` a verb is bare ("Some deny"), where a plural noun takes an `-s` ("Some blocks
/// hold") and a singular noun is followed by a head noun or an auxiliary ("Some error message",
/// "Some error is logged"). An object start after the word ("Each rejects the request") always
/// makes it a verb. Everything else after a quantifier ("any deny", "every error") is a noun.
fn is_pronoun_subject(prefix: &str, before: &str, word: &str, after: &str) -> bool {
    let each = before.eq_ignore_ascii_case("each");
    let plural = ["some", "these", "those"]
        .iter()
        .any(|q| before.eq_ignore_ascii_case(q));
    if !(each || plural) || !opens_clause(prefix, before) {
        return false;
    }
    let next = peek(after, &[&OBJECT_STARTS, &HEADS, &AUXILIARIES]);
    if matches!(next, Peek::Listed(w) if OBJECT_STARTS.contains(&w) && !RELATIVES.contains(&w)) {
        return true;
    }
    let first = word.split_whitespace().next().unwrap_or(word);
    let ends = |suffix: &str| {
        let (t, s) = (first.as_bytes(), suffix.as_bytes());
        t.len() >= s.len() && t[t.len() - s.len()..].eq_ignore_ascii_case(s)
    };
    if each {
        ends("s")
    } else {
        !ends("s") && !ends("ed") && matches!(next, Peek::Other)
    }
}

/// A noun use of an enforcement word: it follows a determiner, or it modifies a head noun.
/// `prefix` is the text before the word, `before` its last token and `after` the text after.
/// A determiner that is a subject on its own is not a noun marker ("Each rejects requests").
/// The modifier rule does not apply after a modal or an auxiliary ("will block path traversal").
/// An adverb ("also", "just") does not switch it off: "also blocks path traversal" is a verb
/// because `blocks` is not a modifier, and "just error messages" is a noun phrase.
fn is_noun_use(prefix: &str, before: &str, word: &str, after: &str) -> bool {
    if DETERMINERS.iter().any(|d| before.eq_ignore_ascii_case(d)) {
        return !is_pronoun_subject(prefix, before, word, after);
    }
    if VERB_MARKERS.iter().any(|m| before.eq_ignore_ascii_case(m))
        || !MODIFIERS.iter().any(|m| word.eq_ignore_ascii_case(m))
    {
        return false;
    }
    matches!(peek(after, &[&HEADS]), Peek::Listed(_))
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
