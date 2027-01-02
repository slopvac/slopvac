"""The tag checks and the npm serialization of publish-ts-sdk.yml, the TypeScript SDK publisher."""

from __future__ import annotations

from pathlib import Path

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github" / "workflows" / "publish-ts-sdk.yml"
VERIFY_TAG = 'python3 scripts/release_provenance.py verify-tag "$TAG" "$SHA"'
TAG_CHECK_ENV = {"TAG": "${{ inputs.tag || github.ref_name }}", "SHA": "${{ github.sha }}"}


@pytest.fixture(scope="module")
def workflow() -> dict:
    return yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))


def _step(job: dict, name: str) -> dict:
    steps = [s for s in job["steps"] if s.get("name") == name]
    assert len(steps) == 1, f"no single step named {name!r}"
    return steps[0]


# A tag check that a condition can skip, or whose failure the job ignores, checks nothing.
def _require_fatal_tag_check(job: dict, step: dict) -> None:
    assert "if" not in step
    assert "continue-on-error" not in step
    assert "continue-on-error" not in job
    assert step["env"] == TAG_CHECK_ENV
    assert step["run"].strip() == VERIFY_TAG


# A dry run checks that the tag it names points at the commit of the verified build, as a real
# run does; the npm job checks it again after the approval.
def test_every_run_checks_the_tag_before_the_build_is_fetched(workflow: dict) -> None:
    validate = workflow["jobs"]["validate"]
    assert "if" not in validate
    _require_fatal_tag_check(validate, _step(validate, "Require the tag to point at this commit"))
    assert workflow["jobs"]["verified"]["needs"] == "validate"


def test_the_npm_job_checks_the_tag_again_after_the_approval(workflow: dict) -> None:
    npm = workflow["jobs"]["npm"]
    assert npm["environment"]["name"] == "npm"
    names = [s.get("name") for s in npm["steps"]]
    recheck = names.index("Require the tag to still point at the built commit")
    assert recheck < names.index("Publish")
    _require_fatal_tag_check(npm, npm["steps"][recheck])


# npm checks the highest published version before a publish but writes `latest` without a
# condition, so two overlapping publishes can leave `latest` on the older release. The npm job
# is the only job that can publish, and one fixed group runs it for one tag at a time. `queue:
# max` keeps every waiting job: GitHub's default keeps one and cancels it when another arrives.
def test_npm_publishes_of_every_tag_run_one_at_a_time(workflow: dict) -> None:
    jobs = workflow["jobs"]
    assert jobs["npm"]["concurrency"] == {
        "group": "publish-ts-sdk-npm",
        "cancel-in-progress": False,
        "queue": "max",
    }
    writers = [
        name
        for name, job in jobs.items()
        if (job.get("permissions") or {}).get("id-token") == "write"
        or "NPM_TOKEN" in yaml.safe_dump(job)
    ]
    assert writers == ["npm"]
    publish = _step(jobs["npm"], "Publish")
    assert "scripts/publish.mjs publish" in publish["run"]
