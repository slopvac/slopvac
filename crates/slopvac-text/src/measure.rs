//! The counts behind the metric rules. A port of the Python reference
//! (`engine.count_clause_boundaries`, `analyze.coordinated_items` and `metrics`). The noun
//! stack, the series and the adjective count read part-of-speech tags, where the reference
//! guessed the part of speech from word lists and suffixes. Every function reads text, and
//! the tags of its words where it needs them; deciding which text to read, and tagging it, is
//! the caller's job.

use std::ops::Range;
use std::sync::LazyLock;

use slopvac_pcre2::Regex;

use crate::pattern::{TextError, find_all, matches_start, re, re_i};
use crate::pyrules::py_isspace;

/// A clause boundary is where a reader starts holding a second idea. Excluded on purpose:
/// a comma before a restrictive clause, a comma in a list of nouns, and a subordinating
/// conjunction that opens the sentence.
static CLAUSE_JOIN: LazyLock<Regex> = LazyLock::new(|| {
    re_i(concat!(
        r";|\s+(?:--|—|–)\s+",
        r"|,\s*(?:and|but|or|so|yet|then|while|whereas|although)\s+(?=\w+\s+\w)",
        r"|,\s*which\b",
        r"|,\s*(?:however|therefore|meanwhile|nevertheless|consequently)\b"
    ))
});

static COORDINATING_CONJUNCTION: LazyLock<Regex> =
    LazyLock::new(|| re_i(r",?\s+\b(?:and|or)\b\s+"));

/// `**x**` and `__x__`, non-greedy and on one line.
static BOLD_SPAN: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?<!\*)\*\*(?!\s)[^*\n]+?(?<!\s)\*\*(?!\*)|__(?!\s)[^_\n]+?(?<!\s)__"));

/// The em dash and the double hyphen that stands in for it. The en dash is not an aside.
static DASH_AS_ASIDE: LazyLock<Regex> = LazyLock::new(|| re(r"—|(?<![-\w])--(?![-\w>])"));

/// A code span closes with a backtick run exactly as long as its opener.
static INLINE_CODE: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?s)(?<!`)(?P<ticks>`+)(?P<body>.*?)(?<!`)(?P=ticks)(?!`)"));

static HTML_COMMENT: LazyLock<Regex> = LazyLock::new(|| re(r"(?s)<!--.*?-->"));

/// A bullet whose visible content opens with a bold run and a colon, with the colon inside
/// or outside the emphasis.
static BOLD_COLON_BULLET: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"^\s*(?:[-*+]|\d+[.)])\s+(?:\*\*|__)[^*_]+?",
        r"(?::(?:\*\*|__)|(?:\*\*|__)\s*:)"
    ))
});

/// The part of speech of a tagged word, as the metrics tell the Penn tags apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartOfSpeech {
    /// `NN`: a singular or mass common noun.
    Noun,
    /// `NNS`: a plural common noun.
    PluralNoun,
    /// `NNP` or `NNPS`: a proper noun.
    ProperNoun,
    /// `JJ`, `JJR` or `JJS`: an adjective.
    Adjective,
    /// `VBD`, `VBP`, `VBZ` or `MD`: a verb that carries tense, or a modal.
    FiniteVerb,
    /// `PRP`: a personal pronoun.
    Pronoun,
    /// `DT`: a determiner, which can stand as a subject (`this runs`).
    Determiner,
    /// `RB`, `RBR`, `RBS` or `WRB`: an adverb.
    Adverb,
    /// `IN`: a preposition or a subordinating conjunction (`because`, `if`).
    Preposition,
    /// `PRP$` or `POS`: a possessive pronoun (`our`) or the possessive ending (`'s`).
    Possessive,
    /// `CD`: a cardinal number.
    Numeral,
    /// Any other tag, punctuation included.
    Other,
}

impl PartOfSpeech {
    /// A noun, common or proper.
    const fn is_noun(self) -> bool {
        matches!(self, Self::Noun | Self::PluralNoun | Self::ProperNoun)
    }

