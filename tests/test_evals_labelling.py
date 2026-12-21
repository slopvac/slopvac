"""Offline tests for the labelling workflow. No model is called."""

from __future__ import annotations

import contextlib
import csv
import datetime as dt
import hashlib
import inspect
import io
import json
import os
import shlex
import sys
from pathlib import Path

import pytest

from evals import __main__ as cli
from evals import labelling as lab
from evals import procs

R = "cat.rule"
DOC_TEXT = "\n".join(f"line {n}" for n in range(1, 11))


def manifest():
    return {
        "documents": [
            {
                "id": "h1",
                "origin": "human",
                "genre": "readmes",
                "source": {},
                "committed": False,
            },
            {
                "id": "h2",
                "origin": "human",
                "genre": "adrs",
                "source": {},
                "committed": False,
            },
            {
                "id": "s1",
                "origin": "seeded-defect",
                "genre": "adrs",
                "committed": False,
                "source": {
                    "parents": ["h2"],
                    "defects": [{"rule": R, "line": 1, "text": "x"}],
                },
            },
        ]
    }


def results():
    def f(line):
        return {"rule": R, "line": line, "text": "t"}

    return {
        "documents": {
            "h1": {"words": 10, "findings": [f(2), f(3), f(4)]},
            "h2": {"words": 10, "findings": [f(5)]},
            "s1": {"words": 10, "findings": [f(1)]},
        }
    }


def test_sampling_skips_seeded_documents_and_balances_documents():
    items = lab.sample_items(manifest(), results(), per_rule=2)
    assert {i["doc"] for i in items} == {
        "h1",
        "h2",
    }  # one from each before a second from h1
    assert len(items) == 2


def test_sampling_is_deterministic_and_extends_without_repeats():
    first = lab.sample_items(manifest(), results(), per_rule=2)
    assert first == lab.sample_items(manifest(), results(), per_rule=2)
    more = lab.sample_items(
        manifest(), results(), per_rule=2, existing=[i["id"] for i in first]
    )
    assert not {i["id"] for i in first} & {i["id"] for i in more}
    assert len(more) == 2  # the two findings left


ITEM = {"id": "x", "doc": "h1", "genre": "readmes", "rule": R, "line": 5, "text": "t"}


def test_prompt_lists_options_in_swapped_positions():
    p1, l1 = lab.build_prompt(ITEM, "tp-first", DOC_TEXT, {R: "about"})
    _, l2 = lab.build_prompt(ITEM, "fp-first", DOC_TEXT, {R: "about"})
    assert (l1["A"], l1["B"]) == ("tp", "fp")
    assert (l2["A"], l2["B"]) == ("fp", "tp")
    assert ">> 5: line 5" in p1
    assert "   2: line 2" in p1 and " 1: line 1" not in p1 and " 9: line 9" not in p1


@pytest.mark.parametrize(
    ("answer", "expected"),
    [
        ("A because it matches", "tp"),
        ("  (B) no", "fp"),
        ("C", "unsure"),
        ("maybe", "unsure"),
        ("D", "unsure"),
    ],
)
def test_answer_parsing(answer, expected):
    assert lab.parse_answer(answer, {"A": "tp", "B": "fp", "C": "unsure"}) == expected


def test_judge_asks_both_orders_and_resumes(tmp_path, monkeypatch):
    path = tmp_path / "d.txt"
    path.write_text(DOC_TEXT)
    monkeypatch.setattr(lab.runner, "text_path", lambda doc, cache: path)
    kw = {
        "family": "anthropic",
        "model": "claude-test",
        "manifest": manifest(),
        "notes": {},
        "cache": tmp_path,
    }
    rows = lab.judge_items([ITEM], lambda prompt: "A", **kw)
    assert [(r["order"], r["verdict"]) for r in rows] == [
        ("tp-first", "tp"),
        ("fp-first", "fp"),
    ]
    again = lab.judge_items([ITEM], lambda prompt: "A", done={("x", "tp-first")}, **kw)
    assert [r["order"] for r in again] == ["fp-first"]


def j(item, family, order, verdict):
    return {"item": item, "family": family, "order": order, "verdict": verdict}


def both(item, family, first, second):
    return [j(item, family, "tp-first", first), j(item, family, "fp-first", second)]


@pytest.mark.parametrize(
    ("first", "second", "expected"),
    [
        ("tp", "tp", "tp"),
        ("fp", "fp", "fp"),
        ("tp", "fp", "unstable"),
        ("unsure", "unsure", "unstable"),
    ],
)
def test_family_verdict_needs_both_orders_to_agree(first, second, expected):
    assert lab.family_verdict(both("i", "f", first, second)) == expected


def test_family_verdict_with_one_order_is_missing():
    assert lab.family_verdict([j("i", "f", "tp-first", "tp")]) == "missing"


def test_kappa_matches_a_hand_computed_value():
    # 10 pairs: 4 tp/tp, 3 fp/fp, 2 tp/fp, 1 fp/tp.
    # observed 0.7; left tp 6 fp 4; right tp 5 fp 5; expected (6*5+4*5)/100 = 0.5.
    pairs = (
        [("tp", "tp")] * 4 + [("fp", "fp")] * 3 + [("tp", "fp")] * 2 + [("fp", "tp")]
    )
    assert lab.cohen_kappa(pairs) == pytest.approx(0.4)


def test_kappa_of_a_constant_rater_is_undefined():
    assert lab.cohen_kappa([("tp", "tp")] * 3) is None


XY = ("x", "y")  # the primary families of the merge unit tests


def items(*ids):
    return [
        {"id": i, "doc": "d", "rule": R, "line": n, "split": "tuning"}
        for n, i in enumerate(ids, 1)
    ]


def test_merge_labels_only_stable_agreement_and_queues_the_rest():
    judgments = [
        *both("a", "x", "tp", "tp"),
        *both("a", "y", "tp", "tp"),  # agree
        *both("b", "x", "tp", "tp"),
        *both("b", "y", "fp", "fp"),  # families disagree
        *both("c", "x", "tp", "tp"),
        *both("c", "y", "tp", "fp"),  # one family unstable
    ]
    out = lab.merge(items("a", "b", "c"), judgments, [], primary=XY)
    assert [(r["item"], r["label"]) for r in out["labels"]] == [("a", "tp")]
    assert sorted(d["item"] for d in out["disputes"]) == ["b", "c"]
    assert out["stats"]["unstable"] == 1


def test_a_human_verdict_beats_the_judges_and_leaves_the_dispute_queue():
    judgments = [*both("b", "x", "tp", "tp"), *both("b", "y", "fp", "fp")]
    human = [
        {"item": "b", "label": "fp", "reviewer": "r", "reason": "why", "date": "d"}
    ]
    out = lab.merge(items("b"), judgments, human, primary=XY)
    assert out["labels"][0]["label"] == "fp" and out["labels"][0]["source"] == "human"
    assert out["disputes"] == []


def test_spot_check_is_capped_and_deterministic():
    ids = [f"i{n}" for n in range(20)]
    judgments = [r for i in ids for fam in "xy" for r in both(i, fam, "tp", "tp")]
    out = lab.merge(items(*ids), judgments, [], spot_cap=3, primary=XY)
    assert len(out["spot_check"]) == 3
    again = lab.merge(items(*ids), judgments, [], spot_cap=3, primary=XY)
    assert out["spot_check"] == again["spot_check"]
    assert len(lab.merge(items(*ids), judgments, [], primary=XY)["spot_check"]) == 20


def test_revisions_record_each_change_once_and_keep_the_reason():
    labels = [
        {"item": "a", "label": "tp", "source": "judges"},
        {"item": "b", "label": "fp", "source": "human"},
        {"item": "c", "label": "tp", "source": "judges"},
    ]
    human = [
        {"item": "b", "label": "fp", "reviewer": "r", "reason": "quote", "date": "d"}
    ]
    revs = lab.revisions_for_merge({"b": "tp", "c": "tp"}, labels, "2026-11-14", human)
    assert [(r["item"], r["from"], r["to"]) for r in revs] == [
        ("a", None, "tp"),
        ("b", "tp", "fp"),
    ]
    assert revs[1]["reason"] == "quote"


def test_underlabelled_lists_rules_below_the_minimum():
    labels = [{"rule": "a", "label": "tp"}] * 3 + [{"rule": "b", "label": "fp"}]
    assert lab.underlabelled(labels, ["a", "b", "c"], minimum=3) == {"b": 0, "c": 0}


def test_human_verdict_needs_a_reason_and_a_real_label():
    with pytest.raises(ValueError, match="reason"):
        lab.record_human(item="a", label="tp", reviewer="r", reason=" ", date="d")
    with pytest.raises(ValueError, match="tp or fp"):
        lab.record_human(item="a", label="unsure", reviewer="r", reason="x", date="d")


def test_precision_uses_labels_and_ignores_unlabelled_findings(tmp_path):
    from evals import scoring

    labels = {
        ("h1", R, n, scoring.item_id("h1", R, n, "t")): v
        for n, v in ((2, "tp"), (3, "fp"), (4, "tp"))
    }
    card = scoring.score(manifest(), results(), labels=labels, resamples=10)
    assert card["rules"][R]["precision"]["rate"] == pytest.approx(2 / 3)
    assert card["rules"][R]["precision"]["n"] == 3


def test_cli_roundtrip_sample_merge_resolve(tmp_path, monkeypatch):
    monkeypatch.setattr(cli.lib, "load_manifest", manifest)
    res = tmp_path / "r.json"
    res.write_text(
        json.dumps(
            {
                "schema": 1,
                "corpus": {"manifest_sha256": cli.runner.manifest_digest(manifest())},
                **results(),
            }
        )
    )
    d = str(tmp_path / "labels")
    assert cli.main(["label", "--dir", d, "sample", str(res), "--per-rule", "2"]) == 0
    items_ = lab.read_jsonl(tmp_path / "labels" / "items.jsonl")
    assert len(items_) == 2
    target = items_[0]["id"]
    assert (
        cli.main(
            [
                "label",
                "--dir",
                d,
                "resolve",
                target,
                "tp",
                "--reviewer",
                "me",
                "--reason",
                "clear case",
                "--date",
                "2026-11-14",
            ]
        )
        == 0
    )
    assert cli.main(["label", "--dir", d, "merge", "--date", "2026-11-14"]) == 0
    labels = lab.read_jsonl(tmp_path / "labels" / "labels.jsonl")
    assert [(r["item"], r["label"], r["source"]) for r in labels] == [
        (target, "tp", "human")
    ]
    revs = lab.read_jsonl(tmp_path / "labels" / "revisions.jsonl")
    assert revs[0]["reason"] == "clear case"
    assert len(lab.read_jsonl(tmp_path / "labels" / "disputes.jsonl")) == 1


def test_resolve_rejects_unknown_items(tmp_path):
    assert (
        cli.main(
            [
                "label",
                "--dir",
                str(tmp_path),
                "resolve",
                "nope",
                "tp",
                "--reviewer",
                "r",
                "--reason",
                "x",
            ]
        )
        == 2
    )


def reservations(d, family):
    ledger = lab.read_jsonl(d / "judgments" / f"{family}.ledger.jsonl")
    return sum(1 for e in ledger if e["event"] == "reserve")


def test_an_interrupted_judge_run_keeps_finished_judgments_and_resumes_without_repeats(
    tmp_path, monkeypatch
):
    monkeypatch.setattr(cli.lib, "load_manifest", manifest)
    path = tmp_path / "d.txt"
    path.write_text(DOC_TEXT)
    monkeypatch.setattr(lab.runner, "text_path", lambda doc, cache: path)
    items_ = [{**ITEM, "id": f"i{n}", "line": 5} for n in range(3)]
    d = tmp_path / "labels"
    lab.write_jsonl(d / "items.jsonl", items_)
    asked = []

    def run(provider_calls_before_crash):
        def ask(prompt):
            if len(asked) >= provider_calls_before_crash:
                raise lab.runner.EngineError("provider crashed")
            asked.append(prompt)
            return "A"

        monkeypatch.setattr(cli.labelling, "command_asker", lambda command, timeout=300, live=None: ask)
        return cli.main(
            [
                "label",
                "--dir",
                str(d),
                "judge",
                "--family",
                "anthropic",
                "--model",
                "claude-test",
                "--provider-cmd",
                "ignored",
                "--rules-dir",
                str(tmp_path),
                "--max-invocations",
                "99",
            ]
        )

    assert run(4) == 2  # 3 items x 2 orders = 6 calls; the 5th call crashes
    saved = lab.read_jsonl(d / "judgments" / "anthropic.jsonl")
    assert len(saved) == 4
    assert reservations(d, "anthropic") == 5  # the crashed call was charged first
    assert run(99) == 0
    assert len(asked) == 6  # the 4 finished calls were not repeated
    assert len(lab.read_jsonl(d / "judgments" / "anthropic.jsonl")) == 6


# --- provenance, resume keys and the spot-check ------------------------------------


@pytest.mark.parametrize(
    ("model", "family"),
    [
        ("claude-sonnet-4", "anthropic"),
        ("us.anthropic.claude-sonnet-4-v1:0", "anthropic"),
        ("gpt-5", "openai"),
        ("o3-mini", "openai"),
        ("gemini-2.5-pro", "google"),
        ("llama-3-70b", "meta"),
        ("amazon-bedrock/mistral.mistral-large-3-675b-instruct", "mistral"),
        ("amazon-bedrock/global.amazon.ergo-1.0", "amazon"),
        ("amazon.nova-pro-v1:0", "amazon"),
        ("amazon-bedrock/global.xai.grok-4.7", "xai"),
        ("grok-4", "xai"),
        ("ergonomic-7b", None),  # ergo only as a word
        ("mystery-model", None),
        ("claude-vs-gpt", None),  # two families named: no single identity
    ],
)
def test_model_family_is_read_from_the_model_id(model, family):
    assert lab.model_family(model) == family


@pytest.mark.parametrize("model", ["gpt-5", "mystery-model"])
def test_judge_refuses_a_family_the_model_id_does_not_confirm(
    tmp_path, monkeypatch, model
):
    path = tmp_path / "d.txt"
    path.write_text(DOC_TEXT)
    monkeypatch.setattr(lab.runner, "text_path", lambda doc, cache: path)
    asked = []
    with pytest.raises(lab.runner.EngineError, match="anthropic"):
        lab.judge_items(
            [ITEM],
            lambda prompt: asked.append(prompt) or "A",
            family="anthropic",
            model=model,
            manifest=manifest(),
            notes={},
            cache=tmp_path,
        )
    assert asked == []


def judge_cli(
    d,
    tmp_path,
    monkeypatch,
    asked,
    *,
    model="claude-test",
    family="anthropic",
    answer=lambda prompt: "A",
    max_invocations=99,
):
    monkeypatch.setattr(
        cli.labelling,
        "command_asker",
        lambda command, timeout=300, live=None: lambda prompt: asked.append(prompt) or answer(prompt),
    )
    return cli.main(
        [
            "label",
            "--dir",
            str(d),
            "judge",
            "--family",
            family,
            "--model",
            model,
            "--provider-cmd",
            "ignored",
            "--rules-dir",
            str(tmp_path),
            "--max-invocations",
            str(max_invocations),
        ]
    )


@pytest.fixture
def judge_env(tmp_path, monkeypatch):
    monkeypatch.setattr(cli.lib, "load_manifest", manifest)
    path = tmp_path / "d.txt"
    path.write_text(DOC_TEXT)
    monkeypatch.setattr(lab.runner, "text_path", lambda doc, cache: path)
    d = tmp_path / "labels"
    lab.write_jsonl(
        d / "items.jsonl", [{**ITEM, "id": "i0", "line": 5, "split": "tuning"}]
    )
    return d


def test_cli_judge_exits_2_and_writes_nothing_on_a_family_mismatch(
    judge_env, tmp_path, monkeypatch
):
    asked = []
    assert judge_cli(judge_env, tmp_path, monkeypatch, asked, model="gpt-5") == 2
    assert asked == []
    assert not (judge_env / "judgments").exists()


def test_a_judgment_by_another_model_is_not_reused_on_resume(
    judge_env, tmp_path, monkeypatch
):
    asked = []
    assert judge_cli(judge_env, tmp_path, monkeypatch, asked) == 0
    assert len(asked) == 2
    assert judge_cli(judge_env, tmp_path, monkeypatch, asked) == 0
    assert len(asked) == 2  # same model: nothing new to ask
    assert judge_cli(judge_env, tmp_path, monkeypatch, asked, model="claude-other") == 0
    assert len(asked) == 4  # other model: both orders asked again


