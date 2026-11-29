"""The peer release-gate check in the workflows.

On a stable tag, `publish-pypi.yml` and `release.yml` each wait for the other's
release-gate job before they publish. `release-provenance.yml` holds the one step that
does it, and each caller names its peer. The step must not be skippable or swallowed,
and the two waits must not wait on each other.
"""

from __future__ import annotations

import shlex

import pytest

from tests.test_release_gate_workflow import ancestors, load, needs_of
from tests.workflow_expr import evaluate

PROVENANCE = "release-provenance.yml"
PEER_COMMAND = [
    "python3",
    "scripts/release_provenance.py",
    "check-peer-gate",
    "$TAG",
    "--repo",
    "$REPO",
    "--sha",
    "$EVENT_SHA",
    "--workflow",
    "$PEER_WORKFLOW",
]
# The check waits up to about two hours (tests/test_release_peer_gate.py), so the job
# that runs it needs a longer timeout than the default ten minutes.
LONGEST_WAIT_MINUTES = 130
PROVENANCE_JOBS = {"provenance", "custom-release-provenance"}


def provenance_job() -> dict:
    return load(PROVENANCE)["jobs"]["provenance"]


def peer_step() -> dict:
    steps = [
        s for s in provenance_job()["steps"] if "check-peer-gate" in s.get("run", "")
    ]
    assert len(steps) == 1
    return steps[0]


def refusal_step() -> dict:
    steps = [
        s for s in provenance_job()["steps"] if "steps.peer.outcome" in s.get("if", "")
    ]
    assert len(steps) == 1
    return steps[0]


def test_the_reusable_workflow_takes_an_optional_peer_workflow_input():
    spec = load(PROVENANCE)["on"]["workflow_call"]["inputs"]["peer-workflow"]
    assert spec["type"] == "string"
    assert spec["default"] == ""
    assert "required" not in spec or spec["required"] == "false"


def test_the_peer_step_runs_the_command_with_the_runs_own_tag_commit_and_peer():
    step = peer_step()
    assert shlex.split(step["run"]) == PEER_COMMAND
    assert step["env"] == {
        "TAG": "${{ github.ref_name }}",
        "REPO": "${{ github.repository }}",
        "EVENT_SHA": "${{ github.sha }}",
        "PEER_WORKFLOW": "${{ inputs.peer-workflow }}",
        "GH_TOKEN": "${{ github.token }}",
    }


def test_the_peer_step_swallows_nothing():
    step = peer_step()
    assert "continue-on-error" not in step
    assert "continue-on-error" not in provenance_job()
    for token in ("||", ";", "|", "&&", "set +e"):
        assert token not in step["run"]


@pytest.mark.parametrize(
    ("context", "runs"),
    [
        # A stable tag run with a peer.
        (
            {
                "inputs.require-candidate": True,
                "inputs.peer-workflow": "release.yml",
                "github.ref_type": "tag",
            },
            True,
        ),
        # The caller names no peer.
        (
            {
                "inputs.require-candidate": True,
                "inputs.peer-workflow": "",
                "github.ref_type": "tag",
            },
            False,
        ),
        # The release plan on a pull request cannot publish.
        (
            {
                "inputs.require-candidate": False,
                "inputs.peer-workflow": "publish-pypi.yml",
                "github.ref_type": "branch",
            },
            False,
        ),
        # The direct dispatch declares neither input.
        ({"inputs.tag": "v3.0.0", "github.ref_type": "branch"}, False),
    ],
    ids=["stable-tag", "no-peer", "pull-request", "dispatch"],
)
def test_the_peer_step_runs_only_for_a_stable_tag_that_names_a_peer(context, runs):
    assert evaluate(peer_step()["if"], context) is runs


@pytest.mark.parametrize(
    ("outcome", "fails"),
    [("skipped", True), ("failure", True), ("cancelled", True), ("success", False)],
)
def test_a_skipped_or_failed_peer_step_fails_the_job_when_a_peer_was_required(
    outcome, fails
):
    context = {
        "inputs.require-candidate": True,
        "inputs.peer-workflow": "release.yml",
        "steps.peer.outcome": outcome,
    }
    assert evaluate(refusal_step()["if"], context) is fails
    assert refusal_step()["run"].rstrip().endswith("exit 1")


def test_no_peer_wanted_means_no_refusal():
    context = {
        "inputs.require-candidate": True,
        "inputs.peer-workflow": "",
        "steps.peer.outcome": "skipped",
    }
    assert evaluate(refusal_step()["if"], context) is False


def test_the_peer_step_has_an_id_for_the_refusal_to_read():
    assert peer_step()["id"] == "peer"


def test_the_job_can_outwait_the_check_and_gains_no_write_access():
    job = provenance_job()
    assert LONGEST_WAIT_MINUTES < int(job["timeout-minutes"]) <= 360
    workflow = load(PROVENANCE)
    assert workflow["permissions"] == {"contents": "read", "actions": "read"}
    assert "permissions" not in job


def test_the_gate_job_name_is_the_one_the_check_looks_for():
    job = load("release-gate.yml")["jobs"]["release-gate"]
    assert job["name"] == "Release gate (command items)"


def test_publish_pypi_waits_for_the_release_workflows_gate():
    job = load("publish-pypi.yml")["jobs"]["provenance"]
    assert job["uses"] == f"./.github/workflows/{PROVENANCE}"
    assert job.get("with") == {"peer-workflow": "release.yml"}


def test_release_waits_for_the_pypi_workflows_gate():
    job = load("release.yml")["jobs"]["custom-release-provenance"]
    assert job["uses"] == f"./.github/workflows/{PROVENANCE}"
    assert job.get("with", {}).get("peer-workflow") == "publish-pypi.yml"
    assert "require-candidate" in job.get("with", {})


@pytest.mark.parametrize(
    ("validate", "runs"),
    [
        ({"publish": "true", "active": "true", "stable": "true"}, True),
        ({"publish": "true", "active": "true", "stable": "false"}, False),
        ({"publish": "false", "active": "true", "stable": "true"}, False),
    ],
    ids=["stable", "candidate", "dry-run"],
)
def test_publish_pypi_sets_the_peer_only_on_a_stable_publishing_run(validate, runs):
    job = load("publish-pypi.yml")["jobs"]["provenance"]
    context = {f"needs.validate.outputs.{k}": v for k, v in validate.items()}
    assert evaluate(job["if"], context, status="success") is runs


def test_release_starts_only_on_stable_tags_and_pull_requests():
    on = load("release.yml")["on"]
    assert on["push"]["tags"] == ["v[0-9]+.[0-9]+.[0-9]+"]
    assert set(on) == {"pull_request", "push"}


@pytest.mark.parametrize(
    ("workflow", "root"), [("publish-pypi.yml", "validate"), ("release.yml", "route")]
)
def test_a_gate_job_waits_for_no_provenance_job_so_the_two_waits_cannot_deadlock(
    workflow, root
):
    jobs = load(workflow)["jobs"]
    assert needs_of(jobs["release-gate"]) == [root]
    assert ancestors(jobs, "release-gate").isdisjoint(PROVENANCE_JOBS)
