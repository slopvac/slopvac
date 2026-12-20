"""`evals check`: coverage, thresholds, twin detection, density, claims and exit codes."""

from __future__ import annotations

import json
import re
import sys
from pathlib import Path

import pytest

from evals import __main__ as cli
from evals import check as ck
from evals import claims as claims_mod
from evals import corpuslib as lib
from evals import gate, labelling, pairs, runner, scoring

R = "cat.rule"
RULE = ck.RuleMeta("warning", "none")
FAST = 40  # bootstrap resamples; enough for a degenerate interval


def thresholds() -> dict:
    return ck.load_thresholds()


# --- builders ---------------------------------------------------------------------


def doc(doc_id: str, origin: str = "human", **source) -> dict:
    return {
        "id": doc_id,
        "origin": origin,
        "genre": "readmes",
        "format": "markdown",
        "source": source,
    }


def result(n_findings: int = 0, *, rule: str = R, words: int = 100, severity: str = "warning") -> dict:
    return {
        "words": words,
        "findings": [
            {"rule": rule, "line": i + 1, "severity": severity} for i in range(n_findings)
        ],
    }


def calm(n: int = 1, **kw) -> dict:
    """A long document, so that a few findings stay under every human-rate limit."""
    return result(n, words=100000, **kw)


def package(docs: list[dict], found: dict, **extra) -> tuple[dict, dict]:
    manifest = {"documents": docs}
    results = {
        "schema": 2,
        "corpus": {"manifest_sha256": runner.manifest_digest(manifest)},
        "batches": [{"kind": "prose", "exit": 0, "documents": sorted(found), "notices": []}],
        "skipped": {},
        "documents": found,
        **extra,
    }
    return manifest, results


def rows_for(manifest, results, labels=None, meta=None, claims=None, baseline=None, previous=None, **kw) -> list[ck.Row]:
    """Evaluate with a baseline and a previous run that equal the run itself, unless given."""
    if claims is None:
        claims = {
            "schema": 1,
            "corpus": {"manifest_sha256": runner.manifest_digest(manifest)},
            "documents": {},
        }
    if baseline is None:
        cards = {
            split: scoring.score(manifest, results, split=split, labels=labels or {}, resamples=FAST)
            for split in gate.SPLITS
        }
        baseline = gate.make_baseline(cards, list(results["documents"]))
    return ck.evaluate(
        manifest,
        results,
        labels or {},
        thresholds(),
        meta if meta is not None else {R: RULE},
        claims,
        baseline=baseline,
        previous=results if previous is None else previous,
        resamples=FAST,
        **kw,
    )


def pick(rows: list[ck.Row], scope: str, check: str) -> ck.Row:
    hits = [r for r in rows if r.scope == scope and r.check == check]
    hits = hits or [r for r in rows if r.scope == scope and r.check.startswith(check)]
    assert len(hits) == 1, [(r.scope, r.check) for r in rows]
    return hits[0]


def labelled(tp: int, fp: int, *, severity: str = "warning"):
    """One human document whose findings carry `tp` true and `fp` false labels."""
    n = tp + fp
    manifest, results = package([doc("h")], {"h": result(n, severity=severity)})
    labels = {("h", R, i + 1, scoring.item_id("h", R, i + 1)): "tp" if i < tp else "fp" for i in range(n)}
    return manifest, results, labels, ck.RuleMeta(severity, "none")


# --- thresholds file -------------------------------------------------------------


def test_thresholds_pin_every_number_of_the_spec_tables() -> None:
    t = thresholds()
    assert t["severity"] == {
        "error": {"precision_point": 0.90, "precision_wilson_lower": 0.75, "seeded_recall": 0.90,
                  "control_fpr": 0.02, "human_per_100_words": 0.05},
        "warning": {"precision_point": 0.80, "precision_wilson_lower": 0.60, "seeded_recall": 0.80,
                    "control_fpr": 0.05, "human_per_100_words": 0.40},
        "suggestion": {"precision_point": 0.65, "precision_wilson_lower": 0.45, "seeded_recall": 0.70,
                       "control_fpr": 0.10, "human_per_100_words": 1.00},
    }
    assert t["twin_detection"] == {
        "strong": {"delta_lower_above": 0.0, "llm_to_human_ratio": 2.0},
        "weak": {"delta_point_above": 0.0},
        "none": {},
    }
    assert t["floors"] == {"min_cases": 10, "wilson_min_true_positives": 20, "wilson_min_labels": 40}
    assert t["density"]["min_pair_share"] == 0.70
    assert t["claims"] == {"min_recall": 0.90, "kind_min_edits": 10, "kind_min_recall": 0.80}
    assert t["bootstrap"]["resamples"] == 1000
    assert t["schema_version"] == 1


def test_spot_check_floors_equal_the_precision_thresholds() -> None:
    severity = thresholds()["severity"]
    assert {k: v["precision_point"] for k, v in severity.items()} == dict(labelling.PRECISION_FLOORS)


def test_allow_list_names_every_code_comments_document_and_its_rules() -> None:
    (entry,) = thresholds()["allow"]
    manifest = lib.load_manifest()
    comment_docs = sorted(d["id"] for d in manifest["documents"] if d["genre"] == "code-comments")
    assert entry["kind"] == "unchecked"
    assert entry["code"] == "comment-rules-not-run"
    assert entry["documents"] == comment_docs
    assert len(entry["rules"]) == 14
    assert not [a for a in thresholds()["allow"] if a["kind"] in ("skipped", "notice")]


def test_a_malformed_thresholds_file_names_the_file_and_field(tmp_path: Path) -> None:
    data = thresholds()
    data["severity"]["error"]["control_fpr"] = "low"
    path = tmp_path / "t.json"
    path.write_text(json.dumps(data))
    with pytest.raises(ck.ThresholdsError, match=r"t\.json: field severity\.error\.control_fpr"):
        ck.load_thresholds(path)


# --- coverage: one test per exit-2 condition -------------------------------------


def complete():
    return package([doc("h1")], {"h1": result()})


def test_a_complete_run_has_no_coverage_problem() -> None:
    manifest, results = complete()
    assert ck.coverage_problems(manifest, results, []) == []


def test_condition_1_a_required_document_has_no_entry() -> None:
    manifest, results = package([doc("h1"), doc("h2")], {"h1": result()})
    (problem,) = ck.coverage_problems(manifest, results, [])
    assert "h2 has no entry" in problem


def test_a_twin_slot_that_is_not_generated_is_not_required() -> None:
    manifest, results = package([doc("h1"), {**doc("t1", "model-twin"), "status": "slot"}], {"h1": result()})
    assert ck.coverage_problems(manifest, results, []) == []


def test_condition_2_an_unchecked_entry_no_allow_entry_covers() -> None:
    manifest, results = complete()
    results["documents"]["h1"].update(
        unchecked=1, unchecked_entries=[{"code": "comment-rules-not-run", "rules": ["core:a.b", "core:a.c"]}]
    )
    assert "no allow-list entry covers" in ck.coverage_problems(manifest, results, [])[0]
    allow = [{"kind": "unchecked", "code": "comment-rules-not-run", "documents": ["h1"], "rules": ["core:a.b"]}]
    assert ck.coverage_problems(manifest, results, allow), "one rule of two is not covered"
    allow[0]["rules"].append("a.c")  # the core: prefix does not matter
    assert ck.coverage_problems(manifest, results, allow) == []
    allow[0]["documents"] = ["other"]
    assert ck.coverage_problems(manifest, results, allow), "the entry names another document"


