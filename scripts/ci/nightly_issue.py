#!/usr/bin/env python3
"""Open, update or close the one tracking issue of a failed nightly.

nightly.yml runs this as its last job, with the result of each job it needs as JSON in
`NEEDS`. A failed or cancelled job opens the issue labelled `nightly-failure`, or adds a
comment to the open one, and a run with none closes it. A rerun of an older scheduled run
keeps the `schedule` event, so a run older than the newest completed scheduled run on main
changes nothing: its result is superseded. The REST API only, through `gh api`.

The weekly full-suite run (`NIGHTLY_SCOPE=full`) keeps its own issue, and only a newer full
run supersedes it, so a daily pass never closes a failure that only the whole suite shows.
Each run's title (`run-name` in nightly.yml) tells the two apart.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys

WORKFLOW = "nightly.yml"
# Per scope: the issue label, the issue title and the run title that nightly.yml's
# `run-name` gives a scheduled run of that scope.
SCOPES = {
    "surface": ("nightly-failure", "Nightly failed on main", "Nightly"),
    "full": (
        "nightly-full-failure",
        "Weekly full-suite nightly failed on main",
        "Nightly (full suite)",
    ),
}
# Enough runs to reach the latest of each scope: one full run a week among the daily ones.
RUNS_PAGE = 30
BAD = {"failure", "cancelled"}


def failing_jobs(needs: dict[str, dict[str, str]]) -> list[str]:
    """The names of the jobs whose result is a failure, sorted."""
    return sorted(name for name, job in needs.items() if job.get("result") in BAD)


def report(failed: list[str], run_url: str, sha: str) -> str:
    jobs = "\n".join(f"- `{name}`" for name in failed)
    return f"Run: {run_url}\nCommit: {sha}\n\nFailing jobs:\n{jobs}\n"


def _call(*args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["gh", "api", *args], capture_output=True, text=True, check=False
    )


def _fail(args: tuple[str, ...], done: subprocess.CompletedProcess[str]) -> None:
    sys.exit(f"gh api {args[0]} failed: {done.stderr.strip()}")


def gh(*args: str) -> str:
    done = _call(*args)
    if done.returncode != 0:
        _fail(args, done)
    return done.stdout


def _already_exists(stdout: str) -> bool:
    """Whether a failed `gh api` reply is GitHub's 422 for a name that is taken."""
    try:
        errors = json.loads(stdout).get("errors")
    except (json.JSONDecodeError, AttributeError):
        return False
    return isinstance(errors, list) and any(
        isinstance(e, dict) and e.get("code") == "already_exists" for e in errors
    )


def ensure_label(repo: str, label: str) -> None:
    """Create the label, or keep the one that is there: a closed issue keeps its label.

    Only GitHub's `already_exists` conflict counts as present; any other error stops.
    """
    args = (f"repos/{repo}/labels", "-f", f"name={label}", "-f", "color=d73a4a")
    done = _call(*args)
    if done.returncode != 0 and not _already_exists(done.stdout):
        _fail(args, done)


def open_issue(repo: str, label: str) -> int | None:
    out = gh(f"repos/{repo}/issues?labels={label}&state=open&per_page=1")
    issues = json.loads(out)
    return issues[0]["number"] if issues else None


def superseded(repo: str, run_number: int, run_title: str) -> bool:
    """Whether a newer scheduled nightly of the same scope has completed on main."""
    out = gh(
        f"repos/{repo}/actions/workflows/{WORKFLOW}/runs"
        f"?event=schedule&branch=main&status=completed&per_page={RUNS_PAGE}"
    )
    runs = json.loads(out).get("workflow_runs")
    if not isinstance(runs, list):
        sys.exit("gh api: the nightly run list is unreadable")
    return any(
        run.get("display_title") == run_title and run["run_number"] > run_number
        for run in runs
    )


def main() -> int:
    repo, run_url = os.environ["GITHUB_REPOSITORY"], os.environ["RUN_URL"]
    label, title, run_title = SCOPES[os.environ["NIGHTLY_SCOPE"]]
    if superseded(repo, int(os.environ["GITHUB_RUN_NUMBER"]), run_title):
        print(f"{run_url}: a newer scheduled nightly has completed; the issue stays as is")
        return 0
    failed = failing_jobs(json.loads(os.environ["NEEDS"]))
    number = open_issue(repo, label)
    if not failed:
        if number is not None:
            gh(
                f"repos/{repo}/issues/{number}/comments",
                "-f",
                f"body=The nightly passed: {run_url}",
            )
            gh(f"repos/{repo}/issues/{number}", "-X", "PATCH", "-f", "state=closed")
        return 0
    body = report(failed, run_url, os.environ["GITHUB_SHA"])
    if number is None:
        ensure_label(repo, label)
        gh(
            f"repos/{repo}/issues",
            "-f",
            f"title={title}",
            "-f",
            f"body={body}",
            "-f",
            f"labels[]={label}",
        )
    else:
        gh(f"repos/{repo}/issues/{number}/comments", "-f", f"body={body}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
