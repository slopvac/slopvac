"""The daily flake report (flake-report.yml): a scheduled call of the shared workflow."""

from __future__ import annotations

import fnmatch
from pathlib import Path

import yaml

WORKFLOWS = Path(__file__).resolve().parents[1] / ".github" / "workflows"
SHARED = "sjors-agentic/ci-workflows/.github/workflows/"


def load(name: str) -> dict:
    # BaseLoader keeps `on` a string key and every scalar a string.
    return yaml.load((WORKFLOWS / name).read_text(), Loader=yaml.BaseLoader)


REPORT = load("flake-report.yml")


def test_the_report_runs_daily_and_on_demand_with_no_default_permissions():
    assert REPORT["on"] == {"schedule": [{"cron": "41 4 * * *"}], "workflow_dispatch": ""}
    assert REPORT["permissions"] == {}


def shared_pin() -> str:
    # The pin every shared-workflow call of test.yml uses; pinact keeps it a real commit.
    pins = {
        job["uses"].split("@")[1].split()[0]
        for job in load("test.yml")["jobs"].values()
        if str(job.get("uses", "")).startswith(SHARED)
    }
    (pin,) = pins
    return pin


def test_the_one_job_reads_the_runs_of_the_junit_uploading_workflows():
    (name, job), = REPORT["jobs"].items()
    assert name == "flake-report"
    assert job["uses"] == f"{SHARED}flake-report.yml@{shared_pin()}"
    assert job["permissions"] == {"actions": "read", "contents": "read"}
    assert job["with"] == {"workflows": "test.yml nightly.yml", "artifact-glob": "junit-*"}


def uploads(workflow: str, glob: str) -> list[str]:
    """Artifacts of `glob` that `workflow` uploads, following its reusable calls."""
    found = []
    for job in load(workflow)["jobs"].values():
        called = str(job.get("uses", ""))
        if called.startswith("./.github/workflows/"):
            found += uploads(called.rsplit("/", 1)[1], glob)
        found += [
            step["with"]["name"]
            for step in job.get("steps", [])
            if str(step.get("uses", "")).startswith("actions/upload-artifact@")
            and fnmatch.fnmatchcase(step["with"]["name"], glob)
        ]
    return found


def test_every_configured_workflow_uploads_an_artifact_matching_the_glob():
    config = REPORT["jobs"]["flake-report"]["with"]
    for workflow in config["workflows"].split():
        assert (WORKFLOWS / workflow).is_file()
        assert uploads(workflow, config["artifact-glob"]), f"{workflow} feeds the report nothing"
