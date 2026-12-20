"""`evals check` refuses a malformed input artifact against its schema file before it compares."""

from __future__ import annotations

import json
from collections.abc import Callable
from pathlib import Path

import pytest
from jsonschema import Draft202012Validator

from evals import check as ck
from evals import gate
from tests.test_evals_check import setup  # noqa: F401  (the fixture)

SCHEMAS = Path(ck.__file__).resolve().parent / "schemas"


@pytest.mark.parametrize("name", ["baseline", "labels", "results"])
def test_each_schema_file_is_a_valid_schema(name: str) -> None:
    Draft202012Validator.check_schema(json.loads((SCHEMAS / f"{name}.schema.json").read_text("utf-8")))


def _empty_rules(data: dict) -> None:
    for split in data["splits"].values():
        for rule in split["rules"]:
            split["rules"][rule] = {}


def _bad_count(data: dict) -> None:
    for split in data["splits"].values():
        for entry in split["rules"].values():
            entry["recall"] = {"hits": "3", "n": 4}


@pytest.mark.parametrize("change", [_empty_rules, _bad_count])
def test_check_refuses_a_baseline_rule_entry_that_breaks_the_schema(setup, capsys, change) -> None:  # noqa: F811
    setup.env.edit(setup.env.baseline_path, change)
    assert setup() == 2
    err = capsys.readouterr().err
    assert "EvidenceError" in err and "baseline schema" in err


def test_check_refuses_a_label_row_with_an_item_that_is_not_a_string(setup, capsys) -> None:  # noqa: F811
    row = json.loads(setup.env.labels.read_text())
    row["item"] = 7
    setup.env.labels.write_text(json.dumps(row) + "\n")
    assert setup() == 2
    assert "labels schema" in capsys.readouterr().err


@pytest.mark.parametrize(
    "change",
    [
        lambda d: d["documents"]["h1"].pop("words"),
        lambda d: d["batches"][0].update(exit=3),
        lambda d: d["batches"][0].update(notices=[{"code": "c", "level": "info", "document": 5}]),
    ],
)
def test_the_results_schema_rejects_a_malformed_results_file(setup, change) -> None:  # noqa: F811
    data = json.loads(setup.env.results_path.read_text())
    ck._schema_check(data, "results", "ok")
    change(data)
    with pytest.raises(ck.EvidenceError, match="results schema"):
        ck._schema_check(data, "results", "bad")


@pytest.mark.parametrize("which", ["results_path", "previous_path"])
def test_check_refuses_a_results_file_with_a_schema_only_violation(setup, capsys, which) -> None:  # noqa: F811
    path = getattr(setup.env, which)
    # The field checks do not read `staging`; only the schema bounds the extractor version.
    setup.env.edit(path, lambda d: d.update(staging={"ui_strings_extractor": -1}))
    assert setup() == 2
    err = capsys.readouterr().err
    assert path.name in err and "staging.ui_strings_extractor" in err and "results schema" in err


@pytest.mark.parametrize("which", ["results_path", "previous_path"])
def test_check_refuses_a_results_corpus_that_is_not_an_object(setup, capsys, which) -> None:  # noqa: F811
    path = getattr(setup.env, which)
    setup.env.edit(path, lambda d: d.update(corpus="bad"))
    assert setup() == 2
    err = capsys.readouterr().err
    assert path.name in err and "field corpus" in err


def test_check_refuses_a_baseline_staging_that_is_not_an_object(setup, capsys) -> None:  # noqa: F811
    setup.env.edit(setup.env.baseline_path, lambda d: d.update(staging="bad"))
    assert setup() == 2
    err = capsys.readouterr().err
    assert "baseline.json" in err and "field staging" in err


def _set_count(split: str | None, metric: str, count: dict) -> Callable[[dict], None]:
    """Set `metric` on every rule of `split`, or of every split when `split` is None."""

    def change(data: dict) -> None:
        for name, entry in data["splits"].items():
            if split in (None, name):
                for rule in entry["rules"].values():
                    rule[metric] = count

    return change


@pytest.mark.parametrize("split", gate.SPLITS)
@pytest.mark.parametrize("metric", ["recall", "control_fpr", "precision"])
def test_check_refuses_a_baseline_count_with_more_hits_than_n(setup, capsys, split, metric) -> None:  # noqa: F811
    setup.env.edit(setup.env.baseline_path, _set_count(split, metric, {"hits": 1, "n": 0}))
    assert setup() == 2
    err = capsys.readouterr().err
    assert "baseline.json" in err and f"field splits.{split}.rules." in err
    assert f".{metric} has hits 1 above n 0" in err


@pytest.mark.parametrize("metric", ["recall", "control_fpr", "precision"])
def test_check_accepts_a_baseline_count_of_zero_over_zero(setup, capsys, metric) -> None:  # noqa: F811
    setup.env.edit(setup.env.baseline_path, _set_count(None, metric, {"hits": 0, "n": 0}))
    setup()
    err = capsys.readouterr().err
    assert "above n" not in err and "breaks the baseline schema" not in err
