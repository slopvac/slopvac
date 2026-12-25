//! The ratchet's statistics: intervals, the noise rules and the comparison with a baseline.
//!
//! This ports `evals/gate.py` without its document-cluster bootstrap, which needs a random
//! number generator the workspace does not have. The noise bound is the Wilson interval.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// A rate measured on fewer cases than this is listed as uncertain and never fails.
pub(super) const MIN_N: u64 = 10;
/// Adjudicated true positives a rule needs before its precision is gated.
pub(super) const MIN_POSITIVES: u64 = 20;
/// Standard deviations of Poisson noise allowed on the human-text count.
pub(super) const HUMAN_SLACK: f64 = 2.0;
/// The two-sided 95% normal quantile.
const Z95: f64 = 1.959_963_984_540_054;

#[allow(clippy::cast_precision_loss, reason = "counts stay far below 2^52")]
const fn float(n: u64) -> f64 {
    n as f64
}

/// Hits out of `n` cases.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Counts {
    pub(super) hits: u64,
    pub(super) n: u64,
}

impl Counts {
    pub(super) fn rate(self) -> f64 {
        float(self.hits) / float(self.n)
    }
}

/// What one rule measured. A metric the rule has no cases for is absent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct RuleCard {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) recall: Option<Counts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) control_fpr: Option<Counts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) precision: Option<Counts>,
    pub(super) human_findings: u64,
}

impl RuleCard {
    /// Record `reported` findings on a judged line. Precision stays absent until a judged
    /// finding matches, as in `evals/scoring.py`: a rule whose findings all moved off their
    /// labels has no precision, which the comparison then reports as no longer measured.
    pub(super) fn judge(&mut self, reported: u64, true_positive: bool) {
        if reported == 0 {
            return;
        }
        let c = self.precision.get_or_insert(Counts { hits: 0, n: 0 });
        c.n += reported;
        c.hits += u64::from(true_positive) * reported;
    }
}

/// The per-rule counts of one run: what a baseline stores and what a run produces.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Scorecard {
    pub(super) human_words: u64,
    pub(super) rules: BTreeMap<String, RuleCard>,
}

/// Wilson score interval for `hits` out of `n`; `None` when `n` is 0.
///
/// The interval of none is exactly 0 at the bottom and of all is exactly 1 at the top:
/// computed, those bounds can miss by a rounding error and mark an unchanged rate as moved.
pub(super) fn wilson(hits: u64, n: u64) -> Option<(f64, f64)> {
    if n == 0 {
        return None;
    }
    let (none, all) = (hits == 0, hits == n);
    let n = float(n);
    let p = float(hits) / n;
    let z2 = Z95 * Z95;
    let denom = 1.0 + z2 / n;
    let centre = (p + z2 / (2.0 * n)) / denom;
    let half = Z95 * (p * (1.0 - p) / n + z2 / (4.0 * n * n)).sqrt() / denom;
    let low = if none { 0.0 } else { (centre - half).max(0.0) };
    let high = if all { 1.0 } else { (centre + half).min(1.0) };
    Some((low, high))
}

fn expected_human(was_findings: u64, words_then: u64, words_now: u64) -> f64 {
    float(was_findings) * float(words_now) / float(words_then)
}

/// The most human-text findings a rule may report: the baseline count scaled by word count,
/// plus two standard deviations of Poisson noise and one.
pub(super) fn human_limit(was_findings: u64, words_then: u64, words_now: u64) -> f64 {
    let expected = expected_human(was_findings, words_then, words_now);
    expected + HUMAN_SLACK * expected.max(1.0).sqrt() + 1.0
}

/// The fewest human-text findings a rule may report before its baseline is stale: the
/// mirror of [`human_limit`] below the expected count.
pub(super) fn human_floor(was_findings: u64, words_then: u64, words_now: u64) -> f64 {
    let expected = expected_human(was_findings, words_then, words_now);
    expected - HUMAN_SLACK * expected.max(1.0).sqrt() - 1.0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Metric {
    Recall,
    ControlFpr,
    Precision,
    HumanFindings,
}

impl Metric {
    const fn name(self) -> &'static str {
        match self {
            Self::Recall => "recall",
            Self::ControlFpr => "control_fpr",
            Self::Precision => "precision",
            Self::HumanFindings => "human_findings",
        }
    }

    /// +1 when a higher value is better.
    const fn direction(self) -> i8 {
        match self {
            Self::Recall | Self::Precision => 1,
            Self::ControlFpr | Self::HumanFindings => -1,
        }
    }
}

