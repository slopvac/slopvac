//! Reviewer model recommendations: parsing, ranking, generated doc and prime text.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::path::PathBuf;

use slopvac_agents::models::{Evals, Status, markdown, prime_guidance};
use slopvac_agents::prime::{self, Level, Settings};
use slopvac_agents::review::ReviewType;

fn run(kind: &str, model: &str, family: &str, tier: &str, rate: f64, runs: u32) -> String {
    format!(
        r#"{{"review_type":"{kind}","family":"{family}","tier":"{tier}","model":"{model}","comparable":true,"success_rate":{rate},"tasks":4,"runs":{runs}}}"#
    )
}

fn file(version: u8, repeats: u32, rows: &[String]) -> String {
    format!(
        r#"{{"schema_version":{version},"status":"published","date":"2026-11-14","repeats":{repeats},"rows":[{}]}}"#,
        rows.join(",")
    )
}

fn pending() -> Evals {
    Evals::parse(
        r#"{"schema_version":3,"status":"pending-reevaluation","date":"2026-11-14","repeats":3,"rows":[]}"#,
    )
    .unwrap()
}

fn evals(rows: &[String]) -> Evals {
    Evals::parse(&file(3, 3, rows)).unwrap()
}

fn sample() -> Evals {
    evals(&[
        run("update", "model-b", "beta", "mid", 0.80, 12),
        run("update", "model-a", "alpha", "frontier", 0.95, 15),
        run("update", "model-c", "alpha", "small", 0.80, 12),
        run("rewrite", "model-a", "alpha", "frontier", 0.90, 12),
    ])
}

/// Only the rewrite reviewer has results, as in the checked-in data.
fn rewrite_only() -> Evals {
    evals(&[
        run("rewrite", "model-a", "alpha", "frontier", 0.90, 12),
        run("rewrite", "model-b", "beta", "fast", 0.60, 12),
    ])
}

#[test]
fn ranking_sorts_by_success_rate_then_model_name() {
    let s = sample();
    let names: Vec<&str> = s
        .ranked(ReviewType::Update)
        .iter()
        .map(|r| r.model.as_str())
        .collect();
    assert_eq!(names, ["model-a", "model-b", "model-c"]);
    assert_eq!(s.ranked(ReviewType::Mechanical).len(), 0);
}

#[test]
fn markdown_table_lists_each_type_with_ranks_and_empty_types_say_so() {
    let md = markdown(&sample());
    assert!(md.contains("Eval results dated 2026-11-14."));
    assert!(md.contains("| 1 | `model-a` | alpha | frontier | 0.95 | 4 | 15 |"));
    assert!(md.contains("| 3 | `model-c` | alpha | small | 0.80 | 4 | 12 |"));
    let mechanical = md
        .split("## mechanical")
        .nth(1)
        .unwrap()
        .split("## update")
        .next()
        .unwrap();
    assert!(mechanical.contains("No eval results for this review type."));
}

#[test]
fn partial_coverage_is_stated_in_the_table_and_in_prime() {
    let sentence = "Results exist only for the rewrite reviewer.";
    assert!(markdown(&rewrite_only()).contains(sentence));
    let prime = prime_guidance(&rewrite_only(), None);
    assert!(prime.contains(sentence));
    assert!(prime.contains("- rewrite: `model-a` (alpha, frontier), `model-b` (beta, fast)"));
    // Two of three types is still partial, and the sentence names both.
    assert!(
        markdown(&sample()).contains("Results exist only for the update and rewrite reviewer.")
    );
}

#[test]
fn full_coverage_adds_no_partial_coverage_sentence() {
    let full = evals(&[
        run("mechanical", "m", "f", "t", 0.9, 12),
        run("update", "m", "f", "t", 0.9, 12),
        run("rewrite", "m", "f", "t", 0.9, 12),
    ]);
    assert!(!markdown(&full).contains("Results exist only"));
    assert!(!prime_guidance(&full, None).contains("Results exist only"));
}

#[test]
fn prime_guidance_says_pick_the_first_available_and_limits_the_list() {
    let many: Vec<String> = (0..7)
        .map(|i| {
            run(
                "update",
                &format!("m{i}"),
                "f",
                "t",
                0.9 - f64::from(i) / 100.0,
                12,
            )
        })
        .collect();
    let text = prime_guidance(&evals(&many), Some(ReviewType::Update));
    assert!(
        text.starts_with("Reviewer models from evals dated 2026-11-14. Pick the first available:")
    );
    assert!(text.contains("`m4` (f, t)"));
    assert!(!text.contains("`m5`"));
    let all = prime_guidance(&sample(), None);
    assert!(all.contains("- update: `model-a` (alpha, frontier), `model-b`"));
    assert!(all.contains("- rewrite: `model-a`"));
    assert!(!all.contains("- mechanical"));
}