    /// A word that can end a subject just before its verb: a noun, a pronoun or a
    /// determiner.
    const fn ends_subject(self) -> bool {
        matches!(
            self,
            Self::Noun | Self::PluralNoun | Self::ProperNoun | Self::Pronoun | Self::Determiner
        )
    }

    /// A word that can sit in a subject: one that can end it, an adjective, a possessive or
    /// a numeral.
    const fn in_subject(self) -> bool {
        self.ends_subject() || matches!(self, Self::Adjective | Self::Possessive | Self::Numeral)
    }
}

/// A word of a text and its part of speech.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaggedWord {
    /// Byte offsets of the word in the text.
    pub range: Range<usize>,
    /// The part of speech its tag gives.
    pub pos: PartOfSpeech,
}

/// How many times the sentence starts a new independent idea.
pub fn clause_boundaries(sentence: &str) -> Result<usize, TextError> {
    Ok(find_all(&CLAUSE_JOIN, sentence)?.len())
}

/// Items in the coordinated series of a sentence, or 0 without a conjunction.
///
/// Counts the commas before the first conjunction and adds two. An item after the first
/// that opens a clause is not an item and is not counted. An item opens a clause when its
/// words, after any adverbs, prepositions and subordinating conjunctions, start with a
/// subject and a finite verb: a run of determiners, possessives, numerals, adjectives, nouns
/// and pronouns that ends in a noun, a pronoun or a determiner, then a finite verb. `it reads
/// the file` in `When it starts, it reads the file, and it stops` is a clause, and so are
/// `because they are fast`, `our server stopped`, `two workers stopped`, `it stops` and
/// `and then the new worker exits`. A subject and verb later in an item belong
/// to a clause inside the item, as `that it invokes` does in `a loader that it invokes` and
/// `before you deploy` in `and restart the pool before you deploy`, and the item counts.
/// `words` are the tagged words of `sentence`, in order, with offsets in `sentence`; without
/// them every item counts.
pub fn coordinated_items(sentence: &str, words: &[TaggedWord]) -> Result<usize, TextError> {
    let Some(&(start, end)) = find_all(&COORDINATING_CONJUNCTION, sentence)?.first() else {
        return Ok(0);
    };
    let mut bounds: Vec<usize> = sentence[..start]
        .match_indices(',')
        .map(|(i, _)| i)
        .collect();
    let items = bounds.len() + 2;
    bounds.push(start);
    let last = end..sentence[end..]
        .find(',')
        .map_or(sentence.len(), |i| end + i);
    let clauses = bounds
        .windows(2)
        .map(|pair| pair[0] + 1..pair[1])
        .chain(std::iter::once(last))
        .filter(|item| opens_clause(words, item))
        .count();
    Ok(items - clauses)
}

/// Whether the words inside `item`, after any adverbs, prepositions and subordinating
/// conjunctions, start with a subject and a finite verb: a run of words that can sit in a
/// subject, the last of which can end one, then a finite verb.
fn opens_clause(words: &[TaggedWord], item: &Range<usize>) -> bool {
    let from = words.partition_point(|w| w.range.start < item.start);
    let mut inside = words[from..]
        .iter()
        .take_while(|w| w.range.end <= item.end)
        .map(|w| w.pos)
        .skip_while(|&pos| matches!(pos, PartOfSpeech::Adverb | PartOfSpeech::Preposition))
        .peekable();
    let mut subject_end = None;
    while let Some(pos) = inside.next_if(|pos| pos.in_subject()) {
        subject_end = Some(pos);
    }
    subject_end.is_some_and(PartOfSpeech::ends_subject)
        && inside.next() == Some(PartOfSpeech::FiniteVerb)
}

/// Words in a stack, counting a run of capitalised words as one name. A stack of only
/// capitalised words counts every word.
fn stack_units(words: &[&str]) -> usize {
    let capitalised = |w: &&str| w.starts_with(|c: char| c.is_ascii_uppercase());
    if words.iter().all(capitalised) {
        return words.len();
    }
    let mut units = 0;
    let mut previous = false;
    for word in words {
        let current = capitalised(word);
        if !(current && previous) {
            units += 1;
        }
        previous = current;
    }
    units
}