def test_condition_2_a_count_with_no_entry_detail_is_incomplete() -> None:
    manifest, results = complete()
    results["documents"]["h1"]["unchecked"] = 2
    assert "unchecked_entries" in ck.coverage_problems(manifest, results, [])[0]


def test_condition_3_a_required_document_is_skipped_for_an_uncovered_reason() -> None:
    manifest, results = package([doc("h1")], {})
    results["skipped"] = {"h1": "not valid JSON"}
    assert "is skipped" in ck.coverage_problems(manifest, results, [])[0]
    allow = [{"kind": "skipped", "reason": "not valid JSON", "documents": ["h1"]}]
    assert ck.coverage_problems(manifest, results, allow) == []


@pytest.mark.parametrize(
    "notice",
    [
        {"code": "extract-unsupported", "level": "info", "document": "h1", "kind": "mermaid"},
        {"code": "something-odd", "level": "warning", "document": "h1", "kind": None},
    ],
)
def test_condition_4_a_notice_names_a_required_document(notice: dict) -> None:
    manifest, results = complete()
    results["batches"][0]["notices"] = [notice]
    assert "names required document h1" in ck.coverage_problems(manifest, results, [])[0]
    allow = [{"kind": "notice", "code": notice["code"], "documents": ["h1"], "kinds": ["other"]}]
    assert ck.coverage_problems(manifest, results, allow), "the kind is not covered"
    allow[0]["kinds"] = [notice["kind"]] if notice["kind"] else []
    assert ck.coverage_problems(manifest, results, allow) == []


def test_an_info_notice_other_than_extract_unsupported_on_a_document_is_fine() -> None:
    manifest, results = complete()
    results["batches"][0]["notices"] = [{"code": "fyi", "level": "info", "document": "h1", "kind": None}]
    assert ck.coverage_problems(manifest, results, []) == []


def test_condition_5_a_root_notice_names_no_document() -> None:
    manifest, results = complete()
    results["batches"][0]["notices"] = [{"code": "fyi", "level": "info", "document": None, "kind": None}]
    assert "names no document" in ck.coverage_problems(manifest, results, [])[0]
    assert ck.coverage_problems(manifest, results, [{"kind": "notice", "code": "fyi", "documents": []}]) == []


def test_condition_6_a_batch_exits_2_with_nothing_to_explain_it() -> None:
    manifest, results = complete()
    results["batches"][0]["exit"] = 2
    assert "exited 2" in ck.coverage_problems(manifest, results, [])[0]
    results["documents"]["h1"].update(
        unchecked=1, unchecked_entries=[{"code": "c", "rules": []}]
    )
    allow = [{"kind": "unchecked", "code": "c", "documents": ["h1"], "rules": []}]
    assert ck.coverage_problems(manifest, results, allow) == []


def test_results_without_a_batches_record_are_incomplete() -> None:
    manifest, results = complete()
    del results["batches"]
    assert "no batches record" in ck.coverage_problems(manifest, results, [])[0]


# --- precision, recall and control rate -------------------------------------------


@pytest.mark.parametrize(
    ("severity", "tp", "fp", "status"),
    [
        ("error", 9, 1, ck.PASS),  # 0.90, exactly at the floor
        ("error", 8, 2, ck.FAIL),
        ("warning", 8, 2, ck.PASS),
        ("warning", 7, 3, ck.FAIL),
        ("suggestion", 13, 7, ck.PASS),  # 0.65
        ("suggestion", 12, 8, ck.FAIL),
        ("error", 8, 1, ck.UNCERTAIN),  # nine labels
    ],
)
def test_precision_point_estimate_at_each_class_floor(severity, tp, fp, status) -> None:
    manifest, results, labels, meta = labelled(tp, fp, severity=severity)
    rows = rows_for(manifest, results, labels, {R: meta})
    assert pick(rows, R, "precision").status == status


def test_many_false_positives_fail_a_rule_with_few_true_positives() -> None:
    manifest, results, labels, meta = labelled(5, 15)
    row = pick(rows_for(manifest, results, labels, {R: meta}), R, "precision")
    assert row.status == ck.FAIL


def test_the_wilson_lower_bound_applies_at_20_true_positives() -> None:
    manifest, results, labels, meta = labelled(20, 2, severity="error")  # 0.909, lower 0.72
    rows = rows_for(manifest, results, labels, {R: meta})
    assert pick(rows, R, "precision").status == ck.PASS
    assert pick(rows, R, "precision Wilson lower").status == ck.FAIL


def test_the_wilson_lower_bound_applies_at_40_labels_and_not_below() -> None:
    manifest, results, labels, meta = labelled(32, 8)
    assert pick(rows_for(manifest, results, labels, {R: meta}), R, "precision Wilson").status == ck.PASS
    manifest, results, labels, meta = labelled(19, 21)  # 40 labels, 19 true positives
    assert [r for r in rows_for(manifest, results, labels, {R: meta}) if "Wilson" in r.check]
    manifest, results, labels, meta = labelled(15, 5)  # 20 labels and 15 true positives
    assert not [r for r in rows_for(manifest, results, labels, {R: meta}) if "Wilson" in r.check]


def seeded(rule_hits: dict[str, tuple[int, int]], controls: dict[str, tuple[int, int]] | None = None):
    """Documents with `(hits, n)` seeded defects and controls per rule, one document each."""
    docs, found = [], {}
    for rule, (hits, n) in rule_hits.items():
        did = f"s-{rule}"
        defects = [{"rule": rule, "line": 10 * (i + 1), "text": "x"} for i in range(n)]
        docs.append(doc(did, "seeded-defect", parents=[f"p-{rule}"], defects=defects))
        found[did] = {
            "words": 100,
            "findings": [{"rule": rule, "line": 10 * (i + 1), "severity": "warning"} for i in range(hits)],
        }
    for rule, (hits, n) in (controls or {}).items():
        did = f"c-{rule}"
        entries = [{"rule": rule, "line": 10 * (i + 1), "text": "x"} for i in range(n)]
        docs.append(doc(did, "clean-control", parents=[f"p-{rule}"], controls=entries))
        found[did] = {
            "words": 100,
            "findings": [{"rule": rule, "line": 10 * (i + 1), "severity": "warning"} for i in range(hits)],
        }
    return package(docs, found)


def test_recall_is_pooled_over_the_class_and_fails_below_the_threshold() -> None:
    meta = {"a.x": ck.RuleMeta("warning", "none"), "a.y": ck.RuleMeta("warning", "none")}
    manifest, results = seeded({"a.x": (9, 10), "a.y": (7, 10)})  # 16 of 20 = 0.80
    assert pick(rows_for(manifest, results, meta=meta), "warning", "seeded recall, pooled").status == ck.PASS
    manifest, results = seeded({"a.x": (9, 10), "a.y": (6, 10)})  # 15 of 20
    assert pick(rows_for(manifest, results, meta=meta), "warning", "seeded recall, pooled").status == ck.FAIL


def test_control_rate_is_pooled_over_the_class_and_fails_above_the_threshold() -> None:
    meta = {"a.x": ck.RuleMeta("error", "none")}
    manifest, results = seeded({}, {"a.x": (1, 50)})  # 0.02
    assert pick(rows_for(manifest, results, meta=meta), "error", "control rate, pooled").status == ck.PASS
    manifest, results = seeded({}, {"a.x": (2, 50)})  # 0.04
    assert pick(rows_for(manifest, results, meta=meta), "error", "control rate, pooled").status == ck.FAIL