def test_a_judgment_under_another_prompt_version_is_not_reused_on_resume(
    judge_env, tmp_path, monkeypatch
):
    asked = []
    assert judge_cli(judge_env, tmp_path, monkeypatch, asked) == 0
    monkeypatch.setattr(lab, "PROMPT_VERSION", "2")
    assert judge_cli(judge_env, tmp_path, monkeypatch, asked) == 0
    assert len(asked) == 4


@pytest.fixture
def three_items(judge_env):
    lab.write_jsonl(
        judge_env / "items.jsonl",
        [{**ITEM, "id": f"i{n}", "line": 5, "split": "tuning"} for n in range(3)],
    )
    return judge_env


def test_judge_stops_at_the_ceiling_with_exit_2_and_keeps_finished_rows(
    three_items, tmp_path, monkeypatch
):
    asked = []  # 3 items x 2 orders = 6 calls wanted; the ceiling allows 4
    assert judge_cli(three_items, tmp_path, monkeypatch, asked, max_invocations=4) == 2
    assert len(asked) == 4
    assert len(lab.read_jsonl(three_items / "judgments" / "anthropic.jsonl")) == 4
    assert reservations(three_items, "anthropic") == 4


def test_judge_resume_is_charged_against_the_same_ledger(
    three_items, tmp_path, monkeypatch
):
    asked = []
    assert judge_cli(three_items, tmp_path, monkeypatch, asked, max_invocations=4) == 2
    # 4 already spent, so a ceiling of 5 leaves exactly one call.
    assert judge_cli(three_items, tmp_path, monkeypatch, asked, max_invocations=5) == 2
    assert len(asked) == 5
    assert judge_cli(three_items, tmp_path, monkeypatch, asked, max_invocations=6) == 0
    assert len(asked) == 6  # no finished call was repeated
    assert reservations(three_items, "anthropic") == 6
    assert len(lab.read_jsonl(three_items / "judgments" / "anthropic.jsonl")) == 6


def test_judge_refuses_judgments_that_have_no_ledger(judge_env, tmp_path, monkeypatch):
    out = judge_env / "judgments" / "anthropic.jsonl"
    lab.write_jsonl(out, [{"item": "i0", "order": "tp-first", "model": "claude-test"}])
    asked = []
    assert judge_cli(judge_env, tmp_path, monkeypatch, asked) == 2
    assert asked == []
    assert len(lab.read_jsonl(out)) == 1
    assert not out.with_suffix(".ledger.jsonl").exists()


def test_judge_requires_max_invocations(judge_env, tmp_path, capsys):
    with pytest.raises(SystemExit) as exc:
        cli.main(
            ["label", "--dir", str(judge_env), "judge", "--family", "anthropic"]
            + ["--model", "claude-test", "--provider-cmd", "x"]
        )
    assert exc.value.code == 2
    assert "--max-invocations" in capsys.readouterr().err


def write_judgments(d, family, model, ids, **extra):
    rows = [
        {
            "item": i,
            "family": family,
            "model": model,
            "order": o,
            "prompt_version": lab.PROMPT_VERSION,
            "verdict": "tp",
            **extra,
        }
        for i in ids
        for o in lab.ORDERS
    ]
    lab.write_jsonl(d / "judgments" / f"{family}.jsonl", rows)


def merge_cli(d, *extra, spot_cap=0):
    """Run `label merge`; tests of other behaviour leave the spot check empty."""
    return cli.main(
        ["label", "--dir", str(d), "merge", "--date", "2026-11-17"]
        + ["--spot-cap", str(spot_cap), *extra]
    )


def test_merge_ignores_checkpoints_without_model_or_prompt_version(tmp_path):
    d = tmp_path / "labels"
    lab.write_jsonl(d / "items.jsonl", items("a"))
    write_judgments(d, "anthropic", "claude-test", ["a"])
    old = [
        {"item": "a", "family": "openai", "order": o, "verdict": "tp"}
        for o in lab.ORDERS
    ]
    lab.write_jsonl(d / "judgments" / "openai.jsonl", old)
    assert merge_cli(d) == 0
    assert lab.read_jsonl(d / "labels.jsonl") == []
    assert [r["item"] for r in lab.read_jsonl(d / "disputes.jsonl")] == ["a"]


def test_merge_ignores_judgments_from_an_older_prompt_version(tmp_path):
    d = tmp_path / "labels"
    lab.write_jsonl(d / "items.jsonl", items("a"))
    write_judgments(d, "anthropic", "claude-test", ["a"])
    write_judgments(d, "openai", "gpt-5", ["a"], prompt_version="0")
    assert merge_cli(d) == 0
    assert lab.read_jsonl(d / "labels.jsonl") == []


def test_merge_counts_only_the_newest_model_of_a_family(tmp_path):
    d = tmp_path / "labels"
    lab.write_jsonl(d / "items.jsonl", items("a"))
    write_judgments(d, "openai", "gpt-5", ["a"])
    write_judgments(d, "anthropic", "claude-old", ["a"])
    path = d / "judgments" / "anthropic.jsonl"
    old = [{**r, "verdict": "fp"} for r in lab.read_jsonl(path)]
    new = [{**r, "model": "claude-new"} for r in lab.read_jsonl(path)]
    lab.write_jsonl(path, [*old, *new])  # claude-new was appended later
    assert merge_cli(d) == 0
    assert [(r["item"], r["label"]) for r in lab.read_jsonl(d / "labels.jsonl")] == [
        ("a", "tp")
    ]


def test_older_model_judgments_never_label_items_the_newest_model_skipped(
    tmp_path, capsys
):
    d = tmp_path / "labels"
    lab.write_jsonl(d / "items.jsonl", items("a", "b", "c"))
    write_judgments(d, "openai", "gpt-5", ["a", "b", "c"])
    write_judgments(d, "anthropic", "claude-old", ["a", "b", "c"])
    path = d / "judgments" / "anthropic.jsonl"
    old = lab.read_jsonl(path)
    write_judgments(d, "anthropic", "claude-new", ["a"])  # newest covers only "a"
    new = lab.read_jsonl(path)
    lab.write_jsonl(path, [*old, *new])
    assert merge_cli(d) == 0
    assert [r["item"] for r in lab.read_jsonl(d / "labels.jsonl")] == ["a"]
    assert sorted(r["item"] for r in lab.read_jsonl(d / "disputes.jsonl")) == [
        "b",
        "c",
    ]
    # 3 items x 2 orders from claude-old are set aside.
    assert "ignored 6 judgments" in capsys.readouterr().err


@pytest.mark.parametrize(
    "bad",
    [
        {"model": 123},
        {"model": ["claude-test"]},
        {"family": None},
        {"family": ["anthropic"]},
    ],
)
def test_merge_exits_2_on_mistyped_provenance_fields(tmp_path, bad):
    d = tmp_path / "labels"
    lab.write_jsonl(d / "items.jsonl", items("a"))
    write_judgments(d, "anthropic", "claude-test", ["a"])
    path = d / "judgments" / "anthropic.jsonl"
    lab.write_jsonl(path, [{**r, **bad} for r in lab.read_jsonl(path)])
    assert merge_cli(d) == 2
    assert not (d / "labels.jsonl").exists()


def test_merge_exits_2_when_a_recorded_family_contradicts_its_model(tmp_path):
    d = tmp_path / "labels"
    lab.write_jsonl(d / "items.jsonl", items("a"))
    write_judgments(d, "openai", "claude-test", ["a"])
    assert merge_cli(d) == 2
    assert not (d / "labels.jsonl").exists()


def auto_labelled(tmp_path, n=20):
    d = tmp_path / "labels"
    ids = [f"i{k}" for k in range(n)]
    lab.write_jsonl(d / "items.jsonl", items(*ids))
    write_judgments(d, "anthropic", "claude-test", ids)
    write_judgments(d, "openai", "gpt-5", ids)
    return d


def resolve_cli(d, item):
    return cli.main(
        ["label", "--dir", str(d), "resolve", item, "tp"]
        + ["--reviewer", "me", "--reason", "checked", "--date", "2026-11-17"]
    )


def test_merge_refuses_automatic_labels_until_the_spot_check_is_recorded(tmp_path):
    d = auto_labelled(tmp_path)  # 20 automatic labels, a cap of 2 to re-check
    assert merge_cli(d, spot_cap=2) == 2
    assert not (d / "labels.jsonl").exists()
    spot = json.loads((d / "spot-check.json").read_text())
    assert len(spot) == 2
    assert resolve_cli(d, spot[0]) == 0
    assert merge_cli(d, spot_cap=2) == 2  # one of two recorded
    assert resolve_cli(d, spot[1]) == 0
    assert merge_cli(d, spot_cap=2) == 0
    labels = lab.read_jsonl(d / "labels.jsonl")
    assert len(labels) == 20
    assert {r["item"] for r in labels if r["source"] == "human"} == set(spot)


def test_a_fully_human_label_set_needs_no_spot_check(tmp_path):
    from evals import scoring

    d = tmp_path / "labels"
    lab.write_jsonl(d / "items.jsonl", items("a", "b", "c"))
    assert resolve_cli(d, "a") == 0
    assert resolve_cli(d, "b") == 0
    assert merge_cli(d) == 0
    got = scoring.load_verdicts(d / "labels.jsonl")
    assert got == {
        ("d", R, 1, "a"): "tp",
        ("d", R, 2, "b"): "tp",
    }
    assert json.loads((d / "spot-check.json").read_text()) == []


def test_hand_judged_scorer_rows_score_without_a_spot_check(tmp_path):
    from evals import scoring

    path = tmp_path / "labels.jsonl"
    lab.write_jsonl(
        path,
        [
            {"doc": "h1", "rule": R, "line": 2, "item": scoring.item_id("h1", R, 2, "t"), "label": "tp"}
            | {"reviewer": "me", "reason": "clear", "date": "2026-11-17"},
            {"doc": "h1", "rule": R, "line": 3, "item": scoring.item_id("h1", R, 3, "t"), "label": "fp"}
            | {"reviewer": "me", "reason": "fine here", "date": "2026-11-17"},
        ],
    )
    card = scoring.score(
        manifest(), results(), labels=scoring.load_verdicts(path), resamples=10
    )
    assert card["rules"][R]["precision"]["n"] == 2


def test_exact_model_ids_reach_judgments_labels_and_the_export(
    judge_env, tmp_path, monkeypatch
):
    from evals import scoring

    def says_tp(prompt):  # picks the "rule is right" option in either order
        return "A" if "A) The flagged text is a genuine" in prompt else "B"

    ids = {
        "anthropic": "amazon-bedrock/global.anthropic.claude-sonnet-5-5",
        "openai": "openai/gpt-5.1-codex",
    }
    for family, model in ids.items():
        assert (
            judge_cli(
                judge_env,
                tmp_path,
                monkeypatch,
                [],
                model=model,
                family=family,
                answer=says_tp,
            )
            == 0
        )
        rows = lab.read_jsonl(judge_env / "judgments" / f"{family}.jsonl")
        assert {r["model"] for r in rows} == {model}
    assert merge_cli(judge_env) == 0
    (label,) = lab.read_jsonl(judge_env / "labels.jsonl")
    assert label["source"] == "judges"
    assert label["models"] == ids
    # The export stays readable by the scorer.
    assert scoring.load_verdicts(judge_env / "labels.jsonl") == {("h1", R, 5, "i0"): "tp"}


def test_sample_dry_run_counts_per_rule_and_writes_nothing(
    tmp_path, monkeypatch, capsys
):
    monkeypatch.setattr(cli.lib, "load_manifest", manifest)
    res = tmp_path / "r.json"
    res.write_text(
        json.dumps(
            {
                "schema": 1,
                "corpus": {"manifest_sha256": cli.runner.manifest_digest(manifest())},
                **results(),
            }
        )
    )
    d = tmp_path / "labels"
    args = ["label", "--dir", str(d), "sample", str(res), "--per-rule", "2"]
    assert cli.main([*args, "--dry-run"]) == 0
    assert capsys.readouterr().out == f"{R}\t2\ntotal\t2\n"
    assert not d.exists()


# --- the human review worksheet ----------------------------------------------------

ALPHA = "cat.alpha"


@pytest.fixture
def sheet_env(tmp_path, monkeypatch):
    """Ten items judged by two families: i0 and i1 disputed, i2..i9 agreed.

    `worksheet_cli` caps the spot check of the eight agreements at 1 item.
    """
    monkeypatch.setattr(cli.lib, "load_manifest", manifest)
    path = tmp_path / "d.txt"
    path.write_text(DOC_TEXT)
    monkeypatch.setattr(lab.runner, "text_path", lambda doc, cache: path)
    d = tmp_path / "labels"
    rules = {"i0": (R, "h1"), "i1": (ALPHA, "h2")}
    lab.write_jsonl(
        d / "items.jsonl",
        [
            {
                **ITEM,
                "id": f"i{n}",
                "rule": rules.get(f"i{n}", (R, "h1"))[0],
                "doc": rules.get(f"i{n}", (R, "h1"))[1],
                "text": "=SUM(1)" if n == 0 else "flagged",
                "split": "tuning",
            }
            for n in range(10)
        ],
    )
    for family, model, other in (
        ("anthropic", "claude-test", "tp"),
        ("openai", "gpt-test", "fp"),
    ):
        lab.write_jsonl(
            d / "judgments" / f"{family}.jsonl",
            [
                {
                    "item": f"i{n}",
                    "family": family,
                    "model": model,
                    "order": o,
                    "prompt_version": lab.PROMPT_VERSION,
                    "verdict": other if n < 2 else "tp",
                }
                for n in range(10)
                for o in lab.ORDERS
            ],
        )
    return d


def worksheet_cli(d, out, tmp_path, *extra):
    return cli.main(
        ["label", "--dir", str(d), "worksheet", "--out", str(out)]
        + ["--rules-dir", str(tmp_path), "--spot-cap", "1", *extra]
    )


def import_cli(d, sheet, reviewer="sjors"):
    return cli.main(
        ["label", "--dir", str(d), "import-worksheet", str(sheet)]
        + ["--reviewer", reviewer, "--date", "2026-11-19"]
    )


def read_sheet(path):
    with open(path, encoding="utf-8", newline="") as fh:
        return list(csv.DictReader(fh))


def fill_sheet(path, answers):
    """answers maps item -> (verdict, reason)."""
    rows = read_sheet(path)
    for row in rows:
        row["verdict"], row["reason"] = answers.get(row["item"], ("", ""))
    with open(path, "w", encoding="utf-8", newline="") as fh:
        out = csv.DictWriter(fh, fieldnames=list(rows[0]))
        out.writeheader()
        out.writerows(rows)


def test_worksheet_holds_both_queues_disputes_first_then_rule_and_doc(
    sheet_env, tmp_path
):
    out = tmp_path / "w.csv"
    assert worksheet_cli(sheet_env, out, tmp_path) == 0
    rows = read_sheet(out)
    # No merge ran, yet both queues exist. Disputes sort by rule: alpha before rule.
    assert [r["queue"] for r in rows] == ["dispute", "dispute", "spot"]
    assert [r["item"] for r in rows[:2]] == ["i1", "i0"]
    assert rows[2]["item"] not in ("i0", "i1")
    first = rows[0]
    assert (first["rule"], first["doc"], first["line"]) == (ALPHA, "h2", "5")
    assert first["judge anthropic"] == "tp" and first["judge openai"] == "fp"
    assert ">> 5: line 5" in first["context"] and "2: line 2" in first["context"]
    assert "8: line 8" in first["context"] and "9: line 9" not in first["context"]
    assert list(first)[-2:] == ["verdict", "reason"]
    assert first["verdict"] == first["reason"] == ""


def test_worksheet_round_trip_records_filled_rows_and_leaves_blanks(
    sheet_env, tmp_path
):
    out = tmp_path / "w.csv"
    assert worksheet_cli(sheet_env, out, tmp_path) == 0
    fill_sheet(out, {"i1": ("tp", "boilerplate"), "i0": ("FP ", "quoted term")})
    assert import_cli(sheet_env, out) == 0
    assert lab.read_jsonl(sheet_env / "human.jsonl") == [
        {
            "item": item,
            "label": label,
            "reviewer": "sjors",
            "reason": reason,
            "date": "2026-11-19",
        }
        for item, label, reason in (
            ("i1", "tp", "boilerplate"),
            ("i0", "fp", "quoted term"),
        )
    ]
    # Reviewed items leave the queue; the blank spot-check row stays.
    again = tmp_path / "again.csv"
    assert worksheet_cli(sheet_env, again, tmp_path) == 0
    assert [r["queue"] for r in read_sheet(again)] == ["spot"]


