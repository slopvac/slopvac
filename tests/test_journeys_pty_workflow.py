"""The journey pty wrapper has a Linux check that runs its test under a timeout.

The check itself is the workflow job: it runs docs/journeys/lib/pty_test.sh with SHELL set to
a non-POSIX shell. These tests cover the step's timeout.
"""

from __future__ import annotations

import shutil
import subprocess
import time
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


@pytest.mark.skipif(shutil.which("timeout") is None, reason="needs coreutils timeout")
def test_a_hung_pty_test_fails_the_step_at_the_timeout(tmp_path):
    stub = tmp_path / "docs" / "journeys" / "lib" / "pty_test.sh"
    stub.parent.mkdir(parents=True)
    stub.write_text("sleep 30\n")
    step = _step()
    env = {**{k: str(v) for k, v in step.get("env", {}).items()}, "PTY_TEST_SECONDS": "1"}
    started = time.monotonic()
    result = subprocess.run(
        ["bash", "-c", step["run"]],
        cwd=tmp_path,
        env={"PATH": "/usr/bin:/bin", **env},
        capture_output=True,
        text=True,
        check=False,
    )
    assert result.returncode == 124, result.stderr
    assert time.monotonic() - started < 10