def test_a_single_rule_fails_when_the_wilson_upper_bound_of_its_recall_is_below_the_class() -> None:
    meta = {"a.x": ck.RuleMeta("warning", "none"), "a.y": ck.RuleMeta("warning", "none")}
    manifest, results = seeded({"a.x": (0, 10), "a.y": (190, 190)})  # pooled 190 of 200
    rows = rows_for(manifest, results, meta=meta)
    assert pick(rows, "warning", "seeded recall, pooled").status == ck.PASS
    assert pick(rows, "a.x", "seeded recall, single").status == ck.FAIL
    assert pick(rows, "a.y", "seeded recall, single").status == ck.PASS


def test_a_single_rule_fails_when_the_wilson_lower_bound_of_its_control_rate_is_above_the_class() -> None:
    meta = {"a.x": ck.RuleMeta("suggestion", "none"), "a.y": ck.RuleMeta("suggestion", "none")}
    manifest, results = seeded({}, {"a.x": (3, 10), "a.y": (0, 400)})  # pooled 3 of 410
    rows = rows_for(manifest, results, meta=meta)
    assert pick(rows, "suggestion", "control rate, pooled").status == ck.PASS
    assert pick(rows, "a.x", "control rate, single").status == ck.FAIL


def test_a_rate_on_fewer_than_10_cases_is_uncertain_and_never_fails() -> None:
    meta = {"a.x": ck.RuleMeta("error", "none")}
    manifest, results = seeded({"a.x": (0, 9)}, {"a.x": (9, 9)})
    rows = rows_for(manifest, results, meta=meta)
    assert pick(rows, "error", "seeded recall, pooled").status == ck.UNCERTAIN
    assert pick(rows, "error", "control rate, pooled").status == ck.UNCERTAIN
    assert not [r for r in rows if "single" in r.check]
    assert ck.exit_code(rows) == 0


def test_human_findings_per_100_words_fail_above_the_class_limit() -> None:
    manifest, results = package([doc("h")], {"h": result(10, words=1000)})  # 1.0 per 100
    meta = {R: ck.RuleMeta("warning", "none")}
    assert pick(rows_for(manifest, results, meta=meta), R, "human findings").status == ck.FAIL
    manifest, results = package([doc("h")], {"h": result(9, words=1000)})  # 0.9, 9 findings
    assert pick(rows_for(manifest, results, meta=meta), R, "human findings").status == ck.UNCERTAIN
    manifest, results = package([doc("h")], {"h": result(4, words=1000)})  # 0.4, at the limit
    assert pick(rows_for(manifest, results, meta=meta), R, "human findings").status == ck.PASS


# --- twin detection and density ---------------------------------------------------


def twin_set(parent_findings: int, twin_findings: int, *, pairs_n: int = 10, family: str = "a"):
    docs, found = [], {}
    for i in range(pairs_n):
        docs.append(doc(f"h{i}"))
        found[f"h{i}"] = result(parent_findings)
        docs.append({**doc(f"t{i}", "model-twin", family=family, outline_of=f"h{i}"), "status": "generated"})
        found[f"t{i}"] = result(twin_findings)
    return package(docs, found)


@pytest.mark.parametrize(
    ("signal", "parent", "twin", "status"),
    [
        ("weak", 0, 1, ck.PASS),
        ("weak", 1, 1, ck.FAIL),
        ("weak", 2, 1, ck.FAIL),
        ("strong", 0, 1, ck.PASS),
        ("strong", 2, 3, ck.FAIL),  # interval above zero, but 1.5x the human rate, not 2x
        ("strong", 1, 1, ck.FAIL),  # no delta
    ],
)
def test_twin_detection_by_ai_signal(signal, parent, twin, status) -> None:
    manifest, results = twin_set(parent, twin)
    rows = rows_for(manifest, results, meta={R: ck.RuleMeta("warning", signal)})
    assert pick(rows, f"{R} [a]", "twin detection").status == status


def test_a_none_signal_rule_is_reported_with_an_interval_and_never_gated() -> None:
    manifest, results = twin_set(0, 3)
    rows = rows_for(manifest, results, meta={R: ck.RuleMeta("warning", "none")})
    row = pick(rows, f"{R} [a]", "twin detection")
    assert row.status == ck.REPORTED
    assert "delta 3.000, interval 3.000 to 3.000 over 10 pairs" in row.detail
    manifest, results = twin_set(3, 0)  # the twin is quieter: still not a failure
    rows = rows_for(manifest, results, meta={R: ck.RuleMeta("warning", "none")})
    assert pick(rows, f"{R} [a]", "twin detection").status == ck.REPORTED


@pytest.mark.parametrize("signal", ["strong", "weak"])
def test_fewer_than_ten_pairs_keep_the_estimate_and_interval_and_are_not_gated(signal) -> None:
    manifest, results = twin_set(0, 2, pairs_n=4)
    row = pick(rows_for(manifest, results, meta={R: ck.RuleMeta("warning", signal)}), f"{R} [a]", "twin detection")
    assert row.status == ck.UNCERTAIN
    assert "delta 2.000, interval 2.000 to 2.000 over 4 pairs" in row.detail


def test_a_measured_none_rule_with_no_findings_is_reported_not_dropped() -> None:
    manifest, results = twin_set(0, 0)
    row = pick(rows_for(manifest, results, meta={R: ck.RuleMeta("warning", "none")}), f"{R} [a]", "twin detection")
    assert row.status == ck.REPORTED
    assert "delta 0.000, interval 0.000 to 0.000 over 10 pairs" in row.detail


def test_a_weak_rule_row_carries_the_paired_interval() -> None:
    manifest, results = twin_set(0, 1)
    rows = rows_for(manifest, results, meta={R: ck.RuleMeta("warning", "weak")})
    assert "interval 1.000 to 1.000 over 10 pairs" in pick(rows, f"{R} [a]", "twin detection").detail


def test_twin_detection_with_fewer_than_10_pairs_is_uncertain() -> None:
    manifest, results = twin_set(0, 1, pairs_n=9)
    rows = rows_for(manifest, results, meta={R: ck.RuleMeta("warning", "strong")})
    assert pick(rows, f"{R} [a]", "twin detection").status == ck.UNCERTAIN


@pytest.mark.parametrize("signal", ["weak", "strong"])
def test_ten_measured_pairs_with_no_findings_are_a_measured_zero_delta_and_fail(signal) -> None:
    manifest, results = twin_set(0, 0)
    rows = rows_for(manifest, results, meta={R: ck.RuleMeta("warning", signal)})
    assert pick(rows, f"{R} [a]", "twin detection").status == ck.FAIL


def test_strong_uses_the_pooled_llm_rate_of_stated_llm_and_twin_text() -> None:
    manifest, results = twin_set(0, 1)  # twin rate 1.0 for the family, no human findings
    docs = [*manifest["documents"], doc("hx"), doc("sx", "stated-llm")]
    meta = {R: ck.RuleMeta("warning", "strong")}
    # human rate: 10 over 1,100 words; pooled llm rate: 30 over 1,100 words
    found = {**results["documents"], "hx": result(10), "sx": result(20)}
    manifest, results = package(docs, found)
    rows = rows_for(manifest, results, meta=meta)
    assert pick(rows, f"{R} [a]", "twin detection").status == ck.PASS
    # the pooled llm rate falls below twice the human rate
    manifest, results = package(docs, {**found, "sx": result(0)})
    rows = rows_for(manifest, results, meta=meta)
    assert pick(rows, f"{R} [a]", "twin detection").status == ck.FAIL


