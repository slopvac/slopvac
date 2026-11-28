//! The ratchet's statistics: intervals, the noise rules and the comparison with a baseline.
//!
//! This ports `evals/gate.py` without its document-cluster bootstrap, which needs a random
//! number generator the workspace does not have. The noise bound is the Wilson interval.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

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

/// The per-rule counts of one run: what a baseline stores and what a run produces.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Scorecard {
    pub(super) human_words: u64,
    pub(super) rules: BTreeMap<String, RuleCard>,
}

/// Wilson score interval for `hits` out of `n`; `None` when `n` is 0.
pub(super) fn wilson(hits: u64, n: u64) -> Option<(f64, f64)> {
    if n == 0 {
        return None;
    }
    let n = float(n);
    let p = float(hits) / n;
    let z2 = Z95 * Z95;
    let denom = 1.0 + z2 / n;
    let centre = (p + z2 / (2.0 * n)) / denom;
    let half = Z95 * (p * (1.0 - p) / n + z2 / (4.0 * n * n)).sqrt() / denom;
    Some(((centre - half).max(0.0), (centre + half).min(1.0)))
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
        let mut out = format!(
            "{} {}: baseline {:.3}, current ",
            self.rule,
            self.metric.name(),
            self.was
        );
        match self.now {
            Some(now) => {
                let _ = write!(out, "{now:.3}");
            }
            None => out.push('-'),
        }
        let _ = match self.bound {
            Bound::Interval(low, high) => write!(out, " (95% interval {low:.3} to {high:.3})"),
            Bound::Limit(limit) => write!(out, " (limit {limit:.3})"),
            Bound::NoLongerMeasured => write!(out, " (no longer measured)"),
        };
        out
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
    let worse = if metric.direction() > 0 {
        high < was_rate
    } else {
        low > was_rate
    };
    if worse {
        out.regressions.push(Regression {
            rule: rule.to_owned(),
            metric,
            was: was_rate,
            now: Some(now.rate()),
            bound: Bound::Interval(low, high),
        });
    }
}

/// Compare a run with a baseline. `positives` maps a rule to its adjudicated true positives.
///
/// A rule the baseline never saw has a baseline of zero human findings and zero false
/// positives on controls. A rule or metric the baseline measured and the run does not is a
/// regression.
pub(super) fn compare(
    baseline: &Scorecard,
    now: &Scorecard,
    positives: &BTreeMap<String, u64>,
) -> Comparison {
    let mut out = Comparison::default();
    let rules: BTreeSet<&String> = baseline.rules.keys().chain(now.rules.keys()).collect();
    for rule in rules {
        let current = now.rules.get(rule);
        let mut was = baseline.rules.get(rule).cloned().unwrap_or_default();
        if was.control_fpr.is_none() {
            was.control_fpr = current
                .and_then(|c| c.control_fpr)
                .map(|c| Counts { hits: 0, n: c.n });
        }
        let pos = positives.get(rule).copied().unwrap_or(0);
        for (metric, was_counts, now_counts) in [
            (Metric::Recall, was.recall, current.and_then(|c| c.recall)),
            (
                Metric::ControlFpr,
                was.control_fpr,
                current.and_then(|c| c.control_fpr),
            ),
            (
                Metric::Precision,
                was.precision,
                current.and_then(|c| c.precision),
            ),
        ] {
            if let Some(was_counts) = was_counts.filter(|w| w.n > 0) {
                compare_counts(rule, metric, was_counts, now_counts, pos, &mut out);
            }
        }
        if baseline.human_words > 0 && now.human_words > 0 {
            let limit = human_limit(was.human_findings, baseline.human_words, now.human_words);
            let found = current.map_or(0, |c| c.human_findings);
            if float(found) > limit {
                let expected =
                    expected_human(was.human_findings, baseline.human_words, now.human_words);
                out.regressions.push(Regression {
                    rule: rule.clone(),
                    metric: Metric::HumanFindings,
                    was: expected,
                    now: Some(float(found)),
                    bound: Bound::Limit(limit),
                });
            }
        }
    }
    out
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

    #[test]
    fn wilson_of_nothing_measured_is_none() {
        assert_eq!(wilson(0, 0), None);
    }

    /// expected = was x now / then; limit = expected + 2 sqrt(max(expected, 1)) + 1.
    #[rstest]
    #[case::scaled_up(9, 1000, 2000, 18.0 + 2.0 * 18.0_f64.sqrt() + 1.0)]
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
        assert!(
            compare(&base, &now, &BTreeMap::new())
                .regressions
                .is_empty()
        );
    }

    #[test]
    fn fewer_than_min_n_cases_is_uncertain_and_never_fails() {
        let base = scorecard(0, &[("core:a.b", card(Some(counts(9, 9)), 0))]);
        let now = scorecard(0, &[("core:a.b", card(Some(counts(0, 9)), 0))]);
        let result = compare(&base, &now, &BTreeMap::new());
        assert!(result.regressions.is_empty());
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
        assert!(
            compare(&base, &at_limit, &BTreeMap::new())
                .regressions
                .is_empty()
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
        assert!(
            compare(&base, &quiet, &BTreeMap::new())
                .regressions
                .is_empty()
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
}
