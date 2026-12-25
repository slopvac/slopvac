#!/usr/bin/env python3
"""Select the release PRs whose trust pin may be stale, and publish a rebuilt pin to them.

The `trust-pin-*` jobs of `.github/workflows/release-please.yml` call this script. A release PR
that edits `plugins/terms` changes the trust pin the prose gate reads (`.slopvac/ci-trust.txt`,
`scripts/ci/terms_trust.py`), so each such PR needs both pin files regenerated on its branch.

* `select` lists every open release PR that the release app authored on this repository and
  whose diff touches `plugins/terms/`. It reads the live PR list, not the `pr` output of the
  release-please action, which holds only the first of several PRs and is empty on a run that
  changed no release notes. So a later dispatch also repairs a PR whose earlier refresh failed.
* `verify` runs in a fresh job, with trusted code from the workflow's own commit and a
  read-only token. It validates the two files that the build job produced, and refuses a PR
  that is no longer open, no longer the app's, or whose head moved after selection.
* `publish` runs next in that job, with the release-app token. It validates the files again,
  refuses a branch whose head is not the selected SHA, and commits only the two files through
  `createCommitOnBranch` with `expectedHeadOid` set to that SHA. A branch that moves between
  the check and the write makes GitHub refuse the commit, so nothing lands.

Usage: release_trust_pin.py select --repo OWNER/NAME --bot LOGIN
       release_trust_pin.py verify --repo OWNER/NAME --bot LOGIN --number N --branch B
                                   --sha SHA --dir DIR
       release_trust_pin.py publish --repo OWNER/NAME --branch B --sha SHA --dir DIR
Each calls `gh api` with the token in `GH_TOKEN`. `select` prints a JSON list of
`{"number", "branch", "sha"}` objects on one line.
"""

from __future__ import annotations

import argparse
import base64
import json
import re
import subprocess
import sys
import tomllib
from collections.abc import Callable
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parent))
import terms_trust

BRANCH_PREFIX = "release-please--branches--main--"
WATCHED = "plugins/terms/"
PIN = ".slopvac/ci-trust.txt"
LOCK = ".slopvac/plugins.lock"
FILES = {"ci-trust.txt": PIN, "plugins.lock": LOCK}
MAX_BYTES = 64 * 1024
SHA = re.compile(r"[0-9a-f]{40}")
HEADLINE = "chore: regenerate the terms trust pin"
MUTATION = (
    "mutation($input: CreateCommitOnBranchInput!) "
    "{ createCommitOnBranch(input: $input) { commit { oid } } }"
)

Api = Callable[..., Any]


def gh_api(path: str, *, paginate: bool = False, body: dict | None = None) -> Any:
    """One `gh api` call; `paginate` merges the pages of a list endpoint into one list."""
    args = ["gh", "api", path]
    if paginate:
        args += ["--paginate", "--slurp"]
    if body is not None:
        args += ["--input", "-"]
    done = subprocess.run(
        args, input=json.dumps(body) if body is not None else None,
        capture_output=True, text=True, check=False,
    )
    if done.returncode != 0:
        sys.exit(f"gh api {path} failed ({done.returncode}): {done.stderr.strip()}")
    data = json.loads(done.stdout)
    if paginate:
        return [item for page in data for item in page]
    return data


def release_pr(pr: dict, repo: str, bot: str) -> bool:
    """Whether `pr` is an open release PR the release app opened from this repository."""
    head = pr.get("head") or {}
    return (
        pr.get("state") == "open"
        and (pr.get("user") or {}).get("login") == bot
        and (head.get("repo") or {}).get("full_name") == repo
        and str(head.get("ref", "")).startswith(BRANCH_PREFIX)
        and (pr.get("base") or {}).get("ref") == "main"
        and bool(SHA.fullmatch(str(head.get("sha", ""))))
    )


def select(repo: str, bot: str, api: Api = gh_api) -> list[dict]:
    """Every open release PR of the app whose diff touches `plugins/terms/`, in PR order."""
    chosen = []
    for pr in api(f"repos/{repo}/pulls?state=open&base=main&per_page=100", paginate=True):
        if not release_pr(pr, repo, bot):
            continue
        files = api(f"repos/{repo}/pulls/{pr['number']}/files?per_page=100", paginate=True)
        if any(str(f.get("filename", "")).startswith(WATCHED) for f in files):
            head = pr["head"]
            chosen.append({"number": pr["number"], "branch": head["ref"], "sha": head["sha"]})
    return chosen


def refusal(pr: dict, repo: str, bot: str, branch: str, sha: str) -> str | None:
    """Why the live PR may not take the commit, or None when it still matches the selection."""
    if not release_pr(pr, repo, bot):
        return "the PR is no longer an open release PR of the release app"
    if pr["head"]["ref"] != branch:
        return f"the PR head branch is {pr['head']['ref']}, not {branch}"
    if pr["head"]["sha"] != sha:
        return f"the branch moved from {sha} to {pr['head']['sha']} after selection"
    return None


