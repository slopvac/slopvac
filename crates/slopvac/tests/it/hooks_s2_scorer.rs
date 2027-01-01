//! Contract tests for the scorer hook (hook wiring design r3, section 5). Each test names the
//! contract sentence it pins. Black-box: a fixture plugin returns canned scores, and the
//! tests assert on `--format json`, the exit code and the plugin's request log.
//!
//! These tests fail until the scorer field exists, by design.
#![allow(
    clippy::assert_is_empty,
    clippy::cast_possible_truncation,
    clippy::format_push_string,
    clippy::needless_pass_by_value,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![cfg(unix)]

use crate::hooks_s2_support;

use hooks_s2_support::{Run, World, config, scorer};
use rstest::rstest;
use serde_json::{Value, json};

/// A document with no finding, so the built-in gate passes.
const CLEAN: &str = "Plain words.\n";

/// `[[hooks.scorers]]` entries: a hook and an optional `min`.
fn cfg(entries: &[(&str, Option<&str>)]) -> String {
    let mut tail = String::new();
    for (hook, min) in entries {
        tail.push_str(&format!("[[hooks.scorers]]\nhook = {hook:?}\n"));
        if let Some(min) = min {
            tail.push_str(&format!("min = {min}\n"));
        }
        tail.push('\n');
    }
    config("", &tail)
}

/// A trusted world with the scorers `ids`, configured as `entries`.
fn world(ids: &[&str], entries: &[(&str, Option<&str>)]) -> World {
    let hooks: Vec<_> = ids.iter().map(|id| scorer(id)).collect();
    let world = World::new(&hooks, &cfg(entries));
    world.trust();
    world.write("doc.md", CLEAN);
    world
}

/// The scorer `id` answers every document with `result`. `{"omit": true}` answers with an
/// entry that holds no `score`, which is `missing`. `{"leave_out": true}` leaves the document's
/// entry out of the result, which breaks protocol section 5.3 and is `failed`.
fn answers(id: &str, result: &Value) -> Value {
    if result.get("omit").is_some() {
        return json!({"hooks": {id: {"default": {}}}});
    }
    if result.get("leave_out").is_some() {
        return json!({"hooks": {id: {"omit_when": "Plain"}}});
    }
    json!({"hooks": {id: {"default": result}}})
}

fn merge(a: Value, b: Value) -> Value {
    let mut out = a;
    for (k, v) in b["hooks"].as_object().unwrap() {
        out["hooks"][k] = v.clone();
    }
    out
}

fn plugin_scores(run: &Run) -> Value {
    run.doc("doc.md")["plugin_scores"].clone()
}

/// **Field.** A document gains `plugin_scores`, one entry per route in `[[hooks.scorers]]`
/// order: `hook` is `<plugin>:<hook>`, `score` is a finite number of at least 0 present only
/// for `scored` and `below-min`, `min` is present only when set, `status` is one of `scored`,
/// `below-min`, `missing` and `failed`.
///
/// `scored`: no effect on the exit.
#[test]
fn heavy_a_scorer_without_min_is_scored_and_leaves_the_exit_alone() {
    let world = world(&["quality"], &[("acme:quality", None)]);
    world.script(&answers("quality", &json!({"score": 42.5})));

    let run = world.lint(&["doc.md"]);

    assert_eq!(
        plugin_scores(&run),
        json!([{"hook": "acme:quality", "score": 42.5, "status": "scored"}]),
        "{}\n{}",
        run.report,
        run.stderr
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.report["summary"]["passed"], true);
    let requests = world.requests("scorer/score");
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["scorer"], "quality");
    assert!(requests[0]["documents"][0]["findings"].is_array());
}

/// **Field.** With no scorer route the field is absent, so such a report matches one from
/// 3.0.0. A listed plugin whose scorer hook `[[hooks.scorers]]` does not name never starts.
#[test]
fn heavy_without_a_scorer_route_the_field_is_absent_and_the_plugin_never_starts() {
    let world = world(&["quality"], &[]);
    world.script(&answers("quality", &json!({"score": 42.5})));

    let run = world.lint(&["doc.md"]);

    assert!(
        run.doc("doc.md").get("plugin_scores").is_none(),
        "{}",
        run.report
    );
    assert_eq!(world.spawns(), 0);
    world.assert_no_requests();
    assert_eq!(run.code, Some(0));
}

