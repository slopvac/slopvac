"""The tracking issue of a failed nightly lists the jobs that failed."""

from __future__ import annotations

import importlib.util
import json
import subprocess
import sys
from pathlib import Path
from typing import Any

import pytest
import yaml

SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "ci" / "nightly_issue.py"
SPEC = importlib.util.spec_from_file_location("nightly_issue", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
issue = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = issue
SPEC.loader.exec_module(issue)


def test_failed_and_cancelled_jobs_count_and_skipped_ones_do_not():
    needs = {
        "heavy": {"result": "failure"},
        "codeql": {"result": "cancelled"},
        "since": {"result": "success"},
        "plugins-check": {"result": "skipped"},
    }
    assert issue.failing_jobs(needs) == ["codeql", "heavy"]


def test_an_all_green_run_has_no_failing_job():
    assert issue.failing_jobs({"heavy": {"result": "success"}}) == []


def test_the_report_names_the_run_and_each_failing_job():
    body = issue.report(["heavy"], "https://example/run/1", "abc")
    assert "https://example/run/1" in body and "- `heavy`" in body


class FakeGitHub:
    """A stateful stand-in for the `gh api` calls the script makes.

    It keeps labels and issues like GitHub does: creating a label that exists answers
    HTTP 422 with an `already_exists` error on stdout, and closing an issue keeps its
    label, so the next red run finds the label already there.
    """

    def __init__(self):
        self.labels: set[str] = set()
        self.issues: list[dict[str, Any]] = []

    def __call__(self, argv, **_kwargs):
        assert argv[:2] == ["gh", "api"], argv
        path, rest = argv[2], argv[3:]
        fields = dict(
            rest[i + 1].split("=", 1) for i, flag in enumerate(rest) if flag == "-f"
        )
        method = (
            rest[rest.index("-X") + 1] if "-X" in rest else ("POST" if fields else "GET")
        )
        route, _, query = path.partition("?")
        parts = route.split("/")[3:]
        if parts == ["labels"] and method == "POST":
            if fields["name"] in self.labels:
                error = {
                    "message": "Validation Failed",
                    "errors": [
                        {"resource": "Label", "code": "already_exists", "field": "name"}
                    ],
                }
                return self.reply(
                    argv, error, code=1, stderr="Validation Failed (HTTP 422)"
                )
            self.labels.add(fields["name"])
            return self.reply(argv, {"name": fields["name"]})
        if parts == ["issues"] and method == "GET":
            assert f"labels={issue.LABEL}" in query and "state=open" in query, query
            found = [
                i
                for i in self.issues
                if i["state"] == "open" and issue.LABEL in i["labels"]
            ]
            return self.reply(argv, found[:1])
        if parts == ["issues"] and method == "POST":
            new = {
                "number": len(self.issues) + 1,
                "state": "open",
                "labels": [fields["labels[]"]],
                "comments": [],
            }
            self.issues.append(new)
            return self.reply(argv, new)
        if len(parts) == 3 and parts[2] == "comments":
            self.issues[int(parts[1]) - 1]["comments"].append(fields["body"])
            return self.reply(argv, {})
        if len(parts) == 2 and method == "PATCH":
            self.issues[int(parts[1]) - 1]["state"] = fields["state"]
            return self.reply(argv, {})
        raise AssertionError(f"unexpected call {argv}")

    @staticmethod
    def reply(argv, body, code=0, stderr=""):
        return subprocess.CompletedProcess(argv, code, json.dumps(body), stderr)


def run_nightly(monkeypatch, github, result: str, run: int) -> int:
    monkeypatch.setattr(issue.subprocess, "run", github)
    monkeypatch.setenv("GITHUB_REPOSITORY", "o/r")
    monkeypatch.setenv("RUN_URL", f"https://example/run/{run}")
    monkeypatch.setenv("GITHUB_SHA", "abc")
    monkeypatch.setenv("NEEDS", json.dumps({"heavy": {"result": result}}))
    return issue.main()


def test_red_green_red_opens_a_second_issue_and_leaves_it_open(monkeypatch):
    github = FakeGitHub()
    codes = [
        run_nightly(monkeypatch, github, result, run)
        for run, result in enumerate(["failure", "success", "failure"], start=1)
    ]
    assert codes == [0, 0, 0]
    assert [i["state"] for i in github.issues] == ["closed", "open"]


def test_a_label_error_other_than_already_exists_stops_the_script(monkeypatch):
    def refuse(argv, **_kwargs):
        if argv[2].endswith("/labels"):
            body = {"message": "Resource not accessible by integration"}
            return FakeGitHub.reply(argv, body, code=1, stderr="HTTP 403")
        return FakeGitHub.reply(argv, [])

    with pytest.raises(SystemExit) as stopped:
        _ = run_nightly(monkeypatch, refuse, "failure", 1)
    assert "HTTP 403" in str(stopped.value.code)


def test_only_a_scheduled_run_opens_or_closes_the_issue():
    # A manual dispatch, green or red, must not close the issue of a red scheduled nightly,
    # which the release gate judges; schedules run on the default branch only.
    workflow = Path(__file__).resolve().parents[1] / ".github" / "workflows" / "nightly.yml"
    job = yaml.safe_load(workflow.read_text(encoding="utf-8"))["jobs"]["nightly-issue"]
    assert job["if"] == "${{ always() && github.event_name == 'schedule' }}"
