"""Structural checks on the judgement-review ledger, review/site-review.json.

The ledger must not credit review that did not happen: a rule whose recorded scope
leaves part of a page unjudged is incomplete for that page, never a page-level pass or
failure.
"""

from __future__ import annotations

import collections
import json
import re
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
LEDGER = ROOT / "review" / "site-review.json"
ENGINEERING = "docs/engineering.md"
DEPARTURES = (197, 281)
# The page blob the engineering verdicts were judged against (named in the 197-281 note).
ENGINEERING_PINNED_BLOB = "80221f5e3cb4843844623dd00b1db1af7fa8df28"
JUDGED = {"pass", "fail-fixed", "fail-open"}
VERDICTS = JUDGED | {"incomplete", "not-reviewed"}
# Scope wording the 8l4.24.34 batch used for a range it did not judge.
PARTIAL_SCOPE = re.compile(r"read through .* only|not judged|excluded", re.IGNORECASE)


@pytest.fixture(scope="module")
def ledger() -> dict:
    return json.loads(LEDGER.read_text(encoding="utf-8"))


def _row(ledger: dict, page: str, rule: str) -> dict:
    rows = [x for x in ledger["verdicts"] if x["page"] == page and x["rule"] == rule]
    assert len(rows) == 1, (page, rule, len(rows))
    return rows[0]


def _section(text: str, heading: str) -> list[str]:
    """Return the lines of the section under ``heading``, up to the next heading of its level."""
    lines = text.splitlines()
    start = lines.index(heading) + 1
    level = heading.split(" ", 1)[0]
    end = next(
        (i for i in range(start, len(lines)) if lines[i].split(" ", 1)[0] == level),
        len(lines),
    )
    return lines[start:end]


def _blob_sha(path: Path) -> str:
    """Return the git blob id of ``path``, the form ``page_revision`` uses."""
    done = subprocess.run(
        ["git", "hash-object", "--", str(path)],
        check=True,
        capture_output=True,
        text=True,
    )
    return done.stdout.strip()


def test_every_verdict_is_known(ledger: dict) -> None:
    assert {x["verdict"] for x in ledger["verdicts"]} <= VERDICTS


def test_counts_match_verdicts(ledger: dict) -> None:
    tally = collections.Counter(x["verdict"] for x in ledger["verdicts"])
    assert ledger["counts"] == dict(tally)
    assert sum(ledger["counts"].values()) == ledger["pages"] * ledger["rules"]


def test_each_page_has_one_row_per_rule(ledger: dict) -> None:
    per_page = collections.Counter(x["page"] for x in ledger["verdicts"])
    assert len(per_page) == ledger["pages"]
    assert set(per_page.values()) == {ledger["rules"]}
    assert len({(x["page"], x["rule"]) for x in ledger["verdicts"]}) == len(
        ledger["verdicts"]
    )


def test_partial_scope_is_never_judged(ledger: dict) -> None:
    """A row that names an unjudged range is incomplete and records that range."""
    partial = [x for x in ledger["verdicts"] if PARTIAL_SCOPE.search(x.get("scope", ""))]
    assert partial, "the engineering rows with an excluded table must be present"
    for x in partial:
        assert x["verdict"] == "incomplete", (x["page"], x["rule"], x["verdict"])
        assert x["excluded"] and all(e["lines"] for e in x["excluded"]), x["rule"]
        assert x["outside_excluded"] in JUDGED, x["rule"]


def test_incomplete_names_its_excluded_range(ledger: dict) -> None:
    for x in ledger["verdicts"]:
        if x["verdict"] == "incomplete":
            ranges = [tuple(int(n) for n in e["lines"].split("-")) for e in x["excluded"]]
            assert all(lo <= hi for lo, hi in ranges), (x["rule"], ranges)


def test_engineering_fabricated_citations_is_not_a_page_pass(ledger: dict) -> None:
    row = _row(
        ledger, ENGINEERING, "core:ai-tells-content-shape.fabricated-citations-remainder"
    )
    assert "197-281" in row["scope"]
    assert row["verdict"] == "incomplete"
    assert [e["lines"] for e in row["excluded"]] == ["197-281"]