/// **Field.** The built-in `score` and its gates do not change, and **Summary**: the run
/// summary gets no plugin score aggregate.
#[test]
fn nightly_a_scorer_changes_neither_the_built_in_score_nor_the_summary_shape() {
    let plain = world(&["quality"], &[]);
    let scored = world(&["quality"], &[("acme:quality", None)]);
    scored.script(&answers("quality", &json!({"score": 1.0})));

    let before = plain.lint(&["doc.md"]);
    let after = scored.lint(&["doc.md"]);

    assert_eq!(before.doc("doc.md")["score"], after.doc("doc.md")["score"]);
    assert_eq!(before.doc("doc.md")["gate"], after.doc("doc.md")["gate"]);
    assert_eq!(before.report["summary"], after.report["summary"]);
}

/// **Outcomes.** `below-min`: `score < min`. A gate reason from the message
/// `gate-plugin-score`, which names the hook, fails the document, and the run exits 1.
///
/// **Summary.** `summary.passed` is false when any document gate fails.
#[test]
fn heavy_a_score_under_min_fails_the_gate_and_exits_1() {
    let world = world(&["quality"], &[("acme:quality", Some("50"))]);
    world.script(&answers("quality", &json!({"score": 42.5})));

    let run = world.lint(&["doc.md"]);

    assert_eq!(
        plugin_scores(&run),
        json!([{"hook": "acme:quality", "score": 42.5, "min": 50.0, "status": "below-min"}]),
        "{}",
        run.report
    );
    let gate = &run.doc("doc.md")["gate"];
    assert_eq!(gate["passed"], false);
    let reasons = gate["reasons"].as_array().unwrap();
    assert!(
        reasons
            .iter()
            .any(|r| r.as_str().unwrap().contains("acme:quality")),
        "{reasons:?}"
    );
    assert_eq!(run.report["summary"]["passed"], false);
    assert_eq!(run.code, Some(1));
}

/// **Edges.** A score equal to `min` passes, and `below-min` means `score < min`.
#[rstest]
#[case::equal("42.5", "scored", 0)]
#[case::just_over("42.51", "below-min", 1)]
#[case::just_under("42.49", "scored", 0)]
fn heavy_a_score_equal_to_min_passes(#[case] min: &str, #[case] status: &str, #[case] exit: i32) {
    let world = world(&["quality"], &[("acme:quality", Some(min))]);
    world.script(&answers("quality", &json!({"score": 42.5})));

    let run = world.lint(&["doc.md"]);

    assert_eq!(plugin_scores(&run)[0]["status"], status, "{}", run.report);
    assert_eq!(plugin_scores(&run)[0]["min"], min.parse::<f64>().unwrap());
    assert_eq!(run.code, Some(exit));
}

/// **Edges.** A score of 0 is a finite number of at least 0, so it is `scored` (and
/// `below-min` under a positive `min`).
#[test]
fn heavy_a_score_of_zero_is_a_valid_score() {
    let world = world(&["quality"], &[("acme:quality", None)]);
    world.script(&answers("quality", &json!({"score": 0})));

    let run = world.lint(&["doc.md"]);

    assert_eq!(plugin_scores(&run)[0]["status"], "scored", "{}", run.report);
    assert_eq!(plugin_scores(&run)[0]["score"], 0.0);
}

/// **Edges.** A score that is negative, or that the parser cannot hold as a finite `f64`,
/// rejects the document's entry with `plugin-output-invalid`, and its status is `failed`.
/// **Outcomes.** `failed` exits 2, with or without `min`.
#[rstest]
#[case::negative(json!({"score": -1.0}), None)]
#[case::negative_with_min(json!({"score": -1.0}), Some("5"))]
#[case::too_large_for_f64(json!({"score": "@@RAW@@"}), None)]
fn heavy_a_score_that_is_not_a_finite_non_negative_number_fails_the_entry(
    #[case] result: Value,
    #[case] min: Option<&str>,
) {
    let world = world(&["quality"], &[("acme:quality", min)]);
    let mut script = answers("quality", &json!({"score": result["score"]}));
    if result["score"] == "@@RAW@@" {
        script["hooks"]["quality"]["raw"] = json!("1e999");
    }
    world.script(&script);

    let run = world.lint(&["doc.md"]);

    let entry = &plugin_scores(&run)[0];
    assert_eq!(entry["status"], "failed", "{}", run.report);
    assert!(entry.get("score").is_none(), "{entry}");
    assert!(
        run.unchecked("doc.md")
            .contains(&"plugin-output-invalid".to_owned()),
        "{}",
        run.report
    );
    assert_eq!(run.code, Some(2));
}

