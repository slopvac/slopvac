"""The test.yml step that reads the ci-workflows pin for the pinned-action tests."""

from __future__ import annotations

import os
import re
import subprocess
from pathlib import Path

import pytest

from tests import test_install_channels as channels
from tests.workflow_files import load

ROOT = Path(__file__).resolve().parents[1]
PIN = re.compile(r"sjors-agentic/ci-workflows/actions/publish-homebrew@([0-9a-f]{40})")


JOB = load("test.yml")["jobs"]["test-tools"]
STEPS = {s["name"]: s for s in JOB["steps"]}


def test_the_pin_step_reads_the_commit_release_yml_pins(tmp_path):
    out = tmp_path / "out"
    subprocess.run(
        ["bash", "-c", STEPS["Read the ci-workflows pin"]["run"]],
        cwd=ROOT,
        env={**os.environ, "GITHUB_OUTPUT": str(out)},
        check=True,
        timeout=30,
    )
    pins = set(PIN.findall((ROOT / ".github" / "workflows" / "release.yml").read_text()))
    assert len(pins) == 1
    assert out.read_text() == f"sha={pins.pop()}\n"


def test_a_missing_checkout_fails_where_ci_requires_it_and_skips_elsewhere(monkeypatch):
    monkeypatch.delenv(channels.CHECKOUT_ENV, raising=False)
    monkeypatch.setenv(channels.REQUIRE_ENV, "1")
    with pytest.raises(pytest.fail.Exception):
        channels.pinned_checkout({"uses": "x@y"})
    monkeypatch.delenv(channels.REQUIRE_ENV)
    with pytest.raises(pytest.skip.Exception):
        channels.pinned_checkout({"uses": "x@y"})