def test_the_paired_delta_is_the_mean_over_pairs_with_a_parent_bootstrap() -> None:
    manifest, results = twin_set(1, 3)  # +2 findings per 100 words in every pair
    out = pairs.paired_deltas(manifest, results, {R}, resamples=FAST)
    d = out[R]["a"]
    assert d["pairs"] == 10
    assert d["mean"] == pytest.approx(2.0)
    assert (d["low"], d["high"]) == (pytest.approx(2.0), pytest.approx(2.0))
    assert d["twin_per_100_words"] == pytest.approx(3.0)


def test_twins_of_one_parent_resample_together() -> None:
    docs, found = [doc("h0"), doc("h1")], {"h0": result(0), "h1": result(0)}
    for i, parent in enumerate(("h0", "h0", "h1")):
        docs.append({**doc(f"t{i}", "model-twin", family="a", outline_of=parent), "status": "generated"})
        found[f"t{i}"] = result(1)
    manifest, results = package(docs, found)
    assert {p.root for p in pairs.twin_pairs(manifest, results)} == {"h0", "h1"}
    d = pairs.paired_deltas(manifest, results, {R}, resamples=FAST)[R]["a"]
    assert d["pairs"] == 3


def density_set(higher: int, total: int = 10):
    docs, found = [], {}
    for i in range(total):
        docs.append(doc(f"h{i}"))
        found[f"h{i}"] = result(1)
        docs.append({**doc(f"t{i}", "model-twin", family="a", outline_of=f"h{i}"), "status": "generated"})
        found[f"t{i}"] = result(2 if i < higher else 1)
    return package(docs, found)


def test_density_needs_70_percent_of_pairs_with_a_higher_twin() -> None:
    meta = {R: ck.RuleMeta("warning", "none")}
    manifest, results = density_set(7)
    assert pick(rows_for(manifest, results, meta=meta), "a", "severity-weighted").status == ck.PASS
    manifest, results = density_set(6)
    assert pick(rows_for(manifest, results, meta=meta), "a", "severity-weighted").status == ck.FAIL


def test_density_weights_findings_by_severity() -> None:
    manifest, results = package(
        [doc("h"), {**doc("t", "model-twin", family="a", outline_of="h"), "status": "generated"}],
        {"h": result(1, severity="error"), "t": result(5, severity="suggestion")},  # 1.0 against 0.5
    )
    assert pairs.density_shares(manifest, results, thresholds()["density"]["weights"])["a"]["higher"] == 0


def test_density_refuses_a_severity_without_a_weight() -> None:
    manifest, results = density_set(7)
    results["documents"]["t0"]["findings"][0]["severity"] = "fatal"
    with pytest.raises(ValueError, match="density.weights"):
        pairs.density_shares(manifest, results, thresholds()["density"]["weights"])


# --- claims ----------------------------------------------------------------------


def rewrite_set(listed_by_kind: dict[str, tuple[int, int]]):
    """One rewrite pair per kind with `(listed, edits)` planted edits."""
    docs, reports = [], {}
    for kind, (listed, n) in listed_by_kind.items():
        edits = [
            {"kind": kind, "line": i + 1, "detail": "d", "original_sentence": f"Sentence {kind} {i}."}
            for i in range(n)
        ]
        docs.append(doc(f"r-{kind}", "rewrite-pair", parents=["p"], edits=edits))
        reports[f"r-{kind}"] = {
            "claims": [
                {"change": "changed", "original": f"Sentence {kind}\n{i}.", "text": "x", "line": 1}
                for i in range(listed)
            ],
            "dropped": [],
        }
    manifest = {"documents": docs}
    claims = {
        "schema": 1,
        "corpus": {"manifest_sha256": runner.manifest_digest(manifest)},
        "documents": reports,
    }
    return manifest, claims


def claim_rows(listed_by_kind):
    manifest, claims = rewrite_set(listed_by_kind)
    return ck._claims_rows(manifest, claims, thresholds())


def test_claims_need_90_percent_of_all_planted_edits() -> None:
    assert pick(claim_rows({"negation": (9, 10), "entity": (9, 10)}), "claims", "planted").status == ck.PASS
    assert pick(claim_rows({"negation": (9, 10), "entity": (8, 10)}), "claims", "planted").status == ck.FAIL


def test_an_edit_kind_with_10_or_more_edits_needs_80_percent() -> None:
    rows = claim_rows({"drop": (8, 10), "number": (7, 10), "entity": (0, 9)})
    assert pick(rows, "claims drop", "edit kind").status == ck.PASS
    assert pick(rows, "claims number", "edit kind").status == ck.FAIL
    assert pick(rows, "claims entity", "edit kind").status == ck.UNCERTAIN


def test_a_dropped_entry_lists_an_edit_too() -> None:
    manifest, claims = rewrite_set({"drop": (0, 2)})
    claims["documents"]["r-drop"]["dropped"] = [{"text": "Sentence  drop 0."}, {"text": "Sentence drop 1."}]
    assert claims_mod.score_claims(manifest, claims)["listed"] == 2


def test_a_rewrite_pair_with_no_claims_report_is_an_input_error() -> None:
    manifest, claims = rewrite_set({"drop": (1, 1)})
    claims["documents"].clear()
    with pytest.raises(runner.EngineError, match="r-drop"):
        claims_mod.score_claims(manifest, claims)


def test_run_claims_calls_the_engine_on_each_pair(tmp_path: Path) -> None:
    manifest, claims = rewrite_set({"drop": (1, 1)})
    parent = {**doc("p"), "committed": False}
    manifest["documents"].append(parent)
    cache = tmp_path / "cache"
    (cache / "docs").mkdir(parents=True)
    for name in ("p", "r-drop"):
        (cache / "docs" / f"{name}.txt").write_text("Hello there.\n")
    script = tmp_path / "fake.py"
    script.write_text(
        "import json,sys\n"
        "if sys.argv[1:] == ['--version']:\n"
        "    print('slopvac 9.9.9')\n"
        "elif sys.argv[1:] == ['rules', '--format', 'json']:\n"
        "    print(json.dumps({'rules': [{'id': 'core:a.b', 'severity': 'error', 'ai_signal': 'weak', 'x': 1}]}))\n"
        "else:\n"
        "    assert sys.argv[1] == 'claims' and '--original' in sys.argv\n"
        "    print(json.dumps({'claims': [], 'dropped': []}))\n"
    )
    engine = runner.Engine("fake", (sys.executable, str(script)))
    out = claims_mod.run_claims(engine, manifest, cache)
    assert out["documents"] == {"r-drop": {"claims": [], "dropped": []}}
    assert out["corpus"]["manifest_sha256"] == runner.manifest_digest(manifest)
    assert out["engine"] == {
        "name": "fake",
        "command": list(engine.command),
        "version": "9.9.9",
        "sha256": runner.binary_digest(engine.command),
    }
    assert out["rules"] == [{"id": "core:a.b", "severity": "error", "ai_signal": "weak"}]


# --- comparisons -----------------------------------------------------------------


