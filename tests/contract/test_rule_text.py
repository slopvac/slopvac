"""The text of every shipped rule: `what`, `why` and the finding message hold no semicolon.

Rule 32 of the house style bans semicolons. `scripts/ci/check_rule_text.py` holds the check,
and the `rule-text` prek hook runs it at commit time and in CI. A message that held one when
the check landed sits in `fixtures/semicolon-messages.txt` until the bulk rule-text PR
rewrites it. The list only shrinks: it stays within `INITIAL` and within the list at the base.
"""

from __future__ import annotations

import hashlib
import json
import sys
from functools import cache
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "ci"))

import check_rule_text as gate  # noqa: E402

# The sha256 of the 37 ids of `INITIAL`, sorted and joined by newlines, when the list landed.
INITIAL_DIGEST = "6d50807db9ce0cbb9ac8f311c0ac3b38db6a90f3e51f4b92c675c50a11a38b0f"


@cache
def _corpus() -> tuple[gate.Rule, ...]:
    return gate.rules(ROOT)


@cache
def _frozen() -> tuple[str, ...]:
    return tuple(gate.frozen_ids((ROOT / gate.FROZEN).read_text(encoding="utf-8")))


def _planted(rule_id: str, message: str) -> gate.Rule:
    return (rule_id, {"message": message, "match": {"kind": "tokens"}})


def test_the_rule_data_is_found() -> None:
    ids = [rule_id for rule_id, _ in _corpus()]
    assert len(ids) > 200
    assert any(not i.startswith("core:") for i in ids)


def test_the_shipped_rule_text_passes() -> None:
    assert gate.problems(_corpus(), _frozen(), base=list(_frozen())) == []
    assert gate.problems(_corpus(), _frozen(), base=None) == []


# The negative controls run on a small synthetic corpus, not the live list, so they hold when
# the bulk rewrite empties that list. Both listed ids are in INITIAL, so the list may hold them.
FIRST, SECOND = sorted(gate.INITIAL)[:2]
CORPUS: tuple[gate.Rule, ...] = (
    _planted(FIRST, "a; b"),
    _planted(SECOND, "c; d"),
    _planted("core:x.clean", "clean"),
)
LISTED = (FIRST, SECOND)


def _fix_first(corpus: tuple[gate.Rule, ...]) -> tuple[gate.Rule, ...]:
    return tuple(r if r[0] != FIRST else _planted(FIRST, "fixed") for r in corpus)


def test_the_synthetic_corpus_passes() -> None:
    assert gate.problems(CORPUS, LISTED, base=list(LISTED)) == []
    assert gate.problems(CORPUS, LISTED, base=None) == []


def test_an_empty_list_passes_once_every_message_is_fixed() -> None:
    # The state the bulk rewrite leaves: no offender and an empty list, at an empty base.
    fixed = tuple(_planted(i, "fixed") for i in (FIRST, SECOND))
    assert gate.problems(fixed, [], base=[]) == []
    assert gate.problems(fixed, [], base=None) == []


@pytest.mark.parametrize("field", ["what", "why"])
def test_a_semicolon_in_what_or_why_fails(field: str) -> None:
    corpus = (*CORPUS, ("core:x.planted", {"message": "m", field: "a; b"}))
    assert gate.problems(corpus, LISTED, None) == [
        f"core:x.planted: `{field}` holds a semicolon"
    ]


def test_an_offender_outside_the_list_fails() -> None:
    corpus = (*CORPUS, _planted("core:x.planted", "a; b"))
    assert gate.problems(corpus, LISTED, None) == [
        "core:x.planted: the message holds a semicolon and is not listed"
    ]


def test_a_fixed_message_left_on_the_list_fails() -> None:
    assert gate.problems(_fix_first(CORPUS), LISTED, None) == [
        f"{FIRST}: listed, but the message no longer holds a semicolon"
    ]


def test_an_offender_added_with_its_id_fails() -> None:
    corpus = (*CORPUS, _planted("core:x.planted", "a; b"))
    frozen = sorted([*LISTED, "core:x.planted"])
    want = ["core:x.planted: added to the list, which only shrinks"]
    assert gate.problems(corpus, frozen, base=list(LISTED)) == want
    assert gate.problems(corpus, frozen, base=None) == want


def test_an_id_swapped_for_another_at_the_same_count_fails() -> None:
    corpus = (*_fix_first(CORPUS), _planted("core:x.planted", "a; b"))
    frozen = sorted([SECOND, "core:x.planted"])
    assert len(frozen) == len(LISTED)
    assert gate.problems(corpus, frozen, base=list(LISTED)) == [
        "core:x.planted: added to the list, which only shrinks"
    ]


def test_an_id_the_base_dropped_cannot_come_back() -> None:
    # The base fixed the first message. A later PR that breaks it again and relists it fails,
    # though INITIAL still holds the id.
    assert gate.problems(CORPUS, LISTED, base=[SECOND]) == [
        f"{FIRST}: added to the list, which only shrinks"
    ]


def test_an_unsorted_list_fails() -> None:
    assert gate.problems(CORPUS, [SECOND, FIRST], None) == [
        "the list is not sorted, or repeats an id"
    ]


def test_the_initial_list_is_pinned_at_37_ids() -> None:
    joined = "\n".join(sorted(gate.INITIAL))
    assert len(gate.INITIAL) == 37
    assert hashlib.sha256(joined.encode()).hexdigest() == INITIAL_DIGEST


def test_a_base_that_is_not_a_commit_is_an_error() -> None:
    assert gate.main(["--base", "0" * 40]) == 2


def _properties(schema: str, definition: str) -> dict[str, dict[str, str]]:
    path = ROOT / "schemas" / "v3" / schema
    return json.loads(path.read_text(encoding="utf-8"))["$defs"][definition]["properties"]


@pytest.mark.parametrize("field", ["what", "why"])
def test_the_rule_schema_scopes_the_semicolon_ban_and_the_page(field: str) -> None:
    # The loader accepts a semicolon in a plugin rule, and only a core rule has a page.
    description = _properties("rule.schema.json", "Rule")[field]["description"]
    assert "the page of a core rule" in description
    assert "The loader checks only that it is not empty." in description
    assert "The semicolon ban covers this repository's rule data." in description


@pytest.mark.parametrize("definition", ["ExplainOutput", "RuleOutput"])
def test_the_output_schema_says_what_a_judgement_rule_states(definition: str) -> None:
    description = _properties("rules-output.schema.json", definition)["what"]["description"]
    assert "what the reviewer checks for a judgement rule" in description


def test_no_judgement_rule_says_what_it_flags() -> None:
    # A judgement rule produces no finding, so its `what` says what the reviewer checks.
    offenders = [
        rule_id
        for rule_id, rule in _corpus()
        if rule["match"]["kind"] == "judgement" and rule.get("what", "").startswith("Flags")
    ]
    assert offenders == []
