"""Offline tests for the eval harness: statistics, scoring, A/B and the runner."""

from __future__ import annotations

import json

import pytest

from evals import ab, metrics, runner, scoring, splits


def doc(doc_id, origin, *, defects=None, controls=None, parents=None, fmt="markdown"):
    source = {}
    if defects is not None:
        source["defects"] = defects
    if controls is not None:
        source["controls"] = controls
    if parents:
        source["parents"] = parents
    return {
        "id": doc_id,
        "origin": origin,
        "format": fmt,
        "source": source,
        "committed": False,
    }


def finding(rule, line):
    return {"rule": rule, "line": line, "severity": "warning"}


def result(words, *findings):
    return {"words": words, "findings": list(findings)}


R1, R2 = "cat.one", "cat.two"

MANIFEST = {
    "documents": [
        doc("h1", "human"),
        doc(
            "s1",
            "seeded-defect",
            defects=[
                {"rule": R1, "line": 10, "text": "x"},
                {"rule": R1, "line": 20, "text": "y"},
                {"rule": R2, "line": 30, "text": "z"},
            ],
            parents=["h1"],
        ),
        doc(
            "c1",
            "clean-control",
            controls=[
                {"rule": R1, "line": 10, "text": "x"},
                {"rule": R2, "line": 30, "text": "z"},
            ],
            parents=["h1"],
        ),
    ]
}
RESULTS = {
    "schema": 1,
    "engine": {"name": "fake"},
    "corpus": {"manifest_sha256": runner.manifest_digest(MANIFEST)},
    "documents": {
        "h1": result(200, finding(R1, 4), finding(R1, 9)),
        # R1 fires at 11 (within slack of 10) but not at 20; R2 misses 30.
        "s1": result(100, finding(R1, 11), finding(R2, 5)),
        # R1 fires on its control at 10; R2 stays quiet.
        "c1": result(100, finding(R1, 10)),
    },
}


# 2 of 3 seeded defects hit by hand: R1 line 10 yes, line 20 no, R2 line 30 no.
def test_recall_counts_hits_within_line_slack():
    card = scoring.score(MANIFEST, RESULTS, resamples=50)
    recall = card["rules"][R1]["recall"]
    assert (recall["hits"], recall["n"]) == (1, 2)
    assert card["rules"][R2]["recall"]["hits"] == 0


def test_control_false_positive_rate_is_per_rule():
    card = scoring.score(MANIFEST, RESULTS, resamples=50)
    assert card["rules"][R1]["control_fpr"]["rate"] == 1.0
    assert card["rules"][R2]["control_fpr"]["rate"] == 0.0


def test_human_baseline_is_findings_per_100_words():
    card = scoring.score(MANIFEST, RESULTS, resamples=50)
    assert card["rules"][R1]["human_per_100_words"] == 1.0  # 2 findings in 200 words


def test_scores_are_deterministic():
    a = scoring.score(MANIFEST, RESULTS, resamples=50)
    assert a == scoring.score(MANIFEST, RESULTS, resamples=50)


def test_split_follows_the_root_parent():
    parent = doc("h-root", "human")
    child = doc("s", "seeded-defect", parents=["h-root"])
    twin = {"id": "t", "origin": "model-twin", "source": {"outline_of": "h-root"}}
    assert splits.split_of(child) == splits.split_of(parent) == splits.split_of(twin)


def test_holdout_share_is_near_the_target():
    share = sum(
        splits.split_of(doc(f"d{i}", "human")) == "holdout" for i in range(2000)
    )
    assert 0.15 < share / 2000 < 0.25


def test_split_filter_keeps_only_that_side():
    mine = splits.split_of(MANIFEST["documents"][0])
    other = "tuning" if mine == "holdout" else "holdout"
    assert scoring.score(MANIFEST, RESULTS, split=other, resamples=10)["rules"] == {}


def test_wilson_interval_matches_a_hand_computed_value():
    interval = metrics.wilson(8, 10)
    assert interval is not None
    low, high = interval
    assert low == pytest.approx(0.4902, abs=1e-3)
    assert high == pytest.approx(0.9433, abs=1e-3)


def test_wilson_of_nothing_is_undefined():
    assert metrics.wilson(0, 0) is None


def test_percentile_interpolates():
    assert metrics.percentile([0.0, 10.0], 0.25) == 2.5


def test_bootstrap_of_a_constant_has_a_zero_width_interval():
    out = metrics.cluster_bootstrap([(1, 1)] * 5, scoring._ratio, resamples=50)
    assert (out["point"], out["low"], out["high"]) == (1.0, 1.0, 1.0)


def test_ab_flags_a_recall_loss_and_ignores_identical_arms():
    worse = json.loads(json.dumps(RESULTS))
    worse["documents"]["s1"]["findings"] = []
    same = ab.ab(MANIFEST, RESULTS, RESULTS, resamples=50)
    assert ab.regressions(same) == []
    report = ab.ab(MANIFEST, RESULTS, worse, resamples=50)
    assert report["rules"][R1]["recall"]["point"] == -0.5
    assert f"{R1}:recall" in ab.regressions(report)


def _llm_card():
    manifest = {
        "documents": [
            doc("h1", "human"),
            doc("l1", "stated-llm"),
            doc("t1", "model-twin", parents=["h1"]),
        ]
    }
    results = {
        "schema": 1,
        "engine": {"name": "fake"},
        "corpus": {"manifest_sha256": runner.manifest_digest(manifest)},
        "documents": {
            "h1": result(200, finding(R1, 4)),
            "l1": result(100, finding(R1, 1), finding(R1, 2), finding(R1, 3)),
            "t1": result(100, finding(R1, 7), finding(R2, 8)),
        },
    }
    return scoring.score(manifest, results, resamples=10)