/// Whether a word can sit in a stack: an ASCII letter, then letters and hyphens.
fn is_plain_word(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_alphabetic())
        && word.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-')
}

/// Words in the longest noun stack of a sentence, and the byte range of the first longest
/// stack in `sentence`, which is `None` when the sentence has no stack.
///
/// A stack is a run of nouns and adjectives that ends in a noun, each word next to the last
/// with only white space between. A quantifying adjective such as `multiple` or `other` is
/// not part of a stack. A plural common noun ends the run it sits in: a plural
/// heads its phrase, and a verb in `-s` after a noun phrase is often tagged as one, as in
/// `the host splits larger batches`. A run of capitalised words inside a stack counts as one
/// word. `words` are the tagged words of `sentence`, in order, with offsets in `sentence`.
#[must_use]
pub fn longest_noun_stack(sentence: &str, words: &[TaggedWord]) -> (usize, Option<Range<usize>>) {
    let mut longest = (0, None);
    let mut keep = |run: &mut Vec<&TaggedWord>| {
        if let Some((units, range)) = closed_stack(sentence, run)
            && units > longest.0
        {
            longest = (units, Some(range));
        }
        run.clear();
    };
    let mut run: Vec<&TaggedWord> = Vec::new();
    for word in words {
        let stackable = can_stack(sentence, word);
        if !stackable
            || run
                .last()
                .is_some_and(|previous| !touches(sentence, previous, word))
        {
            keep(&mut run);
        }
        if stackable {
            run.push(word);
            if word.pos == PartOfSpeech::PluralNoun {
                keep(&mut run);
            }
        }
    }
    keep(&mut run);
    longest
}

/// Adjectives that count or pick out rather than describe, as a determiner does: `multiple
/// retry backoff modes` is a stack of three. The tagger tags them `JJ`, and a reader does
/// not parse them as part of the stack.
const QUANTIFYING_ADJECTIVES: [&str; 17] = [
    "additional",
    "certain",
    "different",
    "few",
    "many",
    "more",
    "most",
    "multiple",
    "numerous",
    "other",
    "own",
    "particular",
    "same",
    "several",
    "specific",
    "such",
    "various",
];

/// Whether `word` of `sentence` can sit in a stack: a noun, or an adjective that is not a
/// quantifying one, of plain letters.
fn can_stack(sentence: &str, word: &TaggedWord) -> bool {
    let text = &sentence[word.range.clone()];
    let describes = || {
        !QUANTIFYING_ADJECTIVES
            .iter()
            .any(|q| q.eq_ignore_ascii_case(text))
    };
    is_plain_word(text)
        && (word.pos.is_noun() || (word.pos == PartOfSpeech::Adjective && describes()))
}

/// Whether only white space stands between `before` and `after` in `sentence`.
fn touches(sentence: &str, before: &TaggedWord, after: &TaggedWord) -> bool {
    sentence[before.range.end..after.range.start]
        .chars()
        .all(py_isspace)
}

/// The units and the byte range of the stack a run of stackable words makes once the
/// adjectives after its last noun are cut, or `None` when it holds no noun.
fn closed_stack(sentence: &str, run: &[&TaggedWord]) -> Option<(usize, Range<usize>)> {
    let end = run.iter().rposition(|w| w.pos.is_noun())? + 1;
    let run = &run[..end];
    let texts: Vec<&str> = run.iter().map(|w| &sentence[w.range.clone()]).collect();
    Some((
        stack_units(&texts),
        run[0].range.start..run[end - 1].range.end,
    ))
}

/// Words tagged as adjectives and words tagged as common nouns in `words`, in that order.
#[must_use]
pub fn adjectives_and_nouns(words: &[TaggedWord]) -> (usize, usize) {
    let count = |f: fn(PartOfSpeech) -> bool| words.iter().filter(|w| f(w.pos)).count();
    (
        count(|pos| pos == PartOfSpeech::Adjective),
        count(|pos| matches!(pos, PartOfSpeech::Noun | PartOfSpeech::PluralNoun)),
    )
}

