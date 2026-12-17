"""Every journey declares its step state once, as a Preconditions item."""

from __future__ import annotations

import re
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
JOURNEYS = sorted((ROOT / "docs" / "journeys").glob("J*/journey.md"))

DECLARATION = re.compile(r"^- P\d+: Step state: (shared|independent)\.")
MENTION = re.compile(r"Step state:")


def declarations(text: str) -> list[tuple[str, str, bool]]:
    """Return (section, line, fenced) for each line that mentions a step state."""
    found: list[tuple[str, str, bool]] = []
    section = ""
    fence = ""
    for line in text.splitlines():
        marker = re.match(r"^\s*(`{3,}|~{3,})", line)
        if marker:
            if not fence:
                fence = marker.group(1)[0]
            elif marker.group(1)[0] == fence:
                fence = ""
            continue
        if not fence and line.startswith("## "):
            section = line[3:].strip()
        if MENTION.search(line):
            found.append((section, line, bool(fence)))
    return found


def check(text: str) -> str | None:
    """Return the problem with a journey's step state, or None when it is valid."""
    found = declarations(text)
    if not found:
        return "missing"
    if len(found) > 1:
        values = {m.group(1) for _, line, _ in found if (m := DECLARATION.match(line))}
        return "conflicting" if len(values) > 1 else "repeated"
    section, line, fenced = found[0]
    if fenced:
        return "fenced"
    if section != "Preconditions":
        return "misplaced"
    if not DECLARATION.match(line):
        return "malformed"
    return None


def journey(body: str) -> str:
    return "# J\n\n## Preconditions\n" + body + "\n## Steps\n### S1\n"


VALID = journey("- P1: Step state: shared.\n")

INVALID = {
    "missing": journey("- P1: a thing.\n"),
    "misplaced": "# J\n\n## Preconditions\n- P1: a.\n\n## Steps\n- P2: Step state: shared.\n",
    "fenced": journey("- P1: a.\n\n```\n- P2: Step state: shared.\n```\n"),
    "conflicting": journey("- P1: Step state: shared.\n- P2: Step state: independent.\n"),
    "repeated": journey("- P1: Step state: shared.\n- P2: Step state: shared.\n"),
    "malformed": journey("- P1: Step state: sometimes.\n"),
}


def test_valid_inline_journey_passes() -> None:
    assert check(VALID) is None
    assert check(journey("- P1: Step state: independent.\n")) is None


@pytest.mark.parametrize(("problem", "text"), INVALID.items())
def test_invalid_inline_journey_is_flagged(problem: str, text: str) -> None:
    assert check(text) == problem


def test_journeys_exist() -> None:
    assert len(JOURNEYS) == 17


@pytest.mark.parametrize("path", JOURNEYS, ids=lambda p: p.parent.name)
def test_each_journey_declares_step_state(path: Path) -> None:
    assert check(path.read_text(encoding="utf-8")) is None
