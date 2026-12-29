"""The journey pty wrapper has a Linux check that runs its test under a timeout.

The check itself is the workflow job: it runs docs/journeys/lib/pty_test.sh with SHELL set to
a non-POSIX shell. These tests cover the step's timeout.
"""

from __future__ import annotations

import os
import shutil
import signal
import subprocess
import sys
from pathlib import Path
from typing import Any

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github" / "workflows" / "journeys-pty.yml"
STEP_TIMEOUT = 'timeout "$PTY_TEST_SECONDS" '

# The Linux lane has coreutils; elsewhere the tests need a `timeout` on PATH.
needs_timeout = pytest.mark.skipif(
    sys.platform != "linux" and shutil.which("timeout") is None,
    reason="needs coreutils timeout",
)


def _step() -> dict[str, Any]:
    jobs = yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))["jobs"]
    (job,) = jobs.values()
    assert job["runs-on"] == "ubuntu-latest"
    return next(s for s in job["steps"] if s.get("name") == "Run pty_test.sh")


def _run_hung_step(tmp_path: Path, run: str, watchdog: float) -> int | None:
    """Run `run` from a checkout whose pty_test.sh hangs. `None` when the watchdog stopped it.

    The step runs in its own process group, and the watchdog kills the whole group, so a hung
    `sleep` cannot keep the test waiting on its output.
    """
    assert shutil.which("timeout"), "the Linux lane needs coreutils timeout"
    stub = tmp_path / "docs" / "journeys" / "lib" / "pty_test.sh"
    stub.parent.mkdir(parents=True)
    stub.write_text("sleep 600\n")
    step = _step()
    env = {**{k: str(v) for k, v in step.get("env", {}).items()}, "PTY_TEST_SECONDS": "1"}
    with subprocess.Popen(
        ["bash", "-c", run],
        cwd=tmp_path,
        env={"PATH": "/usr/bin:/bin", **env},
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        start_new_session=True,
    ) as proc:
        try:
            return proc.wait(timeout=watchdog)
        except subprocess.TimeoutExpired:
            os.killpg(proc.pid, signal.SIGKILL)
            proc.wait()
            return None


@needs_timeout
def test_a_hung_pty_test_fails_the_step_at_the_timeout(tmp_path):
    # The watchdog only stops a hang; the step's own one-second timeout ends it first.
    assert _run_hung_step(tmp_path, _step()["run"], watchdog=120) == 124


@needs_timeout
def test_without_the_timeout_a_hung_pty_test_hangs_the_step(tmp_path):
    run = _step()["run"]
    assert STEP_TIMEOUT in run
    assert _run_hung_step(tmp_path, run.replace(STEP_TIMEOUT, ""), watchdog=3) is None
