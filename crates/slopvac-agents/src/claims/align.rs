//! Pairing original segments with revised ones, without scoring every pair.
//!
//! The pairing is the greedy one over all pairs: take pairs by similarity descending, then
//! original index, then revised index, and skip a pair whose side is already taken. Identical
//! segments score above any cosine, so they pair first, the k-th original with the k-th
//! revised of the same text and kind. A pair with no token in common has cosine 0, below
//! [`MIN_ALIGN`], so only the pairs that share a token are scored, found through an index
//! from token to revised segments. The result equals the all-pairs one.
//!
//! # Ties
//!
//! Exact ties break by the lower original index, then the lower revised index. Two similarities
//! tie only when they are equal bit for bit. For one input, each similarity is computed in one
//! fixed order: dot products and norms are summed in token id order, and an id is the position of
//! the token's first occurrence in the input, not a hash order. So a pair that ties on one run
//! ties on every run of the same input. Reordering tokens in the input can change the ids, and
//! with them the last bits of a similarity, so for two nearly equal candidates it can change
//! which one wins.
//!
//! # Work
//!
//! The work is bounded, not the pairs: every visit of a segment in a posting list counts, a
//! duplicate visit of a pair too, and so does every term of the revised vector in a cosine.
//! The original vector is scattered into a dense table once, and each cosine reads the revised
//! vector against it, in id order, with no hashing. Every sort is charged one step for each element
//! before it runs. The log factor of a comparison sort is not charged: the meter bounds every
//! superlinear path, and a constant or log factor on top of it does not change that bound.

use std::collections::{HashMap, VecDeque};

use super::{Kind, MIN_ALIGN, Segment, Weights};
use crate::error::AgentsError;

/// Steps of work that the comparison may take before a text that is not identical is
/// refused, beyond [`WORK_PER_SEGMENT`] for each segment of the two texts. A step is a byte of
/// a token that is interned, a visit of a segment in a posting list, or a term of the revised
/// vector in a cosine plus one for the pair. Five hundred sentences of ten words on each side
/// that all share a word take about five and a half million steps, the sort of their 250,000 kept pairs
/// included, so the floor leaves room for dense real documents. Each cosine that passes [`MIN_ALIGN`] keeps a record of 24 bytes and costs
/// at least two steps, so at most `limit / 2` records are live. A `Vec` that grows by doubling
/// holds at most twice its length, so the records take at most 24 bytes for each step of the
/// limit, about 400 MB at the floor, and there is no sort scratch: the sort is in place.
const WORK_FLOOR: usize = 16_000_000;
/// See [`WORK_FLOOR`]: the allowance grows with the segments, so the limit is linear in the
/// size of the input.
const WORK_PER_SEGMENT: usize = 32;

/// The work meter of one comparison.
#[derive(Debug)]
pub(super) struct Work {
    spent: usize,
    limit: usize,
}

impl Work {
    /// A meter for a comparison of `segments` segments in all.
    pub(super) fn new(segments: usize) -> Self {
        Self {
            spent: 0,
            limit: WORK_FLOOR.saturating_add(WORK_PER_SEGMENT.saturating_mul(segments)),
        }
    }

    /// A meter with a chosen limit, to test the refusal on small inputs.
    #[cfg(test)]
    pub(super) fn with_limit(limit: usize) -> Self {
        Self { spent: 0, limit }
    }

    /// The refusal for this meter.
    pub(super) fn refusal(&self) -> AgentsError {
        AgentsError::WorkBudget {
            limit: self.limit,
            shown: None,
        }
    }

    /// Count `steps` before they are taken.
    ///
    /// # Errors
    ///
    /// [`AgentsError::WorkBudget`] when the total would pass the limit.
    pub(super) fn charge(&mut self, steps: usize) -> Result<(), AgentsError> {
        self.spent = self.spent.saturating_add(steps);
        if self.spent > self.limit {
            Err(self.refusal())
        } else {
            Ok(())
        }
    }
}

/// What a comparison did on this thread, for tests of the work bound.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Pairs of segments scored by a cosine.
    pub pairs: usize,
    /// Visits of a segment in a posting list, repeated visits of a pair included.
    pub visits: usize,
    /// Terms of the revised vectors read by the cosines, plus one for each cosine.
    pub cosine_ops: usize,
    /// Passes over the revision to search it for the literals of unaligned sentences.
    pub literal_passes: usize,
    /// Passes that tokenize the whole revision, for the coverage of unaligned sentences.
    pub revision_tokenizations: usize,
}