#[test]
fn a_type_without_results_falls_back_to_the_family_rule() {
    assert_eq!(
        prime_guidance(&rewrite_only(), Some(ReviewType::Update)),
        "No eval results yet. Pick a model from a different family than the author's."
    );
    assert_eq!(
        prime_guidance(&evals(&[]), None),
        "No eval results yet. Pick a model from a different family than the author's."
    );
}

#[test]
fn a_row_that_is_not_comparable_is_not_ranked() {
    let apart = run("update", "model-z", "zeta", "fast", 0.5, 12).replace(
        r#""comparable":true,"success_rate":0.5"#,
        r#""comparable":false,"success_rate":null"#,
    );
    let e = evals(&[
        run("update", "model-a", "alpha", "frontier", 0.9, 12),
        apart,
    ]);
    assert_eq!(e.rows.len(), 2);
    let names: Vec<&str> = e
        .ranked(ReviewType::Update)
        .iter()
        .map(|r| r.model.as_str())
        .collect();
    assert_eq!(names, ["model-a"]);
    assert!(!markdown(&e).contains("model-z"));
    assert!(!prime_guidance(&e, None).contains("model-z"));
}

#[test]
fn invalid_results_are_rejected_with_a_code() {
    let cases = [
        file(1, 3, &[]),
        // Schema 2 rates were not matched across reviewers.
        file(2, 3, &[]),
        file(3, 2, &[]),
        file(3, 3, &[run("other", "m", "f", "t", 0.5, 12)]),
        file(3, 3, &[run("update", "m", "f", "t", 1.5, 12)]),
        file(
            3,
            3,
            &[run("update", "m", "f", "t", 0.5, 12).replace("0.5", "null")],
        ),
        r#"{"schema_version":3,"status":"published","date":"d","runs":[]}"#.to_owned(),
        r#"{"schema_version":3,"status":"soon","date":"d","repeats":3,"rows":[]}"#.to_owned(),
        format!(
            r#"{{"schema_version":3,"status":"pending-reevaluation","date":"d","repeats":3,"rows":[{}]}}"#,
            run("update", "m", "f", "t", 0.5, 12)
        ),
        "not json".to_owned(),
    ];
    for c in cases {
        assert_eq!(
            Evals::parse(&c).unwrap_err().code(),
            "models-eval-invalid",
            "{c}"
        );
    }
}

#[test]
fn pending_data_publishes_no_ranking_in_the_table_or_in_prime() {
    let pending_text = "Reviewer model recommendations await re-evaluation.";
    let md = markdown(&pending());
    assert!(md.contains(pending_text));
    assert!(!md.contains("##"));
    assert!(!md.contains('|'));
    for kind in [None, Some(ReviewType::Rewrite)] {
        let prime = prime_guidance(&pending(), kind);
        assert!(prime.starts_with(pending_text), "{prime}");
        assert!(!prime.contains('`'));
    }
}

#[test]
fn embedded_data_ranks_every_review_type() {
    let e = Evals::embedded().unwrap();
    assert_eq!(e.status, Status::Published);
    assert_eq!(e.ranked(ReviewType::Mechanical).len(), 5);
    assert_eq!(e.ranked(ReviewType::Update).len(), 5);
    assert_eq!(e.ranked(ReviewType::Rewrite).len(), 4);
    let text = prime::render(
        Some("review"),
        &Settings {
            level: Level::Default,
            ..Settings::default()
        },
        &clap::Command::new("slopvac"),
        std::path::Path::new("/nonexistent"),
    )
    .unwrap();
    assert!(text.contains(&prime_guidance(&e, None)));
    let by_type = |k| prime_guidance(&e, Some(k));
    assert!(by_type(ReviewType::Mechanical).contains(&e.ranked(ReviewType::Mechanical)[0].model));
    assert!(by_type(ReviewType::Update).contains(&e.ranked(ReviewType::Update)[0].model));
    let rewrite = by_type(ReviewType::Rewrite);
    let positions: Vec<usize> = e
        .ranked(ReviewType::Rewrite)
        .iter()
        .map(|r| rewrite.find(&format!("`{}`", r.model)).unwrap())
        .collect();
    assert!(
        positions.is_sorted(),
        "prime lists the rewrite reviewers in rank order"
    );
}

/// The checked-in table must equal the generated one. Set `SLOPVAC_BLESS=1` to rewrite it.
#[test]
fn checked_in_table_matches_the_generated_one() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/model-recommendations.md");
    let generated = markdown(&Evals::embedded().unwrap());
    if std::env::var_os("SLOPVAC_BLESS").is_some() {
        std::fs::write(&path, &generated).unwrap();
    }
    let on_disk = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert_eq!(
        on_disk, generated,
        "run `SLOPVAC_BLESS=1 cargo test -p slopvac-agents --test models`"
    );
}