/// One rule that got worse.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Regression {
    pub(super) rule: String,
    pub(super) metric: Metric,
    pub(super) was: f64,
    /// `None` when the rule or metric is no longer measured.
    pub(super) now: Option<f64>,
    /// The bound the current value is judged against: the Wilson interval, or for the human
    /// count the largest allowed count.
    pub(super) bound: Bound,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Bound {
    Interval(f64, f64),
    Limit(f64),
    NoLongerMeasured,
}

impl Regression {
    pub(super) fn describe(&self) -> String {
        let now = self
            .now
            .map_or_else(|| "-".to_owned(), |now| format!("{now:.3}"));
        let bound = match self.bound {
            Bound::Interval(low, high) => format!("95% interval {low:.3} to {high:.3}"),
            Bound::Limit(limit) => format!("limit {limit:.3}"),
            Bound::NoLongerMeasured => "no longer measured".to_owned(),
        };
        format!(
            "{} {}: baseline {:.3}, current {now} ({bound})",
            self.rule,
            self.metric.name(),
            self.was
        )
    }
}

/// A rate too thin to gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Uncertain {
    pub(super) rule: String,
    pub(super) metric: Metric,
}

#[derive(Debug, Default)]
pub(super) struct Comparison {
    pub(super) regressions: Vec<Regression>,
    pub(super) uncertain: Vec<Uncertain>,
    /// Rules the run scored and the baseline does not hold.
    pub(super) new_rules: Vec<String>,
    /// Rates that moved beyond the noise in the improving direction. The baseline no longer
    /// describes main, so a later regression would hide inside the slack.
    pub(super) stale: Vec<Regression>,
    /// Rate comparisons (recall, false positives, precision) with enough cases to be gated.
    /// Human-text counts are not included, because every run with words has them.
    pub(super) gated: usize,
}

/// The baseline was taken from another corpus manifest than this run reads.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct ManifestMismatch {
    pub(super) baseline: String,
    pub(super) current: String,
}

pub(super) fn check_manifest(baseline: &str, current: &str) -> Result<(), ManifestMismatch> {
    if baseline == current {
        Ok(())
    } else {
        Err(ManifestMismatch {
            baseline: baseline.to_owned(),
            current: current.to_owned(),
        })
    }
}

fn compare_counts(
    rule: &str,
    metric: Metric,
    was: Counts,
    now: Option<Counts>,
    positives: u64,
    stored: bool,
    out: &mut Comparison,
) {
    let was_rate = was.rate();
    let Some(now) = now else {
        out.regressions.push(Regression {
            rule: rule.to_owned(),
            metric,
            was: was_rate,
            now: None,
            bound: Bound::NoLongerMeasured,
        });
        return;
    };
    let thin = now.n < MIN_N
        || was.n < MIN_N
        || (metric == Metric::Precision && positives < MIN_POSITIVES);
    if thin {
        out.uncertain.push(Uncertain {
            rule: rule.to_owned(),
            metric,
        });
        return;
    }
    let Some((low, high)) = wilson(now.hits, now.n) else {
        return;
    };
    out.gated += usize::from(stored);
    let (worse, better) = if metric.direction() > 0 {
        (high < was_rate, low > was_rate)
    } else {
        (low > was_rate, high < was_rate)
    };
    let moved = Regression {
        rule: rule.to_owned(),
        metric,
        was: was_rate,
        now: Some(now.rate()),
        bound: Bound::Interval(low, high),
    };
    if worse {
        out.regressions.push(moved);
    } else if better && stored {
        out.stale.push(moved);
    }
}

/// Compare the human-text count of one rule with the baseline's, scaled by word count.
fn compare_human(
    rule: &str,
    was_findings: u64,
    (words_then, words_now): (u64, u64),
    found: u64,
    out: &mut Comparison,
) {
    let limit = human_limit(was_findings, words_then, words_now);
    let floor = human_floor(was_findings, words_then, words_now);
    let found_f = float(found);
    let (list, bound) = if found_f > limit {
        (&mut out.regressions, Bound::Limit(limit))
    } else if found_f < floor {
        (&mut out.stale, Bound::Limit(floor))
    } else {
        return;
    };
    list.push(Regression {
        rule: rule.to_owned(),
        metric: Metric::HumanFindings,
        was: expected_human(was_findings, words_then, words_now),
        now: Some(found_f),
        bound,
    });
}

