#!/usr/bin/env python3
"""Open, update or close the one tracking issue of a failed nightly.

nightly.yml runs this as its last job, with the result of each job it needs as JSON in
`NEEDS`. A failed or cancelled job opens the issue labelled `nightly-failure`, or adds a
comment to the open one, and a run with none closes it. The REST API only, through `gh api`.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys

LABEL = "nightly-failure"
TITLE = "Nightly failed on main"
BAD = {"failure", "cancelled"}


def failing_jobs(needs: dict[str, dict[str, str]]) -> list[str]:
    """The names of the jobs whose result is a failure, sorted."""
    return sorted(name for name, job in needs.items() if job.get("result") in BAD)


def report(failed: list[str], run_url: str, sha: str) -> str:
    jobs = "\n".join(f"- `{name}`" for name in failed)
    return f"Run: {run_url}\nCommit: {sha}\n\nFailing jobs:\n{jobs}\n"


def gh(*args: str, stdin: str | None = None) -> str:
    done = subprocess.run(
        ["gh", "api", *args], input=stdin, capture_output=True, text=True, check=False
    )
    if done.returncode != 0:
        sys.exit(f"gh api {args[0]} failed: {done.stderr.strip()}")
    return done.stdout


def open_issue(repo: str) -> int | None:
    out = gh(f"repos/{repo}/issues?labels={LABEL}&state=open&per_page=1")
    issues = json.loads(out)
    return issues[0]["number"] if issues else None


def main() -> int:
    repo, run_url = os.environ["GITHUB_REPOSITORY"], os.environ["RUN_URL"]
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
        gh(f"repos/{repo}/labels", "-f", f"name={LABEL}", "-f", "color=d73a4a", "--silent")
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