@pytest.mark.parametrize(
    ("text", "written"),
    [
        ("=SUM(1)", "'=SUM(1)"),
        ("+1", "'+1"),
        ("-1", "'-1"),
        ("@cmd", "'@cmd"),
        ("\tcell", "'\tcell"),
        ("\rcell", "'\rcell"),
        ("plain = text", "plain = text"),
    ],
)
def test_worksheet_neutralizes_formula_cells(sheet_env, tmp_path, text, written):
    items_ = lab.read_jsonl(sheet_env / "items.jsonl")
    items_[1]["text"] = text
    lab.write_jsonl(sheet_env / "items.jsonl", items_)
    out = tmp_path / "w.csv"
    assert worksheet_cli(sheet_env, out, tmp_path) == 0
    (row,) = [r for r in read_sheet(out) if r["item"] == "i1"]
    assert row["flagged text"] == written


@pytest.mark.parametrize(
    ("typed", "stored"),
    [
        ("'-dash reason", "-dash reason"),  # the quote shields a formula start
        ("'=oops", "=oops"),
        ("'quoted word", "'quoted word"),  # no formula start, so the quote is real
        ("plain", "plain"),
    ],
)
def test_import_strips_only_the_formula_escape_quote(
    sheet_env, tmp_path, typed, stored
):
    out = tmp_path / "w.csv"
    assert worksheet_cli(sheet_env, out, tmp_path) == 0
    fill_sheet(out, {"i1": ("tp", typed)})
    assert import_cli(sheet_env, out) == 0
    (row,) = lab.read_jsonl(sheet_env / "human.jsonl")
    assert row["reason"] == stored


def test_reimporting_a_worksheet_does_not_duplicate_entries(sheet_env, tmp_path):
    out = tmp_path / "w.csv"
    assert worksheet_cli(sheet_env, out, tmp_path) == 0
    fill_sheet(out, {"i1": ("tp", "boilerplate"), "i0": ("fp", "quoted")})
    assert import_cli(sheet_env, out) == 0
    assert import_cli(sheet_env, out) == 0
    assert len(lab.read_jsonl(sheet_env / "human.jsonl")) == 2
    # A changed reason is a new decision and is kept; another reviewer is too.
    fill_sheet(out, {"i1": ("tp", "better reason"), "i0": ("fp", "quoted")})
    assert import_cli(sheet_env, out) == 0
    assert len(lab.read_jsonl(sheet_env / "human.jsonl")) == 3
    assert import_cli(sheet_env, out, reviewer="other") == 0
    assert len(lab.read_jsonl(sheet_env / "human.jsonl")) == 5


@pytest.mark.parametrize(
    ("answers", "message"),
    [
        (
            {"i0": ("fp", "ok"), "i1": ("maybe", "x")},
            "row 2: a human verdict is tp or fp",
        ),
        (
            {"i0": ("fp", "ok"), "i1": ("tp", "  ")},
            "row 2: a human verdict needs a reason",
        ),
        (
            {"i1": ("fp", "ok"), "i0": ("tp", "")},
            "row 3: a human verdict needs a reason",
        ),
    ],
)
def test_import_rejects_bad_rows_naming_the_row_and_writes_nothing(
    sheet_env, tmp_path, capsys, answers, message
):
    out = tmp_path / "w.csv"
    assert worksheet_cli(sheet_env, out, tmp_path) == 0
    fill_sheet(out, answers)  # rows are i1, i0, spot: spreadsheet rows 2, 3, 4
    assert import_cli(sheet_env, out) == 2
    assert message in capsys.readouterr().err
    assert not (sheet_env / "human.jsonl").exists()


def test_import_rejects_an_unknown_item_naming_the_row(sheet_env, tmp_path, capsys):
    out = tmp_path / "w.csv"
    assert worksheet_cli(sheet_env, out, tmp_path) == 0
    rows = read_sheet(out)
    rows[1]["item"], rows[0]["verdict"], rows[0]["reason"] = "nope", "tp", "fine"
    rows[1]["verdict"], rows[1]["reason"] = "fp", "fine"
    with open(out, "w", encoding="utf-8", newline="") as fh:
        w = csv.DictWriter(fh, fieldnames=list(rows[0]))
        w.writeheader()
        w.writerows(rows)
    assert import_cli(sheet_env, out) == 2
    assert "row 3: unknown item 'nope'" in capsys.readouterr().err
    assert not (sheet_env / "human.jsonl").exists()


# --- review round 1 ----------------------------------------------------------------


def test_judge_rejects_a_family_spelled_other_than_the_canonical_lowercase(
    judge_env, tmp_path, monkeypatch
):
    asked = []
    assert judge_cli(judge_env, tmp_path, monkeypatch, asked) == 0
    assert len(asked) == 2
    assert judge_cli(judge_env, tmp_path, monkeypatch, asked, family="ANTHROPIC") == 2
    assert len(asked) == 2  # no paid call, and no second ledger
    assert not list((judge_env / "judgments").glob("ANTHROPIC*"))


@pytest.mark.parametrize(
    "stray",
    ["Anthropic.jsonl", "ANTHROPIC.ledger.jsonl", "Anthropic.ledger.jsonl.lock"],
)
def test_judge_refuses_a_case_variant_of_its_files_in_the_directory(
    judge_env, tmp_path, monkeypatch, stray
):
    (judge_env / "judgments").mkdir()
    (judge_env / "judgments" / stray).write_text("")
    asked = []
    assert judge_cli(judge_env, tmp_path, monkeypatch, asked) == 2
    assert asked == []
    assert [f.name for f in (judge_env / "judgments").iterdir()] == [stray]


@pytest.mark.parametrize(
    ("content", "message"),
    [
        ('queue,item,verdict,reason\n"dispute,i1,tp,x\n', "row"),  # unterminated quote
        ("queue,item,verdict,reason\ndispute,i1,tp\n", "row 2"),  # too few fields
        ("queue,item,verdict,reason\ndispute,i1,tp,x,extra\n", "row 2"),  # too many
        ("queue,item,verdict,reason,item\ndispute,i1,tp,x,i1\n", "item"),  # duplicate
        ("queue,item,verdict\ndispute,i1,tp\n", "reason"),  # missing column
    ],
)
def test_import_rejects_structurally_broken_csv_and_leaves_human_untouched(
    sheet_env, tmp_path, capsys, content, message
):
    human = sheet_env / "human.jsonl"
    lab.write_jsonl(
        human, [{"item": "i0", "label": "tp", "reviewer": "a", "reason": "r"}]
    )
    before = human.read_bytes()
    bad = tmp_path / "bad.csv"
    bad.write_text(content, encoding="utf-8")
    assert import_cli(sheet_env, bad) == 2
    assert message in capsys.readouterr().err
    assert human.read_bytes() == before


def test_import_rejects_a_row_after_a_good_one_without_writing_the_good_row(
    sheet_env, tmp_path, capsys
):
    bad = tmp_path / "bad.csv"
    bad.write_text("item,verdict,reason\ni1,tp,ok\ni0,fp\n", encoding="utf-8")
    assert import_cli(sheet_env, bad) == 2
    assert "row 3" in capsys.readouterr().err
    assert not (sheet_env / "human.jsonl").exists()


def test_worksheet_to_a_directory_reports_and_exits_2(sheet_env, tmp_path, capsys):
    target = tmp_path / "isdir"
    target.mkdir()
    assert worksheet_cli(sheet_env, target, tmp_path) == 2
    assert "evals label worksheet" in capsys.readouterr().err


def test_import_failing_to_append_reports_and_exits_2(
    sheet_env, tmp_path, monkeypatch, capsys
):
    out = tmp_path / "w.csv"
    assert worksheet_cli(sheet_env, out, tmp_path) == 0
    fill_sheet(out, {"i1": ("tp", "ok")})
    (sheet_env / "human.jsonl").mkdir()  # appending to a directory fails
    assert import_cli(sheet_env, out) == 2
    assert "evals label import-worksheet" in capsys.readouterr().err


# --- review round 2 ----------------------------------------------------------------


@pytest.mark.parametrize("leftover", ["anthropic.jsonl", "anthropic.ledger.jsonl.lock"])
def test_judge_refuses_earlier_run_artifacts_when_the_ledger_is_missing(
    judge_env, tmp_path, monkeypatch, leftover
):
    (judge_env / "judgments").mkdir()
    (judge_env / "judgments" / leftover).write_text("")  # zero length still counts
    asked = []
    assert judge_cli(judge_env, tmp_path, monkeypatch, asked) == 2
    assert asked == []
    assert [f.name for f in (judge_env / "judgments").iterdir()] == [leftover]


def test_the_ledger_already_holds_a_calls_reservation_when_the_provider_runs(
    judge_env, tmp_path, monkeypatch
):
    ledger = judge_env / "judgments" / "anthropic.ledger.jsonl"
    asked, seen = [], []

    def answer(prompt):
        # asked already counts this call, so its reservation must be on disk.
        events = lab.read_jsonl(ledger)
        seen.append((len(asked), [e["n"] for e in events if e["event"] == "reserve"]))
        return "A"

    assert judge_cli(judge_env, tmp_path, monkeypatch, asked, answer=answer) == 0
    assert seen == [(1, [1]), (2, [1, 2])]


def test_judge_reports_an_unusable_ledger_path_and_exits_2(
    judge_env, tmp_path, monkeypatch, capsys
):
    (judge_env / "judgments" / "anthropic.ledger.jsonl").mkdir(parents=True)
    asked = []
    assert judge_cli(judge_env, tmp_path, monkeypatch, asked) == 2
    assert asked == []
    assert "evals label judge" in capsys.readouterr().err


# --- release validation: origins, tie-break and the capped spot check ---------------

TIEBREAK_MODEL = "amazon-bedrock/mistral.mistral-large-3-675b-instruct"


def twin_manifest():
    doc = {
        "id": "t1",
        "origin": "model-twin",
        "genre": "readmes",
        "committed": False,
        "source": {"outline_of": "h1"},
    }
    return {"documents": [*manifest()["documents"], doc]}


def results_file(tmp_path, data):
    res = tmp_path / "r.json"
    digest = cli.runner.manifest_digest(data)
    res.write_text(
        json.dumps(
            {
                "schema": 1,
                "corpus": {"manifest_sha256": digest},
                "documents": {
                    **results()["documents"],
                    "t1": {
                        "words": 10,
                        "findings": [{"rule": R, "line": n, "text": "t"} for n in (6, 7)],
                    },
                },
            }
        )
    )
    return res


def test_sample_origins_adds_model_twins_and_keeps_earlier_item_ids(
    tmp_path, monkeypatch
):
    monkeypatch.setattr(cli.lib, "load_manifest", twin_manifest)
    res = results_file(tmp_path, twin_manifest())
    d = tmp_path / "labels"
    base = ["label", "--dir", str(d), "sample", str(res), "--per-rule", "9"]
    assert cli.main(base) == 0
    first = lab.read_jsonl(d / "items.jsonl")
    assert {i["doc"] for i in first} == {"h1", "h2"}  # the default skips twins
    assert cli.main([*base, "--origins", "human,stated-llm,model-twin"]) == 0
    second = lab.read_jsonl(d / "items.jsonl")
    assert second[: len(first)] == first  # earlier items keep their ids
    added = second[len(first) :]
    assert sorted((i["doc"], i["line"]) for i in added) == [("t1", 6), ("t1", 7)]
    assert all(i["origin"] == "model-twin" for i in added)


@pytest.mark.parametrize("origins", ["seeded-defect", "human,clean-control", ","])
def test_sample_origins_refuses_origins_with_seeded_or_no_text(
    tmp_path, capsys, origins
):
    with pytest.raises(SystemExit) as exc:
        cli.main(
            ["label", "--dir", str(tmp_path), "sample", "r.json"]
            + ["--origins", origins]
        )
    assert exc.value.code == 2
    assert "--origins" in capsys.readouterr().err


def tiebreak_judge_cli(d, tmp_path, monkeypatch, asked, *extra, max_invocations=99):
    monkeypatch.setattr(
        cli.labelling,
        "command_asker",
        lambda command, timeout=300, live=None: lambda prompt: asked.append(prompt) or "A",
    )
    return cli.main(
        ["label", "--dir", str(d), "judge", "--family", "mistral"]
        + ["--model", TIEBREAK_MODEL, "--provider-cmd", "ignored"]
        + ["--rules-dir", str(tmp_path)]
        + ["--max-invocations", str(max_invocations), *extra]
    )


def test_judge_items_runs_only_the_named_items_in_both_orders(
    three_items, tmp_path, monkeypatch
):
    disputes = three_items / "disputes.jsonl"
    lab.write_jsonl(disputes, [{"item": "i2", "verdicts": {}}, {"item": "i0"}])
    asked = []
    args = ("--items", str(disputes))
    assert tiebreak_judge_cli(three_items, tmp_path, monkeypatch, asked, *args) == 0
    rows = lab.read_jsonl(three_items / "judgments" / "mistral.jsonl")
    assert [(r["item"], r["order"]) for r in rows] == [
        ("i2", "tp-first"),
        ("i2", "fp-first"),
        ("i0", "tp-first"),
        ("i0", "fp-first"),
    ]
    assert {r["model"] for r in rows} == {TIEBREAK_MODEL}
    assert tiebreak_judge_cli(three_items, tmp_path, monkeypatch, asked, *args) == 0
    assert len(asked) == 4  # the resume keys hold: nothing is asked twice


def usage_provider(tmp_path, stderr_lines):
    """A real provider command: answers A and writes `stderr_lines` to stderr."""
    script = tmp_path / "provider.py"
    script.write_text(
        "import sys\nsys.stdin.read()\nprint('A')\n"
        f"sys.stderr.write({chr(10).join(stderr_lines)!r} + chr(10))\n",
        "utf-8",
    )
    return f"{shlex.quote(sys.executable)} {shlex.quote(str(script))}"


def run_real_judge(d, tmp_path, command, *extra):
    return cli.main(
        ["label", "--dir", str(d), "judge", "--family", "mistral"]
        + ["--model", TIEBREAK_MODEL, "--provider-cmd", command]
        + ["--rules-dir", str(tmp_path), "--max-invocations", "99", *extra]
    )


def test_judge_carries_reported_usage_into_rows_and_the_ledger(three_items, tmp_path):
    command = usage_provider(tmp_path, ['slopvac-usage {"input": 7, "output": 2}'])
    assert run_real_judge(three_items, tmp_path, command) == 0
    rows = lab.read_jsonl(three_items / "judgments" / "mistral.jsonl")
    assert rows
    assert all(r["usage"] == {"input": 7, "output": 2} for r in rows)
    ledger = lab.read_jsonl(three_items / "judgments" / "mistral.ledger.jsonl")
    finishes = [e for e in ledger if e["event"] == "finish"]
    assert len(finishes) == len(rows)
    assert all(e["usage"] == {"input": 7, "output": 2} for e in finishes)


def test_judge_records_null_usage_when_the_provider_reports_none(three_items, tmp_path):
    command = usage_provider(tmp_path, ["a diagnostic, no usage"])
    assert run_real_judge(three_items, tmp_path, command) == 0
    rows = lab.read_jsonl(three_items / "judgments" / "mistral.jsonl")
    assert rows
    assert all(r["usage"] is None for r in rows)
    ledger = lab.read_jsonl(three_items / "judgments" / "mistral.ledger.jsonl")
    finishes = [e for e in ledger if e["event"] == "finish"]
    assert len(finishes) == len(rows)
    assert all(e["usage"] is None for e in finishes)


def test_judge_treats_a_malformed_usage_line_as_null_not_a_failure(three_items, tmp_path):
    huge = "9" * 5000  # past Python's int-conversion limit: json.loads raises ValueError
    command = usage_provider(tmp_path, ['slopvac-usage {"input": ' + huge + "}"])
    assert run_real_judge(three_items, tmp_path, command) == 0
    rows = lab.read_jsonl(three_items / "judgments" / "mistral.jsonl")
    assert rows
    assert all(r["usage"] is None for r in rows)
    ledger = lab.read_jsonl(three_items / "judgments" / "mistral.ledger.jsonl")
    finishes = [e for e in ledger if e["event"] == "finish"]
    assert len(finishes) == len(rows)
    assert all(e["usage"] is None and e["status"] == "ok" for e in finishes)


