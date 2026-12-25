"""The job that runs the pinned-action tests checks the action out, and a skip there fails.

tests/test_install_channels.py runs the dry-run of the publish-homebrew action from a
ci-workflows checkout at the commit release.yml pins. Read from the parsed workflows.
"""

from __future__ import annotations

import os
import re
import subprocess
from pathlib import Path

import pytest
import yaml

from tests import test_install_channels as channels

ROOT = Path(__file__).resolve().parents[1]
PIN = re.compile(r"sjors-agentic/ci-workflows/actions/publish-homebrew@([0-9a-f]{40})")


def load(name: str) -> dict:
    loader = yaml.BaseLoader((ROOT / ".github" / "workflows" / name).read_text())
    try:
        return loader.get_single_data()
    finally:
        loader.dispose()


JOB = load("test.yml")["jobs"]["test-tools"]
STEPS = {s["name"]: s for s in JOB["steps"]}


def test_the_job_checks_out_ci_workflows_read_only_at_the_pin():
    step = STEPS["Check out ci-workflows at the pin"]
    assert step["uses"].startswith("actions/checkout@")
    with_ = step["with"]
    assert with_["repository"] == "sjors-agentic/ci-workflows"
    assert with_["persist-credentials"] == "false"
    assert with_["ref"] == "${{ steps.ciwf.outputs.sha }}"
    assert JOB["env"]["CIWF_ACTIONS_CHECKOUT"] == f"${{{{ github.workspace }}}}/{with_['path']}"
    assert JOB["env"]["SLOPVAC_REQUIRE_CIWF_CHECKOUT"] == "1"
    names = list(STEPS)
    assert names.index("Read the ci-workflows pin") < names.index(step["name"])
    assert names.index(step["name"]) < names.index("Run the tools pytest lane")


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