#[cfg(feature = "test-counters")]
thread_local! {
    static COUNTS: std::cell::Cell<Counts> = const { std::cell::Cell::new(Counts { pairs: 0, visits: 0, cosine_ops: 0, literal_passes: 0, revision_tokenizations: 0 }) };
}

/// The counts on this thread so far. Read the difference around a call.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[must_use]
pub fn counts() -> Counts {
    COUNTS.with(std::cell::Cell::get)
}

#[cfg(feature = "test-counters")]
impl Counts {
    /// The counts since `before`.
    #[must_use]
    pub fn since(self, before: Self) -> Self {
        Self {
            pairs: self.pairs - before.pairs,
            visits: self.visits - before.visits,
            cosine_ops: self.cosine_ops - before.cosine_ops,
            literal_passes: self.literal_passes - before.literal_passes,
            revision_tokenizations: self.revision_tokenizations - before.revision_tokenizations,
        }
    }
}

#[cfg(feature = "test-counters")]
fn count(visits: usize, pairs: usize, cosine_ops: usize) {
    COUNTS.with(|c| {
        let mut n = c.get();
        n.visits += visits;
        n.pairs += pairs;
        n.cosine_ops += cosine_ops;
        c.set(n);
    });
}

/// Note a pass over the revision for literals.
#[cfg(feature = "test-counters")]
pub(super) fn count_literal_pass() {
    COUNTS.with(|c| {
        let mut n = c.get();
        n.literal_passes += 1;
        c.set(n);
    });
}

#[cfg(not(feature = "test-counters"))]
pub(super) fn count_literal_pass() {}

/// Note a pass that tokenizes the whole revision.
#[cfg(feature = "test-counters")]
pub(super) fn count_revision_tokenization() {
    COUNTS.with(|c| {
        let mut n = c.get();
        n.revision_tokenizations += 1;
        c.set(n);
    });
}

#[cfg(not(feature = "test-counters"))]
pub(super) fn count_revision_tokenization() {}

#[cfg(not(feature = "test-counters"))]
fn count(_visits: usize, _pairs: usize, _cosine_ops: usize) {}

/// The aligned pairs, both ways. The similarity of an original segment is at most 1.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Matching {
    pub(super) old_to_new: HashMap<usize, (usize, f64)>,
    pub(super) new_to_old: HashMap<usize, usize>,
}

impl Matching {
    /// The pairing of `n` segments with the `n` identical ones of the other side, in order.
    pub(super) fn identity(n: usize) -> Self {
        let mut matching = Self::default();
        for i in 0..n {
            matching.take(i, i, 2.0);
        }
        matching
    }

    fn take(&mut self, i: usize, j: usize, sim: f64) {
        if !self.old_to_new.contains_key(&i) && !self.new_to_old.contains_key(&j) {
            self.old_to_new.insert(i, (j, sim.min(1.0)));
            self.new_to_old.insert(j, i);
        }
    }
}

/// The one order in which candidate pairs are taken: the highest similarity first, compared as
/// raw `f64` bits with [`f64::total_cmp`], then the lowest original index, then the lowest
/// revised index. It is total, because no two records share both indices.
fn by_rank(a: &(f64, usize, usize), b: &(f64, usize, usize)) -> std::cmp::Ordering {
    b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2))
}

