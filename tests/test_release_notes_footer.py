"""The 3.0.0 breaking-change footer must carry the migration guide's warning."""

from __future__ import annotations

import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
GUIDE = ROOT / "crates/slopvac-migrate/data/migrate-guide.md"
FOOTER = ROOT / "docs/release/3.0.0-unpinned-action-footer.txt"
INTRO = "Old Action tags are immutable, so they cannot warn you. For the root Action:"
# release-please 17.13.1 (pinned in .github/workflows/release-please.yml) reads commit
# messages with @conventional-commits/parser 0.4.1. A later line shaped like
# "Token: value" would start a second footer, so the warning stays one line.
# The 2.1.0 boundary is the first release whose Action passes --no-vale.
NO_VALE = "`--no-vale` when `vale` is false (v2.1.0 and later)"


def _root_action_bullets() -> list[str]:
    lines = GUIDE.read_text(encoding="utf-8").splitlines()
    start = lines.index(INTRO)
    bullets: list[str] = []
    for line in lines[start + 1 :]:
        if line.startswith("- "):
            bullets.append(line)
        elif bullets and line.strip():
            break
    return bullets


def _facts(text: str) -> set[str]:
    spans = set(re.findall(r"`([^`]+)`", text))
    versions = set(re.findall(r"\b\d+\.\d+\.\d+\b", text))
    return spans | versions


def test_the_guide_still_has_the_root_action_warning() -> None:
    bullets = _root_action_bullets()
    assert len(bullets) == 3
    facts = _facts("\n".join(bullets))
    assert {"version", "source", "version: 2.18.1", "2.18.1", "3.0.0"} <= facts
    assert "PyPI" in bullets[0]


def test_the_footer_carries_every_fact_of_the_guide_warning() -> None:
    footer = FOOTER.read_text(encoding="utf-8")
    missing = _facts("\n".join(_root_action_bullets())) - _facts(footer)
    assert not missing
    assert "PyPI" in footer
    assert "exit 2" in footer


def test_the_no_vale_condition_keeps_its_version_boundary() -> None:
    guide = GUIDE.read_text(encoding="utf-8")
    footer = FOOTER.read_text(encoding="utf-8")
    assert NO_VALE in guide
    assert NO_VALE in footer


def test_the_footer_is_one_breaking_change_line() -> None:
    footer = FOOTER.read_text(encoding="utf-8")
    assert footer.endswith("\n")
    lines = footer.splitlines()
    assert len(lines) == 1
    assert lines[0].strip() == lines[0]
    assert lines[0].startswith("BREAKING CHANGE: ")