def test_llm_rate_pools_stated_llm_and_model_twin_text():
    # R1: 3 findings on the stated-LLM answer and 1 on the twin, in 200 words.
    entry = _llm_card()["rules"][R1]
    assert entry["llm_findings"] == 4
    assert entry["llm_per_100_words"] == 2.0
    assert entry["human_per_100_words"] == 0.5  # the human count is untouched


def test_llm_rate_lists_a_rule_that_fires_only_on_llm_text():
    entry = _llm_card()["rules"][R2]
    assert (entry["llm_findings"], entry["llm_per_100_words"]) == (1, 0.5)
    assert entry["human_findings"] == 0


def test_llm_rate_is_undefined_without_llm_words():
    card = scoring.score(MANIFEST, RESULTS, resamples=10)
    assert card["rules"][R1]["llm_findings"] == 0
    assert card["rules"][R1]["llm_per_100_words"] is None


def _recall_interval(parents, per_parent, *, merged=False):
    """Bootstrap interval of R1 seeded recall; even parents hit every variant, odd ones none."""
    docs, found = [], {}
    for p in range(parents):
        docs.append(doc(f"h{p}", "human"))
        found[f"h{p}"] = result(100)
        shape = [1] * per_parent if merged else [1] * 1
        for k in range(1 if merged else per_parent):
            name = f"s{p}.{k}"
            defects = [{"rule": R1, "line": 10, "text": "x"} for _ in shape]
            docs.append(doc(name, "seeded-defect", defects=defects, parents=[f"h{p}"]))
            found[name] = result(100, *([finding(R1, 10)] if p % 2 == 0 else []))
    results = {"documents": found}
    card = scoring.score({"documents": docs}, results, resamples=400)
    stat = card["rules"][R1]["seeded_recall"]
    return stat, stat["bootstrap"][1] - stat["bootstrap"][0]


def test_bootstrap_clusters_variants_by_root_parent():
    stat, width = _recall_interval(10, 5)
    # Raw counts stay per case: 10 parents x 5 variants, half of them hit.
    assert (stat["n"], stat["hits"], stat["documents"]) == (50, 25, 50)
    # Same interval as one document per parent holding all five defects.
    _, merged_width = _recall_interval(10, 5, merged=True)
    assert width == merged_width
    # Per-variant clustering (50 unrelated parents) would be much narrower.
    _, per_variant_width = _recall_interval(50, 1)
    assert width > per_variant_width * 1.5


def test_ab_bootstrap_clusters_variants_by_root_parent():
    def report(per_parent):
        docs, ra, rb = [], {}, {}
        for p in range(10):
            docs.append(doc(f"h{p}", "human"))
            for k in range(per_parent):
                docs.append(
                    doc(
                        f"s{p}.{k}",
                        "seeded-defect",
                        defects=[{"rule": R1, "line": 10, "text": "x"}],
                        parents=[f"h{p}"],
                    )
                )
        manifest = {"documents": docs, "corpus": {}}
        for d in docs:
            hit = [finding(R1, 10)] if d["id"].startswith("s") else []
            ra[d["id"]] = result(100, *hit)
            rb[d["id"]] = result(100, *(hit if int(d["id"][1:].split(".")[0]) % 2 else []))
        digest = runner.manifest_digest(manifest)
        arms = [
            {"engine": {"name": n}, "corpus": {"manifest_sha256": digest}, "documents": r}
            for n, r in (("a", ra), ("b", rb))
        ]
        return ab.ab(manifest, *arms, resamples=300)["rules"][R1]["recall"]

    five, one = report(5), report(1)
    # Five variants of each parent are five copies of one cluster, not five clusters.
    assert five["n"] == one["n"] == 10
    assert (five["low"], five["high"]) == (one["low"], one["high"])


def _precision_interval(parents, per_parent, *, merged=False):
    """Bootstrap interval of R1 labelled precision; even parents are all tp, odd all fp."""
    docs, found, labels = [], {}, {}
    for p in range(parents):
        verdict = "tp" if p % 2 == 0 else "fp"
        names = [f"h{p}"] if merged else [f"h{p}", *(f"t{p}.{k}" for k in range(1, per_parent))]
        for k, name in enumerate(names):
            if k == 0:
                docs.append(doc(name, "human"))
            else:
                twin = doc(name, "model-twin")
                twin["source"]["outline_of"] = f"h{p}"
                docs.append(twin)
            count = per_parent if merged else 1
            fs = []
            for n in range(count):
                line = n + 1
                fs.append({**finding(R1, line), "text": "t"})
                labels[(name, R1, line, scoring.item_id(name, R1, line, "t"))] = verdict
            found[name] = result(100, *fs)
    card = scoring.score(
        {"documents": docs}, {"documents": found}, labels=labels, resamples=400
    )
    stat = card["rules"][R1]["precision"]
    return stat, stat["bootstrap"][1] - stat["bootstrap"][0]


def test_precision_bootstrap_clusters_twins_by_root_parent():
    stat, width = _precision_interval(10, 5)
    assert (stat["n"], stat["tp"], stat["documents"]) == (50, 25, 50)
    _, merged_width = _precision_interval(10, 5, merged=True)
    assert width == merged_width
    _, per_doc_width = _precision_interval(50, 1)
    assert width > per_doc_width * 1.5