def test_judge_treats_deeply_nested_usage_as_null_not_a_failure(three_items, tmp_path):
    nested = "[" * 100000 + "]" * 100000
    command = usage_provider(tmp_path, ['slopvac-usage {"input": ' + nested + "}"])
    assert run_real_judge(three_items, tmp_path, command) == 0
    rows = lab.read_jsonl(three_items / "judgments" / "mistral.jsonl")
    assert rows
    assert all(r["usage"] is None for r in rows)
    ledger = lab.read_jsonl(three_items / "judgments" / "mistral.ledger.jsonl")
    finishes = [e for e in ledger if e["event"] == "finish"]
    assert len(finishes) == len(rows)
    assert all(e["usage"] is None and e["status"] == "ok" for e in finishes)
    assert sorted(e["n"] for e in finishes) == sorted(
        e["n"] for e in ledger if e["event"] == "reserve"
    )


def test_failed_provider_call_records_its_usage_and_hides_the_usage_line(
    three_items, tmp_path, capsys
):
    script = tmp_path / "failing.py"
    script.write_text(
        "import sys\nsys.stdin.read()\n"
        "sys.stderr.write('boom diagnostic\\n'"
        ' + \'slopvac-usage {"input": 5, "output": 1}\\n\')\n'
        "sys.exit(3)\n",
        "utf-8",
    )
    command = f"{shlex.quote(sys.executable)} {shlex.quote(str(script))}"
    # A provider exit is recorded and its pair skipped, so the run itself succeeds.
    assert run_real_judge(three_items, tmp_path, command) == 0
    err = capsys.readouterr().err
    assert "boom diagnostic" in err
    assert "slopvac-usage" not in err
    ledger = lab.read_jsonl(three_items / "judgments" / "mistral.ledger.jsonl")
    first = next(e["n"] for e in ledger if e["event"] == "reserve")
    failed = [e for e in ledger if e["event"] == "finish" and e["n"] == first]
    assert len(failed) == 1
    assert failed[0]["status"] == "failed"
    assert failed[0]["usage"] == {"input": 5, "output": 1}


def test_judge_items_is_charged_against_the_family_ledger_across_runs(
    three_items, tmp_path, monkeypatch
):
    disputes = three_items / "disputes.jsonl"
    lab.write_jsonl(disputes, [{"item": "i0"}, {"item": "i1"}])
    asked = []
    args = ("--items", str(disputes))
    assert (
        tiebreak_judge_cli(
            three_items, tmp_path, monkeypatch, asked, *args, max_invocations=3
        )
        == 2
    )
    assert len(asked) == 3
    assert (
        tiebreak_judge_cli(
            three_items, tmp_path, monkeypatch, asked, *args, max_invocations=3
        )
        == 2
    )
    assert len(asked) == 3  # the three spent calls count against the new run
    assert reservations(three_items, "mistral") == 3


@pytest.mark.parametrize(
    ("content", "message"),
    [([{"item": "nope"}], "unknown item 'nope'"), (None, "is not a file")],
)
def test_judge_items_refuses_unknown_items_before_any_call(
    three_items, tmp_path, monkeypatch, capsys, content, message
):
    chosen = three_items / "chosen.jsonl"
    if content is not None:
        lab.write_jsonl(chosen, content)
    asked = []
    args = ("--items", str(chosen))
    assert tiebreak_judge_cli(three_items, tmp_path, monkeypatch, asked, *args) == 2
    assert asked == []
    assert message in capsys.readouterr().err
    assert not (three_items / "judgments").exists()


def judged(d, family, model, verdicts):
    """verdicts maps item -> (tp-first verdict, fp-first verdict)."""
    rows = [
        {
            "item": item,
            "family": family,
            "model": model,
            "order": order,
            "prompt_version": lab.PROMPT_VERSION,
            "verdict": verdict,
        }
        for item, pair in verdicts.items()
        for order, verdict in zip(lab.ORDERS, pair)
    ]
    lab.write_jsonl(d / "judgments" / f"{family}.jsonl", rows)


@pytest.fixture
def tie_env(tmp_path):
    """a: primaries agree; b, c, d: primaries disagree.

    The tie-break family is stable on b, unstable on c and silent on d, and its
    verdict on a disagrees with the primaries.
    """
    d = tmp_path / "labels"
    lab.write_jsonl(d / "items.jsonl", items("a", "b", "c", "d"))
    judged(
        d,
        "anthropic",
        "claude-test",
        {"a": ("tp", "tp"), "b": ("tp", "tp"), "c": ("tp", "tp"), "d": ("fp", "fp")},
    )
    judged(
        d,
        "openai",
        "gpt-5",
        {"a": ("tp", "tp"), "b": ("fp", "fp"), "c": ("fp", "fp"), "d": ("tp", "tp")},
    )
    judged(
        d,
        "mistral",
        TIEBREAK_MODEL,
        {"a": ("fp", "fp"), "b": ("tp", "tp"), "c": ("tp", "fp")},
    )
    return d


def test_tiebreak_labels_stable_disputes_and_leaves_the_rest_uncertain(tie_env):
    assert merge_cli(tie_env, "--tiebreak", "mistral") == 0
    labels = lab.read_jsonl(tie_env / "labels.jsonl")
    assert [(r["item"], r["label"], r["source"]) for r in labels] == [
        ("a", "tp", "judges"),  # the tie-break verdict on an agreement is unused
        ("b", "tp", "tiebreak"),
    ]
    assert labels[0]["models"] == {"anthropic": "claude-test", "openai": "gpt-5"}
    assert labels[1]["models"] == {
        "anthropic": "claude-test",
        "openai": "gpt-5",
        "mistral": TIEBREAK_MODEL,
    }
    disputes = lab.read_jsonl(tie_env / "disputes.jsonl")
    assert [(r["item"], r["tiebreak"]) for r in disputes] == [
        ("b", "tp"),
        ("c", "unstable"),
        ("d", "missing"),
    ]
    stats = json.loads((tie_env / "stats.json").read_text())
    assert stats["by_source"] == {"judges": 1, "tiebreak": 1}
    assert (stats["uncertain"], stats["uncertain_by_rule"]) == (2, {R: 2})
    assert (stats["primary"], stats["tiebreak"]) == (["anthropic", "openai"], "mistral")


def test_a_new_tiebreak_family_replaces_the_earlier_one_entirely(tie_env):
    # amazon judges every dispute; mistral, the earlier tie-break, has no role.
    judged(tie_env, "amazon", "amazon-bedrock/global.amazon.ergo-1.0",
           {"b": ("fp", "fp"), "c": ("tp", "fp"), "d": ("tp", "tp")})
    assert merge_cli(tie_env, "--tiebreak", "amazon") == 0
    labels = lab.read_jsonl(tie_env / "labels.jsonl")
    assert [(r["item"], r["label"], r["source"]) for r in labels] == [
        ("a", "tp", "judges"),
        ("b", "fp", "tiebreak"),  # amazon's verdict, not mistral's tp
        ("d", "tp", "tiebreak"),  # mistral never judged d
    ]
    assert all("mistral" not in r["models"] for r in labels)
    disputes = lab.read_jsonl(tie_env / "disputes.jsonl")
    assert [(r["item"], r["tiebreak"]) for r in disputes] == [
        ("b", "fp"), ("c", "unstable"), ("d", "tp"),
    ]
    stats = json.loads((tie_env / "stats.json").read_text())
    assert (stats["tiebreak"], stats["ignored_families"]) == ("amazon", ["mistral"])
    assert stats["uncertain"] == 1


def test_agreement_and_kappa_count_only_the_primary_families(tie_env):
    judgments = [
        r for f in ("anthropic", "openai", "mistral")
        for r in lab.read_jsonl(tie_env / "judgments" / f"{f}.jsonl")
    ]
    out = lab.merge(lab.read_jsonl(tie_env / "items.jsonl"), judgments, [],
                    tiebreak="mistral")
    # Four primary pairs: one agreement, three disagreements. The unstable
    # tie-break verdict on c is not a primary instability.
    assert (out["stats"]["kappa_n"], out["stats"]["unstable"]) == (4, 0)
    assert out["stats"]["kappa"] == pytest.approx(
        lab.cohen_kappa([("tp", "tp"), ("tp", "fp"), ("tp", "fp"), ("fp", "tp")])
    )
    assert out["uncertain"] == ["c", "d"]


def test_an_uncertain_dispute_is_not_queued_for_a_human(tie_env, tmp_path, monkeypatch):
    monkeypatch.setattr(cli.lib, "load_manifest", manifest)
    path = tmp_path / "d.txt"
    path.write_text(DOC_TEXT)
    monkeypatch.setattr(lab.runner, "text_path", lambda doc, cache: path)
    items_ = [{**i, "doc": "h1", "genre": "readmes", "text": "t"}
              for i in lab.read_jsonl(tie_env / "items.jsonl")]
    lab.write_jsonl(tie_env / "items.jsonl", items_)
    out = tmp_path / "w.csv"
    assert worksheet_cli(tie_env, out, tmp_path, "--tiebreak", "mistral") == 0
    rows = read_sheet(out)
    assert [r["queue"] for r in rows] == ["spot"]  # cap 1; no dispute rows
    assert rows[0]["item"] in ("a", "b")
    assert rows[0]["judge mistral"] in ("fp", "tp")
    # Without --tiebreak the mistral judgments have no role: the worksheet drops
    # their column and sends the disputes to a human.
    assert worksheet_cli(tie_env, tmp_path / "x.csv", tmp_path) == 0
    rows = read_sheet(tmp_path / "x.csv")
    assert [r["queue"] for r in rows] == ["dispute"] * 3 + ["spot"]
    assert not any(k == "judge mistral" for k in rows[0])


@pytest.mark.parametrize(
    ("extra", "message"),
    [
        (["--tiebreak", "anthropic"], "also a primary family"),
        (["--tiebreak", "mistral", "--primary", "openai,mistral"], "also a primary"),
        (["--tiebreak", "mistral", "--primary", "openai"], "two primary families"),
    ],
)
def test_merge_refuses_a_tiebreak_family_that_is_a_primary_family(
    tie_env, capsys, extra, message
):
    assert merge_cli(tie_env, *extra) == 2
    assert message in capsys.readouterr().err
    assert sorted(f.name for f in tie_env.iterdir()) == ["items.jsonl", "judgments"]


def test_a_human_verdict_beats_a_tiebreak_label_and_revisions_name_both(tie_env):
    assert merge_cli(tie_env, "--tiebreak", "mistral") == 0
    assert resolve_cli(tie_env, "b") == 0  # tp, as the tie-break said: no change
    lab.append_jsonl(
        tie_env / "human.jsonl",
        [lab.record_human(item="b", label="fp", reviewer="me", reason="quoted",
                          date="2026-11-18")],
    )
    assert merge_cli(tie_env, "--tiebreak", "mistral") == 0
    labels = {r["item"]: r for r in lab.read_jsonl(tie_env / "labels.jsonl")}
    assert (labels["b"]["label"], labels["b"]["source"]) == ("fp", "human")
    revs = [r for r in lab.read_jsonl(tie_env / "revisions.jsonl") if r["item"] == "b"]
    assert [(r["from"], r["to"], r["source"]) for r in revs] == [
        (None, "tp", "tiebreak"),
        ("tp", "fp", "human"),
    ]
    assert revs[1]["reason"] == "quoted"


def test_spot_pending_ok_writes_labels_and_counts_the_pending_items(tie_env, capsys):
    assert merge_cli(tie_env, "--tiebreak", "mistral", spot_cap=120) == 2
    assert not (tie_env / "labels.jsonl").exists()
    args = ("--tiebreak", "mistral", "--spot-pending-ok")
    assert merge_cli(tie_env, *args, spot_cap=120) == 0
    spot = json.loads((tie_env / "spot-check.json").read_text())
    assert sorted(spot) == ["a", "b"]  # drawn from automatic and tie-break labels
    assert [r["item"] for r in lab.read_jsonl(tie_env / "labels.jsonl")] == ["a", "b"]
    stats = json.loads((tie_env / "stats.json").read_text())
    assert (stats["spot_check"], stats["spot_pending"]) == (2, 2)
    assert resolve_cli(tie_env, "a") == 0
    assert merge_cli(tie_env, *args, spot_cap=120) == 0
    assert json.loads((tie_env / "spot-check.json").read_text()) == spot
    assert json.loads((tie_env / "stats.json").read_text())["spot_pending"] == 1
    assert "1 of 2 spot-check items" in capsys.readouterr().err


@pytest.mark.parametrize(
    "args",
    [
        ("--primary", "anthropic,opneai", "--tiebreak", "mistral"),
        ("--tiebreak", "mitral"),
    ],
)
def test_unknown_family_in_a_role_exits_nonzero_and_leaves_the_files_alone(
    tie_env, capsys, args
):
    ok = ("--tiebreak", "mistral", "--spot-pending-ok")
    assert merge_cli(tie_env, *ok, spot_cap=120) == 0
    names = ("labels.jsonl", "revisions.jsonl", "stats.json")
    before = {n: (tie_env / n).read_bytes() for n in names}
    capsys.readouterr()
    with pytest.raises(SystemExit) as exc:
        merge_cli(tie_env, *args, "--spot-pending-ok", spot_cap=120)
    assert exc.value.code != 0
    assert "unknown judge family" in capsys.readouterr().err
    assert {n: (tie_env / n).read_bytes() for n in names} == before


def pool_rows(rule, tp, fp):
    return [{"item": f"{rule}-tp{n}", "rule": rule, "label": "tp"} for n in range(tp)] + [
        {"item": f"{rule}-fp{n}", "rule": rule, "label": "fp"} for n in range(fp)
    ]


def test_spot_sample_goes_round_robin_from_the_rule_nearest_its_floor():
    pool = [
        *pool_rows("far", 1, 1),  # warning, precision 0.50: 0.30 from 0.80
        *pool_rows("near", 9, 1),  # error, precision 0.90: on its floor
        *pool_rows("close", 7, 3),  # suggestion, precision 0.70: 0.05 from 0.65
        *pool_rows("unknown", 2, 0),  # no shipped severity: last
    ]
    severities = {"far": "warning", "near": "error", "close": "suggestion"}
    picked = lab.spot_sample(pool, severities, cap=6)
    rule_of = {r["item"]: r["rule"] for r in pool}
    assert [rule_of[i] for i in picked] == [
        "near", "close", "far", "unknown", "near", "close"
    ]
    assert len(set(picked)) == 6
    assert lab.spot_sample(pool, severities, cap=6) == picked
    everything = lab.spot_sample(pool, severities, cap=120)
    assert sorted(everything) == sorted(r["item"] for r in pool)


def test_spot_sample_reads_a_core_rule_id_as_its_unqualified_rule():
    pool = [
        *pool_rows("core:x.near", 1, 0),  # error at precision 1.0: 0.10 away
        *pool_rows("x.near", 8, 1),  # the same rule: 9 tp of 10, on the floor
        *pool_rows("x.far", 1, 1),  # warning at precision 0.50: 0.30 away
    ]
    severities = {"x.near": "error", "x.far": "warning"}
    picked = lab.spot_sample(pool, severities, cap=3)
    rule_of = {r["item"]: r["rule"].removeprefix("core:") for r in pool}
    assert [rule_of[i] for i in picked] == ["x.near", "x.far", "x.near"]


def test_spot_sample_reads_floors_from_the_named_constant(monkeypatch):
    pool = [*pool_rows("w", 8, 2), *pool_rows("s", 8, 2)]  # both at precision 0.80
    severities = {"w": "warning", "s": "suggestion"}
    assert lab.spot_sample(pool, severities, cap=1)[0].startswith("w-")
    monkeypatch.setitem(lab.PRECISION_FLOORS, "suggestion", 0.80)
    monkeypatch.setitem(lab.PRECISION_FLOORS, "warning", 0.10)
    assert lab.spot_sample(pool, severities, cap=1)[0].startswith("s-")


