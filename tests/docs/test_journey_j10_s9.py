"""J10 S9 must edit text that the installed block contains.

S7 ends on the minimal block. S9 edits and checks that block, so every `setup agents`
call in S9 uses the same block mode, and the script asserts the edit changed the file.
"""

from __future__ import annotations

import re
from pathlib import Path

JOURNEY = Path(__file__).resolve().parents[2] / "docs/journeys/J10-agent-flows/journey.md"
MINIMAL_TEXT = "Before writing or reviewing prose, run `slopvac prime` and follow it."


def _section(text: str, step: str) -> str:
    match = re.search(rf"^### {step} .*?(?=^### S\d+ )", text, re.S | re.M)
    assert match, step
    return match.group(0)


def test_s9_uses_one_block_mode_for_every_setup_call() -> None:
    s9 = _section(JOURNEY.read_text(encoding="utf-8"), "S9")
    calls = re.findall(r'"\$SLOPVAC" setup agents[^\n;]*', s9)
    assert calls
    assert all("--block minimal" in call for call in calls), calls


def test_s9_edit_targets_minimal_text_and_asserts_the_change() -> None:
    s9 = _section(JOURNEY.read_text(encoding="utf-8"), "S9")
    sed = re.search(r"sed -i\.bak 's/([^/]*)/", s9)
    assert sed
    pattern = sed.group(1).replace("\\.", ".")
    assert pattern in MINIMAL_TEXT
    assert "cmp -s AGENTS.md pre-edit.md" in s9
