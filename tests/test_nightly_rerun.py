"""Nightly re-runs a first attempt once when GitHub never started a leg."""

from __future__ import annotations

import importlib.util
import json
import subprocess
import sys
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "ci" / "nightly_rerun.py"
SPEC = importlib.util.spec_from_file_location("nightly_rerun", SCRIPT)
assert SPEC and SPEC.loader
nightly_rerun = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(nightly_rerun)

STEP = [{"name": "Set up job", "conclusion": "success"}]
UNACQUIRED = {"name": "heavy / Rust (macos-arm64)", "conclusion": "cancelled", "steps": []}
CANCELLED_MID_RUN = {"name": "heavy / Rust (linux-x64 1/2)", "conclusion": "cancelled", "steps": STEP}
FAILED = {"name": "heavy / Rust (windows-x64)", "conclusion": "failure", "steps": STEP}
PASSED = {"name": "heavy / Rust (linux-x64 2/2)", "conclusion": "success", "steps": STEP}


@pytest.mark.parametrize(
    ("jobs", "conclusion", "attempt", "expected"),
    [
        ([PASSED, UNACQUIRED], "failure", 1, True),
        ([PASSED, FAILED], "failure", 1, False),
        ([PASSED, CANCELLED_MID_RUN], "failure", 1, False),
        ([PASSED, UNACQUIRED], "failure", 2, False),
        ([PASSED, UNACQUIRED], "cancelled", 1, False),
        ([PASSED], "success", 1, False),
        ([{"conclusion": "cancelled"}], "failure", 1, True),
    ],
)
def test_only_an_unstarted_cancelled_job_on_a_failed_first_attempt_reruns(
    jobs, conclusion, attempt, expected
):
    assert nightly_rerun.should_rerun(jobs, conclusion, attempt) is expected


def run_script(stdin: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(SCRIPT), "--conclusion", "failure", "--attempt", "1"],
        input=stdin,
        capture_output=True,
        text=True,
        check=False,
    )


def test_the_script_reads_json_lines_and_prints_the_answer():
    done = run_script("\n".join(json.dumps(job) for job in (PASSED, UNACQUIRED)))
    assert (done.returncode, done.stdout) == (0, "rerun=true\n")


def test_the_script_exits_2_on_input_that_is_not_json():
    assert run_script("not json").returncode == 2