/// Align `old` to `new`, given their weights. `vocabulary` is the number of token ids.
///
/// Memory stays within the limit: a record is kept only after the step that made it was
/// charged, and a step is charged before it runs, so the comparison stops at the limit
/// before it takes the next one. The candidate sort is charged first and runs in place, and
/// the dense table and the index are sized by the charged tokens.
///
/// # Errors
///
/// [`AgentsError::WorkBudget`] when the segments that are not identical would take more
/// than the work limit.
pub(super) fn align_segments(
    old: &[Segment],
    new: &[Segment],
    old_v: &[&Weights],
    new_v: &[&Weights],
    vocabulary: usize,
    work: &mut Work,
) -> Result<Matching, AgentsError> {
    let mut matching = Matching::default();

    // Identical segments first, in order.
    let mut same: HashMap<(Kind, &str), VecDeque<usize>> = HashMap::new();
    for (j, s) in new.iter().enumerate() {
        same.entry((s.kind, s.text.as_str()))
            .or_default()
            .push_back(j);
    }
    for (i, o) in old.iter().enumerate() {
        if let Some(j) = same
            .get_mut(&(o.kind, o.text.as_str()))
            .and_then(VecDeque::pop_front)
        {
            matching.take(i, j, 2.0);
        }
    }

    // The rest by similarity, over the pairs that share a token.
    let mut index: HashMap<(Kind, u32), Vec<usize>> = HashMap::new();
    for (j, s) in new.iter().enumerate() {
        if !matching.new_to_old.contains_key(&j) {
            work.charge(new_v[j].terms.len())?;
            for (id, _) in &new_v[j].terms {
                index.entry((s.kind, *id)).or_default().push(j);
            }
        }
    }
    // The weights of the original segment being scored, by token id. A weight is at least 1,
    // so 0 means the token is not in it.
    let mut dense = vec![0.0_f64; vocabulary];
    let mut last_seen = vec![usize::MAX; new.len()];
    let mut pairs: Vec<(f64, usize, usize)> = Vec::new();
    for (i, o) in old.iter().enumerate() {
        if matching.old_to_new.contains_key(&i) {
            continue;
        }
        work.charge(2 * old_v[i].terms.len())?;
        for (id, w) in &old_v[i].terms {
            dense[*id as usize] = *w;
        }
        let scored = score_candidates(
            i,
            o.kind,
            old_v[i],
            new_v,
            &index,
            &dense,
            &mut last_seen,
            work,
            &mut pairs,
        );
        for (id, _) in &old_v[i].terms {
            dense[*id as usize] = 0.0;
        }
        scored?;
    }
    work.charge(pairs.len())?;
    // The rank is a total order, because no two records share both indices, so the unstable
    // sort gives the one order, and it needs no scratch space.
    pairs.sort_unstable_by(by_rank);
    for (sim, i, j) in pairs {
        matching.take(i, j, sim);
    }
    Ok(matching)
}

