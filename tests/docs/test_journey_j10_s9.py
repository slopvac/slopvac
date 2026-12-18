"""J10 S9 must edit text that the installed block contains, and prove the edit.

S7 ends on the minimal block. S9 edits and checks that block, so every `setup agents`
call in S9 uses the same block mode. The edit lines run for real: a working edit
passes, and a no-op edit or a failed `cmp` stops the step at the comparison, and a missing file stops it under `set -eu` before the comparison.
"""

from __future__ import annotations

import re
import subprocess
from pathlib import Path

JOURNEY = Path(__file__).resolve().parents[2] / "docs/journeys/J10-agent-flows/journey.md"
CONTENT_RS = Path(__file__).resolve().parents[2] / "crates/slopvac-agents/src/content.rs"
EDIT_TARGET = "follow it."


def minimal_block_text(source: str) -> str:
    """The body string of the `BlockKind::Minimal` arm in `steering_block`."""
    match = re.search(r'BlockKind::Minimal => \{\s*"((?:[^"\\]|\\.)*)"\s*\}', source)
    assert match, "Minimal arm not found in content.rs"
    return match.group(1).replace("\\n", "\n")


MINIMAL_TEXT = minimal_block_text(CONTENT_RS.read_text(encoding="utf-8"))


# The launch recipe runs under `set -eu`. Stub the binary wrapper so later checks leave a trace.
STUBS = """SLOPVAC=slopvac
sv_run() { echo "RAN $1"; sv_rc=0; [ "$1" = refused ] && sv_rc=2; : > o.txt; }
"""


def _section(text: str, step: str) -> str:
    match = re.search(rf"^### {step} .*?(?=^### S\d+ )", text, re.S | re.M)
    assert match, step
    return match.group(0)


def _edit_script() -> str:
    """The step's lines from the `cp` of pre-edit.md to the end of the sh block."""
    s9 = _section(JOURNEY.read_text(encoding="utf-8"), "S9")
    match = re.search(r"^cp AGENTS\.md pre-edit\.md.*?(?=^```)", s9, re.S | re.M)
    assert match
    return match.group(0)


def _run(tmp_path: Path, script: str, agents: str | None = MINIMAL_TEXT):
    if agents is not None:
        (tmp_path / "AGENTS.md").write_text(agents, encoding="utf-8")
    return subprocess.run(
        ["sh", "-eu", "-c", STUBS + script + "\necho REACHED_NEXT_COMMAND"],
        cwd=tmp_path,
        capture_output=True,
        text=True,
        check=False,
    )


def test_s9_edit_target_is_in_the_shipped_minimal_block() -> None:
    script = _edit_script()
    assert f"'s/{EDIT_TARGET.replace('.', chr(92) + '.')}/Edited by hand./'" in script
    assert MINIMAL_TEXT.count(EDIT_TARGET) == 1, MINIMAL_TEXT
    assert MINIMAL_TEXT.replace(EDIT_TARGET, "Edited by hand.") != MINIMAL_TEXT


def test_changed_block_text_is_detected(tmp_path: Path) -> None:
    changed = CONTENT_RS.read_text(encoding="utf-8").replace(EDIT_TARGET, "obey it.", 1)
    copy = tmp_path / "content.rs"
    copy.write_text(changed, encoding="utf-8")
    assert minimal_block_text(copy.read_text(encoding="utf-8")).count(EDIT_TARGET) == 0


def test_s9_uses_one_block_mode_for_every_setup_call() -> None:
    s9 = _section(JOURNEY.read_text(encoding="utf-8"), "S9")
    calls = re.findall(r'"\$SLOPVAC" setup agents[^\n;]*', s9)
    assert calls
    assert all("--block minimal" in call for call in calls), calls


def test_s9_real_edit_passes(tmp_path: Path) -> None:
    result = _run(tmp_path, _edit_script())
    assert "edit changed the file" in result.stdout, result
    assert result.returncode == 0, result
    for later in ("stale", "repair", "current", "malformed", "refused"):
        assert f"RAN {later}" in result.stdout, later
    assert "file unchanged" in result.stdout
    assert "REACHED_NEXT_COMMAND" in result.stdout
    assert "Edited by hand." in (tmp_path / "AGENTS.md").read_text(encoding="utf-8")


def test_s9_noop_edit_fails(tmp_path: Path) -> None:
    script = _edit_script().replace("'s/follow it\\./Edited by hand./'", "'s/zzz/yyy/'")
    assert "zzz" in script
    result = _run(tmp_path, script)
    assert "EDIT PROVED NOTHING (cmp status 0)" in result.stdout, result
    assert "edit changed the file" not in result.stdout
    assert "RAN stale" not in result.stdout
    assert "REACHED_NEXT_COMMAND" not in result.stdout
    assert result.returncode == 1


def test_s9_missing_file_fails(tmp_path: Path) -> None:
    result = _run(tmp_path, _edit_script(), agents=None)
    assert "edit changed the file" not in result.stdout
    assert (
        "EDIT PROVED NOTHING" not in result.stdout
    )  # set -eu stops before the comparison
    assert "RAN stale" not in result.stdout
    assert "REACHED_NEXT_COMMAND" not in result.stdout
    assert result.returncode == 1


def test_s9_cmp_error_is_not_proof(tmp_path: Path) -> None:
    script = _edit_script().replace(
        "cmp -s AGENTS.md pre-edit.md", "cmp -s AGENTS.md absent.md"
    )
    result = _run(tmp_path, script)
    assert "EDIT PROVED NOTHING (cmp status 2)" in result.stdout, result
    assert "edit changed the file" not in result.stdout
    assert "RAN stale" not in result.stdout
    assert result.returncode == 1
