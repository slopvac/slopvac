"""The text of every shipped rule: `what`, `why` and the finding message hold no semicolon.

Rule 32 of the house style bans semicolons. The rule data is the category files: the core
plugin's and the validation plugins'. A message that held one when the check landed sits in
`fixtures/semicolon-messages.txt` until the bulk rule-text PR rewrites it.
"""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import pytest

ROOT = Path(__file__).resolve().parents[2]
CORE = ROOT / "crates" / "slopvac-plugin-loader" / "core" / "categories"
PLUGINS = ROOT / "examples" / "validation-plugins"
FROZEN = Path(__file__).resolve().parent / "fixtures" / "semicolon-messages.txt"


def _category_files() -> list[tuple[str, Path]]:
    core = [("core", path) for path in sorted(CORE.glob("*.json"))]
    plugins = [
        (path.parents[1].name, path) for path in sorted(PLUGINS.glob("*/*/categories/*.json"))
    ]
    return core + plugins


def _rules() -> list[tuple[str, dict[str, Any]]]:
    rules = []
    for plugin, path in _category_files():
        category = json.loads(path.read_text(encoding="utf-8"))
        rules += [(f"{plugin}:{category['id']}.{r['id']}", r) for r in category["rules"]]
    return rules


def _frozen() -> list[str]:
    lines = FROZEN.read_text(encoding="utf-8").splitlines()
    return [line for line in lines if line and not line.startswith("#")]


def test_the_rule_data_is_found() -> None:
    ids = [rule_id for rule_id, _ in _rules()]
    assert len(ids) > 200
    assert any(not i.startswith("core:") for i in ids)


@pytest.mark.parametrize("field", ["what", "why"])
def test_no_what_or_why_holds_a_semicolon(field: str) -> None:
    offenders = [rule_id for rule_id, rule in _rules() if ";" in rule.get(field, "")]
    assert offenders == []


def test_no_judgement_rule_says_what_it_flags() -> None:
    # A judgement rule produces no finding, so its `what` says what the reviewer checks.
    offenders = [
        rule_id
        for rule_id, rule in _rules()
        if rule["match"]["kind"] == "judgement" and rule.get("what", "").startswith("Flags")
    ]
    assert offenders == []


def test_no_finding_message_outside_the_frozen_list_holds_a_semicolon() -> None:
    offenders = {rule_id for rule_id, rule in _rules() if ";" in rule["message"]}
    assert sorted(offenders - set(_frozen())) == []


def test_every_frozen_message_still_holds_a_semicolon() -> None:
    # A fixed message leaves the list, so the list only shrinks.
    offenders = {rule_id for rule_id, rule in _rules() if ";" in rule["message"]}
    assert sorted(set(_frozen()) - offenders) == []


def test_the_frozen_list_is_sorted_and_unique() -> None:
    frozen = _frozen()
    assert frozen == sorted(set(frozen))
