"""The commit whose diff to HEAD gives the files a change deleted (os_surface.py, ts_sdk_paths.py).

ci-workflows' actions/changed-files lists no deleted file, so the callers add them from git,
with the diff base that action uses. A pull request's is BASE_SHA, its base commit. A merge
group's is the merge base of HEAD and the tip of QUEUE_BASE_REF (`merge_group.base_ref`), so
the diff holds this entry and every entry ahead of it. `merge_group.base_sha` is not used: it
is the entry ahead, and under HEADGREEN grouping that entry merges on the result of the group
behind it. The checkout needs `fetch-depth: 0`.
"""

from __future__ import annotations

import subprocess
from collections.abc import Mapping
from pathlib import Path


def deleted_base(environ: Mapping[str, str], root: Path) -> str | None:
    """The base commit, "" when the event gives none, None when a merge group's is unknown."""
    if environ.get("EVENT_NAME", "") != "merge_group":
        return environ.get("BASE_SHA", "")
    branch = environ.get("QUEUE_BASE_REF", "").removeprefix("refs/heads/")
    base = _git(root, "merge-base", f"refs/remotes/origin/{branch}", "HEAD")
    # A base equal to HEAD means the branch holds the group already: its diff would be empty.
    if base is None or base == _git(root, "rev-parse", "HEAD"):
        return None
    return base


def _git(root: Path, *args: str) -> str | None:
    proc = subprocess.run(["git", *args], cwd=root, capture_output=True, text=True, check=False)
    return proc.stdout.strip() if proc.returncode == 0 else None
