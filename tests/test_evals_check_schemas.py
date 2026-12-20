"""`evals check` refuses a malformed input artifact against its schema file before it compares."""

from __future__ import annotations

import json
from pathlib import Path

import pytest
from jsonschema import Draft202012Validator

from evals import check as ck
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
