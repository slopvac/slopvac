"""The release seam check fails on a binary that names a test seam and passes on one that does not."""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "ci" / "check_release_test_seams.py"


def run_check(binary: Path) -> int:
    return subprocess.run(
        [sys.executable, str(SCRIPT), str(binary)],
        capture_output=True,
        text=True,
        check=False,
    ).returncode


@pytest.mark.parametrize(
    ("content", "code"),
    [
        (b"\x7fELF...SLOPVAC_TEST_SETUP_HOOK\x00...", 1),
        (b"\x7fELF...SLOPVAC_TEST_SETUP\x00HOOK...", 0),
    ],
)
def test_a_binary_fails_only_when_it_names_the_seam(
    tmp_path: Path, content: bytes, code: int
) -> None:
    binary = tmp_path / "slopvac"
    binary.write_bytes(content)
    assert run_check(binary) == code


def test_a_missing_binary_is_incomplete(tmp_path: Path) -> None:
    assert run_check(tmp_path / "absent") == 2