def test_a_regression_against_the_previous_candidate_fails() -> None:
    meta = {"a.x": ck.RuleMeta("warning", "none")}
    docs, found, old = [], {}, {}
    for i in range(30):
        docs.append(doc(f"h{i}"))
        docs.append(doc(f"s{i}", "seeded-defect", parents=[f"h{i}"], defects=[{"rule": "a.x", "line": 5, "text": "x"}]))
        found[f"h{i}"] = {"words": 100, "findings": []}
        old[f"h{i}"] = found[f"h{i}"]
        found[f"s{i}"] = {"words": 100, "findings": []}  # the new candidate misses it
        old[f"s{i}"] = {"words": 100, "findings": [{"rule": "a.x", "line": 5, "severity": "warning"}]}
    manifest, results = package(docs, found)
    _, previous = package(docs, old)
    rows = rows_for(manifest, results, meta=meta, previous=previous)
    assert pick(rows, "a.x", "no regression against the previous").status == ck.FAIL


# --- the command -----------------------------------------------------------------


ENGINE = {"name": "fake", "command": ["/bin/fake"], "version": "3.0.0-test", "sha256": "ab" * 32}
RULES = [{"id": f"core:{R}", "severity": "warning", "ai_signal": "none"}]


class Env:
    """Inputs for `check` on 24 human documents of one finding each, all consistent."""

    def __init__(self, folder: Path) -> None:
        self.dir = folder
        self.labels_dir = folder / "labels"
        self.labels_dir.mkdir()
        self.labels = self.labels_dir / "labels.jsonl"
        self.results_path = folder / "results.json"
        self.claims_path = folder / "claims.json"
        self.baseline_path = folder / "baseline.json"
        self.previous_path = folder / "previous.json"
        self.docs = [doc(f"h{i}") for i in range(1, 25)]
        self.build({d["id"]: calm() for d in self.docs})
        self.labels.write_text(self.label_row("h1", 1, "tp"))

    @staticmethod
    def label_row(doc_id: str, line: int, verdict: str) -> str:
        row = {"doc": doc_id, "rule": R, "line": line, "item": scoring.item_id(doc_id, R, line), "label": verdict}
        return json.dumps(row) + "\n"

    def build(self, found: dict, *, rules=None, engine=None, docs=None, unscored=()) -> None:
        """Write results, previous, baseline and claims for the same manifest."""
        self.docs = docs if docs is not None else self.docs
        self.manifest, results = package(self.docs, found, engine=engine or ENGINE)
        runner.dump_results(results, self.results_path)
        runner.dump_results(results, self.previous_path)
        cards = {
            s_: scoring.score(self.manifest, results, split=s_, resamples=FAST)
            for s_ in gate.SPLITS
        }
        gate.dump_baseline(
            gate.make_baseline(cards, [i for i in results["documents"] if i not in unscored]),
            self.baseline_path,
        )
        claims_mod.dump_claims(
            {
                "schema": 1,
                "engine": engine or ENGINE,
                "rules": RULES if rules is None else rules,
                "corpus": results["corpus"],
                "documents": {},
            },
            self.claims_path,
        )

    def edit(self, path: Path, change) -> None:
        data = json.loads(path.read_text())
        change(data)
        path.write_text(json.dumps(data))


@pytest.fixture
def setup(tmp_path, monkeypatch):
    env = Env(tmp_path)
    limits = thresholds()
    limits["allow"] = []
    limits_path = tmp_path / "thresholds.json"
    limits_path.write_text(json.dumps(limits))
    monkeypatch.setattr(ck, "THRESHOLDS_PATH", limits_path)  # the CLI has no flag for this
    monkeypatch.setattr(lib, "load_manifest", lambda: env.manifest)

    def run(*extra: str, drop: str = "") -> int:
        full = {
            "--labels": str(env.labels),
            "--claims": str(env.claims_path),
            "--baseline": str(env.baseline_path),
            "--previous": str(env.previous_path),
        }
        full.pop(drop, None)
        argv = ["check", str(env.results_path)]
        for flag, value in full.items():
            argv += [flag, value]
        return cli.main([*argv, *extra])

    run.env = env  # type: ignore[attr-defined]
    return run


def test_check_exits_0_when_every_rule_passes(setup, capsys) -> None:
    assert setup() == 0
    assert "Release-validation check" in capsys.readouterr().out


@pytest.mark.parametrize("flag", ["--labels", "--claims", "--baseline", "--previous"])
def test_check_exits_2_when_a_required_input_is_missing(setup, capsys, flag) -> None:
    assert setup(drop=flag) == 2
    assert f"{flag} is required" in capsys.readouterr().err


def test_check_has_no_flag_to_replace_the_thresholds(setup) -> None:
    with pytest.raises(SystemExit) as exc:
        setup("--thresholds", "x.json")
    assert exc.value.code == 2


def test_check_with_an_empty_labels_file_exits_2(setup) -> None:
    setup.env.labels.write_text("")
    assert setup() == 2


def test_check_on_an_incomplete_run_exits_2_and_prints_no_verdict(setup, capsys) -> None:
    env = setup.env
    found = {d["id"]: calm() for d in env.docs}
    env.build(found, docs=[*env.docs, doc("h99")])  # the results have no entry for h99
    env.edit(env.results_path, lambda r: r["documents"].pop("h99", None))
    assert setup() == 2
    out = capsys.readouterr().out
    assert "incomplete" in out and "| pass" not in out


def test_check_exits_2_when_a_batch_entry_lacks_its_fields(setup, capsys) -> None:
    setup.env.edit(setup.env.results_path, lambda r: r.update(batches=[{}]))
    assert setup() == 2
    err = capsys.readouterr().err
    assert "results.json: field batches[0].kind must be a string" in err


def test_check_exits_2_for_a_batch_with_empty_membership(setup, capsys) -> None:
    setup.env.edit(setup.env.results_path, lambda r: r["batches"][0].update(documents=[]))
    assert setup() == 2
    assert "results.json: field batches[0].documents must be a non-empty array" in capsys.readouterr().err


@pytest.mark.parametrize("status", [-1, 3, "0"])
def test_check_exits_2_for_a_batch_exit_status_outside_the_documented_set(setup, capsys, status) -> None:
    setup.env.edit(setup.env.results_path, lambda r: r["batches"][0].update(exit=status))
    assert setup() == 2
    assert "results.json: field batches[0].exit must be one of 0, 1, 2" in capsys.readouterr().err


@pytest.mark.parametrize("status", [0.0, True])
def test_check_exits_2_for_a_batch_exit_status_that_is_not_an_integer(setup, capsys, status) -> None:
    setup.env.edit(setup.env.results_path, lambda r: r["batches"][0].update(exit=status))
    assert setup() == 2
    assert "results.json: field batches[0].exit must be one of 0, 1, 2" in capsys.readouterr().err


def test_check_exits_2_for_an_unchecked_entry_without_a_code(setup, capsys) -> None:
    setup.env.edit(
        setup.env.results_path,
        lambda r: r["documents"]["h1"].update(unchecked=1, unchecked_entries=[{"rules": []}]),
    )
    assert setup() == 2
    assert "results.json: field documents[h1].unchecked_entries[0] must be" in capsys.readouterr().err


def test_check_exits_2_when_the_baseline_lists_a_document_the_candidate_did_not_score(setup, capsys) -> None:
    setup.env.edit(setup.env.baseline_path, lambda b: b["documents"].append("h99"))
    assert setup() == 2
    err = capsys.readouterr().err
    assert "baseline" in err and "documents" in err and "1 documents" in err and "h99" in err


