#!/usr/bin/env python3
"""Fail a pull request that adds or removes a plugins/<name>/ directory under a releasing title.

Release-please 17.6.0 counts release-please-config.json and .release-please-manifest.json
for the root package, so a `feat`, `fix` or `perf` commit (or any `!` commit) that adds or
removes a plugin directory bumps the binary. docs/release/distribution.md, under
"Add a plugin without a binary release", says to use a `chore:` title for that PR. This
check enforces it.

Environment:

* EVENT_NAME: only `pull_request` is checked; any other event prints a skip notice and
  exits 0 (a merge-queue entry has no PR title).
* PR_TITLE: the PR title. It is untrusted: it is only parsed, never echoed or run.
* BASE_SHA: the PR base commit. The check compares the plugin directories in it with
  those in HEAD, so a change inside an existing plugin never counts.

Exit 0 when the check passes or skips, 1 when the title is refused, 2 on a missing
variable or a git failure.
"""

from __future__ import annotations

import os
import re
import subprocess
import sys
from collections.abc import Sequence

DOC = "docs/release/distribution.md"
DOC_HEADING = "Add a plugin without a binary release"
RELEASING_TYPES = {"feat", "fix", "perf"}
TITLE = re.compile(r"^(?P<type>[A-Za-z]+)(?:\([^()\r\n]*\))?(?P<bang>!)?:")
NAME = re.compile(r"^[A-Za-z0-9._-]+$")


class GitError(RuntimeError):
    """A git command failed."""


def releasing(title: str) -> bool:
    """True when release-please would count this title as a release."""
    match = TITLE.match(title.strip())
    if match is None:
        return False
    return bool(match["bang"]) or match["type"].lower() in RELEASING_TYPES


def plugin_dirs(rev: str) -> set[str]:
    """The plugins/<name> directories in a revision."""
    done = subprocess.run(
        ["git", "ls-tree", "-d", "--name-only", "-z", rev, "plugins/"],
        capture_output=True,
        text=True,
        check=False,
    )
    if done.returncode != 0:
        # A revision with no plugins/ directory lists nothing; a bad revision fails.
        verify = subprocess.run(
            ["git", "rev-parse", "--verify", "--quiet", f"{rev}^{{commit}}"],
            capture_output=True,
            check=False,
        )
        if verify.returncode != 0:
            raise GitError(f"cannot read revision {rev}")
        return set()
    return {
        p
        for p in done.stdout.split("\0")
        if p and NAME.match(p.removeprefix("plugins/"))
    }


def main(argv: Sequence[str]) -> int:
    del argv
    if os.environ.get("EVENT_NAME") != "pull_request":
        print(
            "skip: the plugin title check reads a pull request title; not a pull request"
        )
        return 0
    title, base = os.environ.get("PR_TITLE"), os.environ.get("BASE_SHA")
    if title is None or not base:
        print("::error::PR_TITLE and BASE_SHA must be set")
        return 2
    try:
        before, after = plugin_dirs(base), plugin_dirs("HEAD")
    except GitError as error:
        print(f"::error::{error}")
        return 2
    changed = sorted(before ^ after)
    if not changed or not releasing(title):
        return 0
    names = ", ".join(f"{d} ({'added' if d in after else 'removed'})" for d in changed)
    print(
        f"::error::this PR adds or removes a plugin directory ({names}) under a title that "
        "release-please counts as a release, which would bump the binary. Retitle the PR "
        f"with a non-releasing type such as `chore:`, as `{DOC}` describes under "
        f'"{DOC_HEADING}", then re-run this job.'
    )
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