/// Compare a run with a baseline. `positives` maps a rule to its adjudicated true positives.
///
/// As in `gate.py`, a rule with no stored false-positive rate (absent from the baseline, or
/// present without that metric) is held to zero false positives on its clean controls. A
/// rate made up this way is gated but does not count as a stored comparison. A rule or
/// metric the baseline measured and the run does not is a regression.
pub(super) fn compare(
    baseline: &Scorecard,
    now: &Scorecard,
    positives: &BTreeMap<String, u64>,
) -> Comparison {
    let mut out = Comparison::default();
    let rules: BTreeSet<&String> = baseline.rules.keys().chain(now.rules.keys()).collect();
    for rule in rules {
        let current = now.rules.get(rule);
        let stored = baseline.rules.get(rule);
        if stored.is_none() {
            out.new_rules.push(rule.clone());
        }
        let mut was = stored.cloned().unwrap_or_default();
        let control_stored = was.control_fpr.is_some_and(|c| c.n > 0);
        if !control_stored {
            was.control_fpr = current
                .and_then(|c| c.control_fpr)
                .filter(|c| c.n > 0)
                .map(|c| Counts { hits: 0, n: c.n });
        }
        let pos = positives.get(rule).copied().unwrap_or(0);
        for (metric, was_counts, now_counts) in [
            (
                Metric::Recall,
                was.recall,
                current.and_then(|c| c.recall).filter(|c| c.n > 0),
            ),
            (
                Metric::ControlFpr,
                was.control_fpr,
                current.and_then(|c| c.control_fpr).filter(|c| c.n > 0),
            ),
            (
                Metric::Precision,
                was.precision,
                current.and_then(|c| c.precision).filter(|c| c.n > 0),
            ),
        ] {
            if let Some(was_counts) = was_counts.filter(|w| w.n > 0) {
                let held = metric != Metric::ControlFpr || control_stored;
                compare_counts(rule, metric, was_counts, now_counts, pos, held, &mut out);
            }
        }
        if baseline.human_words > 0 && now.human_words > 0 {
            let words = (baseline.human_words, now.human_words);
            let found = current.map_or(0, |c| c.human_findings);
            compare_human(rule, was.human_findings, words, found, &mut out);
        }
    }
    out
}

/// Why a run or a baseline cannot back a gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Unusable {
    NoDocuments,
    NoBankEntries,
    NoRules,
    NoHumanWords,
    BaselineNoRules,
    BaselineNoHumanWords,
    /// Nothing had enough cases to be gated, so a pass would compare nothing.
    NothingGated,
}

impl Unusable {
    pub(super) const fn describe(self) -> &'static str {
        match self {
            Self::NoDocuments => "the corpus has no committed documents",
            Self::NoBankEntries => "the defect bank has no entries",
            Self::NoRules => "no rule was scored",
            Self::NoHumanWords => "the human-text documents have no words",
            Self::BaselineNoRules => "the baseline holds no rules",
            Self::BaselineNoHumanWords => "the baseline records no human-text words",
            Self::NothingGated => "no comparison had enough cases to be gated",
        }
    }
}

/// A run needs inputs and at least one scored rule.
pub(super) fn check_inputs(
    documents: usize,
    bank_entries: usize,
    card: &Scorecard,
) -> Result<(), Unusable> {
    if documents == 0 {
        Err(Unusable::NoDocuments)
    } else if bank_entries == 0 {
        Err(Unusable::NoBankEntries)
    } else if card.rules.is_empty() {
        Err(Unusable::NoRules)
    } else if card.human_words == 0 {
        Err(Unusable::NoHumanWords)
    } else {
        Ok(())
    }
}

/// A baseline must stand on its own: it holds rules and a human-text word count.
pub(super) fn check_baseline(baseline: &Scorecard) -> Result<(), Unusable> {
    if baseline.rules.is_empty() {
        Err(Unusable::BaselineNoRules)
    } else if baseline.human_words == 0 {
        Err(Unusable::BaselineNoHumanWords)
    } else {
        Ok(())
    }
}

/// A comparison that gated nothing proves nothing.
pub(super) fn check_gated(comparison: &Comparison) -> Result<(), Unusable> {
    if comparison.gated == 0 {
        Err(Unusable::NothingGated)
    } else {
        Ok(())
    }
}