/// Runs of ASCII letters and apostrophes, the words that the density metrics divide by.
#[must_use]
pub fn plain_words(text: &str) -> usize {
    let mut count = 0;
    let mut inside = false;
    for b in text.bytes() {
        let word = b.is_ascii_alphabetic() || b == b'\'';
        if word && !inside {
            count += 1;
        }
        inside = word;
    }
    count
}

/// Bold spans in markup text, except a span that opens a table cell: that bold is the key of
/// the row, not emphasis. `cells` holds the offset in `markup` where each table cell's content
/// starts, in ascending order, as the parser found the cells.
pub fn bold_spans(markup: &str, cells: &[usize]) -> Result<usize, TextError> {
    bold_spans_with_steps(markup, cells).map(|(count, _)| count)
}

/// [`bold_spans`] and the number of cell offsets it read. The spans and the cells are
/// both in source order, so one walk visits each cell once.
fn bold_spans_with_steps(markup: &str, cells: &[usize]) -> Result<(usize, usize), TextError> {
    let (mut count, mut steps) = (0, 0);
    let mut cells = cells.iter().copied().peekable();
    for (start, _) in find_all(&BOLD_SPAN, markup)? {
        while cells.next_if(|&cell| cell < start).is_some() {
            steps += 1;
        }
        if cells.next_if_eq(&start).is_some() {
            steps += 1;
        } else {
            count += 1;
        }
    }
    Ok((count, steps))
}

/// Em dashes and double hyphens used as an aside in markup text.
pub fn dashes_as_aside(markup: &str) -> Result<usize, TextError> {
    Ok(find_all(&DASH_AS_ASIDE, markup)?.len())
}

/// Markup text with inline code and HTML comments blanked to spaces, byte for byte, so an
/// offset in the output is the same offset in `markup`. A comment keeps its line breaks so
/// later lines stay where they were; a code span does not, as its text is one span.
pub fn without_code_and_comments(markup: &str) -> Result<String, TextError> {
    let mut out = String::with_capacity(markup.len());
    let mut last = 0;
    for (start, end) in find_all(&INLINE_CODE, markup)? {
        out.push_str(&markup[last..start]);
        out.extend(std::iter::repeat_n(' ', end - start));
        last = end;
    }
    out.push_str(&markup[last..]);
    let mut blanked = String::with_capacity(out.len());
    last = 0;
    for (start, end) in find_all(&HTML_COMMENT, &out)? {
        blanked.push_str(&out[last..start]);
        blanked.extend(
            out.as_bytes()[start..end]
                .iter()
                .map(|&b| if b == b'\n' { '\n' } else { ' ' }),
        );
        last = end;
    }
    blanked.push_str(&out[last..]);
    Ok(blanked)
}

/// Whether a raw line is a bullet that opens with a bold run and a colon.
pub fn is_bold_colon_bullet(line: &str) -> Result<bool, TextError> {
    matches_start(&BOLD_COLON_BULLET, line)
}

#[cfg(test)]
mod tests {
    use super::*;

    use PartOfSpeech::{Adjective as J, Determiner as D, FiniteVerb as V, Noun as N, Other as O};
    use PartOfSpeech::{Adverb as R, Preposition as I, Pronoun as P, ProperNoun as Np};
    use PartOfSpeech::{Numeral as C, PluralNoun as Ns, Possessive as Ps};

    /// The words of `text`, each split at white space and tagged in turn by `tags`. A
    /// comma or full stop that ends a word is a token of its own, tagged [`PartOfSpeech::Other`].
    fn tagged(text: &str, tags: &[PartOfSpeech]) -> Vec<TaggedWord> {
        let mut words = Vec::new();
        let mut at = 0;
        for word in text.split_whitespace() {
            let start = at + text[at..].find(word).unwrap();
            at = start + word.len();
            let bare = word.trim_end_matches([',', '.']);
            words.push(start..start + bare.len());
            if bare.len() < word.len() {
                words.push(start + bare.len()..at);
            }
        }
        let mut tags = tags.iter();
        words
            .into_iter()
            .map(|range| {
                let pos = if matches!(&text[range.clone()], "," | ".") {
                    O
                } else {
                    *tags.next().unwrap()
                };
                TaggedWord { range, pos }
            })
            .collect()
    }