def test_the_spot_check_stays_the_same_when_a_human_overturns_a_label():
    ids = [f"i{n}" for n in range(6)]
    judgments = [r for i in ids for fam in "xy" for r in both(i, fam, "tp", "tp")]
    before = lab.merge(items(*ids), judgments, [], spot_cap=3, primary=XY,
                       severities={R: "error"})["spot_check"]
    human = [lab.record_human(item=i, label="fp", reviewer="r", reason="no",
                              date="d") for i in ids[:4]]
    after = lab.merge(items(*ids), judgments, human, spot_cap=3, primary=XY,
                      severities={R: "error"})
    assert after["spot_check"] == before
    assert after["spot_pending"] == [i for i in before if i not in ids[:4]]


def test_rule_severities_come_from_the_shipped_rule_data(tmp_path):
    (tmp_path / "cat.yml").write_text(
        "id: cat\nrules:\n  - id: one\n    severity: warning\n  - id: two\n",
        encoding="utf-8",
    )
    assert lab.rule_severities(tmp_path, packs=()) == {"cat.one": "warning"}
    shipped = lab.rule_severities(cli.DEFAULT_RULES_DIR)
    assert shipped["ai-residue.chat-leakage"] == "error"
    assert set(shipped.values()) <= set(lab.PRECISION_FLOORS)


# --- review round 1 of the tie-break change ------------------------------------------


def test_the_documented_tiebreak_sequence_runs_end_to_end_with_fake_judges(
    tmp_path, monkeypatch
):
    """README Labels: judge both primaries, merge, judge --items disputes, merge --tiebreak."""
    monkeypatch.setattr(cli.lib, "load_manifest", manifest)
    path = tmp_path / "d.txt"
    path.write_text(DOC_TEXT)
    monkeypatch.setattr(lab.runner, "text_path", lambda doc, cache: path)
    d = tmp_path / "labels"
    agreed, disputed = {**ITEM, "id": "agreed", "line": 5}, {**ITEM, "id": "disputed", "line": 7}
    lab.write_jsonl(d / "items.jsonl", [agreed | {"split": "tuning"}, disputed | {"split": "tuning"}])

    def says(verdict_by_line):
        def answer(prompt):
            line = 5 if ">> 5:" in prompt else 7
            tp_first = "A) The flagged text is a genuine" in prompt
            return "A" if (verdict_by_line[line] == "tp") == tp_first else "B"

        return answer

    calls = {}
    for family, model, verdicts in (
        ("anthropic", "claude-test", {5: "tp", 7: "tp"}),
        ("openai", "gpt-5", {5: "tp", 7: "fp"}),
    ):
        calls[family] = []
        assert (
            judge_cli(d, tmp_path, monkeypatch, calls[family], model=model,
                      family=family, answer=says(verdicts))
            == 0
        )
    # The plain merge stops on the pending spot check but still writes both queues.
    assert cli.main(["label", "--dir", str(d), "merge", "--date", "2026-11-17"]) == 2
    assert [r["item"] for r in lab.read_jsonl(d / "disputes.jsonl")] == ["disputed"]
    assert json.loads((d / "spot-check.json").read_text()) == ["agreed"]
    assert not (d / "labels.jsonl").exists()
    assert not (d / "stats.json").exists()
    asked = []
    monkeypatch.setattr(
        cli.labelling,
        "command_asker",
        lambda command, timeout=300, live=None: lambda prompt: asked.append(prompt) or says({5: "fp", 7: "fp"})(prompt),
    )
    assert (
        cli.main(
            ["label", "--dir", str(d), "judge", "--family", "mistral"]
            + ["--model", TIEBREAK_MODEL, "--provider-cmd", "ignored"]
            + ["--rules-dir", str(tmp_path), "--max-invocations", "2"]
            + ["--items", str(d / "disputes.jsonl")]
        )
        == 0
    )
    assert len(asked) == 2 and all(">> 7:" in p for p in asked)
    assert (
        cli.main(
            ["label", "--dir", str(d), "merge", "--date", "2026-11-17"]
            + ["--tiebreak", "mistral", "--spot-pending-ok"]
        )
        == 0
    )
    labels = lab.read_jsonl(d / "labels.jsonl")
    assert [(r["item"], r["label"], r["source"]) for r in labels] == [
        ("agreed", "tp", "judges"),
        ("disputed", "fp", "tiebreak"),
    ]


def test_a_merge_without_tiebreak_ignores_the_tiebreak_family_judgments(tie_env):
    lab.write_jsonl(tie_env / "items.jsonl", items("a", "b", "c", "d", "e"))
    judged(tie_env, "anthropic", "claude-test", {
        "a": ("tp", "tp"), "b": ("tp", "tp"), "c": ("tp", "tp"),
        "d": ("fp", "fp"), "e": ("fp", "fp"),
    })
    judged(tie_env, "openai", "gpt-5", {
        "a": ("tp", "tp"), "b": ("fp", "fp"), "c": ("fp", "fp"),
        "d": ("tp", "tp"), "e": ("fp", "fp"),
    })
    mistral = tie_env / "judgments" / "mistral.jsonl"
    rows = lab.read_jsonl(mistral)
    mistral.unlink()
    assert merge_cli(tie_env) == 0
    before = {f: (tie_env / f).read_bytes() for f in ("labels.jsonl", "disputes.jsonl")}
    lab.write_jsonl(mistral, [r for r in rows if r["item"] == "b"])  # disputes only
    assert merge_cli(tie_env) == 0
    # Out of role, the mistral verdicts change no label or dispute.
    assert {f: (tie_env / f).read_bytes() for f in before} == before
    stats = json.loads((tie_env / "stats.json").read_text())
    assert stats["ignored_families"] == ["mistral"]
    assert merge_cli(tie_env, "--tiebreak", "mistral") == 0
    labels = {r["item"]: r["source"] for r in lab.read_jsonl(tie_env / "labels.jsonl")}
    assert labels == {"a": "judges", "e": "judges", "b": "tiebreak"}
    stats = json.loads((tie_env / "stats.json").read_text())
    assert (stats["kappa_n"], stats["primary"]) == (5, ["anthropic", "openai"])


def test_primary_names_two_other_families_and_strays_are_ignored(tmp_path):
    d = tmp_path / "labels"
    lab.write_jsonl(d / "items.jsonl", items("a"))
    write_judgments(d, "google", "gemini-2.5-pro", ["a"])
    write_judgments(d, "openai", "gpt-5", ["a"])
    assert merge_cli(d) == 0  # google is neither a default primary nor a tie-break
    assert lab.read_jsonl(d / "labels.jsonl") == []
    assert [r["item"] for r in lab.read_jsonl(d / "disputes.jsonl")] == ["a"]
    assert merge_cli(d, "--primary", "google,openai") == 0
    (label,) = lab.read_jsonl(d / "labels.jsonl")
    assert label["models"] == {"google": "gemini-2.5-pro", "openai": "gpt-5"}


def test_spot_priority_reads_the_built_in_diagram_and_terms_packs():
    severities = lab.rule_severities(cli.DEFAULT_RULES_DIR)
    assert severities["diagram.label-run-on"] == "warning"
    assert severities["terms.casing"] == "warning"
    # The 3.x core pack wins where the Python YAML ships another severity.
    assert severities["prose-scope.code-change-prose-scope"] == "suggestion"
    pool = [
        *pool_rows("core:ai-residue.chat-leakage", 1, 1),  # error at 0.50: 0.40 away
        *pool_rows("core:diagram.label-run-on", 8, 2),  # warning at 0.80: on its floor
    ]
    (first,) = lab.spot_sample(pool, severities, cap=1)
    assert first.startswith("core:diagram.label-run-on-")


def test_a_vanished_tiebreak_label_gets_a_removal_revision(tie_env):
    assert merge_cli(tie_env, "--tiebreak", "mistral") == 0
    # A new tie-break model judges only c, so b loses its stable tie-break verdict.
    mistral = tie_env / "judgments" / "mistral.jsonl"
    newer = [
        {**r, "model": "mistral-large-next", "verdict": "tp"}
        for r in lab.read_jsonl(mistral)
        if r["item"] == "c"
    ]
    lab.append_jsonl(mistral, newer)
    assert merge_cli(tie_env, "--tiebreak", "mistral") == 0
    labels = {r["item"]: r["source"] for r in lab.read_jsonl(tie_env / "labels.jsonl")}
    assert labels == {"a": "judges", "c": "tiebreak"}
    revs = [r for r in lab.read_jsonl(tie_env / "revisions.jsonl") if r["item"] == "b"]
    assert revs[-1] == {
        "item": "b",
        "from": "tp",
        "to": None,
        "source": "removed",
        "from_source": "tiebreak",
        "date": "2026-11-17",
    }


def _on_line(*findings, doc="h1"):
    return {
        "documents": {
            doc: {
                "words": 10,
                "findings": [{"rule": R, "line": 7, **f} for f in findings],
            }
        }
    }


def test_same_rule_findings_on_one_line_get_distinct_ids():
    res = _on_line(
        {"text": "utm_source="},
        {"text": "utm_medium="},
        {"text": "utm_campaign=", "column": 5},
        {"text": "utm_campaign=", "column": 30},
        {"text": "alone", "line": 9},
    )
    items = lab.sample_items(manifest(), res, per_rule=10)
    assert len(items) == 5
    assert len({i["id"] for i in items}) == 5


def test_a_second_finding_on_a_labelled_line_keeps_the_first_findings_id_and_label(
    tmp_path,
):
    first = lab.sample_items(manifest(), _on_line({"text": "utm_source="}), per_rule=9)
    (kept,) = first
    labels = [{"item": kept["id"], "label": "tp", "source": "judges"}]
    both = _on_line({"text": "utm_source="}, {"text": "utm_medium="})
    more = lab.sample_items(
        manifest(), both, per_rule=9, existing=[i["id"] for i in first]
    )
    assert [i["text"] for i in more] == ["utm_medium="]
    assert more[0]["id"] != kept["id"]
    # Resampling the same line, in either report order, never renames the first.
    swapped = _on_line({"text": "utm_medium="}, {"text": "utm_source="})
    ids = {i["text"]: i["id"] for i in lab.sample_items(manifest(), swapped, per_rule=9)}
    assert ids["utm_source="] == kept["id"]
    assert labels[0]["item"] == kept["id"]


def test_ids_are_unambiguous_across_text_and_repeat_column():
    from evals import scoring

    ids = scoring.finding_ids(
        "h1",
        [
            {"rule": R, "line": 7, "text": "x", "column": 1},
            {"rule": R, "line": 7, "text": "x", "column": 2},
            {"rule": R, "line": 7, "text": "x|1"},
            {"rule": R, "line": 7, "text": "y"},
        ],
    )
    assert len(set(ids)) == 4 and None not in ids


def _ids(findings, doc="h1"):
    from evals import scoring

    return scoring.finding_ids(
        doc, [{"rule": R, "line": 7, **f} for f in findings]
    )


def test_removing_the_first_of_two_identical_matches_keeps_the_second_id():
    both = _ids([{"text": "x", "column": 5}, {"text": "x", "column": 20}])
    # Once the first is gone the second is alone on its line: it is no repeat,
    # so it takes the plain id. Only a surviving repeat keeps the column id.
    three = _ids(
        [{"text": "x", "column": 5}, {"text": "x", "column": 20}, {"text": "x", "column": 40}]
    )
    without_first = _ids([{"text": "x", "column": 20}, {"text": "x", "column": 40}])
    assert without_first == three[1:]
    assert both[1] == three[1]


def test_reordering_a_report_keeps_every_id():
    found = [
        {"text": "x", "column": 5},
        {"text": "x", "column": 20},
        {"text": "y"},
        {"text": "x", "column": 40},
    ]
    ids = dict(zip((5, 20, "y", 40), _ids(found)))
    order = [3, 1, 2, 0]
    shuffled = dict(zip((found[n].get("column", "y") for n in order), _ids([found[n] for n in order])))
    assert ids == shuffled


def test_a_repeat_without_a_column_has_no_id_and_sample_refuses_it():
    assert _ids([{"text": "x"}, {"text": "x"}]) == [None, None]
    with pytest.raises(ValueError, match="no column"):
        lab.sample_items(manifest(), _on_line({"text": "x"}, {"text": "x"}), per_rule=5)


def test_the_judge_prompt_names_the_occurrence_by_column():
    item = {"id": "i", "rule": R, "line": 2, "text": "x", "genre": "g", "column": 17}
    prompt, _ = lab.build_prompt(item, "tp-first", "a\nb x x\nc", {})
    assert "line 2, column 17" in prompt
    plain, _ = lab.build_prompt({**item, "column": None}, "tp-first", "a\nb x x\nc", {})
    assert "column" not in plain


def test_sample_keeps_the_column_on_the_item():
    (item,) = lab.sample_items(
        manifest(), _on_line({"text": "x", "column": 9}), per_rule=5
    )
    assert item["column"] == 9


def test_runner_keeps_column_and_end_column():
    from evals import runner

    slim = runner._slim(
        {"rule_id": R, "line": 3, "column": 4, "end_line": 3, "end_column": 9, "matched_text": "x"}
    )
    assert (slim["column"], slim["end_column"]) == (4, 9)
    assert "column" not in runner._slim({"rule_id": R, "line": 3})


def test_adjudicated_recall_drops_when_a_tp_vanishes_and_an_fp_stays_on_its_line():
    from evals import scoring

    ids = {t: scoring.item_id("h1", R, 7, t) for t in ("good", "bad")}
    labels = {("h1", R, 7, ids["good"]): "tp", ("h1", R, 7, ids["bad"]): "fp"}

    def recall(*texts):
        res = _on_line(*({"text": t} for t in texts))
        card = scoring.score(manifest(), res, labels=labels, resamples=10)
        return card["rules"][R]["adjudicated_recall"]["rate"]

    assert recall("good", "bad") == 1.0
    assert recall("bad") == 0.0


def test_score_and_baseline_exit_2_on_a_label_file_without_item_ids(
    tmp_path, capsys, monkeypatch
):
    monkeypatch.setattr(cli.lib, "load_manifest", manifest)
    monkeypatch.setattr(cli.runner, "load_results", lambda _p: results())
    monkeypatch.setattr(cli.runner, "check_corpus", lambda *_a: None)
    results_path = tmp_path / "r.json"
    old = tmp_path / "old-labels.jsonl"
    old.write_text(json.dumps({"doc": "h1", "rule": R, "line": 2, "label": "tp"}) + "\n")
    for cmd, extra in (("score", []), ("baseline", ["--out", str(tmp_path / "b.json")])):
        code = cli.main([cmd, str(results_path), "--labels", str(old), *extra])
        err = capsys.readouterr().err
        assert code == 2, cmd
        assert "id-map.jsonl" in err and "Traceback" not in err


def test_score_joins_labels_on_the_item_id_not_the_line(tmp_path):
    from evals import scoring

    res = _on_line({"text": "good"}, {"text": "bad"})
    ids = {
        t: scoring.item_id("h1", R, 7, t) for t in ("good", "bad")
    }
    labels = {("h1", R, 7, ids["good"]): "tp", ("h1", R, 7, ids["bad"]): "fp"}
    card = scoring.score(manifest(), res, labels=labels, resamples=10)
    assert card["rules"][R]["precision"]["rate"] == pytest.approx(1 / 2)
    assert card["rules"][R]["precision"]["n"] == 2


def test_sample_and_merge_refuse_duplicate_stored_ids_and_name_them(
    tmp_path, monkeypatch, capsys
):
    monkeypatch.setattr(cli.lib, "load_manifest", manifest)
    d = tmp_path / "labels"
    lab.write_jsonl(d / "items.jsonl", items("dup", "dup", "ok"))
    res = tmp_path / "r.json"
    res.write_text(
        json.dumps(
            {
                "schema": 1,
                "corpus": {"manifest_sha256": cli.runner.manifest_digest(manifest())},
                "documents": results()["documents"],
            }
        )
    )
    before = (d / "items.jsonl").read_bytes()
    assert cli.main(["label", "--dir", str(d), "sample", str(res)]) == 2
    assert "dup" in capsys.readouterr().err
    assert (d / "items.jsonl").read_bytes() == before
    with pytest.raises(ValueError, match="dup"):
        lab.merge(lab.read_jsonl(d / "items.jsonl"), [], [])
    assert merge_cli(d) == 2
    assert "dup" in capsys.readouterr().err
    assert not (d / "labels.jsonl").exists()


