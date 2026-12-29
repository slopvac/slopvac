"""The tracking issue of a failed nightly lists the jobs that failed."""

from __future__ import annotations

import importlib.util
import json
import subprocess
import sys
import urllib.parse
from pathlib import Path
from typing import Any

import pytest
import yaml

from tests.workflow_expr import render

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


@pytest.mark.parametrize(
    ("result", "failing"),
    [("skipped", []), ("success", []), ("failure", ["accuracy"])],
)
def test_the_issue_passes_a_skipped_accuracy_fallback_and_reports_a_failed_one(result, failing):
    # nightly.yml runs the accuracy gate only when the heavy tier is skipped.
    workflow = Path(__file__).resolve().parents[1] / ".github" / "workflows" / "nightly.yml"
    jobs = yaml.safe_load(workflow.read_text(encoding="utf-8"))["jobs"]
    assert {"heavy", "accuracy"} <= set(jobs["nightly-issue"]["needs"])
    needs = {"heavy": {"result": "success"}, "accuracy": {"result": result}}
    assert issue.failing_jobs(needs) == failing


def test_the_report_names_the_run_and_each_failing_job():
    body = issue.report(["heavy"], "https://example/run/1", "abc")
    assert "https://example/run/1" in body and "- `heavy`" in body


class FakeGitHub:
    """A stateful stand-in for the `gh api` calls the script makes.

    It keeps labels, issues and completed scheduled runs like GitHub does: creating a
    label that exists answers HTTP 422 with an `already_exists` error on stdout, closing
    an issue keeps its label, so the next red run finds the label already there, and the
    run list honours its filters and lists the newest run first.
    """

    def __init__(self):
        self.labels: set[str] = set()
        self.issues: list[dict[str, Any]] = []
        # (run_number, display_title) of each completed scheduled run.
        self.completed: list[tuple[int, str]] = []
        self.routes = {
            "POST labels": self.create_label,
            "GET issues": self.list_issues,
            "POST issues": self.create_issue,
            "POST issues/#/comments": self.comment,
            "PATCH issues/#": self.edit_issue,
            "GET actions/workflows/nightly.yml/runs": self.list_runs,
        }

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
        shape = "/".join("#" if part.isdigit() else part for part in parts)
        handler = self.routes.get(f"{method} {shape}")
        if handler is None:
            raise AssertionError(f"unexpected call {argv}")
        body, code, stderr = handler(parts, fields, query)
        return self.reply(argv, body, code=code, stderr=stderr)

    def create_label(self, _parts, fields, _query):
        if fields["name"] in self.labels:
            error = {
                "message": "Validation Failed",
                "errors": [
                    {"resource": "Label", "code": "already_exists", "field": "name"}
                ],
            }
            return error, 1, "Validation Failed (HTTP 422)"
        self.labels.add(fields["name"])
        return {"name": fields["name"]}, 0, ""

    def list_issues(self, _parts, _fields, query):
        params = dict(urllib.parse.parse_qsl(query))
        assert params.get("state") == "open", query
        found = [
            i for i in self.issues if i["state"] == "open" and params["labels"] in i["labels"]
        ]
        return found[:1], 0, ""

    def create_issue(self, _parts, fields, _query):
        new = {
            "number": len(self.issues) + 1,
            "state": "open",
            "labels": [fields["labels[]"]],
            "title": fields["title"],
            "comments": [],
        }
        self.issues.append(new)
        return new, 0, ""

    def comment(self, parts, fields, _query):
        self.issues[int(parts[1]) - 1]["comments"].append(fields["body"])
        return {}, 0, ""

    def edit_issue(self, parts, fields, _query):
        self.issues[int(parts[1]) - 1]["state"] = fields["state"]
        return {}, 0, ""

    def list_runs(self, _parts, _fields, query):
        params = dict(urllib.parse.parse_qsl(query))
        filters = {k: params.get(k) for k in ("event", "branch", "status")}
        assert filters == {"event": "schedule", "branch": "main", "status": "completed"}
        newest = sorted(self.completed, reverse=True)[: int(params.get("per_page", "30"))]
        runs = [{"run_number": n, "display_title": title} for n, title in newest]
        return {"workflow_runs": runs}, 0, ""

    @staticmethod
    def reply(argv, body, code=0, stderr=""):
        return subprocess.CompletedProcess(argv, code, json.dumps(body), stderr)