/// A scorecard can be recorded when it passes the input checks and, compared with itself,
/// gates at least one rate.
pub(super) fn check_recordable(
    documents: usize,
    bank_entries: usize,
    card: &Scorecard,
    positives: &BTreeMap<String, u64>,
) -> Result<(), Unusable> {
    check_inputs(documents, bank_entries, card)?;
    check_gated(&compare(card, card, positives))
}

/// Only the value `1` selects recording; any other value, even `0`, compares.
pub(super) fn recording_requested(value: Option<&str>) -> bool {
    value == Some("1")
}

/// Facts about the environment a recording would run in.
pub(super) struct RecordContext<'a> {
    pub(super) ci: bool,
    pub(super) tree_clean: bool,
    pub(super) commit: Option<&'a str>,
    pub(super) head: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum RecordRefusal {
    InCi,
    DirtyTree,
    NoCommit,
    CommitIsNotHead,
}

/// Recording rewrites the committed baseline, so it needs a clean checkout whose commit is
/// the one named, and never runs in CI.
pub(super) fn check_record_allowed(ctx: &RecordContext<'_>) -> Result<(), RecordRefusal> {
    if ctx.ci {
        Err(RecordRefusal::InCi)
    } else if !ctx.tree_clean {
        Err(RecordRefusal::DirtyTree)
    } else {
        match ctx.commit {
            None => Err(RecordRefusal::NoCommit),
            Some(c) if c != ctx.head => Err(RecordRefusal::CommitIsNotHead),
            Some(_) => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    fn counts(hits: u64, n: u64) -> Counts {
        Counts { hits, n }
    }

    fn card(recall: Option<Counts>, human: u64) -> RuleCard {
        RuleCard {
            recall,
            human_findings: human,
            ..RuleCard::default()
        }
    }

    fn scorecard(words: u64, rules: &[(&str, RuleCard)]) -> Scorecard {
        Scorecard {
            human_words: words,
            rules: rules
                .iter()
                .map(|(name, c)| ((*name).to_owned(), c.clone()))
                .collect(),
        }
    }

    /// Worked by hand from the Wilson formula with z = 1.96, and agreeing with the published
    /// tables for 0/10, 5/10 and 10/10.
    #[rstest]
    #[case::none_of_ten(0, 10, 0.0, 0.2775)]
    #[case::half_of_ten(5, 10, 0.2366, 0.7634)]
    #[case::all_of_ten(10, 10, 0.7225, 1.0)]
    #[case::fifteen_of_twenty(15, 20, 0.5313, 0.8882)]
    fn wilson_bounds(#[case] hits: u64, #[case] n: u64, #[case] low: f64, #[case] high: f64) {
        let (l, h) = wilson(hits, n).unwrap();
        assert!((l - low).abs() < 1e-3, "low {l} vs {low}");
        assert!((h - high).abs() < 1e-3, "high {h} vs {high}");
    }

    /// None and all hits sit on the edge of the unit interval; computed bounds there can
    /// miss it by a rounding error, which would mark an unchanged 0/12 or 10/10 as moved.
    #[test]
    fn wilson_bounds_are_exact_at_none_and_all_hits() {
        for n in MIN_N..=200 {
            assert_eq!(wilson(0, n).map(|(low, _)| low), Some(0.0), "0/{n}");
            assert_eq!(wilson(n, n).map(|(_, high)| high), Some(1.0), "{n}/{n}");
        }
    }

    #[test]
    fn identical_cards_at_none_and_all_hits_neither_regress_nor_go_stale() {
        let positives = BTreeMap::from([("core:a.b".to_owned(), MIN_POSITIVES)]);
        for n in MIN_N..=200 {
            for hits in [0, n] {
                let edge = RuleCard {
                    recall: Some(counts(hits, n)),
                    control_fpr: Some(counts(hits, n)),
                    precision: Some(counts(hits, n)),
                    human_findings: 0,
                };
                let card = scorecard(0, &[("core:a.b", edge)]);
                let result = compare(&card, &card, &positives);
                let moved = (result.regressions.len(), result.stale.len());
                assert_eq!(moved, (0, 0), "{hits}/{n}: {result:?}");
            }
        }
    }

    #[test]
    fn wilson_of_nothing_measured_is_none() {
        assert_eq!(wilson(0, 0), None);
    }

    /// expected = was x now / then; limit = expected + 2 sqrt(max(expected, 1)) + 1.
    #[rstest]
    // 9 x 2000 / 1000 = 18; sqrt(18) = 4.242640687119285; 18 + 2 x 4.242640687119285 + 1
    // = 27.48528137423857.
    #[case::scaled_up(9, 1000, 2000, 27.485_281_374_238_57)]
    #[case::same_corpus(100, 500, 500, 121.0)]
    #[case::none_before_floors_the_root_at_one(0, 500, 500, 3.0)]
    fn human_limit_is_expected_plus_poisson_noise(
        #[case] was: u64,
        #[case] then: u64,
        #[case] now: u64,
        #[case] limit: f64,
    ) {
        assert!((human_limit(was, then, now) - limit).abs() < 1e-9);
    }

    #[test]
    fn a_recall_gain_beyond_the_interval_is_stale_not_a_regression() {
        // baseline 10/20; now 20/20, interval 0.839 to 1.0, entirely above 0.5.
        let base = scorecard(0, &[("core:a.b", card(Some(counts(10, 20)), 0))]);
        let now = scorecard(0, &[("core:a.b", card(Some(counts(20, 20)), 0))]);
        let result = compare(&base, &now, &BTreeMap::new());
        assert_eq!(result.regressions.len(), 0);
        assert_eq!(result.stale.len(), 1);
        assert_eq!(result.stale[0].metric, Metric::Recall);
    }

    #[test]
    fn a_recall_gain_inside_the_interval_is_noise() {
        let base = scorecard(0, &[("core:a.b", card(Some(counts(10, 20)), 0))]);
        let now = scorecard(0, &[("core:a.b", card(Some(counts(12, 20)), 0))]);
        assert_eq!(compare(&base, &now, &BTreeMap::new()).stale.len(), 0);
    }

    #[rstest]
    // expected 156, floor 156 - 2 x sqrt(156) - 1 = 130.02: 50 is far below it.
    #[case::fell_far_below(156, 50, 1)]
    #[case::inside_the_noise(156, 140, 0)]
    #[case::grew_instead(50, 156, 0)]
    fn human_findings_far_below_the_baseline_are_stale(
        #[case] was: u64,
        #[case] now: u64,
        #[case] stale: usize,
    ) {
        let base = scorecard(1000, &[("core:a.b", card(None, was))]);
        let current = scorecard(1000, &[("core:a.b", card(None, now))]);
        assert_eq!(
            compare(&base, &current, &BTreeMap::new()).stale.len(),
            stale
        );
    }

    #[test]
    fn a_recall_drop_beyond_the_interval_regresses() {
        // baseline 20/20; now 10/20, interval 0.299 to 0.701, entirely below 1.0.
        let base = scorecard(0, &[("core:a.b", card(Some(counts(20, 20)), 0))]);
        let now = scorecard(0, &[("core:a.b", card(Some(counts(10, 20)), 0))]);
        let result = compare(&base, &now, &BTreeMap::new());
        assert_eq!(result.regressions.len(), 1);
        let text = result.regressions[0].describe();
        assert!(
            text.starts_with("core:a.b recall: baseline 1.000, current 0.500 (95% interval 0.299"),
            "{text}"
        );
    }

    #[test]
    fn a_recall_drop_inside_the_interval_is_noise_and_one_outside_is_not() {
        // baseline 20/20; now 19/20, interval 0.764 to 0.991: the upper bound is below 1.0,
        // so a single miss at n=20 against a perfect baseline regresses.
        let base = scorecard(0, &[("core:a.b", card(Some(counts(20, 20)), 0))]);
        let one_miss = scorecard(0, &[("core:a.b", card(Some(counts(19, 20)), 0))]);
        assert_eq!(
            compare(&base, &one_miss, &BTreeMap::new())
                .regressions
                .len(),
            1
        );
        // baseline 10/20; now 8/20: interval 0.219 to 0.613 holds 0.5.
        let base = scorecard(0, &[("core:a.b", card(Some(counts(10, 20)), 0))]);
        let now = scorecard(0, &[("core:a.b", card(Some(counts(8, 20)), 0))]);
        assert_eq!(compare(&base, &now, &BTreeMap::new()).regressions.len(), 0);
    }

    #[test]
    fn fewer_than_min_n_cases_is_uncertain_and_never_fails() {
        let base = scorecard(0, &[("core:a.b", card(Some(counts(9, 9)), 0))]);
        let now = scorecard(0, &[("core:a.b", card(Some(counts(0, 9)), 0))]);
        let result = compare(&base, &now, &BTreeMap::new());
        assert_eq!(result.regressions.len(), 0);
        assert_eq!(
            result.uncertain,
            [Uncertain {
                rule: "core:a.b".into(),
                metric: Metric::Recall
            }]
        );
    }

    #[test]
    fn ten_cases_are_enough_to_gate() {
        let base = scorecard(0, &[("core:a.b", card(Some(counts(10, 10)), 0))]);
        let now = scorecard(0, &[("core:a.b", card(Some(counts(0, 10)), 0))]);
        assert_eq!(compare(&base, &now, &BTreeMap::new()).regressions.len(), 1);
    }

    #[rstest]
    #[case::nineteen_positives_is_uncertain(19, 0)]
    #[case::twenty_positives_gates(20, 1)]
    fn precision_is_gated_from_twenty_adjudicated_positives(
        #[case] positives: u64,
        #[case] regressions: usize,
    ) {
        let precise = |hits| RuleCard {
            precision: Some(counts(hits, 40)),
            ..RuleCard::default()
        };
        let base = scorecard(0, &[("core:a.b", precise(40))]);
        let now = scorecard(0, &[("core:a.b", precise(10))]);
        let pos = BTreeMap::from([("core:a.b".to_owned(), positives)]);
        assert_eq!(compare(&base, &now, &pos).regressions.len(), regressions);
    }

    #[test]
    fn a_false_positive_rate_rise_beyond_the_interval_regresses() {
        let fpr = |hits| RuleCard {
            control_fpr: Some(counts(hits, 20)),
            ..RuleCard::default()
        };
        let base = scorecard(0, &[("core:a.b", fpr(0))]);
        // 12/20: interval 0.387 to 0.781, entirely above 0.
        let now = scorecard(0, &[("core:a.b", fpr(12))]);
        let result = compare(&base, &now, &BTreeMap::new());
        assert_eq!(result.regressions.len(), 1);
        assert_eq!(result.regressions[0].metric, Metric::ControlFpr);
    }

    #[test]
    fn a_rule_missing_from_the_current_scorecard_is_a_regression() {
        let base = scorecard(0, &[("core:a.b", card(Some(counts(20, 20)), 0))]);
        let now = scorecard(0, &[]);
        let result = compare(&base, &now, &BTreeMap::new());
        assert_eq!(
            result.regressions[0].describe(),
            "core:a.b recall: baseline 1.000, current - (no longer measured)"
        );
    }

    #[test]
    fn human_findings_above_the_poisson_limit_regress() {
        // baseline 9 in 1000 words, now 2000 words: limit 27.485.
        let base = scorecard(1000, &[("core:a.b", card(None, 9))]);
        let at_limit = scorecard(2000, &[("core:a.b", card(None, 27))]);
        assert_eq!(
            compare(&base, &at_limit, &BTreeMap::new())
                .regressions
                .len(),
            0
        );
        let over = scorecard(2000, &[("core:a.b", card(None, 28))]);
        let result = compare(&base, &over, &BTreeMap::new());
        assert_eq!(
            result.regressions[0].describe(),
            "core:a.b human_findings: baseline 18.000, current 28.000 (limit 27.485)"
        );
    }

    #[test]
    fn a_new_rule_with_no_human_findings_passes_and_one_with_many_regresses() {
        let base = scorecard(1000, &[]);
        let quiet = scorecard(1000, &[("core:n.r", card(None, 3))]);
        assert_eq!(
            compare(&base, &quiet, &BTreeMap::new()).regressions.len(),
            0
        );
        let loud = scorecard(1000, &[("core:n.r", card(None, 4))]);
        assert_eq!(compare(&base, &loud, &BTreeMap::new()).regressions.len(), 1);
    }

    #[test]
    fn another_manifest_is_an_error() {
        assert_eq!(check_manifest("aa", "aa"), Ok(()));
        assert_eq!(
            check_manifest("aa", "bb"),
            Err(ManifestMismatch {
                baseline: "aa".into(),
                current: "bb".into()
            })
        );
    }

    fn full_card() -> Scorecard {
        scorecard(1000, &[("core:a.b", card(Some(counts(20, 20)), 1))])
    }

    #[test]
    fn precision_that_matches_no_judged_finding_is_absent_not_zero_of_zero() {
        let mut rule = RuleCard::default();
        rule.judge(0, true);
        rule.judge(0, false);
        assert_eq!(rule.precision, None);
        rule.judge(2, true);
        rule.judge(1, false);
        assert_eq!(rule.precision, Some(counts(2, 3)));
    }

    #[test]
    fn precision_the_baseline_measured_and_the_run_lost_is_a_regression() {
        // Detections moved one line off their labels: recall holds, precision vanishes.
        let measured = RuleCard {
            recall: Some(counts(20, 20)),
            precision: Some(counts(40, 40)),
            ..RuleCard::default()
        };
        let moved = RuleCard {
            recall: Some(counts(20, 20)),
            precision: None,
            ..RuleCard::default()
        };
        let base = scorecard(0, &[("core:a.b", measured)]);
        let now = scorecard(0, &[("core:a.b", moved)]);
        let pos = BTreeMap::from([("core:a.b".to_owned(), 30)]);
        let result = compare(&base, &now, &pos);
        assert_eq!(
            result.regressions[0].describe(),
            "core:a.b precision: baseline 1.000, current - (no longer measured)"
        );
    }

    #[test]
    fn a_zero_of_zero_precision_counts_as_no_longer_measured() {
        let base = RuleCard {
            precision: Some(counts(40, 40)),
            ..RuleCard::default()
        };
        let now = RuleCard {
            precision: Some(counts(0, 0)),
            ..RuleCard::default()
        };
        let result = compare(
            &scorecard(0, &[("core:a.b", base)]),
            &scorecard(0, &[("core:a.b", now)]),
            &BTreeMap::new(),
        );
        assert_eq!(result.regressions.len(), 1);
    }

    #[rstest]
    #[case::no_documents(0, 5, full_card(), Unusable::NoDocuments)]
    #[case::no_bank(5, 0, full_card(), Unusable::NoBankEntries)]
    #[case::no_rules(5, 5, scorecard(1000, &[]), Unusable::NoRules)]
    #[case::no_human_words(
        5,
        5,
        scorecard(0, &[("core:a.b", card(Some(counts(20, 20)), 0))]),
        Unusable::NoHumanWords
    )]
    fn an_empty_input_is_unusable(
        #[case] documents: usize,
        #[case] bank: usize,
        #[case] card: Scorecard,
        #[case] why: Unusable,
    ) {
        assert_eq!(check_inputs(documents, bank, &card), Err(why));
        assert_eq!(
            check_recordable(documents, bank, &card, &BTreeMap::new()),
            Err(why)
        );
    }

    #[test]
    fn a_baseline_with_no_words_and_no_rules_gates_nothing() {
        let empty = scorecard(0, &[]);
        let result = compare(&empty, &full_card(), &BTreeMap::new());
        assert_eq!(result.regressions.len(), 0);
        assert_eq!(check_gated(&result), Err(Unusable::NothingGated));
    }

    #[test]
    fn a_card_whose_rates_are_all_thin_cannot_be_recorded() {
        let thin = scorecard(0, &[("core:a.b", card(Some(counts(3, 3)), 0))]);
        let thin = Scorecard {
            human_words: 10,
            ..thin
        };
        assert_eq!(
            check_recordable(1, 1, &thin, &BTreeMap::new()),
            Err(Unusable::NothingGated)
        );
        assert_eq!(
            check_recordable(1, 1, &full_card(), &BTreeMap::new()),
            Ok(())
        );
    }

    #[rstest]
    #[case::one(Some("1"), true)]
    #[case::zero(Some("0"), false)]
    #[case::empty(Some(""), false)]
    #[case::true_word(Some("true"), false)]
    #[case::unset(None, false)]
    fn only_the_value_one_selects_recording(#[case] value: Option<&str>, #[case] record: bool) {
        assert_eq!(recording_requested(value), record);
    }

    #[rstest]
    #[case::ci(true, true, Some("abc"), Err(RecordRefusal::InCi))]
    #[case::dirty(false, false, Some("abc"), Err(RecordRefusal::DirtyTree))]
    #[case::no_commit(false, true, None, Err(RecordRefusal::NoCommit))]
    #[case::other_commit(false, true, Some("def"), Err(RecordRefusal::CommitIsNotHead))]
    #[case::allowed(false, true, Some("abc"), Ok(()))]
    fn recording_needs_a_clean_checkout_at_the_named_commit_outside_ci(
        #[case] ci: bool,
        #[case] tree_clean: bool,
        #[case] commit: Option<&str>,
        #[case] expected: Result<(), RecordRefusal>,
    ) {
        let ctx = RecordContext {
            ci,
            tree_clean,
            commit,
            head: "abc",
        };
        assert_eq!(check_record_allowed(&ctx), expected);
    }

    fn controls(hits: u64, n: u64) -> RuleCard {
        RuleCard {
            control_fpr: Some(counts(hits, n)),
            ..RuleCard::default()
        }
    }

    fn regressed(result: &Comparison) -> Vec<(&str, Metric)> {
        result
            .regressions
            .iter()
            .map(|r| (r.rule.as_str(), r.metric))
            .collect()
    }

    /// `gate.py` compares a rule the baseline lacks against zero false positives on clean
    /// controls, so a new rule that fires on clean text fails until the baseline is recorded
    /// again. Fifteen of twenty has a Wilson interval of 0.531 to 0.888, all above zero.
    #[test]
    fn a_new_rule_that_fires_on_clean_controls_regresses() {
        let base = scorecard(1000, &[("core:a.b", card(Some(counts(20, 20)), 0))]);
        let now = scorecard(
            1000,
            &[
                ("core:a.b", card(Some(counts(20, 20)), 0)),
                ("core:new.rule", controls(15, 20)),
            ],
        );
        let result = compare(&base, &now, &BTreeMap::new());
        assert_eq!(regressed(&result), [("core:new.rule", Metric::ControlFpr)]);
        assert_eq!(result.new_rules, ["core:new.rule"]);
    }

    /// The same fallback holds for a rule the baseline has, when it stores no false-positive
    /// rate for it: the rule gains 20 clean controls and fires on 15.
    #[test]
    fn a_baseline_rule_without_a_stored_control_rate_is_held_to_zero() {
        let base = scorecard(1000, &[("core:a.b", card(Some(counts(20, 20)), 0))]);
        let gained = RuleCard {
            recall: Some(counts(20, 20)),
            control_fpr: Some(counts(15, 20)),
            ..RuleCard::default()
        };
        let now = scorecard(1000, &[("core:a.b", gained)]);
        let result = compare(&base, &now, &BTreeMap::new());
        assert_eq!(regressed(&result), [("core:a.b", Metric::ControlFpr)]);
    }

    /// The zero false-positive fallback is gated, but it is not a rate the baseline stores,
    /// so it cannot satisfy the guard that something stored was compared.
    #[test]
    fn a_made_up_control_rate_does_not_count_as_a_stored_comparison() {
        let base = scorecard(1000, &[("core:a.b", card(Some(counts(9, 9)), 0))]);
        let now = RuleCard {
            recall: Some(counts(9, 9)),
            control_fpr: Some(counts(0, 20)),
            ..RuleCard::default()
        };
        let result = compare(
            &base,
            &scorecard(1000, &[("core:a.b", now)]),
            &BTreeMap::new(),
        );
        assert_eq!(result.regressions.len(), 0);
        assert_eq!(result.gated, 0);
        assert_eq!(check_gated(&result), Err(Unusable::NothingGated));
    }

    #[test]
    fn a_stored_rate_on_fewer_than_min_n_cases_is_not_eligible() {
        let base = scorecard(1000, &[("core:a.b", card(Some(counts(9, 9)), 0))]);
        let now = scorecard(1000, &[("core:a.b", card(Some(counts(9, 20)), 0))]);
        assert_eq!(compare(&base, &now, &BTreeMap::new()).gated, 0);
    }

    #[rstest]
    #[case::no_rules(scorecard(1000, &[]), Err(Unusable::BaselineNoRules))]
    #[case::no_words(
        scorecard(0, &[("core:a.b", card(Some(counts(20, 20)), 0))]),
        Err(Unusable::BaselineNoHumanWords)
    )]
    #[case::whole(full_card(), Ok(()))]
    fn a_baseline_must_stand_on_its_own(
        #[case] baseline: Scorecard,
        #[case] expected: Result<(), Unusable>,
    ) {
        assert_eq!(check_baseline(&baseline), expected);
    }

    #[test]
    fn a_baseline_with_no_human_words_skips_the_human_check_so_the_baseline_check_must_stop_it() {
        let base = scorecard(0, &[("core:a.b", card(Some(counts(20, 20)), 0))]);
        let now = scorecard(1000, &[("core:a.b", card(Some(counts(20, 20)), 900))]);
        assert_eq!(compare(&base, &now, &BTreeMap::new()).regressions.len(), 0);
        assert_eq!(check_baseline(&base), Err(Unusable::BaselineNoHumanWords));
    }
}
