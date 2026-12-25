#!/usr/bin/env python3
"""Open, update or close the one tracking issue of a failed nightly.

nightly.yml runs this as its last job, with the result of each job it needs as JSON in
`NEEDS`. A failed or cancelled job opens the issue labelled `nightly-failure`, or adds a
comment to the open one, and a run with none closes it. A rerun of an older scheduled run
keeps the `schedule` event, so a run older than the newest completed scheduled run on main
changes nothing: its result is superseded. The REST API only, through `gh api`.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys

LABEL = "nightly-failure"
TITLE = "Nightly failed on main"
WORKFLOW = "nightly.yml"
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


def ensure_label(repo: str) -> None:
    """Create the label, or keep the one that is there: a closed issue keeps its label.

    Only GitHub's `already_exists` conflict counts as present; any other error stops.
    """
    args = (f"repos/{repo}/labels", "-f", f"name={LABEL}", "-f", "color=d73a4a")
    done = _call(*args)
    if done.returncode != 0 and not _already_exists(done.stdout):
        _fail(args, done)


def open_issue(repo: str) -> int | None:
    out = gh(f"repos/{repo}/issues?labels={LABEL}&state=open&per_page=1")
    issues = json.loads(out)
    return issues[0]["number"] if issues else None


def superseded(repo: str, run_number: int) -> bool:
    """Whether a newer scheduled nightly on main has completed since this run started."""
    out = gh(
        f"repos/{repo}/actions/workflows/{WORKFLOW}/runs"
        "?event=schedule&branch=main&status=completed&per_page=1"
    )
    runs = json.loads(out).get("workflow_runs")
    if not isinstance(runs, list):
        sys.exit("gh api: the nightly run list is unreadable")
    return bool(runs) and runs[0]["run_number"] > run_number


def main() -> int:
    repo, run_url = os.environ["GITHUB_REPOSITORY"], os.environ["RUN_URL"]
    if superseded(repo, int(os.environ["GITHUB_RUN_NUMBER"])):
        print(f"{run_url}: a newer scheduled nightly has completed; the issue stays as is")
        return 0
    failed = failing_jobs(json.loads(os.environ["NEEDS"]))
    number = open_issue(repo)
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
        ensure_label(repo)
        gh(
            f"repos/{repo}/issues",
            "-f",
            f"title={TITLE}",
            "-f",
            f"body={body}",
            "-f",
            f"labels[]={LABEL}",
        )
    else:
        gh(f"repos/{repo}/issues/{number}/comments", "-f", f"body={body}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