def run_nightly(monkeypatch, github, result: str, run: int, scope: str = "surface") -> int:
    monkeypatch.setattr(issue.subprocess, "run", github)
    monkeypatch.setenv("GITHUB_REPOSITORY", "o/r")
    monkeypatch.setenv("RUN_URL", f"https://example/run/{run}")
    monkeypatch.setenv("GITHUB_SHA", "abc")
    monkeypatch.setenv("GITHUB_RUN_NUMBER", str(run))
    monkeypatch.setenv("NEEDS", json.dumps({"heavy": {"result": result}}))
    monkeypatch.setenv("NIGHTLY_SCOPE", scope)
    code = issue.main()
    github.completed.append((run, issue.SCOPES[scope][2]))
    return code


def test_red_green_red_opens_a_second_issue_and_leaves_it_open(monkeypatch):
    github = FakeGitHub()
    codes = [
        run_nightly(monkeypatch, github, result, run)
        for run, result in enumerate(["failure", "success", "failure"], start=1)
    ]
    assert codes == [0, 0, 0]
    assert [i["state"] for i in github.issues] == ["closed", "open"]


def test_a_passing_rerun_of_an_older_nightly_leaves_the_newer_failure_open(monkeypatch):
    github = FakeGitHub()
    _ = run_nightly(monkeypatch, github, "success", 1)
    _ = run_nightly(monkeypatch, github, "failure", 2)
    github.completed.remove((1, "Nightly"))  # a rerun puts run 1 back in progress
    _ = run_nightly(monkeypatch, github, "success", 1)
    assert [(i["state"], len(i["comments"])) for i in github.issues] == [("open", 0)]
    github.completed.remove((2, "Nightly"))  # a rerun of the newest run still closes the issue
    _ = run_nightly(monkeypatch, github, "success", 2)
    assert [(i["state"], len(i["comments"])) for i in github.issues] == [("closed", 1)]


def test_a_daily_pass_leaves_the_weekly_full_suite_failure_open(monkeypatch):
    github = FakeGitHub()
    _ = run_nightly(monkeypatch, github, "failure", 1, scope="full")
    _ = run_nightly(monkeypatch, github, "success", 2)
    _ = run_nightly(monkeypatch, github, "failure", 3)
    states = [(i["title"], i["state"]) for i in github.issues]
    assert states == [(issue.SCOPES["full"][1], "open"), (issue.SCOPES["surface"][1], "open")]
    _ = run_nightly(monkeypatch, github, "success", 4, scope="full")
    assert [i["state"] for i in github.issues] == ["closed", "open"]


def test_the_run_titles_are_the_ones_nightly_yml_names_its_runs():
    workflow = Path(__file__).resolve().parents[1] / ".github" / "workflows" / "nightly.yml"
    run_name = yaml.safe_load(workflow.read_text(encoding="utf-8"))["run-name"]
    assert {
        scope: render(run_name, {"github.event.schedule": cron})
        for scope, cron in [("full", "41 3 * * 1"), ("surface", "41 3 * * 0,2-6")]
    } == {scope: titles[2] for scope, titles in issue.SCOPES.items()}


def test_a_label_error_other_than_already_exists_stops_the_script(monkeypatch):
    def refuse(argv, **_kwargs):
        if argv[2].endswith("/labels"):
            body = {"message": "Resource not accessible by integration"}
            return FakeGitHub.reply(argv, body, code=1, stderr="HTTP 403")
        if argv[2].startswith("repos/o/r/actions/"):
            return FakeGitHub.reply(argv, {"workflow_runs": []})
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
