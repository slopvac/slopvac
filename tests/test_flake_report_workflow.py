"""The daily flake report (flake-report.yml): a scheduled call of the shared workflow."""

from __future__ import annotations

from pathlib import Path

import yaml

WORKFLOWS = Path(__file__).resolve().parents[1] / ".github" / "workflows"
PIN = "e8f08c94d8e81f04adef68b00203fc6ef20312a6"


def load(name: str) -> dict:
    # BaseLoader keeps `on` a string key and every scalar a string.
    return yaml.load((WORKFLOWS / name).read_text(), Loader=yaml.BaseLoader)


REPORT = load("flake-report.yml")


def test_the_report_runs_daily_and_on_demand_with_no_default_permissions():
    assert REPORT["on"] == {"schedule": [{"cron": "41 4 * * *"}], "workflow_dispatch": ""}
    assert REPORT["permissions"] == {}


def test_the_one_job_reads_the_runs_of_the_junit_uploading_workflows():
    (name, job), = REPORT["jobs"].items()
    assert name == "flake-report"
    assert job["uses"] == f"sjors-agentic/ci-workflows/.github/workflows/flake-report.yml@{PIN}"
    assert job["permissions"] == {"actions": "read", "contents": "read"}
    assert job["with"] == {"workflows": "test.yml nightly.yml", "artifact-glob": "junit-*"}


def test_the_named_workflows_exist_and_upload_matching_artifacts():
    for workflow in REPORT["jobs"]["flake-report"]["with"]["workflows"].split():
        assert (WORKFLOWS / workflow).is_file()
    uploaded = [
        step["with"]["name"]
        for name in ("test.yml", "heavy.yml")
        for job in load(name)["jobs"].values()
        for step in job.get("steps", [])
        if str(step.get("uses", "")).startswith("actions/upload-artifact@")
        and str(step["with"]["name"]).startswith("junit-")
    ]
    assert uploaded
