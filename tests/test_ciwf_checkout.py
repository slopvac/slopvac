"""The test.yml step that reads the ci-workflows pin for the pinned-action tests."""

from __future__ import annotations

import os
import re
import subprocess
from pathlib import Path

from tests.workflow_files import load

ROOT = Path(__file__).resolve().parents[1]
PIN = re.compile(r"sjors-agentic/ci-workflows/actions/publish-homebrew@([0-9a-f]{40})")


JOB = load("test.yml")["jobs"]["test-tools"]
STEPS = {s["name"]: s for s in JOB["steps"]}


def test_the_pin_step_reads_the_commit_release_sign_yml_pins(tmp_path):
    out = tmp_path / "out"
    subprocess.run(
        ["bash", "-c", STEPS["Read the ci-workflows pin"]["run"]],
        cwd=ROOT,
        env={**os.environ, "GITHUB_OUTPUT": str(out)},
        check=True,
        timeout=30,
    )
    pins = set(PIN.findall((ROOT / ".github" / "workflows" / "release-sign.yml").read_text()))
    assert len(pins) == 1
    assert out.read_text() == f"sha={pins.pop()}\n"
