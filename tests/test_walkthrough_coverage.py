"""The walk-through coverage check reports uncovered items, stale tokens and shares."""

from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "release" / "walkthrough_coverage.py"

INVENTORY = [
    {"kind": "command", "name": "lint", "keys": ["lint"]},
    {"kind": "command", "name": "terms add", "keys": ["terms add"]},
    {"kind": "command", "name": "terms list", "keys": ["terms list"]},
    {"kind": "flag", "name": "--json", "keys": ["--json"]},
    {"kind": "flag", "name": "--sarif", "keys": ["--sarif"]},
    {"kind": "format", "name": "json", "keys": ["json"]},
    {"kind": "format", "name": "sarif", "keys": ["sarif"]},
    {"kind": "rule", "name": "core:a.b", "keys": ["core:a.b"]},
    {"kind": "harness", "name": "codex", "keys": ["codex"]},
    {"kind": "harness", "name": "kiro", "keys": ["kiro"]},
    {"kind": "hook-kind", "name": "tagger", "keys": ["tagger"]},
    {"kind": "suffix", "name": ".md", "keys": [".md", "md"]},
]

CARDS = """\
alias l 'slopvac lint --json'

**S1.01 — Prose**
covers: `l a.md --format json`; `for h in codex; s setup $h --stale-flag; end`
Owner-comment:

### S1.02 — List
covers: terms/add,list,--json,md,typo-token,core:a.b
Result:
"""


def run(tmp_path: Path) -> dict:
    inventory = tmp_path / "inventory.json"
    inventory.write_text(json.dumps(INVENTORY), encoding="utf-8")
    cards = tmp_path / "cards.md"
    cards.write_text(CARDS, encoding="utf-8")
    done = subprocess.run(
        [
            sys.executable,
            str(SCRIPT),
            str(cards),
            "--inventory",
            str(inventory),
            "--json",
        ],
        capture_output=True,
        text=True,
        check=True,
    )
    return json.loads(done.stdout)


def test_report_groups_uncovered_items_and_shares(tmp_path: Path) -> None:
    report = run(tmp_path)
    kinds = report["kinds"]
    assert report["cards"] == 2
    assert kinds["command"]["uncovered"] == []
    assert kinds["flag"]["uncovered"] == ["--sarif"]
    assert kinds["format"]["uncovered"] == ["sarif"]
    assert kinds["harness"]["uncovered"] == ["kiro"]
    assert kinds["harness"]["share"] == 0.5
    assert kinds["rule"]["share"] == 1.0
    assert kinds["suffix"]["covered"] == 1


def test_hook_kinds_and_sdk_are_marked_wave_2(tmp_path: Path) -> None:
    kinds = run(tmp_path)["kinds"]
    assert kinds["hook-kind"]["wave"] == "wave-2"
    assert kinds["hook-kind"]["uncovered"] == ["tagger"]
    assert kinds["sdk"]["wave"] == "wave-2"
    assert kinds["command"]["wave"] == "wave-1"


def test_tokens_that_match_nothing_are_listed_with_their_cards(tmp_path: Path) -> None:
    unmatched = {u["token"]: u["cards"] for u in run(tmp_path)["unmatched_tokens"]}
    assert unmatched["--stale-flag"] == ["S1.01"]
    assert unmatched["typo-token"] == ["S1.02"]
    assert "codex" not in unmatched