LABELS_DIR = Path(__file__).parent.parent / "evals" / "labels"


def _old_id(doc, rule, line):
    return hashlib.sha256(f"{doc}|{rule}|{line}".encode()).hexdigest()[:12]


def test_id_map_gives_every_old_id_its_new_ids_and_the_label_files_follow_it():
    from evals import scoring

    rows = lab.read_jsonl(LABELS_DIR / "id-map.jsonl")
    olds = [m["old"] for m in rows]
    assert len(olds) == len(set(olds)), "duplicate map keys"
    # Grouped by status, sorted by old id inside each group.
    statuses = [m["status"] for m in rows]
    assert statuses == ["remapped"] * 2517 + ["ambiguous"] * 20
    for status in ("remapped", "ambiguous"):
        group = [m["old"] for m in rows if m["status"] == status]
        assert group == sorted(group)
    mapped = {m["old"]: m for m in rows}
    items = lab.read_jsonl(LABELS_DIR / "items.jsonl")
    assert len({i["id"] for i in items}) == len(items)
    by_doc: dict[str, list[dict]] = {}
    for i in items:
        by_doc.setdefault(i["doc"], []).append(i)
    legacy: dict[str, list[str]] = {}
    for doc, rs in by_doc.items():
        found = [{"rule": r["rule"], "line": r["line"], "text": r["text"]} for r in rs]
        # No stored item repeats text on a line: a repeat needs a column.
        assert [r["id"] for r in rs] == scoring.finding_ids(doc, found)
        for r in rs:
            legacy.setdefault(_old_id(doc, r["rule"], r["line"]), []).append(r["id"])
    assert {o: m["new"] for o, m in mapped.items() if m["new"]} == legacy
    for m in mapped.values():
        assert m["status"] == ("remapped" if len(m["new"]) == 1 else "ambiguous")
    ambiguous = [m for m in rows if m["status"] == "ambiguous"]
    assert sum(1 for m in ambiguous if not m["new"]) == 4  # same text twice, no column
    assert sum(len(m["new"]) for m in ambiguous) == 39
    ids = {i["id"] for i in items}
    for name in ("labels", "revisions", "disputes"):
        for r in lab.read_jsonl(LABELS_DIR / f"{name}.jsonl"):
            assert r["item"] in ids
    for path in sorted((LABELS_DIR / "judgments").glob("*[!r].jsonl")):
        if path.name.endswith(".ledger.jsonl"):
            continue
        for r in lab.read_jsonl(path):
            assert r["item"] in ids or mapped[r["item"]]["status"] == "ambiguous"


ARCHIVE_SHA256 = {
    "labels": "28a3d04929cbde5a0b8fd887e1dbbd540b67eec0247d403589cf23f7ea54904f",
    "revisions": "ca311ff2170c47bfbcfd4b0122d00d130d76824dc81e220bc493f0f933d18681",
    "disputes": "5635c14c5ed7912b18764b7ba531c42a70f0c9e1f3fda72f096f5447e6be6338",
}


def test_every_pre_migration_row_is_remapped_or_archived_unchanged():
    rows = lab.read_jsonl(LABELS_DIR / "id-map.jsonl")
    ambiguous = {m["old"] for m in rows if m["status"] == "ambiguous"}
    live_ids = {i["id"] for i in lab.read_jsonl(LABELS_DIR / "items.jsonl")}
    counts = {}
    for kind, digest in ARCHIVE_SHA256.items():
        path = LABELS_DIR / "archive" / f"{kind}.jsonl"
        # Preservation: the archived bytes are the pre-migration rows, untouched.
        assert hashlib.sha256(path.read_bytes()).hexdigest() == digest
        archived = lab.read_jsonl(path)
        assert {r["item"] for r in archived} <= ambiguous  # under their OLD ids
        assert not {r["item"] for r in archived} & live_ids  # and never scored
        counts[kind] = len(archived)
    assert counts == {"labels": 48, "revisions": 48, "disputes": 4}
    # Labels and revisions were one row per item (2347 before, 48 archived).
    # Later judging added rows, and the maintainer's 120 spot-check verdicts
    # (2026-12-21) added 25 revisions; pin the live-plus-archive totals exactly.
    totals = {}
    for kind in ("labels", "revisions"):
        live = lab.read_jsonl(LABELS_DIR / f"{kind}.jsonl")
        totals[kind] = len(live) + counts[kind]
        assert {r["item"] for r in live} <= live_ids
    assert totals["labels"] == 2451
    assert totals["revisions"] == 2808


def test_duplicate_ids_are_all_named_and_judge_and_merge_refuse_cleanly(
    judge_env, tmp_path, monkeypatch, capsys
):
    names = [f"d{n:02d}" for n in range(12)]
    rows = items(*names, *names)
    with pytest.raises(ValueError) as exc:
        lab.check_unique_ids(rows)
    assert all(n in str(exc.value) for n in names)
    assert "more" not in str(exc.value)
    lab.write_jsonl(judge_env / "items.jsonl", rows)
    lab.write_jsonl(judge_env / "labels.jsonl", [{"item": "d00", "label": "tp"}])
    snapshot = {p.name: p.read_bytes() for p in judge_env.iterdir() if p.is_file()}
    asked: list[str] = []
    assert judge_cli(judge_env, tmp_path, monkeypatch, asked) == 2
    err = capsys.readouterr().err
    assert all(n in err for n in names)
    assert asked == []
    assert not (judge_env / "judgments").exists()  # no ledger, lock or judgment file
    assert merge_cli(judge_env) == 2
    err = capsys.readouterr().err
    assert all(n in err for n in names)
    assert {p.name: p.read_bytes() for p in judge_env.iterdir() if p.is_file()} == snapshot


def _labels_for(items, verdicts):
    return {
        (i["doc"], i["rule"], i["line"], i["id"]): v for i, v in zip(items, verdicts)
    }


def test_two_identical_matches_then_one_survivor_keeps_its_verdict_and_is_not_resampled():
    from evals import scoring

    both = _on_line({"text": "x", "column": 5}, {"text": "x", "column": 20})
    items = sorted(lab.sample_items(manifest(), both, per_rule=9), key=lambda i: i["column"])
    labels = _labels_for(items, ["fp", "tp"])
    survivor = _on_line({"text": "x", "column": 20})
    assert lab.sample_items(manifest(), survivor, per_rule=9, existing=items) == []
    card = scoring.score(manifest(), survivor, labels=labels, items=items, resamples=10)
    assert card["rules"][R]["precision"]["tp"] == 1
    assert card["rules"][R]["precision"]["n"] == 1
    assert card["rules"][R]["adjudicated_recall"]["rate"] == 1.0


def test_one_labelled_match_then_a_second_identical_one_only_the_original_inherits():
    from evals import scoring

    alone = _on_line({"text": "x", "column": 5})
    items = lab.sample_items(manifest(), alone, per_rule=9)
    labels = _labels_for(items, ["tp"])
    both = _on_line({"text": "x", "column": 5}, {"text": "x", "column": 20})
    new = lab.sample_items(manifest(), both, per_rule=9, existing=items)
    assert [i["column"] for i in new] == [20]
    card = scoring.score(manifest(), both, labels=labels, items=items, resamples=10)
    assert card["rules"][R]["precision"]["n"] == 1
    assert card["rules"][R]["precision"]["tp"] == 1


def test_a_column_less_item_matches_only_a_sole_finding():
    from evals import scoring

    item = {"id": "old", "doc": "h1", "rule": R, "line": 7, "text": "x"}
    sole = [{"rule": R, "line": 7, "text": "x", "column": 3}]
    assert scoring.match_items("h1", sole, [item]) == ["old"]
    twin = sole + [{"rule": R, "line": 7, "text": "x", "column": 9}]
    assert scoring.match_items("h1", twin, [item]) == [None, None]


def test_sample_refuses_a_batch_with_a_repeated_id_before_writing(
    tmp_path, monkeypatch, capsys
):
    monkeypatch.setattr(cli.lib, "load_manifest", manifest)
    res = tmp_path / "r.json"
    same = {"rule": R, "line": 7, "text": "x", "column": 5}
    res.write_text(
        json.dumps(
            {
                "schema": 1,
                "corpus": {"manifest_sha256": cli.runner.manifest_digest(manifest())},
                "documents": {"h1": {"words": 10, "findings": [same, dict(same)]}},
            }
        )
    )
    d = tmp_path / "labels"
    assert cli.main(["label", "--dir", str(d), "sample", str(res)]) == 2
    err = capsys.readouterr().err
    assert "repeats 1 item id" in err
    assert not d.exists()


# --- provider timeouts, skipped pairs and parallel workers -------------------------

import threading  # noqa: E402
import time  # noqa: E402


def provider_env(tmp_path, monkeypatch, count=1):
    monkeypatch.setattr(cli.lib, "load_manifest", manifest)
    path = tmp_path / "d.txt"
    path.write_text(DOC_TEXT)
    monkeypatch.setattr(lab.runner, "text_path", lambda doc, cache: path)
    items_ = [{**ITEM, "id": f"i{n}", "line": 5} for n in range(count)]
    d = tmp_path / "labels"
    lab.write_jsonl(d / "items.jsonl", items_)
    return d, items_


def run_judge(tmp_path, d, *extra, ceiling="99"):
    return cli.main(
        [
            "label", "--dir", str(d), "judge", "--family", "anthropic",
            "--model", "claude-test", "--provider-cmd", "ignored",
            "--rules-dir", str(tmp_path), "--max-invocations", ceiling, *extra,
        ]
    )  # fmt: skip


def test_command_asker_kills_a_provider_that_outlives_its_timeout():
    # The provider starts a grandchild that holds the pipes open, like opencode does.
    script = (
        "import subprocess, sys, time; "
        "subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)']); "
        "time.sleep(60)"
    )
    ask = lab.command_asker(shlex.join([sys.executable, "-c", script]), timeout=1)
    started = time.monotonic()
    with pytest.raises(lab.ProviderFailure) as caught:
        ask("prompt")
    assert caught.value.kind == "timeout"
    assert time.monotonic() - started < 15


def test_a_credential_exit_code_is_told_apart_from_an_exit():
    for code, kind in ((procs.CREDENTIAL_EXIT, "credential"), (1, "provider-exit")):
        script = f"import sys; sys.stderr.write('could not resolve credentials'); sys.exit({code})"
        with pytest.raises(lab.ProviderFailure) as caught:
            lab.command_asker(shlex.join([sys.executable, "-c", script]))("prompt")
        assert caught.value.kind == kind


def test_the_default_provider_timeout_outlasts_the_credential_refresh():
    from evals import opencode_model

    assert inspect.signature(lab.command_asker).parameters["timeout"].default == procs.OUTER_TIMEOUT
    parsed = cli.build_parser().parse_args(
        ["label", "judge", "--family", "f", "--model", "m", "--provider-cmd", "c",
         "--max-invocations", "1"]
    )  # fmt: skip
    assert parsed.timeout == procs.OUTER_TIMEOUT
    assert parsed.timeout > opencode_model.CREDENTIAL_WAIT + opencode_model.CREDENTIAL_TIMEOUT


def test_the_shipped_adapter_stops_judge_when_credential_refresh_is_exhausted(
    tmp_path, monkeypatch
):
    from evals import opencode_model

    d, _ = provider_env(tmp_path, monkeypatch, count=2)
    spent = []

    def short_lived(profile, parent):
        expiry = dt.datetime.now(dt.UTC) + dt.timedelta(seconds=30)
        return {"AWS_ACCESS_KEY_ID": "x"}, expiry

    monkeypatch.setattr(opencode_model, "export_credentials", short_lived)
    monkeypatch.setattr(opencode_model, "CREDENTIAL_WAIT", 0)

    def asker(command, timeout, live=None):
        def ask(prompt):
            spent.append(1)
            err = io.StringIO()
            monkeypatch.setattr(sys, "stdin", io.StringIO(prompt))
            with contextlib.redirect_stderr(err):
                code = opencode_model.main(["--model", "m", "--aws-profile", "p"])
            assert "expire" in err.getvalue()
            if code != 0:
                raise lab.ProviderFailure(
                    "credential" if code == procs.CREDENTIAL_EXIT else "provider-exit",
                    "adapter failed",
                )
            return "A"

        return ask

    monkeypatch.setattr(cli.labelling, "command_asker", asker)
    assert run_judge(tmp_path, d) == 2
    rows = lab.read_jsonl(d / "judgments" / "anthropic.jsonl")
    assert [(r["status"], r["error"]) for r in rows] == [("failed", "credential")]
    assert len(spent) == 1
    assert reservations(d, "anthropic") == 1


@pytest.mark.parametrize("bad", ["0", "-1", "nan", "inf", "x"])
def test_judge_refuses_a_timeout_that_is_not_finite_and_positive(tmp_path, bad):
    with pytest.raises(SystemExit):
        run_judge(tmp_path, tmp_path / "labels", "--timeout", bad)


@pytest.mark.parametrize("bad", ["0", "-1", "33", "x"])
def test_judge_refuses_a_worker_count_outside_the_bound(tmp_path, bad):
    with pytest.raises(SystemExit):
        run_judge(tmp_path, tmp_path / "labels", "--workers", bad)


def test_judge_passes_its_timeout_to_the_provider_command(tmp_path, monkeypatch):
    d, _ = provider_env(tmp_path, monkeypatch)
    seen = []

    def asker(command, timeout, live=None):
        seen.append(timeout)
        return lambda prompt: "A"

    monkeypatch.setattr(cli.labelling, "command_asker", asker)
    assert run_judge(tmp_path, d, "--timeout", "7.5") == 0
    assert seen == [7.5]


def test_a_pair_that_keeps_failing_is_skipped_and_the_run_continues(
    tmp_path, monkeypatch, capsys
):
    d, _ = provider_env(tmp_path, monkeypatch, count=2)
    calls = []

    def ask(prompt):
        calls.append(prompt)
        if "tp-first-marker" in prompt:
            return "A"
        raise lab.ProviderFailure("timeout", "ran past 1 s")

    # Item i0 hangs in both orders; its calls are told apart by the item id.
    def asker(command, timeout, live=None):
        def inner(prompt):
            if "i0" in prompt or ITEM["text"] not in prompt:
                pass
            return ask_by_item(prompt)

        return inner

    state = {"n": 0}

    def ask_by_item(prompt):
        state["n"] += 1
        if state["n"] <= 3:  # the first pair uses all its attempts
            raise lab.ProviderFailure("timeout", "ran past 1 s")
        return "A"

    monkeypatch.setattr(cli.labelling, "command_asker", asker)
    assert run_judge(tmp_path, d) == 0
    rows = lab.read_jsonl(d / "judgments" / "anthropic.jsonl")
    failed = [r for r in rows if r.get("status") == "failed"]
    assert len(failed) == 3
    assert all(r["error"] == "timeout" and "verdict" not in r for r in failed)
    assert len(rows) - 3 == 3  # the other three pairs were judged
    assert reservations(d, "anthropic") == 6
    assert "skipped i0 tp-first" in capsys.readouterr().err
    # A second run asks nothing about the skipped pair and nothing about finished ones.
    state["n"] = -99
    assert run_judge(tmp_path, d) == 0
    assert state["n"] == -99
    assert reservations(d, "anthropic") == 6


def test_failed_rows_count_against_attempts_across_runs(tmp_path, monkeypatch):
    d, _ = provider_env(tmp_path, monkeypatch)
    calls = []

    def asker(command, timeout, live=None):
        def ask(prompt):
            calls.append(prompt)
            raise lab.ProviderFailure("provider-exit", "exited 1")

        return ask

    monkeypatch.setattr(cli.labelling, "command_asker", asker)
    assert run_judge(tmp_path, d) == 0
    assert len(calls) == 6  # 2 orders x 3 attempts
    assert run_judge(tmp_path, d) == 0
    assert len(calls) == 6


def test_a_credential_failure_is_recorded_and_stops_the_run(tmp_path, monkeypatch):
    d, _ = provider_env(tmp_path, monkeypatch, count=2)
    calls = []

    def asker(command, timeout, live=None):
        def ask(prompt):
            calls.append(prompt)
            raise lab.ProviderFailure("credential", "could not resolve credentials")

        return ask

    monkeypatch.setattr(cli.labelling, "command_asker", asker)
    assert run_judge(tmp_path, d) == 2
    assert len(calls) == 1
    rows = lab.read_jsonl(d / "judgments" / "anthropic.jsonl")
    assert [(r["status"], r["error"]) for r in rows] == [("failed", "credential")]