def validated(directory: Path) -> dict[str, bytes]:
    """The two pin files of `directory`, keyed by repository path; exits on anything else."""
    entries = sorted(p.name for p in directory.iterdir())
    if entries != sorted(FILES):
        sys.exit(f"the build artifact holds {entries}, expected exactly {sorted(FILES)}")
    files = {}
    for name, path in FILES.items():
        source = directory / name
        if source.is_symlink() or not source.is_file():
            sys.exit(f"{name} in the build artifact is not a regular file")
        data = source.read_bytes()
        if len(data) > MAX_BYTES:
            sys.exit(f"{name} in the build artifact exceeds {MAX_BYTES} bytes")
        files[path] = data
    pin = terms_trust.read_pin(directory / "ci-trust.txt")
    if terms_trust.trust_hash(lock_digest(files[LOCK])) != pin:
        sys.exit("the trust pin does not match the lock digest of the terms plugin")
    return files


def lock_digest(data: bytes) -> str:
    """The tree digest of the one `terms` entry of a plugin lock; exits on any other shape."""
    try:
        lock = tomllib.loads(data.decode("utf-8"))
    except (UnicodeDecodeError, tomllib.TOMLDecodeError) as error:
        sys.exit(f"plugins.lock does not parse: {error.__class__.__name__}")
    plugins = lock.get("plugins")
    if not isinstance(plugins, list) or len(plugins) != 1 or not isinstance(plugins[0], dict):
        sys.exit("plugins.lock must lock exactly one plugin")
    entry = plugins[0]
    digest = str(entry.get("digest", ""))
    if entry.get("id") != "terms" or entry.get("source") != "plugins/terms":
        sys.exit("plugins.lock must lock the terms plugin from plugins/terms")
    if not terms_trust.DIGEST.fullmatch(digest):
        sys.exit("plugins.lock carries no sha256 tree digest")
    return digest


def current(repo: str, sha: str, path: str, api: Api) -> bytes:
    """The bytes of `path` at commit `sha`."""
    data = api(f"repos/{repo}/contents/{path}?ref={sha}")
    return base64.b64decode(data["content"])


def commit_input(repo: str, branch: str, sha: str, files: dict[str, bytes]) -> dict:
    """The `createCommitOnBranch` input that adds `files` only when `branch` is still `sha`."""
    return {
        "branch": {"repositoryNameWithOwner": repo, "branchName": branch},
        "expectedHeadOid": sha,
        "message": {"headline": HEADLINE},
        "fileChanges": {
            "additions": [
                {"path": path, "contents": base64.b64encode(data).decode()}
                for path, data in sorted(files.items())
            ],
        },
    }


def verify(args: argparse.Namespace, api: Api = gh_api) -> str:
    """Validate the pin files and refuse a live PR that no longer matches the selection."""
    validated(Path(args.dir))
    live = api(f"repos/{args.repo}/pulls/{args.number}")
    reason = refusal(live, args.repo, args.bot, args.branch, args.sha)
    if reason:
        sys.exit(f"refusing to publish to PR #{args.number}: {reason}")
    return f"PR #{args.number} is still at {args.sha}"


def publish(args: argparse.Namespace, api: Api = gh_api) -> str:
    """Commit the validated pin files to the branch, only while it still points at `sha`."""
    files = validated(Path(args.dir))
    head = api(f"repos/{args.repo}/git/ref/heads/{args.branch}")["object"]["sha"]
    if head != args.sha:
        sys.exit(f"refusing to publish: {args.branch} moved from {args.sha} to {head}")
    if all(current(args.repo, args.sha, path, api) == data for path, data in files.items()):
        return "current"
    body = {"query": MUTATION, "variables": {"input": commit_input(
        args.repo, args.branch, args.sha, files)}}
    answer = api("graphql", body=body)
    if answer.get("errors") or not (answer.get("data") or {}).get("createCommitOnBranch"):
        sys.exit(f"GitHub refused the commit to {args.branch}: {answer.get('errors')}")
    return "committed " + answer["data"]["createCommitOnBranch"]["commit"]["oid"]


def parse(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="Refresh the terms trust pin on release PRs.")
    sub = parser.add_subparsers(dest="command", required=True)
    choose = sub.add_parser("select")
    check = sub.add_parser("verify")
    write = sub.add_parser("publish")
    for command in (choose, check, write):
        command.add_argument("--repo", required=True)
    for command in (choose, check):
        command.add_argument("--bot", required=True)
    check.add_argument("--number", required=True, type=int)
    for command in (check, write):
        command.add_argument("--branch", required=True)
        command.add_argument("--sha", required=True)
        command.add_argument("--dir", required=True)
    return parser.parse_args(argv)


def main(argv: list[str]) -> int:
    args = parse(argv)
    if args.command == "select":
        print(json.dumps(select(args.repo, args.bot)))
    else:
        print({"verify": verify, "publish": publish}[args.command](args))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
