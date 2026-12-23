"""Structure of publish-crates.yml and the one-crate publish allowlist (bead slopvac-8l4.9.216.5)."""

from __future__ import annotations

import tomllib
from pathlib import Path

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github" / "workflows" / "publish-crates.yml"


@pytest.fixture(scope="module")
def workflow() -> dict:
    return yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))


def _publishable_crates() -> set[str]:
    workspace = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
    default = workspace["workspace"]["package"]["publish"]
    found = set()
    for manifest in sorted((ROOT / "crates").glob("*/Cargo.toml")):
        package = tomllib.loads(manifest.read_text(encoding="utf-8"))["package"]
        publish = package.get("publish", {})
        if publish == {"workspace": True}:
            publish = default
        if publish is not False:
            found.add(package["name"])
    return found


def test_only_slopvac_plugin_joins_the_publishable_crates() -> None:
    # frontmatter-spans was already publishable and has its own pipeline.
    assert _publishable_crates() == {"slopvac-plugin", "frontmatter-spans"}


def test_the_workflow_runs_on_prs_and_manual_dispatch_only(workflow: dict) -> None:
    triggers = workflow.get("on") or workflow[True]
    assert set(triggers) == {"pull_request", "workflow_dispatch"}
    assert "crates/slopvac-plugin/**" in triggers["pull_request"]["paths"]
    assert triggers["workflow_dispatch"]["inputs"]["dry-run"]["default"] is True


def test_permissions_default_to_none_and_no_job_gets_an_oidc_token(workflow: dict) -> None:
    assert workflow["permissions"] == {}
    for name, job in workflow["jobs"].items():
        assert job["permissions"] == {"contents": "read"}, name


def test_only_the_gated_job_sees_the_token(workflow: dict) -> None:
    jobs = workflow["jobs"]
    assert jobs["publish"]["environment"]["name"] == "crates-io"
    assert jobs["publish"]["needs"] == "dry-run"
    assert jobs["publish"]["if"] == "${{ needs.dry-run.outputs.publish == 'true' }}"
    assert "environment" not in jobs["dry-run"]
    with_secret = [
        (name, step.get("name"))
        for name, job in jobs.items()
        for step in job["steps"]
        if "secrets." in str(step.get("env", ""))
    ]
    assert with_secret == [("publish", "Publish")]


def test_dry_run_never_publishes_and_publish_is_not_a_dry_run(workflow: dict) -> None:
    jobs = workflow["jobs"]
    runs = {
        name: [str(s.get("run", "")) for s in job["steps"] if "cargo publish" in str(s.get("run", ""))]
        for name, job in jobs.items()
    }
    assert runs["dry-run"] == ["cargo publish --dry-run --locked -p slopvac-plugin"]
    assert runs["publish"] == ["cargo publish --locked -p slopvac-plugin"]


def test_checkouts_use_the_event_commit_and_keep_no_credentials(workflow: dict) -> None:
    for name, job in workflow["jobs"].items():
        for step in job["steps"]:
            if str(step.get("uses", "")).startswith("actions/checkout@"):
                assert step["with"]["ref"] == "${{ github.sha }}", name
                assert step["with"]["persist-credentials"] is False, name
