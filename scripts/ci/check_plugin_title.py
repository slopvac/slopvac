#!/usr/bin/env python3
"""Fail a pull request that adds or removes a plugins/<name>/ directory under a releasing title.

Release-please 17.6.0 counts release-please-config.json and .release-please-manifest.json
for the root package, so a commit of a releasing type (see below) that adds or
removes a plugin directory bumps the binary. docs/release/distribution.md, under
"Add a plugin without a binary release", says to use a `chore:` title for that PR. This
check enforces it.

Environment:

* EVENT_NAME: `pull_request` checks the PR title and `merge_group` checks the subject of
  the queue's squash commit, which is the title that lands. Any other event prints a skip
  notice and exits 0.
* PR_TITLE: the PR title from the event. A re-run reuses the event, so when PR_NUMBER and
  REPO are set the check reads the current title through `gh api` instead. The title is
  untrusted: it is only parsed, never echoed or run.
* BASE_SHA: the PR base commit. The check compares the plugin directories in it with
  those in HEAD, so a change inside an existing plugin never counts. In the merge queue
  the check compares HEAD with its parent instead, the entry's own change.

The releasing types are the changelog sections that release-please-config.json does not
hide, plus any `!` commit.

Exit 0 when the check passes or skips, 1 when the title is refused, 2 on a missing
variable or a git failure.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
from collections.abc import Sequence
from pathlib import Path

DOC = "docs/release/distribution.md"
DOC_HEADING = "Add a plugin without a binary release"
CONFIG = Path(__file__).resolve().parents[2] / "release-please-config.json"
TITLE = re.compile(r"^(?P<type>[A-Za-z]+)(?:\([^()\r\n]*\))?(?P<bang>!)?:")
NAME = re.compile(r"^[A-Za-z0-9._-]+$")


class GitError(RuntimeError):
    """A git or gh command failed."""


def releasing_types() -> set[str]:
    """The commit types release-please shows in a changelog, so a commit of one releases."""
    sections = json.loads(CONFIG.read_text())["changelog-sections"]
    return {s["type"] for s in sections if not s.get("hidden", False)}


def releasing(title: str) -> bool:
    """True when release-please would count this title as a release."""
    match = TITLE.match(title.strip())
    if match is None:
        return False
    return bool(match["bang"]) or match["type"].lower() in releasing_types()


def output(args: list[str], what: str) -> str:
    try:
        done = subprocess.run(args, capture_output=True, text=True, check=False)
    except OSError as error:
        raise GitError(f"cannot read {what}") from error
    if done.returncode != 0:
        raise GitError(f"cannot read {what}")
    return done.stdout


def current_title(event: str) -> str | None:
    """The title that lands: the queue's squash subject, or the PR's current title."""
    if event == "merge_group":
        return output(
            ["git", "log", "-1", "--format=%s", "HEAD"], "the merge commit"
        ).strip()
    number, repo = os.environ.get("PR_NUMBER"), os.environ.get("REPO")
    if number and repo:
        api = ["gh", "api", f"repos/{repo}/pulls/{number}", "--jq", ".title"]
        return output(api, "the pull request title").rstrip("\n")
    return os.environ.get("PR_TITLE")


def plugin_dirs(rev: str) -> set[str]:
    """The plugins/<name> directories in a revision."""
    # A revision with no plugins/ directory lists nothing; any failure is an error, never
    # an empty set, so a broken read cannot pass as "no plugin changed".
    listing = output(
        ["git", "ls-tree", "-d", "--name-only", "-z", rev, "plugins/"],
        f"revision {rev}",
    )
    return {
        p for p in listing.split("\0") if p and NAME.match(p.removeprefix("plugins/"))
    }


def main(argv: Sequence[str]) -> int:
    del argv
    event = os.environ.get("EVENT_NAME", "")
    if event not in {"pull_request", "merge_group"}:
        print("skip: the plugin title check runs on pull requests and the merge queue")
        return 0
    # A queue entry's HEAD is its own squash commit on top of the entries ahead of it, so
    # it compares with its parent; the queue base would also count those earlier entries.
    base = "HEAD^" if event == "merge_group" else os.environ.get("BASE_SHA")
    try:
        title = current_title(event)
        if title is None or not base:
            print("::error::PR_TITLE and BASE_SHA must be set")
            return 2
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
        f'"{DOC_HEADING}", then re-run this job; it reads the current title.'
    )
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