def test_failed_rows_are_no_judgment_for_resume_and_merge():
    rows = [
        {**j("i", "anthropic", "tp-first", "tp"), "model": "claude-t", "prompt_version": lab.PROMPT_VERSION},
        {"item": "i", "family": "anthropic", "order": "fp-first", "model": "claude-t",
         "prompt_version": lab.PROMPT_VERSION, "status": "failed", "error": "timeout"},
    ]  # fmt: skip
    assert lab.completed(rows, "claude-t") == {("i", "tp-first")}
    usable, ignored = lab.usable_judgments(rows)
    assert [r["order"] for r in usable] == ["tp-first"]
    assert ignored == 1


def judge_direct(tmp_path, monkeypatch, ask, count, **kw):
    monkeypatch.setattr(lab.runner, "text_path", lambda doc, cache: tmp_path / "d.txt")
    (tmp_path / "d.txt").write_text(DOC_TEXT)
    items_ = [{**ITEM, "id": f"i{n}", "line": 5} for n in range(count)]
    return lab.judge_items(
        items_, ask, family="anthropic", model="claude-test",
        manifest=manifest(), notes={}, cache=tmp_path, **kw,
    )  # fmt: skip


def test_workers_run_calls_at_once_and_sink_calls_never_overlap(tmp_path, monkeypatch):
    barrier = threading.Barrier(3, timeout=10)  # passes only with 3 calls in flight
    inside = []
    overlap = []

    def sink(row):
        inside.append(1)
        overlap.append(len(inside) > 1)
        time.sleep(0.01)
        inside.pop()

    def ask(prompt):
        barrier.wait()
        return "A"

    rows = judge_direct(
        tmp_path, monkeypatch, ask, 3, workers=3, sink=sink,
        budget=lab.models.Budget(99),
    )  # fmt: skip
    assert len(rows) == 6
    assert not any(overlap)


def test_workers_never_exceed_the_ceiling_and_stop_after_the_first_hard_error(
    tmp_path, monkeypatch
):
    budget = lab.models.Budget(4)
    sunk = []
    with pytest.raises(lab.models.BudgetExceeded):
        judge_direct(
            tmp_path, monkeypatch, lambda prompt: "A", 10, workers=4,
            sink=sunk.append, budget=budget,
        )  # fmt: skip
    assert budget.spent == 4
    assert len(sunk) == 4  # every paid call was recorded

    started = []

    def boom(prompt):
        started.append(1)
        raise lab.runner.EngineError("bug")

    with pytest.raises(lab.runner.EngineError, match="bug"):
        judge_direct(tmp_path, monkeypatch, boom, 50, workers=2)
    assert len(started) <= 4  # in flight plus a small margin, not 100


class CountingLock:
    """A lock that counts the threads blocked in `acquire`."""

    def __init__(self):
        self._real = threading.Lock()
        self.waiting = 0

    def acquire(self, *args, **kw):
        self.waiting += 1
        try:
            return self._real.acquire(*args, **kw)
        finally:
            self.waiting -= 1

    def release(self):
        self._real.release()

    def __enter__(self):
        self.acquire()
        return self

    def __exit__(self, *exc):
        self.release()


def test_a_blocked_reservation_never_starts_after_a_credential_failure(
    tmp_path, monkeypatch
):
    """Worker B is blocked at the budget lock while worker A publishes the stop."""

    class Gated(lab.models.Budget):
        def __init__(self):
            super().__init__(99)
            self._lock = CountingLock()
            self.a_holds_lock = threading.Event()
            self.calls = 0

        def reserve(self, model=None, stop=None):
            self.calls += 1
            if self.calls == 2:  # worker B: go to the lock only once A holds it
                assert self.a_holds_lock.wait(10)
            return super().reserve(model, stop)

        def halt(self, stop):
            with self._lock:  # the test holds the lock, B is blocked on it
                self.a_holds_lock.set()
                deadline = time.monotonic() + 10
                while self._lock.waiting < 1:
                    assert time.monotonic() < deadline
                    time.sleep(0.001)
                stop.set()  # publish stop, then release B by leaving the lock

    budget = Gated()
    starts = []

    def ask(prompt):
        starts.append(prompt)
        raise lab.ProviderFailure("credential", "no credentials")

    with pytest.raises(lab.ProviderFailure):
        judge_direct(tmp_path, monkeypatch, ask, 2, workers=2, budget=budget)
    assert len(starts) == 1
    assert budget.spent == 1


def test_an_interrupt_stops_retries_and_resume_repeats_no_charged_call(
    tmp_path, monkeypatch
):
    live = procs.LiveGroups()
    ledger = tmp_path / "ledger.jsonl"
    sunk = []
    second_attempt = threading.Event()
    asks = []

    def ask(prompt):
        asks.append(1)
        if len(asks) == 1:
            raise lab.ProviderFailure("provider-exit", "exited 1")
        second_attempt.set()  # the interrupt may only arrive from inside attempt two
        assert live.cancelled.wait(10)  # the second attempt dies with the interrupt
        raise lab.ProviderFailure("provider-exit", "killed")

    def sink(row):
        sunk.append(row)

    real_wait = lab.wait

    def interrupting_wait(futures, **kw):
        assert second_attempt.wait(10)
        raise KeyboardInterrupt

    monkeypatch.setattr(lab, "wait", interrupting_wait)
    with lab.models.Budget(99, ledger) as budget:
        with pytest.raises(KeyboardInterrupt):
            judge_direct(
                tmp_path, monkeypatch, ask, 1, workers=1, sink=sink, budget=budget,
                live=live,
            )  # fmt: skip
        assert budget.spent == len(sunk)  # every charged attempt was recorded first
    assert len(asks) == 2  # no third attempt after the interrupt

    monkeypatch.setattr(lab, "wait", real_wait)
    resumed = []
    with lab.models.Budget(99, ledger) as budget:
        judge_direct(
            tmp_path, monkeypatch, lambda p: resumed.append(1) or "A", 1, workers=1,
            sink=sunk.append, budget=budget,
            failed=lab.failed_attempts(sunk, "claude-test"),
            done=lab.completed(sunk, "claude-test"),
        )  # fmt: skip
        assert budget.spent == 2 + 2
    failed = lab.failed_attempts(sunk, "claude-test")
    assert max(failed.values()) == 2 and len(resumed) == 2


def test_live_groups_cancel_kills_a_provider_call_in_flight():
    live = procs.LiveGroups()
    ask = lab.command_asker(shlex.join(["sleep", "60"]), timeout=60, live=live)
    threading.Timer(0.5, live.cancel).start()
    started = time.monotonic()
    with pytest.raises(lab.ProviderFailure):
        ask("prompt")
    assert time.monotonic() - started < 15


def test_a_replacement_model_with_only_failures_leaves_no_stale_verdicts():
    base = {"family": "anthropic", "prompt_version": lab.PROMPT_VERSION}
    rows = [
        {**j("i", "anthropic", "tp-first", "tp"), **base, "model": "claude-old"},
        {**j("i", "anthropic", "fp-first", "tp"), **base, "model": "claude-old"},
        {"item": "i", "order": "tp-first", "model": "claude-new", "status": "failed",
         "error": "timeout", **base},
    ]  # fmt: skip
    usable, ignored = lab.usable_judgments(rows)
    assert usable == []
    assert ignored == 3


def test_a_failed_row_write_halts_the_run_before_another_call_starts(
    tmp_path, monkeypatch
):
    starts = []

    def ask(prompt):
        starts.append(prompt)
        raise lab.ProviderFailure("provider-exit", "exited 1")

    def unwritable(row):
        raise OSError("disk full")

    with pytest.raises(OSError, match="disk full"):
        judge_direct(
            tmp_path, monkeypatch, ask, 3, workers=1, sink=unwritable,
            budget=lab.models.Budget(99),
        )  # fmt: skip
    assert len(starts) == 1


def test_undecodable_provider_output_is_a_failed_attempt_with_no_verdict(
    tmp_path, monkeypatch
):
    script = "import sys; sys.stdout.buffer.write(bytes([255, 254]))"
    ask = lab.command_asker(shlex.join([sys.executable, "-c", script]))
    with pytest.raises(lab.ProviderFailure) as caught:
        ask("prompt")
    assert caught.value.kind == "provider-exit"
    rows = judge_direct(tmp_path, monkeypatch, ask, 1)
    assert rows and all(r.get("status") == "failed" and "verdict" not in r for r in rows)
    assert len(rows) == 2 * lab.MAX_ATTEMPTS


def test_a_credential_export_timeout_reaches_judge_as_a_credential_failure(
    tmp_path, monkeypatch
):
    """The shipped adapter exits with `CREDENTIAL_EXIT` when `aws` hangs."""
    bindir = tmp_path / "bin"
    bindir.mkdir()
    aws = bindir / "aws"
    aws.write_text("#!/bin/sh\nsleep 60\n")
    aws.chmod(0o755)
    monkeypatch.setenv("PATH", f"{bindir}:{os.environ['PATH']}")
    monkeypatch.setenv("PYTHONPATH", str(Path(__file__).resolve().parents[1]))
    cmd = shlex.join(
        [sys.executable, "-c",
         "from evals import opencode_model as m; m.CREDENTIAL_TIMEOUT = 1; "
         "m.CREDENTIAL_RETRY_DELAYS = (); "
         "raise SystemExit(m.main(['--model', 'm', '--aws-profile', 'p']))"]
    )  # fmt: skip
    with pytest.raises(lab.ProviderFailure) as caught:
        lab.command_asker(cmd, timeout=60)("prompt")
    assert caught.value.kind == "credential"


def test_a_missing_later_cache_document_does_not_block_earlier_items(tmp_path):
    first = tmp_path / "ok.txt"
    first.write_text(DOC_TEXT)
    man = {"documents": [{**manifest()["documents"][0], "id": "h1"},
                         {**manifest()["documents"][0], "id": "h2"}]}  # fmt: skip
    items_ = [{**ITEM, "id": "a", "doc": "h1"}, {**ITEM, "id": "b", "doc": "h2"}]
    real = lab.runner.text_path
    lab.runner.text_path = lambda doc, cache: first if doc["id"] == "h1" else tmp_path / "gone.txt"
    sunk = []
    try:
        with pytest.raises(FileNotFoundError):
            lab.judge_items(
                items_, lambda prompt: "A", family="anthropic", model="claude-test",
                manifest=man, notes={}, cache=tmp_path, sink=sunk.append,
            )  # fmt: skip
    finally:
        lab.runner.text_path = real
    assert [(r["item"], r["order"]) for r in sunk] == [("a", "tp-first"), ("a", "fp-first")]


def test_a_closed_stderr_cannot_hide_a_credential_failure(tmp_path, monkeypatch):
    calls = []

    def ask(prompt):
        calls.append(prompt)
        raise lab.ProviderFailure("credential", "no credentials")

    closed = io.StringIO()
    closed.close()
    monkeypatch.setattr(lab.sys, "stderr", closed)
    sunk = []
    with pytest.raises(lab.ProviderFailure):
        judge_direct(tmp_path, monkeypatch, ask, 2, sink=sunk.append)
    assert len(calls) == 1
    assert [(r["status"], r["error"]) for r in sunk] == [("failed", "credential")]


BAD_STDERR = "import sys; sys.stderr.buffer.write(b'bad \\xff\\xfe bytes'); "


def test_malformed_stderr_keeps_the_credential_exit_status():
    script = BAD_STDERR + f"sys.exit({procs.CREDENTIAL_EXIT})"
    with pytest.raises(lab.ProviderFailure) as caught:
        lab.command_asker(shlex.join([sys.executable, "-c", script]))("prompt")
    assert caught.value.kind == "credential"


def test_malformed_stdout_is_a_retryable_provider_failure():
    script = "import sys; sys.stdout.buffer.write(b'\\xff')"
    with pytest.raises(lab.ProviderFailure) as caught:
        lab.command_asker(shlex.join([sys.executable, "-c", script]))("prompt")
    assert caught.value.kind == "provider-exit"


# --- label resample: the nine items the id migration could not map ---------------

ADR_DOC = "adrs.adr-madr.docs-decisions-0010-support-categories-md.3047de"
LOST_TARGETS = {  # old id: (doc, rule, line, items, text), from the pre-migration items
    "51e9411e5bac": (ADR_DOC, "core:docs-discipline.internal-refs", 13, 2, "ADRs"),
    "8fdb51a99584": (
        "code-comments.tokio-rs-tokio.tokio-src-runtime-task-join-rs-97.5c83e7",
        "core:prose-format.emoji-heading",
        42,
        2,
        "\u266b",
    ),
    "ae289411f036": (ADR_DOC, "core:docs-discipline.internal-refs", 9, 3, "ADRs"),
    "efb026517ae4": (
        "twin.mistral.product.fastapi-fastapi.docs-en-docs-advanced-nosql-databases-md.385980",
        "core:prose-inclusive.exclusive",
        5,
        2,
        "master",
    ),
}
LOST_TEXT = {old: t[4] for old, t in LOST_TARGETS.items()}


def _resample_env(tmp_path, monkeypatch, *, columns=True, skip=(), texts=None):
    """A copy of the real labels plus a report that repeats each lost text."""
    import shutil

    labels = tmp_path / "labels"
    shutil.copytree(LABELS_DIR, labels)
    lost = lab.lost_old_ids(labels)
    assert lost == LOST_TARGETS
    docs: dict[str, list[dict]] = {}
    for old, (doc, rule, line, count, _) in LOST_TARGETS.items():
        if old in skip:
            continue
        for n in range(count):
            found = {"rule": rule, "line": line, "text": (texts or LOST_TEXT)[old]}
            if columns:
                found["column"] = 5 + 20 * n
            docs.setdefault(doc, []).append(found)
        # A finding of other text on the line was remapped once and is not a repeat.
        docs[doc].append({"rule": rule, "line": line, "text": "other", "column": 1})
    real = cli.lib.load_manifest()
    res = tmp_path / "report.json"
    res.write_text(
        json.dumps(
            {
                "schema": 1,
                "corpus": {"manifest_sha256": cli.runner.manifest_digest(real)},
                "documents": {d: {"words": 10, "findings": f} for d, f in docs.items()},
            }
        )
    )
    return labels, res, lost


def _resample(labels, res, *extra):
    return cli.main(["label", "--dir", str(labels), "resample", str(res), *extra])


def test_resample_restores_all_nine_lost_items_with_columns(tmp_path, monkeypatch):
    labels, res, lost = _resample_env(tmp_path, monkeypatch)
    assert sum(t[3] for t in lost.values()) == 9
    before = lab.read_jsonl(labels / "items.jsonl")
    assert _resample(labels, res) == 0
    items = lab.read_jsonl(labels / "items.jsonl")
    assert items[: len(before)] == before
    added = items[len(before) :]
    assert len(added) == 9
    assert {i["origin"] for i in added} == {"human", "model-twin"}  # twins included
    assert all(isinstance(i["column"], int) and i["text"] != "other" for i in added)
    assert len({i["id"] for i in items}) == len(items)
    recorded = {r["old"]: r["new"] for r in lab.read_jsonl(labels / "resampled.jsonl")}
    assert set(recorded) == set(lost)
    assert sorted(i for ids in recorded.values() for i in ids) == sorted(
        i["id"] for i in added
    )
    assert all(len(recorded[o]) == LOST_TARGETS[o][3] for o in LOST_TARGETS)
    for o, (doc, rule, line, count, text) in LOST_TARGETS.items():  # exact membership
        assert sorted(recorded[o]) == sorted(
            cli.scoring.item_id(doc, rule, line, text, 5 + 20 * n) for n in range(count)
        )
        members = [i for i in added if (i["doc"], i["line"], i["text"]) == (doc, line, text)]
        assert sorted(i["id"] for i in members) == sorted(recorded[o])
    for o, ids in recorded.items():  # the archived labels stay under the old ids
        assert not set(ids) & {r["item"] for r in lab.read_jsonl(labels / "archive" / "labels.jsonl")}
        assert o in {r["item"] for r in lab.read_jsonl(labels / "archive" / "labels.jsonl")}
    # Judging then labels them as ordinary pending items, and a rerun adds nothing.
    assert _resample(labels, res) == 0
    assert lab.read_jsonl(labels / "items.jsonl") == items


