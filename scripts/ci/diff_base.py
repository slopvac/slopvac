"""The one diff base of a change, for the changed-files list and the selectors that add to it.

test.yml and ts-sdk.yml run this before ci-workflows' actions/changed-files and pass the
`sha` it writes to GITHUB_OUTPUT both as that action's `base-sha` and as the BASE_SHA of
os_surface.py and ts_sdk_paths.py, which add the deleted files the action leaves out. One
value for both keeps the list and the deletions on the same diff: each consumer that
resolved its own base could read a different tip of main.

A pull request's base is PR_BASE_SHA, its base commit. A merge group's is the merge base of
HEAD and the tip of QUEUE_BASE_REF (`merge_group.base_ref`) in this checkout, so the diff
holds this entry and every entry ahead of it. `merge_group.base_sha` is not used: it is the
entry ahead, and under HEADGREEN grouping that entry merges on the result of the group
behind it. The checkout needs `fetch-depth: 0`. An empty `sha` means the base is unknown,
and each selector then runs in full.

Usage: python3 scripts/ci/diff_base.py
"""

from __future__ import annotations

import os
import subprocess
import sys
from collections.abc import Mapping
from pathlib import Path


def diff_base(environ: Mapping[str, str], root: Path) -> str:
    """The base commit, or "" when it is unknown."""
    event = environ.get("EVENT_NAME", "")
    if event == "pull_request":
        return environ.get("PR_BASE_SHA", "")
    branch = environ.get("QUEUE_BASE_REF", "").removeprefix("refs/heads/")
    if event != "merge_group" or not branch:
        return ""
    base = _git(root, "merge-base", f"refs/remotes/origin/{branch}", "HEAD")
    # A base equal to HEAD means the branch holds the group already: its diff would be empty.
    if base is None or base == _git(root, "rev-parse", "HEAD"):
        return ""
    return base


def _git(root: Path, *args: str) -> str | None:
    proc = subprocess.run(["git", *args], cwd=root, capture_output=True, text=True, check=False)
    return proc.stdout.strip() if proc.returncode == 0 else None


def main() -> int:
    sha = diff_base(os.environ, Path.cwd())
    if sha:
        print(f"diff base: {sha}")
    else:
        print("::warning::no diff base, so the jobs that route by the changed files run in full")
    output = os.environ.get("GITHUB_OUTPUT")
    if output:
        with open(output, "a", encoding="utf-8") as handle:
            handle.write(f"sha={sha}\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
