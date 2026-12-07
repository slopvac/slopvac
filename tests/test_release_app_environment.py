"""A job that reads the release App private key runs in the `release-app` environment.

The environment's deployment policy then guards every mint of the App token, and a
repository-level copy of the key is never what a job reads. A reusable workflow cannot
receive an environment secret through `secrets:`, so no workflow passes the key down.
"""

from __future__ import annotations

from pathlib import Path

import yaml

WORKFLOWS = Path(__file__).resolve().parent.parent / ".github" / "workflows"
KEY = "RELEASE_APP_PRIVATE_KEY"
ENVIRONMENT = "release-app"

# `release-provenance.yml` also runs on pull requests, where it mints nothing and the
# environment's branch policy would refuse the pull-request ref. The environment is
# conditional there, with the same condition as the mint step.
CONDITIONAL = (
    "${{ (github.ref_type == 'tag' || inputs.tag != '') && 'release-app' || '' }}"
)
CONDITIONAL_JOBS = {"release-provenance.yml:provenance": CONDITIONAL}


def load() -> dict[str, dict]:
    return {
        p.name: yaml.safe_load(p.read_text())
        for p in sorted(WORKFLOWS.glob("*.yml"))
    }


def mentions_key(node: object) -> bool:
    if isinstance(node, str):
        return KEY in node
    if isinstance(node, dict):
        return any(mentions_key(k) or mentions_key(v) for k, v in node.items())
    if isinstance(node, list):
        return any(mentions_key(item) for item in node)
    return False


def environment_of(job: dict) -> str | None:
    environment = job.get("environment")
    if isinstance(environment, dict):
        environment = environment.get("name")
    return environment if isinstance(environment, str) else None


def test_every_job_that_reads_the_release_app_key_declares_release_app():
    wrong = []
    readers = set()
    for name, workflow in load().items():
        for job_id, job in (workflow.get("jobs") or {}).items():
            if not mentions_key(job):
                continue
            key = f"{name}:{job_id}"
            readers.add(key)
            if environment_of(job) != CONDITIONAL_JOBS.get(key, ENVIRONMENT):
                wrong.append(key)
    assert wrong == []
    assert {"release-please.yml:release-please", "release.yml:host"} <= readers


def test_no_workflow_passes_the_key_to_a_reusable_workflow():
    passing = [
        name
        for name, workflow in load().items()
        for job in (workflow.get("jobs") or {}).values()
        if "uses" in job and mentions_key(job.get("secrets"))
    ]
    declaring = [
        name
        for name, workflow in load().items()
        if mentions_key((workflow.get("on") or workflow.get(True) or {}).get("workflow_call"))
    ]
    assert passing == [] and declaring == []


def test_the_key_is_not_mentioned_outside_jobs():
    assert [
        name
        for name, workflow in load().items()
        if mentions_key({k: v for k, v in workflow.items() if k != "jobs"})
    ] == []
