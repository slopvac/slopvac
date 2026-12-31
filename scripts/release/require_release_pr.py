"""Require that a stable release push is the merge of release-please's release PR.

The ``stable-release`` job of ``release-stable.yml`` runs this before it creates the release
branch or dispatches release.yml::

    python3 scripts/release/require_release_pr.py SHA --repo O/R --bot LOGIN

A push to main that moves the root package of ``.release-please-manifest.json`` to a stable
X.Y.Z releases only when SHA is the merge commit of exactly one merged pull request, and that
pull request is release-please's release PR:

* the release App opened it: its author is LOGIN, ``<app slug>[bot]``;
* its head branch starts with ``release-please--`` and lives in O/R, not in a fork;
* its base branch is ``main``;
* it carries the ``autorelease: pending`` label. In stable mode the root package sets
  ``skip-github-release``, so release-please leaves the merged PR pending until
  ``release-after.yml`` relabels it ``autorelease: tagged``.

It reads the pull requests of the commit (``repos/O/R/commits/SHA/pulls``) with ``GH_TOKEN``.
Exit 0 names the release PR. An API error, a malformed or full page, zero or several merged
pull requests with merge commit SHA, or one that is not the release PR exits 1 with the reason
on stderr, so the job stops before the release branch and the dispatch.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from collections.abc import Callable, Sequence

Runner = Callable[[Sequence[str]], str]

RELEASE_BRANCH_PREFIX = "release-please--"
BASE_BRANCH = "main"
PENDING_LABEL = "autorelease: pending"
PER_PAGE = 100
_SHA = re.compile(r"[0-9a-f]{40}")
_REPO = re.compile(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+")


def gh(argv: Sequence[str]) -> str:
    """Run ``gh`` with ``argv`` and the ``GH_TOKEN`` of the environment."""
    done = subprocess.run(argv, capture_output=True, check=False, timeout=120)
    if done.returncode != 0:
        stderr = done.stderr.decode("utf-8", errors="replace").strip()
        raise RuntimeError(f"{' '.join(argv[:3])} failed: {stderr}")
    return done.stdout.decode("utf-8")


def merged_prs(sha: str, repo: str, run: Runner) -> list[dict[str, object]]:
    """The merged pull requests whose merge commit is ``sha``; fails closed on a bad answer."""
    url = f"repos/{repo}/commits/{sha}/pulls?per_page={PER_PAGE}"
    text = run(["gh", "api", url])
    try:
        data = json.loads(text)
    except json.JSONDecodeError as err:
        raise ValueError(f"{url} is not JSON: {err}") from err
    if not isinstance(data, list) or not all(isinstance(pr, dict) for pr in data):
        raise ValueError(f"{url} holds no pull request list")
    if len(data) >= PER_PAGE:
        raise ValueError(f"{url} lists {len(data)} pull requests; refusing to guess")
    return [pr for pr in data if pr.get("merged_at") and pr.get("merge_commit_sha") == sha]


def _field(value: object, *keys: str) -> object:
    for key in keys:
        value = value.get(key) if isinstance(value, dict) else None
    return value


def release_pr_problems(pr: dict[str, object], repo: str, bot: str) -> list[str]:
    """Why ``pr`` is not the release PR that ``bot`` opened in ``repo``; empty when it is."""
    problems = []
    author = _field(pr, "user", "login")
    if author != bot:
        problems.append(f"author {author!r} is not {bot!r}")
    head = _field(pr, "head", "ref")
    if not isinstance(head, str) or not head.startswith(RELEASE_BRANCH_PREFIX):
        problems.append(f"head branch {head!r} does not start with {RELEASE_BRANCH_PREFIX!r}")
    head_repo = _field(pr, "head", "repo", "full_name")
    if head_repo != repo:
        problems.append(f"head repository {head_repo!r} is not {repo!r}")
    base = _field(pr, "base", "ref")
    if base != BASE_BRANCH:
        problems.append(f"base branch {base!r} is not {BASE_BRANCH!r}")
    labels = pr.get("labels")
    names = [_field(label, "name") for label in labels] if isinstance(labels, list) else []
    if PENDING_LABEL not in names:
        problems.append(f"no {PENDING_LABEL!r} label")
    return problems


def require_release_pr(sha: str, *, repo: str, bot: str, run: Runner) -> int:
    """The number of the one merged release PR with merge commit ``sha``; raises otherwise."""
    if not _SHA.fullmatch(sha):
        raise ValueError(f"not a full lowercase commit sha: {sha}")
    if not _REPO.fullmatch(repo):
        raise ValueError(f"not an owner/repository name: {repo}")
    prs = merged_prs(sha, repo, run)
    if len(prs) != 1:
        found = ", ".join(f"#{pr.get('number')}" for pr in prs) or "none"
        raise ValueError(f"expected one merged pull request with merge commit {sha}, found {found}")
    pr = prs[0]
    problems = release_pr_problems(pr, repo, bot)
    if problems:
        raise ValueError(
            f"#{pr.get('number')} is not a release-please release PR: " + "; ".join(problems)
        )
    number = pr.get("number")
    if not isinstance(number, int):
        raise ValueError(f"the release PR of {sha} has no number")
    return number


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Require the merged release PR of a push.")
    parser.add_argument("sha")
    parser.add_argument("--repo", required=True)
    parser.add_argument("--bot", required=True, help="login of the release App")
    args = parser.parse_args(argv)
    try:
        number = require_release_pr(args.sha, repo=args.repo, bot=args.bot, run=gh)
    except (ValueError, RuntimeError) as err:
        print(f"require_release_pr: {err}", file=sys.stderr)
        return 1
    print(f"{args.sha} is the merge commit of release PR #{number}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
