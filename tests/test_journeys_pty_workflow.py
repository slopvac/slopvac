"""The journey pty wrapper has a Linux check that runs its test under a timeout."""

from __future__ import annotations

import shutil
import subprocess
from pathlib import Path
from typing import Any

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github" / "workflows" / "journeys-pty.yml"


def _step() -> dict[str, Any]:
    jobs = yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))["jobs"]
    (job,) = jobs.values()
    assert job["runs-on"] == "ubuntu-latest"
    return next(s for s in job["steps"] if s.get("name") == "Run pty_test.sh")


def test_the_pty_test_runs_under_a_timeout():
    run = _step()["run"]
    assert run.startswith("timeout ")
    assert run.endswith("sh docs/journeys/lib/pty_test.sh")


@pytest.mark.skipif(shutil.which("script") is None, reason="needs util-linux script")
def test_the_step_command_passes_on_the_checkout():
    result = subprocess.run(
        ["bash", "-c", _step()["run"]], cwd=ROOT, capture_output=True, text=True, check=False
    )
    assert result.returncode == 0, result.stderr
