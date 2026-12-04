"""The vocabulary generator replays stored Vale results only where replay is allowed.

CI sets ``SLOPVAC_REQUIRE_VALE=1`` on the one step that regenerates the vocabulary fixture
from Vale. There, a missing or old Vale must fail the check instead of replaying the stored
findings, which would pass a stale fixture.
"""

from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

import pytest

GENERATOR = (
    Path(__file__).resolve().parents[2]
    / "crates/slopvac-engine/tests/fixtures/generate_vocabulary.py"
)


def _old_vale(tmp_path: Path) -> Path:
    stub = tmp_path / "vale"
    stub.write_text('#!/bin/sh\necho "vale version 3.24.0"\n', encoding="utf-8")
    stub.chmod(0o755)
    return stub


def _check(vale: Path, *, require: bool) -> subprocess.CompletedProcess[str]:
    env = {**os.environ, "SLOPVAC_VALE": str(vale)}
    env.pop("SLOPVAC_REQUIRE_VALE", None)
    if require:
        env["SLOPVAC_REQUIRE_VALE"] = "1"
    return subprocess.run(
        [sys.executable, str(GENERATOR), "--check"],
        capture_output=True,
        text=True,
        check=False,
        env=env,
    )


@pytest.mark.parametrize("kind", ["missing", "old"])
def test_required_vale_refuses_to_replay(tmp_path: Path, kind: str) -> None:
    vale = tmp_path / "no-such-vale" if kind == "missing" else _old_vale(tmp_path)
    result = _check(vale, require=True)
    assert result.returncode != 0, result.stdout
    assert "SLOPVAC_REQUIRE_VALE" in result.stderr
    assert "3.27" in result.stderr


def test_without_the_requirement_the_check_replays(tmp_path: Path) -> None:
    result = _check(_old_vale(tmp_path), require=False)
    assert result.returncode == 0, result.stderr or result.stdout
