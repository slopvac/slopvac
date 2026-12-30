"""The peer release-gate check in the workflows.

On a stable tag, `publish-pypi.yml` and `release.yml` each wait for the other's
release-gate job before they publish. `release-provenance.yml` holds the one step that
does it, and each caller names its peer. The step must not be skippable or swallowed,
and the two waits must not wait on each other.
"""

from __future__ import annotations

import re
import shlex
from copy import deepcopy

import pytest

from tests.test_release_gate_workflow import (
    RELEASE_OUTPUTS,
    STABLE_OUTPUTS,
    ancestors,
    load,
    needs_of,
)
from tests.workflow_expr import evaluate, run_jobs

PROVENANCE = "release-provenance.yml"
PEER_COMMAND = [
    "python3",
    "scripts/release_provenance.py",
    "check-peer-gate",
    "$TAG",
    "--repo",
    "$REPO",
    "--sha",
    "$SHA",
    "--workflow",
    "$PEER",
    "--own-workflow",
    "$OWN",
    "--run-id",
    "$RUN_ID",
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


@pytest.mark.parametrize("name", ["peer-workflow", "own-workflow"])
def test_the_reusable_workflow_takes_optional_workflow_inputs(name):
    spec = load(PROVENANCE)["on"]["workflow_call"]["inputs"][name]
    assert spec["type"] == "string"
    assert spec["default"] == ""
    assert "required" not in spec or spec["required"] == "false"


def test_the_peer_step_runs_the_command_with_the_runs_own_tag_commit_and_peer():
    step = peer_step()
    # The command may wrap over lines with a trailing backslash.
    assert shlex.split(step["run"].replace("\\\n", " ")) == PEER_COMMAND
    assert step["env"] == {
        "TAG": "${{ github.ref_name }}",
        "REPO": "${{ github.repository }}",
        "SHA": "${{ github.sha }}",
        "PEER": "${{ inputs.peer-workflow }}",
        "OWN": "${{ inputs.own-workflow }}",
        "RUN_ID": "${{ github.run_id }}",
        "GH_TOKEN": "${{ github.token }}",
    }


def test_the_check_binds_to_the_run_that_called_the_workflow():
    """In a called workflow `github.run_id` is the caller's run id.

    That is the publish-pypi.yml or release.yml run this check must bind to, so the
    peer runs it accepts are the ones created with this push.
    """
    assert peer_step()["env"]["RUN_ID"] == "${{ github.run_id }}"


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


def bare(condition: str) -> str:
    match = re.fullmatch(r"\$\{\{\s*(.*?)\s*\}\}", " ".join(condition.split()))
    assert match is not None
    return match[1]


def runs_after(step: dict, context: dict, job_status: str) -> bool:
    """Whether Actions runs ``step`` when the job's status so far is ``job_status``.

    A step whose `if:` names no status function runs as `success() && (<if>)`, so it
    never runs once an earlier step failed or the run was cancelled.
    """
    return evaluate(f"success() && ({bare(step['if'])})", context, status=job_status)


@pytest.mark.parametrize(
    ("outcome", "job_status", "refuses"),
    [
        # A skipped required check leaves the job green, so the refusal must fail it.
        ("skipped", "success", True),
        ("success", "success", False),
        # A failed or cancelled check already fails the job, and the refusal stays idle.
        ("failure", "failure", False),
        ("cancelled", "cancelled", False),
    ],
)
def test_a_skipped_peer_check_is_refused_and_a_failed_one_fails_the_job_itself(
    outcome, job_status, refuses
):
    context = {
        "inputs.require-candidate": True,
        "inputs.peer-workflow": "release.yml",
        "steps.peer.outcome": outcome,
    }
    assert runs_after(refusal_step(), context, job_status) is refuses
    assert refusal_step()["run"].rstrip().endswith("exit 1")
    # The peer step itself fails the job when its command exits non-zero.
    assert "continue-on-error" not in peer_step()


def test_no_peer_wanted_means_no_refusal():
    context = {
        "inputs.require-candidate": True,
        "inputs.peer-workflow": "",
        "steps.peer.outcome": "skipped",
    }
    assert runs_after(refusal_step(), context, "success") is False


@pytest.mark.parametrize(
    ("workflow", "outputs", "provenance", "stopped"),
    [
        ("publish-pypi.yml", STABLE_OUTPUTS, "provenance", {"publish"}),
        (
            "release.yml",
            RELEASE_OUTPUTS,
            "custom-release-provenance",
            {"sign", "host", "announce"},
        ),
    ],
    ids=["pypi", "release"],
)
def test_a_failed_provenance_job_stops_the_jobs_that_publish(
    workflow, outputs, provenance, stopped
):
    jobs = deepcopy(load(workflow)["jobs"])
    assert stopped <= run_jobs(jobs, {}, outputs)
    after = run_jobs(jobs, {}, outputs, fail=frozenset({provenance}))
    assert stopped.isdisjoint(after)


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


@pytest.mark.parametrize(
    ("workflow", "provenance", "peer"),
    [
        ("release.yml", "release-gate", "publish-pypi.yml"),
        ("release.yml", "custom-release-provenance", "publish-pypi.yml"),
    ],
)
def test_each_caller_names_its_own_file_and_the_other(workflow, provenance, peer):
    """The check finds this push's own run by the caller's file name, so a caller must
    name itself, and the peer must be the other release workflow."""
    with_ = load(workflow)["jobs"][provenance].get("with", {})
    assert with_.get("own-workflow") == workflow
    assert with_.get("peer-workflow") == peer


def test_the_manual_dispatch_reaches_the_check_on_a_tag():
    """`task release` dispatches publish-pypi.yml on an existing tag. That run is not a push, so
    the check anchors it on the push it publishes."""
    assert "workflow_dispatch" in load("publish-pypi.yml")["on"]
    context = {
        "inputs.require-candidate": True,
        "inputs.peer-workflow": "release.yml",
        "github.ref_type": "tag",
    }
    assert evaluate(peer_step()["if"], context) is True


def test_publish_pypi_runs_no_gate_and_waits_for_no_peer():
    # The release gate ran in the merge queue's release build (release-build.yml), so the tag
    # runs none. Its provenance call keeps the tag ruleset check and skips the passed-candidate
    # check: the queue built and tested this very commit.
    jobs = load("publish-pypi.yml")["jobs"]
    job = jobs["provenance"]
    assert job["uses"] == f"./.github/workflows/{PROVENANCE}"
    assert job["with"] == {"require-candidate": "false"}
    assert "release-gate" not in jobs
    assert "release-gate" in load("release-build.yml")["jobs"]


def test_release_waits_for_the_pypi_workflows_gate():
    job = load("release.yml")["jobs"]["custom-release-provenance"]
    assert job["uses"] == f"./.github/workflows/{PROVENANCE}"
    assert job.get("with", {}).get("peer-workflow") == "publish-pypi.yml"
    assert job.get("with", {}).get("own-workflow") == "release.yml"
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


@pytest.mark.parametrize(("workflow", "root"), [("release.yml", "route")])
def test_a_gate_job_waits_for_no_provenance_job_so_the_two_waits_cannot_deadlock(
    workflow, root
):
    jobs = load(workflow)["jobs"]
    assert needs_of(jobs["release-gate"]) == [root]
    assert ancestors(jobs, "release-gate").isdisjoint(PROVENANCE_JOBS)
