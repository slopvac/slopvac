"""The diff bases of a change, for the changed-files list and the selectors that add to it.

test.yml and ts-sdk.yml run this before ci-workflows' actions/changed-files. It writes two
commits to GITHUB_OUTPUT. `sha` is that action's `base-sha` and the BASE_SHA of
os_surface.py and ts_sdk_paths.py, which add the files deleted since it that the action
leaves out. One value for both keeps the list and the deletions on the same diff: each
consumer that resolved its own base could read a different tip of main. `entry_sha` is the
selectors' ENTRY_BASE_SHA, and they add every path changed since it.

A pull request's two bases are both PR_BASE_SHA, its base commit. A merge group's `sha` is
the merge base of HEAD and the tip of QUEUE_BASE_REF (`merge_group.base_ref`) in this
checkout, so the diff holds this entry and every entry ahead of it. Its `entry_sha` is
QUEUE_BASE_SHA (`merge_group.base_sha`), the entry ahead, so the diff holds this entry's
own changes. The group diff alone can miss them: a file the entry ahead adds and this entry
deletes is absent at both ends of it. The checkout needs `fetch-depth: 0`. Empty values
mean a base is unknown, and each selector then runs in full.

Usage: python3 scripts/ci/diff_base.py
"""

from __future__ import annotations

import os
import subprocess
import sys
from collections.abc import Mapping
from pathlib import Path


def diff_bases(environ: Mapping[str, str], root: Path) -> tuple[str, str]:
    """The group base and the entry base, or two empty strings when either is unknown."""
    event = environ.get("EVENT_NAME", "")
    if event == "pull_request":
        base = environ.get("PR_BASE_SHA", "")
        return base, base
    entry = environ.get("QUEUE_BASE_SHA", "")
    branch = environ.get("QUEUE_BASE_REF", "").removeprefix("refs/heads/")
    if event != "merge_group" or not branch or not entry:
        return "", ""
    base = _git(root, "merge-base", f"refs/remotes/origin/{branch}", "HEAD")
    # A base equal to HEAD means the branch holds the group already: its diff would be empty.
    if base is None or base == _git(root, "rev-parse", "HEAD"):
        return "", ""
    return base, entry


def _git(root: Path, *args: str) -> str | None:
    proc = subprocess.run(["git", *args], cwd=root, capture_output=True, text=True, check=False)
    return proc.stdout.strip() if proc.returncode == 0 else None


def main() -> int:
    sha, entry_sha = diff_bases(os.environ, Path.cwd())
    if sha:
        print(f"diff base: {sha}, entry base: {entry_sha}")
    else:
        print("::warning::no diff base, so the jobs that route by the changed files run in full")
    output = os.environ.get("GITHUB_OUTPUT")
    if output:
        with open(output, "a", encoding="utf-8") as handle:
            handle.write(f"sha={sha}\nentry_sha={entry_sha}\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