/// **Edges.** A duplicate document id makes the whole result invalid, so each document of the
/// request is `failed`.
#[test]
fn heavy_a_duplicate_document_id_fails_every_document_of_the_result() {
    let world = world(&["quality"], &[("acme:quality", None)]);
    world.write("other.md", CLEAN);
    world.script(&json!({"hooks": {"quality": {"default": {"score": 1}, "duplicate": true}}}));

    let run = world.lint(&["doc.md", "other.md"]);

    for path in ["doc.md", "other.md"] {
        assert_eq!(
            run.doc(path)["plugin_scores"][0]["status"],
            "failed",
            "{}",
            run.report
        );
        assert!(
            run.unchecked(path)
                .contains(&"plugin-output-invalid".to_owned())
        );
    }
    assert_eq!(run.code, Some(2));
}

/// **Edges.** A hook listed twice in `[[hooks.scorers]]` is refused at the second entry with
/// `config-invalid-value`.
#[test]
fn a_scorer_listed_twice_is_config_invalid_value() {
    let world = world(
        &["quality"],
        &[("acme:quality", None), ("acme:quality", Some("5"))],
    );

    let run = world.lint(&["doc.md"]);

    run.assert_refused("config-invalid-value");
    assert_eq!(world.spawns(), 0);
}

/// **Outcomes.** `missing`: the document's entry is present and has no `score`. Without
/// `min`, nothing else changes.
#[test]
fn a_missing_score_without_min_changes_nothing() {
    let world = world(&["quality"], &[("acme:quality", None)]);
    world.script(&answers("quality", &json!({"omit": true})));

    let run = world.lint(&["doc.md"]);

    assert_eq!(
        plugin_scores(&run),
        json!([{"hook": "acme:quality", "status": "missing"}]),
        "{}",
        run.report
    );
    assert_eq!(run.unchecked("doc.md"), Vec::<String>::new());
    assert_eq!(run.code, Some(0));
}

/// **Outcomes.** `failed`: an entry that the result leaves out breaks protocol section 5.3, so
/// the result is invalid. Each document of the request is `failed` with `plugin-output-invalid`,
/// with or without `min`, and the run exits 2.
#[rstest]
#[case::without_min(None)]
#[case::with_min(Some("50"))]
fn heavy_an_entry_that_the_result_leaves_out_is_failed_and_exits_2(#[case] min: Option<&str>) {
    let world = world(&["quality"], &[("acme:quality", min)]);
    world.script(&answers("quality", &json!({"leave_out": true})));

    let run = world.lint(&["doc.md"]);

    let entry = &plugin_scores(&run)[0];
    assert_eq!(entry["status"], "failed", "{}", run.report);
    assert!(entry.get("score").is_none(), "{entry}");
    assert_eq!(run.unchecked("doc.md"), ["plugin-output-invalid"]);
    assert_eq!(run.code, Some(2));
}

/// **Outcomes.** `missing`: with `min`, `scorer-score-missing` goes into `unchecked`, and the
/// run exits 2. `min` is present, `score` is not.
#[test]
fn a_missing_score_with_min_is_unchecked_and_exits_2() {
    let world = world(&["quality"], &[("acme:quality", Some("50"))]);
    world.script(&answers("quality", &json!({"omit": true})));

    let run = world.lint(&["doc.md"]);

    assert_eq!(
        plugin_scores(&run),
        json!([{"hook": "acme:quality", "min": 50.0, "status": "missing"}]),
        "{}",
        run.report
    );
    assert_eq!(run.unchecked("doc.md"), ["scorer-score-missing"]);
    assert_eq!(run.code, Some(2));
}

/// **Outcomes.** `below-min` ... exits 1. When the run is incomplete for any reason, another
/// scorer's `failed` included, it exits 2. Here a missing score with `min` sits beside a
/// below-min sibling.
#[rstest]
#[case::missing_sibling(json!({"omit": true}), "missing")]
#[case::negative_sibling(json!({"score": -3}), "failed")]
fn heavy_an_incomplete_run_exits_2_even_with_a_below_min_scorer(
    #[case] other: Value,
    #[case] status: &str,
) {
    let world = world(
        &["alpha", "beta"],
        &[("acme:alpha", Some("50")), ("acme:beta", Some("50"))],
    );
    world.script(&merge(
        answers("alpha", &other),
        answers("beta", &json!({"score": 10})),
    ));

    let run = world.lint(&["doc.md"]);

    let scores = plugin_scores(&run);
    assert_eq!(scores[0]["status"], status, "{}", run.report);
    assert_eq!(scores[1]["status"], "below-min");
    assert_eq!(run.doc("doc.md")["gate"]["passed"], false);
    assert_eq!(run.code, Some(2));
}