    fn stack<'t>(text: &'t str, tags: &[PartOfSpeech]) -> (usize, Option<&'t str>) {
        let (n, range) = longest_noun_stack(text, &tagged(text, tags));
        (n, range.map(|r| &text[r]))
    }

    fn items(text: &str, tags: &[PartOfSpeech]) -> usize {
        coordinated_items(text, &tagged(text, tags)).unwrap()
    }

    #[test]
    fn a_semicolon_and_a_comma_conjunction_each_start_a_clause() {
        assert_eq!(
            clause_boundaries("We read it; we parse it, and then we emit it.").unwrap(),
            2
        );
    }

    #[test]
    fn a_comma_before_a_conjunction_with_one_word_after_is_not_a_boundary() {
        // The lookahead wants two words after the conjunction.
        assert_eq!(clause_boundaries("Read it, and stop.").unwrap(), 0);
    }

    #[test]
    fn a_sentence_with_no_conjunction_has_no_series() {
        assert_eq!(coordinated_items("Red, green, blue.", &[]).unwrap(), 0);
    }

    #[test]
    fn a_series_counts_its_commas_before_the_first_conjunction_plus_two() {
        assert_eq!(
            coordinated_items("We ship a, b, c, and d.", &[]).unwrap(),
            4
        );
        assert_eq!(coordinated_items("We ship a and b, c, d.", &[]).unwrap(), 2);
    }

    #[test]
    fn an_item_with_a_subject_and_a_finite_verb_is_a_clause() {
        // `it reads the file` and `it checks the lock` are clauses; `When it starts` is the
        // first item, which holds the lead-in and always counts.
        let text = "When it starts, it reads the file, it checks the lock, and the plan.";
        assert_eq!(items(text, &[O, P, V, P, V, D, N, P, V, D, N, O, D, N]), 2);
    }

    #[test]
    fn the_item_after_the_conjunction_can_be_a_clause() {
        let text = "We ship a, b, c, and it stops.";
        assert_eq!(items(text, &[P, V, D, N, N, O, P, V]), 3);
    }

    #[test]
    fn an_adverb_before_the_subject_still_opens_a_clause() {
        let text = "We ship a, b, c, and then it stops.";
        assert_eq!(items(text, &[P, V, D, N, N, O, R, P, V]), 3);
    }

    #[test]
    fn a_middle_item_that_a_subordinating_conjunction_opens_is_a_clause() {
        let text = "We ship it, because it is fast, the cache, and the report.";
        assert_eq!(items(text, &[P, V, P, I, P, V, J, D, N, O, D, N]), 3);
    }

    #[test]
    fn a_last_item_that_opens_with_a_modified_subject_is_a_clause() {
        let text = "We ship a parser, a loader, a cache, and the new worker exits.";
        assert_eq!(items(text, &[P, V, D, N, D, N, D, N, O, D, J, N, V]), 3);
    }

    #[test]
    fn a_relative_clause_inside_a_middle_item_does_not_make_it_a_clause() {
        // `it invokes` is a clause inside the item `a loader that it invokes`.
        let text = "We ship the parser, a loader that it invokes, the cache, and the report.";
        assert_eq!(items(text, &[P, V, D, N, D, N, O, P, V, D, N, O, D, N]), 4);
    }

    #[test]
    fn a_clause_inside_the_last_item_does_not_make_it_a_clause() {
        // `you deploy` opens a clause inside the item `restart the pool before you deploy`.
        let text = "Open a, set b, set c, and restart the pool before you deploy.";
        assert_eq!(items(text, &[V, N, V, N, V, N, O, V, D, N, O, P, V]), 4);
    }

    #[test]
    fn an_item_whose_subject_opens_with_a_possessive_is_a_clause() {
        let text =
            "The build started, our server stopped, their worker restarted, and its cache failed.";
        assert_eq!(items(text, &[D, N, V, Ps, N, V, Ps, N, V, O, Ps, N, V]), 1);
    }

    #[test]
    fn an_item_whose_subject_opens_with_a_numeral_is_a_clause() {
        let text = "We ship the parser, two workers stopped, the cache, and the report.";
        assert_eq!(items(text, &[P, V, D, N, C, Ns, V, D, N, O, D, N]), 3);
    }

    #[test]
    fn a_possessive_ending_inside_the_subject_keeps_it_a_clause() {
        // `the team` `'s` `build` is one subject, with the possessive ending as its own word.
        let text = "We ship the parser, the team 's build failed, the cache, and the report.";
        assert_eq!(items(text, &[P, V, D, N, D, N, Ps, N, V, D, N, O, D, N]), 3);
    }

    #[test]
    fn items_that_open_with_a_possessive_or_a_numeral_but_no_verb_count() {
        // `our server invokes` is a relative clause inside `two loaders that our server invokes`.
        let text =
            "We ship our parser, two loaders that our server invokes, its cache, and the report.";
        assert_eq!(
            items(text, &[P, V, Ps, N, C, Ns, O, Ps, N, V, Ps, N, O, D, N]),
            4
        );
    }

    #[test]
    fn an_item_whose_verb_has_no_subject_before_it_counts() {
        // `runs` follows `then`, no subject word.
        let text = "We ship a, then runs it, c, and d.";
        assert_eq!(items(text, &[P, V, D, O, V, P, N, O, N]), 4);
    }

    #[test]
    fn a_stack_is_a_run_of_nouns_and_adjectives_that_ends_in_a_noun() {
        let text = "Set the default cache key prefix.";
        assert_eq!(
            stack(text, &[V, D, J, N, N, N]),
            (4, Some("default cache key prefix"))
        );
    }

    #[test]
    fn a_trailing_adjective_is_cut_from_the_stack() {
        let text = "The cache key prefix is empty.";
        assert_eq!(
            stack(text, &[D, N, N, N, V, J]),
            (3, Some("cache key prefix"))
        );
        let text = "cache key prefix length stale";
        assert_eq!(
            stack(text, &[N, N, N, N, J]),
            (4, Some("cache key prefix length"))
        );
    }

    #[test]
    fn a_quantifying_adjective_is_not_part_of_a_stack() {
        let text = "multiple retry backoff modes";
        assert_eq!(stack(text, &[J, N, N, N]), (3, Some("retry backoff modes")));
        let text = "Other retry backoff modes";
        assert_eq!(stack(text, &[J, N, N, N]), (3, Some("retry backoff modes")));
    }

    #[test]
    fn a_run_of_adjectives_alone_is_no_stack() {
        assert_eq!(stack("big red fast", &[J, J, J]), (0, None));
    }

    #[test]
    fn a_verb_an_article_and_a_comma_end_a_stack() {
        let text = "file watcher registration covers the new path, index size.";
        assert_eq!(
            stack(text, &[N, N, N, V, D, J, N, N, N]),
            (3, Some("file watcher registration"))
        );
    }

    #[test]
    fn a_plural_noun_ends_the_stack_it_sits_in() {
        // `holds` is a verb the tagger may read as a plural noun.
        let text = "the data plugin holds declarative files";
        assert_eq!(
            stack(text, &[D, N, N, Ns, J, Ns]),
            (3, Some("data plugin holds"))
        );
        let text = "cluster node pool settings page";
        assert_eq!(
            stack(text, &[N, N, N, Ns, N]),
            (4, Some("cluster node pool settings"))
        );
    }

    #[test]
    fn a_word_that_is_not_plain_letters_ends_a_stack() {
        let text = "cache v2 key prefix";
        assert_eq!(stack(text, &[N, N, N, N]), (2, Some("key prefix")));
        let text = "real-time cache key prefix";
        assert_eq!(
            stack(text, &[J, N, N, N]),
            (4, Some("real-time cache key prefix"))
        );
    }

    #[test]
    fn a_run_of_capitalised_words_inside_a_mixed_stack_is_one_name() {
        // Five words, but `New Zealand` is one unit.
        let text = "New Zealand provincial migration unit";
        assert_eq!(stack(text, &[Np, Np, J, N, N]).0, 4);
        // A stack of only capitalised words counts every word.
        assert_eq!(
            stack("Apache Cassandra Seed Provider", &[Np, Np, Np, Np]).0,
            4
        );
    }

    #[test]
    fn the_spray_counts_adjectives_against_common_nouns() {
        let text = "The big red car hits the Ferrari.";
        assert_eq!(
            adjectives_and_nouns(&tagged(text, &[D, J, J, N, V, D, Np])),
            (2, 1)
        );
    }

    #[test]
    fn plain_words_count_letter_and_apostrophe_runs() {
        assert_eq!(plain_words("don't use x-ray 42 times"), 5);
    }

    #[test]
    fn a_bold_span_that_opens_a_table_cell_is_not_counted() {
        let rows = "| **Mapping.** A **term** here. | **Edges.** |\n|---|---|\n";
        assert_eq!(bold_spans(rows, &[2, 34]).unwrap(), 1);
    }

    #[test]
    fn a_pipe_outside_a_parsed_cell_does_not_hide_a_span() {
        assert_eq!(bold_spans("Use | **fast** for this mode.", &[]).unwrap(), 1);
    }

    /// One line of `n` spans `**x** `, with every other span opening a cell.
    fn long_line(n: usize) -> (String, Vec<usize>) {
        let line = "**x** ".repeat(n);
        let cells = (0..n).step_by(2).map(|i| i * 6).collect();
        (line, cells)
    }

    #[test]
    fn the_cell_walk_is_linear_in_the_spans_on_a_long_line() {
        let (line, _) = long_line(10_000);
        assert_eq!(bold_spans_with_steps(&line, &[]).unwrap(), (10_000, 0));
        let (line, cells) = long_line(10_000);
        let (count, steps) = bold_spans_with_steps(&line, &cells).unwrap();
        assert_eq!((count, steps), (5_000, 5_000));
        // A cell inside every other span, none at a span: each cell is read once.
        let shifted: Vec<usize> = cells.iter().map(|c| c + 1).collect();
        let (count, big) = bold_spans_with_steps(&line, &shifted).unwrap();
        assert_eq!(count, 10_000);
        let (half, half_cells) = long_line(5_000);
        let half_cells: Vec<usize> = half_cells.iter().map(|c| c + 1).collect();
        let (_, small) = bold_spans_with_steps(&half, &half_cells).unwrap();
        assert_eq!((small, big), (2_500, 5_000));
    }

    #[test]
    fn bold_spans_count_both_marker_forms() {
        assert_eq!(
            bold_spans("**a** and __b__ but ** c** or **d", &[]).unwrap(),
            2
        );
    }

    #[test]
    fn dashes_count_the_em_dash_and_the_double_hyphen_aside() {
        let text = "a — b -- c a--b --flag a–b";
        assert_eq!(dashes_as_aside(text).unwrap(), 2);
    }

    #[test]
    fn inline_code_and_comments_are_removed_from_markup() {
        let out = without_code_and_comments("a `x` b <!-- c\nd --> e").unwrap();
        assert_eq!(out, "a     b       \n      e");
        assert_eq!(out.len(), "a `x` b <!-- c\nd --> e".len());
    }

    #[test]
    fn a_comment_is_blanked_one_space_per_byte() {
        let markup = "<!-- 中é -->\n| A | x **B** |";
        let out = without_code_and_comments(markup).unwrap();
        assert_eq!(out.len(), markup.len());
        assert_eq!(out.find("**B**"), markup.find("**B**"));
        assert_eq!(
            out,
            format!("{}\n| A | x **B** |", " ".repeat("<!-- 中é -->".len()))
        );
    }

    #[test]
    fn a_bold_colon_bullet_allows_the_colon_inside_or_outside() {
        for (line, want) in [
            ("- **Thing:** text", true),
            ("1. __Thing__: text", true),
            ("  * **Thing** : text", true),
            ("- **just bold** text", false),
            ("**Thing:** text", false),
        ] {
            assert_eq!(is_bold_colon_bullet(line).unwrap(), want, "{line}");
        }
    }
}