@pytest.mark.parametrize(
    "unchecked",
    [
        {"unchecked_entries": [{"code": "comment-rules-not-run", "rules": ["a.b"]}]},  # no count
        {"unchecked": 2, "unchecked_entries": [{"code": "c", "rules": []}]},  # count differs
        {"unchecked": 1, "unchecked_entries": [{"code": "c", "rules": "a.b"}]},  # detail malformed
    ],
)
def test_check_exits_2_for_an_unchecked_entry_whose_count_or_detail_does_not_match(setup, capsys, unchecked) -> None:
    setup.env.edit(setup.env.results_path, lambda r: r["documents"]["h1"].update(unchecked))
    assert setup() == 2
    assert "results.json: field documents[h1].unchecked" in capsys.readouterr().err


def test_check_exits_2_for_a_baseline_that_is_a_json_array(setup, capsys) -> None:
    setup.env.baseline_path.write_text("[]")
    assert setup() == 2
    assert "a baseline must be a JSON object" in capsys.readouterr().err


def test_check_exits_2_for_a_label_verdict_outside_the_vocabulary(setup, capsys) -> None:
    setup.env.labels.write_text(Env.label_row("h1", 1, "tp") + Env.label_row("h1", 2, "maybe"))
    assert setup() == 2
    assert "labels.jsonl:2: field label must be one of tp, fp" in capsys.readouterr().err


@pytest.mark.parametrize("splits", [{}, {"tuning": {"rules": {}, "human_words": 0}}])
def test_check_exits_2_for_a_baseline_with_empty_or_missing_splits(setup, capsys, splits) -> None:
    setup.env.edit(setup.env.baseline_path, lambda b: b.update(splits=splits))
    assert setup() == 2
    assert "baseline.json: field splits" in capsys.readouterr().err


def test_check_exits_2_for_a_changed_claim_without_text(setup, capsys) -> None:
    claim = {"change": "changed", "original": "Old."}
    setup.env.edit(
        setup.env.claims_path,
        lambda c: c["documents"].update(r1={"claims": [claim], "dropped": []}),
    )
    assert setup() == 2
    assert "claims.json: report for r1: claims[0].text must be a string" in capsys.readouterr().err


def test_check_exits_2_when_the_baseline_staged_ui_strings_differently(setup, capsys) -> None:
    ui = {**doc("u1"), "format": "json"}  # a ui-strings document that the run lints
    env = setup.env
    found = {d["id"]: calm() for d in env.docs}
    env.build({**found, "u1": calm()}, docs=[*env.docs, ui])
    env.edit(env.results_path, lambda r: r.update(staging={"ui_strings_extractor": 1}))
    env.edit(env.baseline_path, lambda b: b.update(staging={"ui_strings_extractor": 0}))
    assert setup() == 2


def test_the_ratchet_runs_on_the_shared_population_and_names_what_it_leaves_out(setup, capsys) -> None:
    env = setup.env
    found = {d["id"]: calm() for d in env.docs}
    drawio = [{**doc(f"d{i}"), "format": "drawio"} for i in range(3)]
    env.build(
        {**found, **{d["id"]: calm() for d in drawio}},
        docs=[*env.docs, *drawio],
        unscored={d["id"] for d in drawio},
    )
    env.edit(env.results_path, lambda r: r.update(staging={"ui_strings_extractor": 1}))
    assert setup() == 0
    out = capsys.readouterr().out
    assert "not ratcheted against 2.x (format drawio) | reported | 3 documents" in out


def test_the_ratchet_takes_the_intersection_of_the_baseline_and_run_documents() -> None:
    docs = [doc("h1"), doc("h2"), {**doc("d1"), "format": "drawio"}]
    manifest, results = package(docs, {d["id"]: calm() for d in docs})
    baseline = {"documents": ["h1"]}  # h2 was missing from the cache of the baseline run
    shared, left_out = ck.ratchet_population(manifest, results, baseline)
    assert sorted(shared["documents"]) == ["h1"]
    assert dict(left_out) == {"markdown": 1, "drawio": 1}


@pytest.mark.parametrize("members", [None, [], [1]])
def test_a_baseline_without_membership_is_refused(members) -> None:
    manifest, results = package([doc("h1")], {"h1": calm()})
    baseline = {} if members is None else {"documents": members}
    with pytest.raises(ck.EvidenceError, match="baseline: field documents"):
        ck.ratchet_population(manifest, results, baseline)


def test_check_exits_2_for_a_baseline_without_document_membership(setup, capsys) -> None:
    setup.env.edit(setup.env.baseline_path, lambda b: b.pop("documents"))
    assert setup() == 2
    assert "baseline: field documents" in capsys.readouterr().err


def test_a_label_on_a_document_the_baseline_did_not_score_is_left_out_of_the_ratchet(monkeypatch) -> None:
    docs = [doc("h1"), doc("h99")]
    manifest, results = package(docs, {"h1": calm(), "h99": calm()})
    baseline = {"documents": ["h1"]}
    seen: list = []
    monkeypatch.setattr(ck.gate, "compare", lambda b, cards, labels: seen.append(labels) or {"regressions": [], "uncertain": []})
    labels = {("h1", R, 1, "i1"): "tp", ("h99", R, 1, "i2"): "fp", ("h99", R, 2, "i3"): "fp"}
    ck._baseline_rows(manifest, results, labels, baseline, FAST)
    assert seen == [[{"rule": R, "label": "tp"}]]


def test_a_regression_on_an_excluded_format_must_not_reach_the_ratchet_verdict() -> None:
    """The candidate loses every drawio seeded hit; the shared markdown population is unchanged."""

    def seeded(prefix: str, fmt: str, n: int) -> list[dict]:
        return [
            {**doc(f"{prefix}{i}", "seeded-defect", parents=["h1"], defects=[{"rule": R, "line": 5, "text": "x"}]), "format": fmt}
            for i in range(n)
        ]

    md, drawio = seeded("m", "markdown", 40), seeded("d", "drawio", 40)
    docs = [doc("h1"), *md, *drawio]

    def found(drawio_hits: bool) -> dict:
        out = {"h1": calm(0), **{d["id"]: calm(1) for d in md}}
        for d in drawio:
            out[d["id"]] = calm(1 if drawio_hits else 0)
        for d in out.values():
            for f in d["findings"]:
                f["line"] = 5
        return out

    manifest, base = package(docs, found(True))
    shared_ids = ["h1", *(d["id"] for d in md)]
    base_shared = {**base, "documents": {i: base["documents"][i] for i in shared_ids}}
    cards = {s_: scoring.score(manifest, base_shared, split=s_, resamples=FAST) for s_ in gate.SPLITS}
    baseline = gate.make_baseline(cards, shared_ids)
    _, results = package(docs, found(False))
    rows = ck._baseline_rows(manifest, results, {}, baseline, FAST)
    assert not [r for r in rows if r.status == ck.FAIL]
    unfiltered = {s_: scoring.score(manifest, results, split=s_, resamples=FAST) for s_ in gate.SPLITS}
    assert gate.compare(baseline, unfiltered, labels=[])["regressions"], "the probe must fail when unfiltered"


def test_check_exits_2_for_a_reported_rule_with_no_shipped_severity(setup, capsys) -> None:
    env = setup.env
    found = {d["id"]: calm() for d in env.docs}
    env.build({**found, "h1": calm(rule="x.unknown")})
    assert setup() == 2
    assert "x.unknown" in capsys.readouterr().err


