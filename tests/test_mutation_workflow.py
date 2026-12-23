"""mutation.yml calls the shared mutation workflow; release.yml patches the shell installer.

Both are asserted on the parsed YAML: the pin, the modes, the permissions and the step order.
"""

from __future__ import annotations

import json
from pathlib import Path

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
WORKFLOWS = ROOT / ".github" / "workflows"
SHARED = "sjors-agentic/ci-workflows/.github/workflows/"


def _load(name: str) -> dict:
    # BaseLoader keeps `on` a string key and every scalar a string.
    return yaml.load((WORKFLOWS / name).read_text(encoding="utf-8"), Loader=yaml.BaseLoader)


MUTATION = _load("mutation.yml")
JOBS = MUTATION["jobs"]


def _shared_pin(job: dict, workflow: str) -> str:
    uses = job["uses"]
    assert uses.startswith(SHARED + workflow + "@"), uses
    return uses.split("@", 1)[1]


def test_both_jobs_call_the_shared_workflow_at_the_pin_that_test_yml_uses() -> None:
    test_pin = _shared_pin(_load("test.yml")["jobs"]["static-checks"], "static-checks.yml")
    assert len(test_pin) == 40
    for job in JOBS.values():
        assert _shared_pin(job, "mutation.yml") == test_pin


def test_a_pull_request_runs_the_diff_and_the_schedule_runs_the_whole_workspace() -> None:
    assert JOBS["diff"]["with"]["mode"] == "pr"
    assert JOBS["diff"]["if"] == "${{ github.event_name == 'pull_request' && github.event.pull_request.draft != true }}"
    assert JOBS["full"]["with"]["mode"] == "release"
    assert JOBS["full"]["if"] == "${{ github.event_name != 'pull_request' }}"
    assert {job["with"]["tool"] for job in JOBS.values()} == {"cargo-mutants"}
    assert set(MUTATION["on"]) == {"pull_request", "schedule", "workflow_dispatch"}


def test_neither_run_gates_until_a_baseline_exists() -> None:
    for job in JOBS.values():
        assert "gate" not in job["with"]
        assert "min-score" not in job["with"]


def test_the_caller_holds_no_more_than_read_access() -> None:
    assert MUTATION["permissions"] == {}
    for job in JOBS.values():
        assert job["permissions"] == {"contents": "read"}


def test_the_toolchain_setup_installs_rust_and_nextest_only() -> None:
    for job in JOBS.values():
        setup = json.loads(job["with"]["setup"])
        assert setup["tools"] == "rust"
        assert setup["install"] == "none"
        assert setup["cargo-tools"].startswith("nextest@")


def test_the_release_workflow_patches_the_installer_between_the_build_and_the_upload() -> None:
    steps = _load("release.yml")["jobs"]["build-global-artifacts"]["steps"]
    names = [step.get("name") or step.get("id") for step in steps]
    patch = names.index("Harden the shell installer")
    assert names.index("cargo-dist") < patch < names.index("Upload artifacts")
    assert steps[patch]["run"] == (
        "python3 scripts/release/patch_installer.py target/distrib/slopvac-installer.sh"
    )
    assert any(s.get("uses", "").startswith("actions/setup-python@") for s in steps[:patch])


@pytest.mark.parametrize("name", ["mutation.yml"])
def test_every_action_is_pinned_by_full_sha(name: str) -> None:
    for job in _load(name)["jobs"].values():
        ref = job["uses"].split("@", 1)[1]
        assert len(ref) == 40 and set(ref) <= set("0123456789abcdef")
