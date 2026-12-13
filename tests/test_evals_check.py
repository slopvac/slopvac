"""`evals check`: coverage, thresholds, twin detection, density, claims and exit codes."""

from __future__ import annotations

import json
import sys
from pathlib import Path

import pytest

from evals import __main__ as cli
from evals import check as ck
from evals import claims as claims_mod
from evals import corpuslib as lib
from evals import labelling, pairs, runner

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


def rows_for(manifest, results, labels=None, meta=None, claims=None, **kw) -> list[ck.Row]:
    return ck.evaluate(
        manifest,
        results,
        labels or {},
        thresholds(),
        meta if meta is not None else {R: RULE},
        claims,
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
    labels = {("h", R, i + 1): "tp" if i < tp else "fp" for i in range(n)}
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


def test_a_none_signal_rule_is_reported_only() -> None:
    manifest, results = twin_set(0, 3)
    rows = rows_for(manifest, results, meta={R: ck.RuleMeta("warning", "none")})
    assert not [r for r in rows if "twin detection" in r.check]


def test_twin_detection_with_fewer_than_10_pairs_is_uncertain() -> None:
    manifest, results = twin_set(0, 1, pairs_n=9)
    rows = rows_for(manifest, results, meta={R: ck.RuleMeta("warning", "strong")})
    assert pick(rows, f"{R} [a]", "twin detection").status == ck.UNCERTAIN


def test_twin_detection_with_fewer_than_10_findings_is_uncertain() -> None:
    manifest, results = twin_set(0, 0)
    rows = rows_for(manifest, results, meta={R: ck.RuleMeta("warning", "strong")})
    assert pick(rows, f"{R} [a]", "twin detection").status == ck.UNCERTAIN


def test_the_paired_delta_is_the_mean_over_pairs_with_a_parent_bootstrap() -> None:
    manifest, results = twin_set(1, 3)  # +2 findings per 100 words in every pair
    out = pairs.paired_deltas(manifest, results, {R}, interval_rules={R}, resamples=FAST)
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
    d = pairs.paired_deltas(manifest, results, {R}, interval_rules={R}, resamples=FAST)[R]["a"]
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
                {"change": "changed", "original": f"Sentence {kind}\n{i}.", "line": 1}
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
        "assert sys.argv[1] == 'claims' and '--original' in sys.argv\n"
        "print(json.dumps({'claims': [], 'dropped': []}))\n"
    )
    engine = runner.Engine("fake", (sys.executable, str(script)))
    out = claims_mod.run_claims(engine, manifest, cache)
    assert out["documents"] == {"r-drop": {"claims": [], "dropped": []}}
    assert out["corpus"]["manifest_sha256"] == runner.manifest_digest(manifest)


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


@pytest.fixture
def setup(tmp_path, monkeypatch):
    manifest, results = complete()
    manifest, results = package(manifest["documents"], results["documents"])
    labels_dir = tmp_path / "labels"
    labels_dir.mkdir()
    labels = labels_dir / "labels.jsonl"
    labels.write_text(json.dumps({"doc": "h1", "rule": R, "line": 1, "label": "tp"}) + "\n")
    results_path = tmp_path / "results.json"
    runner.dump_results(results, results_path)
    claims = tmp_path / "claims.json"
    claims_mod.dump_claims(
        {"schema": 1, "corpus": results["corpus"], "documents": {}}, claims
    )
    limits = thresholds()
    limits["allow"] = []
    limits_path = tmp_path / "thresholds.json"
    limits_path.write_text(json.dumps(limits))
    monkeypatch.setattr(lib, "load_manifest", lambda: manifest)
    monkeypatch.setattr(ck, "rule_metadata", lambda packs=None: {R: RULE})

    def run(*extra: str) -> int:
        argv = ["check", str(results_path), "--thresholds", str(limits_path), *extra]
        return cli.main(argv)

    return run, labels, claims, labels_dir


def test_check_exits_0_when_every_rule_passes(setup, capsys) -> None:
    run, labels, claims, _ = setup
    assert run("--labels", str(labels), "--claims", str(claims)) == 0
    assert "did not run: no --baseline" in capsys.readouterr().out


def test_check_without_labels_exits_2(setup) -> None:
    run, _, claims, _ = setup
    assert run("--claims", str(claims)) == 2


def test_check_with_an_empty_labels_file_exits_2(setup, tmp_path) -> None:
    run, _, claims, _ = setup
    empty = tmp_path / "empty.jsonl"
    empty.write_text("")
    assert run("--labels", str(empty), "--claims", str(claims)) == 2


def test_check_without_claims_exits_2(setup) -> None:
    run, labels, _, _ = setup
    assert run("--labels", str(labels)) == 2


def test_check_on_an_incomplete_run_exits_2_and_prints_no_verdict(setup, capsys, tmp_path) -> None:
    run, labels, claims, _ = setup
    manifest = lib.load_manifest()
    manifest["documents"].append(doc("h2"))
    _, results = package(manifest["documents"], {"h1": result()})
    runner.dump_results(results, tmp_path / "results.json")
    assert run("--labels", str(labels), "--claims", str(claims)) == 2
    out = capsys.readouterr().out
    assert "incomplete" in out and "| pass" not in out


def test_final_exits_2_while_a_spot_check_item_has_no_human_verdict(setup) -> None:
    run, labels, claims, labels_dir = setup
    (labels_dir / "spot-check.json").write_text(json.dumps(["i1", "i2"]))
    (labels_dir / "human.jsonl").write_text(json.dumps({"item": "i1", "label": "tp"}) + "\n")
    assert run("--labels", str(labels), "--claims", str(claims), "--final") == 2
    assert run("--labels", str(labels), "--claims", str(claims)) == 0  # not the final round
    (labels_dir / "human.jsonl").write_text(
        "".join(json.dumps({"item": i, "label": "tp"}) + "\n" for i in ("i1", "i2"))
    )
    assert run("--labels", str(labels), "--claims", str(claims), "--final") == 0


def test_final_without_a_spot_check_file_exits_2(setup) -> None:
    run, labels, claims, _ = setup
    assert run("--labels", str(labels), "--claims", str(claims), "--final") == 2


def test_check_exits_1_when_a_rule_fails(setup, tmp_path, monkeypatch) -> None:
    run, _, claims, _ = setup
    manifest, results = package([doc("h1")], {"h1": result(12)})
    results_path = tmp_path / "results.json"
    runner.dump_results(results, results_path)
    monkeypatch.setattr(lib, "load_manifest", lambda: manifest)
    bad = tmp_path / "bad.jsonl"
    bad.write_text(
        "".join(
            json.dumps({"doc": "h1", "rule": R, "line": i, "label": "fp"}) + "\n"
            for i in range(1, 13)
        )
    )
    assert run("--labels", str(bad), "--claims", str(claims)) == 1