def test_a_rule_found_only_on_an_unlabelled_derived_document_needs_metadata(setup, capsys) -> None:
    env = setup.env
    derived = doc("s1", "seeded-defect", parents=["h2"], defects=[])
    found = {d["id"]: calm() for d in env.docs}
    env.build({**found, "s1": calm(rule="ste-words.spelling")}, docs=[*env.docs, derived])
    assert setup() == 2
    assert "ste-words.spelling" in capsys.readouterr().err


def test_check_exits_2_for_a_rule_without_a_valid_ai_signal(setup, capsys) -> None:
    for bad in ({"id": f"core:{R}", "severity": "warning"}, {"id": f"core:{R}", "severity": "warning", "ai_signal": "loud"}):
        setup.env.build({d["id"]: calm() for d in setup.env.docs}, rules=[bad])
        assert setup() == 2
        assert "ai_signal" in capsys.readouterr().err


def test_check_exits_2_for_duplicate_rule_ids_after_the_core_mapping(setup, capsys) -> None:
    twice = [RULES[0], {"id": R, "severity": "error", "ai_signal": "none"}]
    setup.env.build({d["id"]: calm() for d in setup.env.docs}, rules=twice)
    assert setup() == 2
    assert "repeats the rule" in capsys.readouterr().err


def test_check_exits_2_when_the_claims_come_from_another_engine(setup, capsys) -> None:
    setup.env.edit(setup.env.claims_path, lambda c: c["engine"].update(version="3.0.0-other"))
    assert setup() == 2
    assert "engine version" in capsys.readouterr().err


def test_check_exits_2_for_a_rebuilt_binary_with_the_same_name_and_version(setup, capsys) -> None:
    setup.env.edit(setup.env.claims_path, lambda c: c["engine"].update(sha256="cd" * 32))
    assert setup() == 2
    assert "engine sha256" in capsys.readouterr().err


@pytest.mark.parametrize("path", ["claims_path", "results_path"])
def test_check_exits_2_when_an_engine_digest_is_missing(setup, capsys, path) -> None:
    setup.env.edit(getattr(setup.env, path), lambda d: d["engine"].pop("sha256"))
    assert setup() == 2
    assert "engine sha256 is missing" in capsys.readouterr().err


def _eval_config(env, monkeypatch) -> dict | None:
    """An eval config with a blocklist in a stand-in `evals/`, and its record."""
    evals_dir = env.dir / "evals"
    evals_dir.mkdir()
    (evals_dir / "words.toml").write_text("schema_version = 3\n")
    (evals_dir / "eval.toml").write_text('schema_version = 3\n[terms]\nblocklists = ["words.toml"]\n')
    monkeypatch.setattr(lib, "EVALS_DIR", evals_dir)
    record = runner.config_record(evals_dir / "eval.toml")
    (evals_dir / "words.toml").write_text("schema_version = 3\n# edited\n")
    return record


def test_check_exits_2_when_the_results_name_a_stale_blocklist(setup, capsys, monkeypatch) -> None:
    stale = _eval_config(setup.env, monkeypatch)
    setup.env.edit(setup.env.results_path, lambda r: r.update(config=stale))
    assert setup() == 2
    assert "blocklist digests differ" in capsys.readouterr().err


def test_check_exits_2_when_the_results_config_is_not_an_object(setup, capsys) -> None:
    setup.env.edit(setup.env.results_path, lambda r: r.update(config=[]))
    assert setup() == 2
    assert "config must be an object" in capsys.readouterr().err


@pytest.mark.parametrize("which", ["results_path", "previous_path"])
@pytest.mark.parametrize("text", ["[]", "null", '"x"', "3"])
def test_check_exits_2_when_the_results_file_is_not_an_object(setup, capsys, text, which) -> None:
    path = getattr(setup.env, which)
    path.write_text(text)
    assert setup() == 2
    err = capsys.readouterr().err
    assert "EvidenceError" in err
    assert str(path) in err
    assert "results must be a JSON object" in err


def test_check_accepts_a_previous_run_with_a_stale_blocklist(setup, monkeypatch) -> None:
    stale = _eval_config(setup.env, monkeypatch)
    setup.env.edit(setup.env.previous_path, lambda r: r.update(config=stale))
    assert setup() == 0

def test_check_exits_1_when_a_rule_fails(setup) -> None:
    env = setup.env
    env.build({d["id"]: calm(12) if d["id"] == "h1" else calm() for d in env.docs})
    env.labels.write_text("".join(Env.label_row("h1", i, "fp") for i in range(1, 13)))
    assert setup() == 1


def human_row(item: str, **over) -> str:
    return json.dumps({"item": item, "label": "tp", "reviewer": "m", "reason": "r", **over}) + "\n"


def merged_row(item: str, label: str = "tp") -> str:
    return json.dumps({"item": item, "doc": "h1", "rule": R, "line": 1, "label": label, "source": "human"}) + "\n"


def test_final_exits_2_while_a_spot_check_item_has_no_human_verdict(setup) -> None:
    env = setup.env
    (env.labels_dir / "spot-check.json").write_text(json.dumps(["i1", "i2"]))
    (env.labels_dir / "human.jsonl").write_text(human_row("i1"))
    env.labels.write_text(Env.label_row("h1", 1, "tp") + merged_row("i1") + merged_row("i2"))
    assert setup("--final") == 2
    assert setup() == 0  # not the final round
    (env.labels_dir / "human.jsonl").write_text(human_row("i1") + human_row("i2"))
    assert setup("--final") == 0


def test_final_exits_2_when_a_worksheet_import_follows_the_merge(setup, capsys) -> None:
    env = setup.env
    (env.labels_dir / "spot-check.json").write_text(json.dumps(["i1"]))
    env.labels.write_text(Env.label_row("h1", 1, "tp") + merged_row("i1", "tp"))
    (env.labels_dir / "human.jsonl").write_text(human_row("i1", label="tp"))
    assert setup("--final") == 0
    # the reviewer flips the verdict after `label merge` wrote the labels
    (env.labels_dir / "human.jsonl").write_text(human_row("i1", label="tp") + human_row("i1", label="fp"))
    assert setup("--final") == 2
    assert "run `label merge` again" in capsys.readouterr().err


def test_final_without_a_spot_check_file_exits_2(setup) -> None:
    assert setup("--final") == 2


@pytest.mark.parametrize(
    ("row", "field"),
    [
        ({"item": "i1"}, "label"),
        ({"item": "i1", "label": "unsure", "reviewer": "m"}, "label"),
        ({"item": "i1", "label": "tp"}, "reviewer"),
        ({"item": "i1", "label": "tp", "reviewer": " "}, "reviewer"),
        ({"label": "tp", "reviewer": "m"}, "item"),
    ],
)
def test_final_rejects_a_malformed_human_row_naming_file_and_line(setup, capsys, row, field) -> None:
    folder = setup.env.labels_dir
    (folder / "spot-check.json").write_text(json.dumps(["i1"]))
    (folder / "human.jsonl").write_text(human_row("i0") + json.dumps(row) + "\n")
    assert setup("--final") == 2
    assert f"human.jsonl:2: field {field}" in capsys.readouterr().err


# --- allow-list, metadata, comparisons, claims evidence ---------------------------


def test_the_committed_allow_list_passes_its_own_validation() -> None:
    ck.validate_allow(thresholds()["allow"], lib.load_manifest())


