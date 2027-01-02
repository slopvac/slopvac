"""The tag checks of publish-ts-sdk.yml, the TypeScript SDK publisher."""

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


# A dry run checks that the tag it names points at the commit of the verified build, as a real
# run does; the npm job checks it again after the approval.
def test_every_run_checks_the_tag_before_the_build_is_fetched(workflow: dict) -> None:
    validate = workflow["jobs"]["validate"]
    step = _step(validate, "Require the tag to point at this commit")
    assert "if" not in step
    assert step["env"] == TAG_CHECK_ENV
    assert step["run"].strip() == VERIFY_TAG
    assert workflow["jobs"]["verified"]["needs"] == "validate"


def test_the_npm_job_checks_the_tag_again_after_the_approval(workflow: dict) -> None:
    npm = workflow["jobs"]["npm"]
    assert npm["environment"]["name"] == "npm"
    names = [s.get("name") for s in npm["steps"]]
    recheck = names.index("Require the tag to still point at the built commit")
    assert recheck < names.index("Publish")
    step = npm["steps"][recheck]
    assert step["env"] == TAG_CHECK_ENV
    assert step["run"].strip() == VERIFY_TAG