/// **Outcomes.** `failed`: the request errored or hit a dead process. The code goes into
/// `unchecked`, and the run exits 2, with or without `min`.
#[rstest]
#[case::dead_process(json!({"die_on": "scorer/score"}), "plugin-exited", None)]
#[case::dead_process_with_min(json!({"die_on": "scorer/score"}), "plugin-exited", Some("5"))]
fn a_failed_scorer_goes_into_unchecked_and_exits_2(
    #[case] script: Value,
    #[case] code: &str,
    #[case] min: Option<&str>,
) {
    let world = world(&["quality"], &[("acme:quality", min)]);
    world.script(&script);

    let run = world.lint(&["doc.md"]);

    assert_eq!(plugin_scores(&run)[0]["status"], "failed", "{}", run.report);
    assert!(
        run.unchecked("doc.md").contains(&code.to_owned()),
        "{}",
        run.report
    );
    assert_eq!(run.code, Some(2));
}

/// **Outcomes.** `failed`: a request-level error is also `failed`, and exits 2.
#[test]
fn a_scorer_request_error_is_failed_and_exits_2() {
    let world = world(&["quality"], &[("acme:quality", None)]);
    world.script(&json!({"request_error": {"method": "scorer/score", "code": -32603}}));

    let run = world.lint(&["doc.md"]);

    assert_eq!(plugin_scores(&run)[0]["status"], "failed", "{}", run.report);
    assert!(!run.unchecked("doc.md").is_empty());
    assert_eq!(run.code, Some(2));
}

/// **Field.** `plugin_scores` holds one entry per route in `[[hooks.scorers]]` order.
#[rstest]
#[case::alpha_first(&["acme:alpha", "acme:beta"])]
#[case::beta_first(&["acme:beta", "acme:alpha"])]
fn heavy_entries_follow_the_configured_order(#[case] order: &[&str]) {
    let entries: Vec<(&str, Option<&str>)> = order.iter().map(|h| (*h, None)).collect();
    let world = world(&["alpha", "beta"], &entries);
    world.script(&merge(
        answers("alpha", &json!({"score": 1})),
        answers("beta", &json!({"score": 2})),
    ));

    let run = world.lint(&["doc.md"]);

    let scores = plugin_scores(&run);
    let hooks: Vec<&str> = scores
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["hook"].as_str().unwrap())
        .collect();
    assert_eq!(hooks, order, "{}", run.report);
}

/// **Trust (shared).** An untrusted scorer plugin never starts: the run exits 2 with
/// `plugin-untrusted` before any document is linted.
#[test]
fn an_untrusted_scorer_plugin_never_starts() {
    let world = World::new(&[scorer("quality")], &cfg(&[("acme:quality", None)]));
    world.sync();
    world.write("doc.md", CLEAN);

    let run = world.lint(&["doc.md"]);

    run.assert_refused("plugin-untrusted");
    assert_eq!(world.spawns(), 0);
}

/// **Routes (shared).** A `[[hooks.scorers]]` entry for a hook the manifest does not declare
/// is `config-hook-unclaimed` with exit 2, before any spawn.
#[test]
fn a_scorer_route_to_an_undeclared_hook_is_config_hook_unclaimed() {
    let world = world(&["quality"], &[("acme:other", None)]);

    let run = world.lint(&["doc.md"]);

    run.assert_refused("config-hook-unclaimed");
    assert_eq!(world.spawns(), 0);
}

/// **Document path.** With `document-path` granted, a `scorer/score` document carries the path of
/// the file relative to the project root (plugin-protocol.md, sections 4.2 and 8.1); without the
/// grant it carries no `path` key. A label that cannot be a protocol path, such as a file name
/// with a backslash, goes without one.
/// PR-justified: a plugin trust, a lint, a second trust and two lints. The grant is negotiated at
/// the plugin's start, so only a started code plugin can show what the host sends.
#[test]
fn a_scorer_gets_the_document_path_only_when_granted() {
    let world = world(&["quality"], &[("acme:quality", None)]);
    world.script(&answers("quality", &json!({"score": 1.0})));
    world.write("a\\b.md", CLEAN);
    let paths = || -> Vec<Option<Value>> {
        world
            .documents("scorer/score")
            .iter()
            .map(|d| d.as_object().unwrap().get("path").cloned())
            .collect()
    };

    let ungranted = world.lint(&["doc.md"]);
    let before = paths();
    world.offer_document_path();
    world.trust();
    let granted = world.lint(&["doc.md"]);
    let unrepresentable = world.lint(&["a\\b.md"]);

    for run in [&ungranted, &granted, &unrepresentable] {
        assert_ne!(run.code, Some(2), "{}", run.stderr);
    }
    assert_eq!(before, [None]);
    assert_eq!(paths(), [None, Some(json!("doc.md")), None]);
}