/// Score original segment `i` against the revised segments that share a token with it, and
/// keep the pairs that reach [`MIN_ALIGN`]. `dense` holds the weights of `i`.
#[allow(
    clippy::too_many_arguments,
    reason = "one pass, split out of align_segments"
)]
fn score_candidates(
    i: usize,
    kind: Kind,
    old_v: &Weights,
    new_v: &[&Weights],
    index: &HashMap<(Kind, u32), Vec<usize>>,
    dense: &[f64],
    last_seen: &mut [usize],
    work: &mut Work,
    pairs: &mut Vec<(f64, usize, usize)>,
) -> Result<(), AgentsError> {
    for (token, _) in &old_v.terms {
        let Some(candidates) = index.get(&(kind, *token)) else {
            continue;
        };
        work.charge(candidates.len())?;
        count(candidates.len(), 0, 0);
        for &j in candidates {
            if last_seen[j] == i {
                continue;
            }
            last_seen[j] = i;
            let ops = 1 + new_v[j].terms.len();
            work.charge(ops)?;
            count(0, 1, ops);
            // The dot product over the revised terms in id order; a token the original lacks
            // adds 0, which is exact.
            let dot: f64 = new_v[j]
                .terms
                .iter()
                .map(|(id, w)| dense[*id as usize] * w)
                .sum();
            let denom = old_v.norm * new_v[j].norm;
            let sim = if denom == 0.0 { 0.0 } else { dot / denom };
            if sim >= MIN_ALIGN {
                pairs.push((sim, i, j));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use rstest::rstest;

    use super::*;
    use crate::claims::{TokenCache, segments};

    /// The pairing of `origin/main` before the index, copied apart from the code under test:
    /// its idf table, vectors and cosine, and the greedy pass over every pair of segments.
    mod original {
        use std::collections::{HashMap, HashSet};

        use super::super::{MIN_ALIGN, Matching, Segment};
        use crate::claims::{ratio, tokens};
        use crate::error::AgentsError;

        /// A vector as `(id, weight)` terms in id order, where an id is the position of the
        /// token's first occurrence over the original segments and then the revised ones.
        type Vector = Vec<(usize, f64)>;

        fn vectorize(
            text: &str,
            ids: &HashMap<String, usize>,
            idf: &HashMap<String, f64>,
        ) -> Result<Vector, AgentsError> {
            let mut counts: HashMap<usize, (f64, f64)> = HashMap::new();
            for t in tokens(text)? {
                let entry = counts
                    .entry(ids[&t])
                    .or_insert((0.0, idf.get(&t).copied().unwrap_or(1.0)));
                entry.0 += 1.0;
            }
            let mut v: Vector = counts.into_iter().map(|(id, (n, w))| (id, n * w)).collect();
            v.sort_unstable_by_key(|(id, _)| *id);
            Ok(v)
        }

        /// The cosine, with every sum taken in token id order, the order the code under test
        /// uses. Float addition is not associative, so another order (a hash order, or
        /// smallest first) gives last-digit differences, and the mathematically tied pairs
        /// would rank differently in the two paths. In this order the bits are the same.
        /// The dot product sums the shared terms in id order; the code under test also adds
        /// the terms the other side lacks, which are exact zeros and change no bit.
        fn cosine(a: &Vector, b: &Vector) -> f64 {
            let b_weights: HashMap<usize, f64> = b.iter().copied().collect();
            let dot: f64 = a
                .iter()
                .filter_map(|(id, w)| b_weights.get(id).map(|x| w * x))
                .sum();
            let norm = |v: &Vector| v.iter().map(|(_, w)| w * w).sum::<f64>().sqrt();
            let denom = norm(a) * norm(b);
            if denom == 0.0 { 0.0 } else { dot / denom }
        }

        fn idf_table(
            old: &[Segment],
            new: &[Segment],
        ) -> Result<HashMap<String, f64>, AgentsError> {
            let mut df: HashMap<String, usize> = HashMap::new();
            for s in old.iter().chain(new) {
                for t in tokens(&s.text)?.into_iter().collect::<HashSet<_>>() {
                    *df.entry(t).or_insert(0) += 1;
                }
            }
            let n = old.len() + new.len();
            Ok(df
                .into_iter()
                .map(|(t, c)| (t, ((ratio(n + 1, c + 1)).ln()) + 1.0))
                .collect())
        }

        /// The id of each token: its position among the distinct tokens by first occurrence.
        fn id_table(
            old: &[Segment],
            new: &[Segment],
        ) -> Result<HashMap<String, usize>, AgentsError> {
            let mut ids: HashMap<String, usize> = HashMap::new();
            for s in old.iter().chain(new) {
                for t in tokens(&s.text)? {
                    let next = ids.len();
                    ids.entry(t).or_insert(next);
                }
            }
            Ok(ids)
        }

        pub(super) fn align(old: &[Segment], new: &[Segment]) -> Result<Matching, AgentsError> {
            let idf = idf_table(old, new)?;
            let ids = id_table(old, new)?;
            let old_v = old
                .iter()
                .map(|s| vectorize(&s.text, &ids, &idf))
                .collect::<Result<Vec<Vector>, _>>()?;
            let new_v = new
                .iter()
                .map(|s| vectorize(&s.text, &ids, &idf))
                .collect::<Result<Vec<Vector>, _>>()?;

            let mut pairs: Vec<(f64, usize, usize)> = Vec::new();
            for (i, o) in old.iter().enumerate() {
                for (j, r) in new.iter().enumerate() {
                    let sim = if o.text == r.text && o.kind == r.kind {
                        2.0
                    } else {
                        cosine(&old_v[i], &new_v[j])
                    };
                    if sim >= MIN_ALIGN && o.kind == r.kind {
                        pairs.push((sim, i, j));
                    }
                }
            }
            pairs.sort_by(super::super::by_rank);
            let mut old_to_new: HashMap<usize, (usize, f64)> = HashMap::new();
            let mut new_to_old: HashMap<usize, usize> = HashMap::new();
            for (sim, i, j) in pairs {
                if !old_to_new.contains_key(&i) && !new_to_old.contains_key(&j) {
                    old_to_new.insert(i, (j, sim.min(1.0)));
                    new_to_old.insert(j, i);
                }
            }
            Ok(Matching {
                old_to_new,
                new_to_old,
            })
        }
    }

    /// The pairing of two texts by the index.
    fn indexed(original: &str, revised: &str) -> Matching {
        let old = segments(original).expect("segments");
        let new = segments(revised).expect("segments");
        let mut work = Work::new(old.len() + new.len());
        let cache = TokenCache::new(&old, &new, &mut work).expect("tokens");
        let weights = |segs: &[Segment]| -> Vec<&Weights> {
            segs.iter().map(|s| cache.of(&s.text)).collect()
        };
        align_segments(
            &old,
            &new,
            &weights(&old),
            &weights(&new),
            cache.vocabulary,
            &mut work,
        )
        .expect("within budget")
    }

    /// The pairing of two texts by the copy of the original.
    fn all_pairs(original: &str, revised: &str) -> Matching {
        let old = segments(original).expect("segments");
        let new = segments(revised).expect("segments");
        original::align(&old, &new).expect("segments")
    }

    /// Both ways of the pairing agree: the same pairs, and the same similarities bit for bit,
    /// because both sum in token id order.
    fn assert_same(fast: &Matching, slow: &Matching, context: &str) {
        assert_eq!(fast.new_to_old, slow.new_to_old, "{context}");
        assert_eq!(fast.old_to_new.len(), slow.old_to_new.len(), "{context}");
        for (i, (j, sim)) in &fast.old_to_new {
            let (slow_j, slow_sim) = slow.old_to_new[i];
            assert_eq!(*j, slow_j, "{context}: segment {i}");
            assert_eq!(
                sim.to_bits(),
                slow_sim.to_bits(),
                "{context}: {sim} vs {slow_sim}"
            );
        }
    }

    const COUNTEREXAMPLE_ORIGINAL: &str =
        "- Alpha beta.\nOf the.\nAlpha beta!  | alpha | beta | Beta alpha. Beta alpha.  Of the.\n";
    const COUNTEREXAMPLE_REVISED: &str = "Gamma.\n\n`code` alpha.\nAlpha beta gamma. - Alpha beta.\n```\nAlpha beta\n```\n\n# Alpha\n\n\n\n";

    /// A counterexample the differential found in a merge group (run 49161698024): three
    /// originals tie mathematically on one revised segment, and the paths ranked the
    /// last-digit noise differently.
    #[test]
    fn the_merge_group_counterexample_pairs_the_same_both_ways() {
        assert_same(
            &indexed(COUNTEREXAMPLE_ORIGINAL, COUNTEREXAMPLE_REVISED),
            &all_pairs(COUNTEREXAMPLE_ORIGINAL, COUNTEREXAMPLE_REVISED),
            "counterexample",
        );
    }

    /// The same counterexample, with the winning pairs pinned apart from the reference.
    #[test]
    fn the_merge_group_counterexample_pairs_these_segments() {
        let got = indexed(COUNTEREXAMPLE_ORIGINAL, COUNTEREXAMPLE_REVISED);
        assert_eq!(pairs_of(&got), [(0, 2), (3, 4)]);
    }

    /// Two candidates that differ by less than a nanounit: the higher raw score wins even
    /// though the weaker one has the lower index.
    #[test]
    fn a_difference_below_a_nanounit_still_picks_the_higher_score() {
        let word_run = |n: usize| format!("{} zeta.\n\n", "alpha ".repeat(n));
        let original = format!("{}{}", word_run(1500), word_run(1501));
        let got = indexed(&original, "Alpha.\n");
        assert_eq!(pairs_of(&got), [(1, 0)]);
        // alpha is in all three segments, so its weight is 1; zeta is in two of three.
        let zeta = (4.0_f64 / 3.0).ln() + 1.0;
        let cosine = |n: f64| n / n.hypot(zeta);
        let (weaker, stronger) = (cosine(1500.0), cosine(1501.0));
        assert!(stronger - weaker > 0.0 && stronger - weaker < 1e-9);
        assert!((got.old_to_new[&1].1 - stronger).abs() < 1e-12, "{got:?}");
    }

    /// The pairs as sorted `(original, revised)` indices.
    fn pairs_of(m: &Matching) -> Vec<(usize, usize)> {
        let mut out: Vec<(usize, usize)> =
            m.old_to_new.iter().map(|(i, (j, _))| (*i, *j)).collect();
        out.sort_unstable();
        out
    }

    /// Alignments worked out by hand. Each text is a list of one-sentence paragraphs, so the
    /// indices are the paragraph numbers.
    #[rstest]
    // The two originals hold the same words, so they tie on every revised segment, and the
    // lower index takes the revised one: cosine is 2 / (sqrt 2 * sqrt 2 + zeta²) either way.
    #[case::tie_goes_to_the_lower_original(
        "Alpha beta.\n\nBeta alpha.\n",
        "Alpha beta zeta.\n",
        &[(0, 0)]
    )]
    // The two originals hold the same four words in another order, so the dot products of a
    // sum in hash order could differ in the last digit, and the tie would go either way. The
    // sum is in token id order, so it is the same bits, and the lower original wins.
    #[case::tie_of_many_words_is_not_broken_by_summation_order(
        "Alpha beta gamma delta.\n\nDelta gamma beta alpha.\n",
        "Alpha beta gamma delta zeta.\n",
        &[(0, 0)]
    )]
    // Two revised segments tie on one original: the lower revised index is taken.
    #[case::tie_goes_to_the_lower_revised(
        "Alpha beta zeta.\n",
        "Alpha beta.\n\nBeta alpha.\n",
        &[(0, 0)]
    )]
    // Equal text with another kind is not a pair, and neither is a word in common.
    #[case::kind_mismatch_is_not_paired(
        "Alpha beta gamma.\n",
        "```\nAlpha beta gamma.\n```\n",
        &[]
    )]
    // No token survives in either side, so the cosine is 0.
    #[case::empty_vectors_are_not_paired("The and.\n", "Of the.\n", &[])]
    // Identical text pairs without a cosine, even when it holds no token.
    #[case::identical_empty_vectors_are_paired("The and.\n", "The and.\n", &[(0, 0)])]
    // Repeats pair k-th with k-th: the original's third sentence has no partner left.
    #[case::repeats_pair_in_order(
        "One.\n\nOne.\n\nTwo.\n\nOne.\n",
        "One.\n\nTwo.\n\nOne.\n",
        &[(0, 0), (1, 2), (2, 1)]
    )]
    fn alignment_worked_by_hand(
        #[case] original: &str,
        #[case] revised: &str,
        #[case] expected: &[(usize, usize)],
    ) {
        let got = indexed(original, revised);
        assert_eq!(pairs_of(&got), expected);
        assert_same(&got, &all_pairs(original, revised), "oracle");
    }

    /// Sentences that repeat, nearly repeat, tie, differ in kind, and hold only stopwords.
    const PIECES: [&str; 14] = [
        "Alpha beta.",
        "Alpha beta gamma.",
        "Beta alpha.",
        "Alpha beta!",
        "Gamma.",
        "The and.",
        "Of the.",
        "Alpha beta gamma delta.",
        "`code` alpha.",
        "- Alpha beta.",
        "```\nAlpha beta\n```",
        "# Alpha",
        "| alpha | beta |",
        "",
    ];
    const SEPARATORS: [&str; 3] = ["\n\n", "\n", " "];

    fn text() -> impl Strategy<Value = String> {
        prop::collection::vec(
            (
                prop::sample::select(&PIECES[..]),
                prop::sample::select(&SEPARATORS[..]),
            ),
            0..10,
        )
        .prop_map(|parts| {
            parts.into_iter().fold(String::new(), |out, (piece, sep)| {
                format!("{out}{piece}{sep}")
            })
        })
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(512))]

        /// The index pairs exactly the segments that scoring every pair of the original does.
        #[test]
        fn nightly_the_index_pairs_what_the_original_all_pairs_pass_paired(a in text(), b in text()) {
            let fast = indexed(&a, &b);
            assert_same(&fast, &all_pairs(&a, &b), &format!("{a:?} vs {b:?}"));
        }

        #[test]
        fn nightly_a_text_pairs_with_itself_as_the_original_did(a in text()) {
            let fast = indexed(&a, &a);
            assert_same(&fast, &all_pairs(&a, &a), &format!("{a:?}"));
        }
    }

    #[test]
    fn the_work_meter_refuses_past_its_limit_and_names_it() {
        let mut work = Work::new(0);
        assert!(work.charge(WORK_FLOOR).is_ok());
        let error = work.charge(1).expect_err("one step over");
        assert!(matches!(
            error,
            AgentsError::WorkBudget { limit, shown: None } if limit == WORK_FLOOR
        ));
    }

    #[test]
    fn a_text_has_its_norm_once_weighted() {
        let old = segments("Alpha beta.\n").expect("segments");
        let mut work = Work::new(1);
        let cache = TokenCache::new(&old, &[], &mut work).expect("tokens");
        let weights = cache.of(&old[0].text);
        let squares: f64 = weights.terms.iter().map(|(_, w)| w * w).sum();
        assert!((weights.norm - squares.sqrt()).abs() < 1e-12);
        assert_eq!(weights.terms.len(), 2);
    }
}