@pytest.mark.parametrize(
    "entry",
    [
        {"kind": "skipped", "reason": "not valid JSON", "documents": ["c1"]},
        {"kind": "notice", "code": "extract-unsupported", "documents": ["c1"]},
        {"kind": "unchecked", "code": "diagram-unchecked", "documents": ["c1"], "rules": ["a.b"]},
        {"kind": "unchecked", "code": "comment-rules-not-run", "documents": ["h1"], "rules": ["a.b"]},
        {"kind": "unchecked", "code": "comment-rules-not-run", "documents": [], "rules": ["a.b"]},
        {"kind": "unchecked", "code": "comment-rules-not-run", "documents": ["c1"], "rules": []},
    ],
)
def test_an_allow_entry_the_design_does_not_permit_is_rejected(entry) -> None:
    manifest = {"documents": [{**doc("c1"), "genre": "code-comments"}, doc("h1")]}
    with pytest.raises(ck.ThresholdsError, match=r"allow\[0\]"):
        ck.validate_allow([entry], manifest)


def test_check_exits_2_when_the_thresholds_allow_a_skip_reason(setup, capsys) -> None:
    limits = json.loads(ck.THRESHOLDS_PATH.read_text())
    limits["allow"] = [{"kind": "skipped", "reason": "not valid JSON", "documents": ["h1"]}]
    ck.THRESHOLDS_PATH.write_text(json.dumps(limits))
    assert setup() == 2
    assert "only unchecked 'comment-rules-not-run' is permitted" in capsys.readouterr().err


def test_empty_batches_are_a_coverage_problem() -> None:
    manifest, results = complete()
    results["batches"] = []
    assert "empty batches" in ck.coverage_problems(manifest, results, [])[0]


def test_rule_metadata_reads_the_engine_rule_list_with_the_core_prefix_mapped_away() -> None:
    meta = ck.rule_metadata([{"id": "core:ste-words.spelling", "severity": "suggestion", "ai_signal": "none"}], "f.json")
    assert meta == {"ste-words.spelling": ck.RuleMeta("suggestion", "none")}
    with pytest.raises(ck.MissingRuleMetadata, match=r"f\.json: rules\[0\]"):
        ck.rule_metadata([{"id": "a.b", "severity": "fatal"}], "f.json")
    with pytest.raises(ck.MissingRuleMetadata, match="non-empty"):
        ck.rule_metadata([], "f.json")


def test_a_reported_rule_with_no_metadata_is_an_error_not_an_uncertain_row() -> None:
    manifest, results = package([doc("h")], {"h": calm(rule="core:ste-words.spelling")})
    with pytest.raises(ck.MissingRuleMetadata, match="ste-words.spelling"):
        rows_for(manifest, results, meta={R: RULE})
    meta = {"ste-words.spelling": ck.RuleMeta("suggestion", "none")}
    assert rows_for(manifest, results, meta=meta)


def test_a_candidate_that_loses_every_core_prefixed_seeded_hit_fails_the_ab_comparison() -> None:
    defects = [{"rule": R, "line": 5, "text": "x"}]
    docs = [doc("h1")] + [doc(f"s{i}", "seeded-defect", parents=["h1"], defects=defects) for i in range(20)]

    def run(rule: str, hit: bool) -> dict:
        found = {d["id"]: result(0) for d in docs}
        if hit:
            for d in docs[1:]:
                found[d["id"]] = {"words": 100, "findings": [{"rule": rule, "line": 5, "severity": "warning"}]}
        return found

    manifest, previous = package(docs, run(f"core:{R}", True))
    _, current = package(docs, run(f"core:{R}", False))
    rows = ck._previous_rows(manifest, previous, current, FAST)
    assert [r for r in rows if r.status == ck.FAIL], "losing every qualified hit must regress"
    _, same = package(docs, run(f"core:{R}", True))
    assert not [r for r in ck._previous_rows(manifest, previous, same, FAST) if r.status == ck.FAIL]
    # an unqualified previous arm and a qualified current arm compare on the same id
    _, bare = package(docs, run(R, True))
    assert not [r for r in ck._previous_rows(manifest, bare, same, FAST) if r.status == ck.FAIL]


def test_a_previous_candidate_regression_keeps_a_qualified_rule_id(monkeypatch) -> None:
    monkeypatch.setattr(ck.ab_mod, "ab", lambda *a, **k: {})
    monkeypatch.setattr(ck.ab_mod, "regressions", lambda report: ["core:a.x:recall"])
    (row,) = ck._previous_rows({}, {}, {}, FAST)
    assert row.scope == "core:a.x"
    assert "(recall)" in row.check
    assert row.status == ck.FAIL


def test_a_claims_report_missing_a_required_array_is_an_input_error() -> None:
    manifest, claims = rewrite_set({"drop": (1, 1)})
    del claims["documents"]["r-drop"]["dropped"]
    with pytest.raises(runner.EngineError, match=r"r-drop: field dropped must be an array"):
        claims_mod.score_claims(manifest, claims)


@pytest.mark.parametrize("key", ["name", "command", "version"])
def test_claims_must_name_the_engine_of_the_results(key) -> None:
    claims = {"engine": ENGINE}
    claims_mod.check_identity(claims, {"engine": ENGINE})
    other = {"engine": {**ENGINE, key: ["other"] if key == "command" else "other"}}
    with pytest.raises(runner.EngineError, match=f"engine {key}"):
        claims_mod.check_identity(other, {"engine": ENGINE})


def test_results_record_the_sha256_of_the_engine_binary(tmp_path: Path) -> None:
    binary = tmp_path / "engine"
    binary.write_bytes(b"one")
    first = runner.binary_digest((str(binary),))
    binary.write_bytes(b"two")
    assert first != runner.binary_digest((str(binary),))
    assert runner.binary_digest(("/no/such/engine",)) is None


def test_claims_without_an_engine_record_are_refused() -> None:
    with pytest.raises(runner.EngineError, match="both record the engine"):
        claims_mod.check_identity({}, {"engine": ENGINE})


def _results_with(change) -> dict:
    _, results = package([doc("h1")], {"h1": result(1)})
    change(results["documents"]["h1"])
    return results


@pytest.mark.parametrize(
    ("change", "field"),
    [
        (lambda e: e.update(words=True), "documents[h1].words"),
        (lambda e: e["findings"][0].update(line=True), "documents[h1].findings[0]"),
        (lambda e: e.update(unchecked=True), "documents[h1].unchecked"),
    ],
)
def test_stored_results_reject_a_bool_where_an_integer_is_expected(change, field) -> None:
    with pytest.raises(ck.EvidenceError, match=re.escape(f"field {field}")):
        ck.validate_results(_results_with(change), "results.json")


def test_stored_results_still_take_plain_integers() -> None:
    ck.validate_results(_results_with(lambda e: e.update(unchecked=0)), "results.json")


def test_a_label_row_with_a_bool_line_is_rejected(tmp_path: Path) -> None:
    path = tmp_path / "labels.jsonl"
    path.write_text(json.dumps({"doc": "h1", "rule": R, "line": True, "label": "tp"}) + "\n")
    with pytest.raises(ck.EvidenceError, match="field line"):
        ck.validate_labels(path)


def test_a_baseline_with_a_bool_human_words_is_rejected() -> None:
    entry = {"rules": {R: {}}, "human_words": True}
    with pytest.raises(ck.EvidenceError, match="human_words"):
        ck.validate_baseline(
            {"schema": 1, "splits": {s: dict(entry) for s in gate.SPLITS}}, "baseline.json"
        )