def test_resample_dry_run_writes_nothing(tmp_path, monkeypatch, capsys):
    labels, res, _ = _resample_env(tmp_path, monkeypatch)
    snap = {p.name: p.read_bytes() for p in labels.iterdir() if p.is_file()}
    assert _resample(labels, res, "--dry-run") == 0
    assert "9 new items for 4 old ids" in capsys.readouterr().out
    assert {p.name: p.read_bytes() for p in labels.iterdir() if p.is_file()} == snap


def test_resample_refuses_a_report_without_columns_and_writes_nothing(
    tmp_path, monkeypatch, capsys
):
    labels, res, _ = _resample_env(tmp_path, monkeypatch, columns=False)
    snap = {p.name: p.read_bytes() for p in labels.iterdir() if p.is_file()}
    assert _resample(labels, res) == 2
    assert "no column" in capsys.readouterr().err
    assert {p.name: p.read_bytes() for p in labels.iterdir() if p.is_file()} == snap


def test_resample_refuses_a_report_that_lacks_one_of_the_findings(
    tmp_path, monkeypatch, capsys
):
    labels, res, _ = _resample_env(tmp_path, monkeypatch)
    data = json.loads(res.read_text())
    doc = next(iter(data["documents"]))
    findings = data["documents"][doc]["findings"]
    findings.remove(next(f for f in findings if f["text"] != "other"))
    res.write_text(json.dumps(data))
    assert _resample(labels, res) == 2
    assert "the labels held" in capsys.readouterr().err
    assert not (labels / "resampled.jsonl").exists()


def _snap(d):
    return {p.relative_to(d): p.read_bytes() for p in d.rglob("*") if p.is_file()}


def test_resample_count_mismatch_leaves_items_unchanged(tmp_path, monkeypatch):
    labels, res, _ = _resample_env(tmp_path, monkeypatch)
    data = json.loads(res.read_text())
    doc = next(iter(data["documents"]))
    findings = data["documents"][doc]["findings"]
    findings.remove(next(f for f in findings if f["text"] != "other"))
    res.write_text(json.dumps(data))
    snap = _snap(labels)
    assert _resample(labels, res) == 2
    assert _snap(labels) == snap


def test_resample_ignores_replacement_text_with_the_same_count(
    tmp_path, monkeypatch, capsys
):
    other = {old: "replaced" for old in LOST_TEXT}
    labels, res, _ = _resample_env(tmp_path, monkeypatch, texts=other)
    snap = _snap(labels)
    assert _resample(labels, res) == 2
    assert "the labels held" in capsys.readouterr().err
    assert _snap(labels) == snap


def test_resample_refuses_repeats_at_one_column_and_writes_nothing(
    tmp_path, monkeypatch, capsys
):
    labels, res, _ = _resample_env(tmp_path, monkeypatch)
    data = json.loads(res.read_text())
    for d in data["documents"].values():
        for f in d["findings"]:
            if f["text"] != "other":
                f["column"] = 7
    res.write_text(json.dumps(data))
    snap = _snap(labels)
    assert _resample(labels, res) == 2
    assert "repeats" in capsys.readouterr().err
    assert _snap(labels) == snap


def test_resample_with_the_wrong_dir_exits_2_and_writes_nothing(
    tmp_path, monkeypatch
):
    _, res, _ = _resample_env(tmp_path, monkeypatch)
    wrong = tmp_path / "wrong"
    wrong.mkdir()
    assert _resample(wrong, res) == 2
    assert list(wrong.iterdir()) == []


def test_resample_refuses_an_id_without_archive_metadata(tmp_path, monkeypatch):
    labels, res, _ = _resample_env(tmp_path, monkeypatch)
    rows = [
        r
        for r in lab.read_jsonl(labels / "archive" / "labels.jsonl")
        if r["item"] != "51e9411e5bac"
    ]
    lab.write_jsonl(labels / "archive" / "labels.jsonl", rows)
    snap = _snap(labels)
    assert _resample(labels, res) == 2
    assert _snap(labels) == snap


def test_resample_rerun_writes_nothing_and_refuses_a_remap(tmp_path, monkeypatch):
    labels, res, _ = _resample_env(tmp_path, monkeypatch)
    assert _resample(labels, res) == 0
    done = _snap(labels)
    stamps = {p: (labels / p).stat().st_mtime_ns for p in done}
    assert _resample(labels, res) == 0
    assert _snap(labels) == done
    assert {p: (labels / p).stat().st_mtime_ns for p in done} == stamps
    rows = lab.read_jsonl(labels / "resampled.jsonl")
    rows[0]["new"] = ["000000000000", *rows[0]["new"][1:]]
    lab.write_jsonl(labels / "resampled.jsonl", rows)
    bad = _snap(labels)
    assert _resample(labels, res) == 2
    assert _snap(labels) == bad


def test_resample_failure_between_renames_changes_neither_file(
    tmp_path, monkeypatch, capsys
):
    labels, res, _ = _resample_env(tmp_path, monkeypatch)
    snap = _snap(labels)
    real = cli.labelling.write_jsonl

    def boom(path, rows):
        if path.name.startswith("resampled"):
            raise OSError("disk full")
        real(path, rows)

    monkeypatch.setattr(cli.labelling, "write_jsonl", boom)
    with pytest.raises(OSError):
        _resample(labels, res)
    assert _snap(labels) == snap
    assert "new items" not in capsys.readouterr().out


def test_resample_failure_at_the_second_rename_restores_both_files(
    tmp_path, monkeypatch
):
    labels, res, _ = _resample_env(tmp_path, monkeypatch)
    snap = _snap(labels)
    real = cli.os.replace

    def boom(src, dst):
        if Path(dst).name == "resampled.jsonl":
            raise OSError("rename failed")
        real(src, dst)

    monkeypatch.setattr(cli.os, "replace", boom)
    with pytest.raises(OSError):
        _resample(labels, res)
    assert _snap(labels) == snap  # items.jsonl restored, no resampled.jsonl, no temporaries
    monkeypatch.setattr(cli.os, "replace", real)
    assert _resample(labels, res) == 0
    assert len(lab.read_jsonl(labels / "resampled.jsonl")) == 4


def _plant_sidecars(labels):
    planted = {}
    for name in ("items.jsonl.bak", "items.jsonl.tmp", "resampled.jsonl.bak", "resampled.jsonl.tmp"):
        (labels / name).write_bytes(b"operator data " + name.encode())
        planted[name] = (labels / name).read_bytes()
    return planted


def _assert_sidecars(labels, planted):
    for name, data in planted.items():
        assert (labels / name).read_bytes() == data


def test_resample_keeps_preexisting_bak_and_tmp_sidecars_on_success(tmp_path, monkeypatch):
    labels, res, _ = _resample_env(tmp_path, monkeypatch)
    planted = _plant_sidecars(labels)
    assert _resample(labels, res) == 0
    _assert_sidecars(labels, planted)
    assert len(lab.read_jsonl(labels / "resampled.jsonl")) == 4
    assert {p.name for p in labels.iterdir() if p.is_file()} >= set(planted)


def test_resample_keeps_preexisting_sidecars_when_the_second_rename_fails(tmp_path, monkeypatch):
    labels, res, _ = _resample_env(tmp_path, monkeypatch)
    planted = _plant_sidecars(labels)
    snap = _snap(labels)
    real = cli.os.replace

    def boom(src, dst):
        if Path(dst).name == "resampled.jsonl":
            raise OSError("rename failed")
        real(src, dst)

    monkeypatch.setattr(cli.os, "replace", boom)
    with pytest.raises(OSError):
        _resample(labels, res)
    _assert_sidecars(labels, planted)
    assert _snap(labels) == snap


@pytest.mark.parametrize(
    "new",
    [["abc", None], [1, 2], "abc", None, [["a"]]],
)
@pytest.mark.parametrize("extra", [(), ("--dry-run",)])
def test_resample_refuses_a_recorded_row_with_non_string_ids(tmp_path, monkeypatch, new, extra):
    labels, res, _ = _resample_env(tmp_path, monkeypatch)
    assert _resample(labels, res) == 0
    rows = lab.read_jsonl(labels / "resampled.jsonl")
    rows[0]["new"] = new
    lab.write_jsonl(labels / "resampled.jsonl", rows)
    bad = _snap(labels)
    assert _resample(labels, res, *extra) == 2
    assert _snap(labels) == bad


def test_resample_refuses_a_recorded_row_with_an_unhashable_old_id(tmp_path, monkeypatch):
    labels, res, _ = _resample_env(tmp_path, monkeypatch)
    assert _resample(labels, res) == 0
    rows = lab.read_jsonl(labels / "resampled.jsonl")
    rows[0]["old"] = ["x"]
    lab.write_jsonl(labels / "resampled.jsonl", rows)
    bad = _snap(labels)
    assert _resample(labels, res) == 2
    assert _snap(labels) == bad


def test_resample_reordered_report_leaves_both_files_untouched(tmp_path, monkeypatch):
    labels, res, _ = _resample_env(tmp_path, monkeypatch)
    assert _resample(labels, res) == 0
    done = _snap(labels)
    stamps = {p: (labels / p).stat().st_mtime_ns for p in done}
    data = json.loads(res.read_text())
    for d in data["documents"].values():
        d["findings"].reverse()
    res.write_text(json.dumps(data))
    rows = lab.read_jsonl(labels / "resampled.jsonl")
    lab.write_jsonl(labels / "resampled.jsonl", [dict(r, new=r["new"][::-1]) for r in rows[::-1]])
    before = _snap(labels)
    stamps = {p: (labels / p).stat().st_mtime_ns for p in before}
    assert _resample(labels, res) == 0
    assert _snap(labels) == before
    assert {p: (labels / p).stat().st_mtime_ns for p in before} == stamps


def test_resample_keeps_an_occurrence_stored_under_its_singleton_id(
    tmp_path, monkeypatch
):
    labels, res, lost = _resample_env(tmp_path, monkeypatch)
    old, (doc, rule, line, count, text) = next(iter(lost.items()))
    single = cli.scoring.item_id(doc, rule, line, text)
    stored = {
        "id": single, "doc": doc, "rule": rule, "line": line, "text": text,
        "column": 5, "genre": "g", "origin": "human", "split": "dev",
    }
    items = lab.read_jsonl(labels / "items.jsonl")
    lab.write_jsonl(labels / "items.jsonl", [*items, stored])
    assert _resample(labels, res) == 0
    after = lab.read_jsonl(labels / "items.jsonl")
    assert after.count(stored) == 1
    same = [i for i in after if (i["doc"], i["line"], i["text"]) == (doc, line, text)]
    assert len(same) == count  # the stored one counts; no column-qualified twin at column 5
    assert not [i for i in same if i["id"] != single and i.get("column") == 5]
    recorded = {r["old"]: r["new"] for r in lab.read_jsonl(labels / "resampled.jsonl")}
    assert single in recorded[old] and len(recorded[old]) == count
    # Its verdict stays attached: the scorer joins the column-5 finding to the stored id.
    findings = [
        {"rule": rule, "line": line, "text": text, "column": 5 + 20 * n}
        for n in range(count)
    ]
    assert cli.scoring.match_items(doc, findings, after)[0] == single


def _asker(script, timeout=60):
    return lab.command_asker(shlex.join([sys.executable, "-c", script]), timeout)


USAGE_ERR = "sys.stderr.write('slopvac-usage {\"input\": 7, \"output\": 2}\\n'); sys.stderr.flush(); "


def test_malformed_stdout_with_the_credential_exit_is_a_credential_failure():
    script = "import sys; sys.stdout.buffer.write(b'\\xff'); " + f"sys.exit({procs.CREDENTIAL_EXIT})"
    with pytest.raises(lab.ProviderFailure) as caught:
        _asker(script)("prompt")
    assert caught.value.kind == "credential"


def test_malformed_stdout_with_credential_exit_stops_judge_after_one_call(
    tmp_path, monkeypatch
):
    script = "import sys; sys.stdout.buffer.write(b'\\xff'); " + f"sys.exit({procs.CREDENTIAL_EXIT})"
    ask = _asker(script)
    calls = []

    def counted(prompt):
        calls.append(prompt)
        return ask(prompt)

    budget = lab.models.Budget(99)
    with pytest.raises(lab.ProviderFailure) as caught:
        judge_direct(tmp_path, monkeypatch, counted, 2, budget=budget)
    assert caught.value.kind == "credential"
    assert len(calls) == 1
    assert budget.spent == 1


def test_a_timeout_keeps_the_usage_the_command_flushed():
    script = "import sys, time; " + USAGE_ERR + "time.sleep(60)"
    with pytest.raises(lab.ProviderFailure) as caught:
        _asker(script, timeout=1)("prompt")
    assert caught.value.kind == "timeout"
    assert caught.value.usage == {"input": 7, "output": 2}


def test_a_decode_failure_keeps_the_usage_the_command_reported():
    script = "import sys; " + USAGE_ERR + "sys.stdout.buffer.write(b'\\xff')"
    with pytest.raises(lab.ProviderFailure) as caught:
        _asker(script)("prompt")
    assert caught.value.usage == {"input": 7, "output": 2}


@pytest.mark.parametrize(
    "script",
    [
        "import sys, time; " + USAGE_ERR + "time.sleep(60)",
        "import sys; " + USAGE_ERR + "sys.stdout.buffer.write(b'\\xff')",
    ],
    ids=["timeout", "decode"],
)
def test_the_ledger_finish_records_usage_for_both_failure_paths(
    tmp_path, monkeypatch, script
):
    ledger = tmp_path / "ledger.jsonl"
    budget = lab.models.Budget(99, ledger)
    judge_direct(tmp_path, monkeypatch, _asker(script, timeout=1), 1, budget=budget)
    finishes = [
        json.loads(line)
        for line in ledger.read_text().splitlines()
        if '"finish"' in line
    ]
    assert finishes and all(
        e["status"] == "failed" and e["usage"] == {"input": 7, "output": 2}
        for e in finishes
    )


def test_admission_is_closed_while_the_credential_checkpoint_is_written(
    tmp_path, monkeypatch
):
    seen_stop = []

    class Spy(lab.models.Budget):
        def reserve(self, model=None, stop=None):
            seen_stop.append(stop)
            return super().reserve(model, stop)

    budget = Spy(99)
    outcome = []

    def sink(row):
        # The failed row is being written: another worker must not get in.
        def other_worker():
            try:
                budget.reserve("claude-test", seen_stop[0])
                outcome.append("admitted")
            except lab.models.Stopped:
                outcome.append("stopped")

        thread = threading.Thread(target=other_worker)
        thread.start()
        thread.join(10)

    def ask(prompt):
        raise lab.ProviderFailure("credential", "no credentials")

    with pytest.raises(lab.ProviderFailure):
        judge_direct(tmp_path, monkeypatch, ask, 2, sink=sink, budget=budget)
    assert outcome == ["stopped"]


@pytest.mark.parametrize("empty", ["", ",", " , "])
def test_an_explicitly_empty_primary_is_refused_not_defaulted(tmp_path, capsys, empty):
    d = tmp_path / "labels"
    lab.write_jsonl(d / "items.jsonl", items("a"))
    write_judgments(d, "anthropic", "claude-test", ["a"])
    write_judgments(d, "openai", "gpt-5", ["a"])
    assert merge_cli(d, "--primary", empty) == 2  # was 0: the default pair was used
    assert "two primary families, not 0" in capsys.readouterr().err
    assert not (d / "labels.jsonl").exists()
    assert merge_cli(d) == 0  # the option absent still selects the default pair


def test_the_readme_labels_example_merges_before_it_scores():
    readme = (cli.lib.EVALS_DIR / "README.md").read_text()
    example = next(
        b.split("```")[0] for b in readme.split("```sh") if "label sample results.json" in b
    ).splitlines()
    last_merge = max(i for i, line in enumerate(example) if "label merge" in line)
    last_human = max(
        i for i, line in enumerate(example) if "label resolve" in line or "import-worksheet" in line
    )
    (score,) = (i for i, line in enumerate(example) if line.startswith("python -m evals score"))
    assert last_human < last_merge < score


def test_primary_help_names_the_real_default(capsys):
    with pytest.raises(SystemExit):
        cli.main(["label", "merge", "--help"])
    out = " ".join(capsys.readouterr().out.split())
    assert "(default: anthropic,openai)" in out
    assert "every judged family" not in out