def test_departures_are_labelled_entries_and_ledger_credits_no_new_review(
    ledger: dict,
) -> None:
    """The departures became labelled entries; the ledger still judges only the pinned old revision.

    The recorded verdicts and the 197-281 exclusion name the table of the old page blob.
    The restructured section is unreviewed text, so the ledger must keep that blob, keep
    the range excluded, and credit no verdict to the new format.
    """
    text = (ROOT / ENGINEERING).read_text(encoding="utf-8")
    section = _section(text, "## Approved departures")
    assert not [ln for ln in section if ln.startswith("|")], "departures must not be a table"
    entries = [i for i, ln in enumerate(section) if ln.startswith("### ")]
    assert len(entries) >= 2
    for start, end in zip(entries, [*entries[1:], len(section)]):
        labels = {
            m.group(1)
            for ln in section[start:end]
            if (m := re.match(r"- (Departure|Standard|Reason|Source|Alternatives|Residual risk):", ln))
        }
        assert {"Departure", "Standard", "Reason", "Source"} <= labels, section[start]
    row = _row(
        ledger, ENGINEERING, "core:ai-tells-formatting.table-wrapping-one-sentence"
    )
    assert row["verdict"] not in {"fail-fixed", "fail-open"}
    assert row.get("line") != DEPARTURES[0]
    fabricated = _row(
        ledger, ENGINEERING, "core:ai-tells-content-shape.fabricated-citations-remainder"
    )
    assert fabricated["verdict"] == "incomplete"
    assert fabricated["page_revision"] == ENGINEERING_PINNED_BLOB
    assert fabricated["page_revision"] != _blob_sha(ROOT / ENGINEERING), (
        "the page changed since the ledger pinned it: re-review before crediting the new text"
    )


def test_open_table_work_names_the_long_sentence_rules(ledger: dict) -> None:
    work = [
        w
        for w in ledger["batch_8l4_24_34"]["open_work"]
        if w["page"] == ENGINEERING and w["lines"] == "197-281"
    ]
    assert len(work) == 1
    assert work[0]["bead"] == "slopvac-8l4.24.66"
    assert "core:ai-tells-formatting.table-wrapping-one-sentence" not in work[0]["rules"]
    assert {"core:prose-craft.sentence-length", "core:prose-discipline.run-on"} <= set(
        work[0]["rules"]
    )


def test_batch_rows_share_one_revision(ledger: dict) -> None:
    """Within the batch, a page has one blob and a rule one section hash."""
    batch = ledger["batch_8l4_24_34"]["pages"]
    rows = [
        x
        for x in ledger["verdicts"]
        if x["page"] in batch and x["verdict"] != "not-reviewed"
    ]
    for page in batch:
        assert len({x["page_revision"] for x in rows if x["page"] == page}) == 1, page
    assert {x["page_revision"] for x in rows if x["page"] == ENGINEERING} == {
        ENGINEERING_PINNED_BLOB
    }
    by_rule = collections.defaultdict(set)
    for x in rows:
        by_rule[x["rule"]].add(x["rule_revision"])
    assert {r: v for r, v in by_rule.items() if len(v) != 1} == {}


def test_plan_meta_narration_row_is_a_head_read(ledger: dict) -> None:
    row = _row(
        ledger,
        "docs/design/slopvac-3.md",
        "core:ai-tells-structure.meta-narration-remainder",
    )
    assert row["method"] == "read"
    assert row["verdict"] == "pass"
    assert row["line"] is None
    assert "changes" not in row
    assert "This document records the decisions" not in (ROOT / row["page"]).read_text(
        encoding="utf-8"
    )


def test_github_action_keeps_legacy_fork_anchor() -> None:
    text = (ROOT / "docs/ci/github-action.md").read_text(encoding="utf-8")
    assert '<a id="pull-requests-from-forks-1"></a>' in text
    assert "## Pull requests from forks" in text
