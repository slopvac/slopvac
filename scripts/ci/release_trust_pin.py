#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["jsonschema==4.26.0"]
#
# [tool.uv]
# exclude-newer = "2026-12-21T00:00:00Z"
# ///
"""Select the release PRs whose trust pin may be stale, and publish a rebuilt pin to them.

The `trust-pin-*` jobs of `.github/workflows/release-please.yml` call this script. A release PR
that edits `plugins/terms` changes the trust pin the prose gate reads (`.slopvac/ci-trust.txt`,
`scripts/ci/terms_trust.py`), so each such PR needs both pin files regenerated on its branch.

* `select` lists every open release PR that the release app authored on this repository and
  whose diff touches `plugins/terms/`, and leaves out a head that an earlier run already
  verified: one whose `trust-pin-publish <sha>` job, in a completed run of this workflow on
  `main`, succeeded and ran its record step, which it does only when the head was current. It reads the live PR list, not the `pr` output of the
  release-please action, which holds only the first of several PRs and is empty on a run that
  changed no release notes. So a later dispatch also repairs a PR whose earlier refresh failed.
* `verify` runs in a fresh job, with trusted code from the workflow's own commit and a
  read-only token. It validates the two files that the build job produced, the lock against
  `schemas/v3/plugins-lock.schema.json` of that commit, and refuses a PR
  that is no longer open, no longer the app's, or whose head moved after selection.
* `publish` runs next in that job, with the release-app token. It validates the files again,
  refuses a branch whose head is not the selected SHA, and commits the files that differ from
  the head, or are missing from it, through
  `createCommitOnBranch` with `expectedHeadOid` set to that SHA. A branch that moves between
  the check and the write makes GitHub refuse the commit, so nothing lands.

Usage: release_trust_pin.py select --repo OWNER/NAME --bot LOGIN
       release_trust_pin.py verify --repo OWNER/NAME --bot LOGIN --number N --branch B
                                   --sha SHA --dir DIR
       release_trust_pin.py publish --repo OWNER/NAME --branch B --sha SHA --dir DIR
Each calls `gh api` with the token in `GH_TOKEN`. `select` prints a JSON list of
`{"number", "branch", "sha"}` objects on one line. `verify` and `publish` need `jsonschema`:
run them as `uv run --locked --script`, which installs it from `release_trust_pin.py.lock`.
"""

from __future__ import annotations

import argparse
import base64
import json
import os
import re
import stat
import subprocess
import sys
import tomllib
from collections.abc import Callable
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parent))
import terms_trust

ROOT = Path(__file__).resolve().parents[2]
SCHEMAS = ROOT / "schemas" / "v3"
LOCK_SCHEMA = "plugins-lock.schema.json"

BRANCH_PREFIX = "release-please--branches--main--"
WATCHED = "plugins/terms/"
PIN = ".slopvac/ci-trust.txt"
LOCK = ".slopvac/plugins.lock"
FILES = {"ci-trust.txt": PIN, "plugins.lock": LOCK}
MAX_BYTES = 64 * 1024
SHA = re.compile(r"[0-9a-f]{40}")
HEADLINE = "chore: regenerate the terms trust pin"
# The publish job is named `trust-pin-publish ${{ matrix.pr.sha }}`. Its record step runs only
# when that head already carried the current pin, so a successful one records a verified head.
WORKFLOW = ".github/workflows/release-please.yml"
PUBLISH_JOB = re.compile(r"trust-pin-publish ([0-9a-f]{40})")
RECORD_STEP = "Record the head as current"
RECENT_RUNS = 20
STATUS_LINE = re.compile(r"HTTP/[0-9.]+ ([0-9]{3})")
MUTATION = (
    "mutation($input: CreateCommitOnBranchInput!) "
    "{ createCommitOnBranch(input: $input) { commit { oid } } }"
)

Api = Callable[..., Any]


def gh_api(path: str, *, paginate: bool = False, body: dict | None = None,
           missing_ok: bool = False) -> Any:
    """One `gh api` call; `paginate` merges the pages of a list endpoint into one list.

    With `missing_ok`, a response whose HTTP status is 404 gives None. The status comes from
    the status line that `--include` prints, not from the error text; any other failure exits.
    """
    args = ["gh", "api", path]
    if paginate:
        args += ["--paginate", "--slurp"]
    if missing_ok:
        args += ["--include"]
    if body is not None:
        args += ["--input", "-"]
    done = subprocess.run(
        args, input=json.dumps(body) if body is not None else None,
        capture_output=True, text=True, check=False,
    )
    stdout = done.stdout
    if missing_ok:
        parts = re.split(r"\r?\n\r?\n", stdout, maxsplit=1)
        status = STATUS_LINE.match(parts[0])
        if status and status.group(1) == "404":
            return None
        stdout = parts[1] if len(parts) == 2 else ""
    if done.returncode != 0:
        sys.exit(f"gh api {path} failed ({done.returncode}): {done.stderr.strip()}")
    data = json.loads(stdout)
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


def verified_heads(repo: str, api: Api) -> set[str]:
    """The heads a publish job found current, in recent completed runs on `main`.

    A head counts when its publish job succeeded and so did the job's record step, which runs
    only when the head needed no commit. A head that took a repair commit is not recorded.

    Only a run of this workflow file, from a push or a dispatch on this repository's `main`,
    counts: a pull request or another branch cannot run that workflow file's code there.
    """
    runs = api(f"repos/{repo}/actions/workflows/release-please.yml/runs"
               f"?branch=main&status=completed&per_page={RECENT_RUNS}")["workflow_runs"]
    heads = set()
    for run in runs:
        if not (
            run.get("event") in ("push", "workflow_dispatch")
            and run.get("head_branch") == "main"
            and run.get("path") == WORKFLOW
            and (run.get("repository") or {}).get("full_name") == repo
            and (run.get("head_repository") or {}).get("full_name") == repo
        ):
            continue
        for job in api(f"repos/{repo}/actions/runs/{run['id']}/jobs?per_page=100")["jobs"]:
            name = PUBLISH_JOB.fullmatch(str(job.get("name", "")))
            recorded = any(step.get("name") == RECORD_STEP and step.get("conclusion") == "success"
                           for step in job.get("steps") or [])
            if name and job.get("conclusion") == "success" and recorded:
                heads.add(name.group(1))
    return heads


def select(repo: str, bot: str, api: Api = gh_api) -> list[dict]:
    """Every open release PR of the app whose diff touches `plugins/terms/` and whose head no
    earlier run verified, in PR order."""
    chosen = []
    verified = None
    for pr in api(f"repos/{repo}/pulls?state=open&base=main&per_page=100", paginate=True):
        if not release_pr(pr, repo, bot):
            continue
        files = api(f"repos/{repo}/pulls/{pr['number']}/files?per_page=100", paginate=True)
        if not any(str(f.get("filename", "")).startswith(WATCHED) for f in files):
            continue
        if verified is None:
            verified = verified_heads(repo, api)
        if pr["head"]["sha"] not in verified:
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
    files = {path: capped(directory / name) for name, path in FILES.items()}
    pin = terms_trust.parse_pin(files[PIN], "ci-trust.txt")
    lock_digest(files[LOCK])
    if terms_trust.portable_pin() != pin:
        sys.exit("the trust pin is not the portable pin of the terms plugin at plugins/terms")
    return files


def capped(source: Path) -> bytes:
    """The bytes of the regular file `source`, read no further than `MAX_BYTES` + 1."""
    try:
        handle = open(source, "rb", opener=lambda p, f: os.open(p, f | os.O_NOFOLLOW))
    except OSError:
        sys.exit(f"{source.name} in the build artifact is not a regular file")
    with handle:
        if not stat.S_ISREG(os.fstat(handle.fileno()).st_mode):
            sys.exit(f"{source.name} in the build artifact is not a regular file")
        data = handle.read(MAX_BYTES + 1)
    if len(data) > MAX_BYTES:
        sys.exit(f"{source.name} in the build artifact exceeds {MAX_BYTES} bytes")
    return data


def schema_error(lock: dict) -> str | None:
    """Where `lock` breaks `plugins-lock.schema.json`, read from this script's own commit."""
    from jsonschema import Draft202012Validator
    from referencing import Registry, Resource
    from referencing.jsonschema import DRAFT202012

    docs = [json.loads(p.read_text()) for p in sorted(SCHEMAS.glob("*.schema.json"))]
    registry = Registry().with_resources(
        [(doc["$id"], Resource.from_contents(doc, DRAFT202012)) for doc in docs])
    schema = json.loads((SCHEMAS / LOCK_SCHEMA).read_text())
    errors = sorted(Draft202012Validator(schema, registry=registry).iter_errors(lock),
                    key=lambda e: [str(p) for p in e.absolute_path])
    if not errors:
        return None
    first = errors[0]
    return f"/{'/'.join(str(p) for p in first.absolute_path)} fails `{first.validator}`"


def lock_digest(data: bytes) -> str:
    """The tree value of the pin for the one `terms` entry of a plugin lock: the stand-in of its
    path source, which the binary reads in place. A digest that an older lock still holds is
    ignored, as the binary ignores it. Exits on any other shape."""
    try:
        lock = tomllib.loads(data.decode("utf-8"))
    except (UnicodeDecodeError, tomllib.TOMLDecodeError) as error:
        sys.exit(f"plugins.lock does not parse: {error.__class__.__name__}")
    where = schema_error(lock)
    if where:
        sys.exit(f"plugins.lock does not match schemas/v3/{LOCK_SCHEMA} at {where}")
    plugins = lock.get("plugins")
    if not isinstance(plugins, list) or len(plugins) != 1 or not isinstance(plugins[0], dict):
        sys.exit("plugins.lock must lock exactly one plugin")
    entry = plugins[0]
    if entry.get("id") != "terms" or entry.get("source") != "plugins/terms":
        sys.exit("plugins.lock must lock the terms plugin from plugins/terms")
    # A directory source is never content-locked: the binary reads no digest for it.
    return terms_trust.path_digest("plugins/terms")


def current(repo: str, sha: str, path: str, api: Api) -> bytes | None:
    """The bytes of `path` at commit `sha`, or None when GitHub answers 404 for it there."""
    data = api(f"repos/{repo}/contents/{path}?ref={sha}", missing_ok=True)
    if data is None:
        return None
    if not isinstance(data, dict) or data.get("type") != "file" or data.get("encoding") != "base64":
        sys.exit(f"{path} at {sha} is not a file that the contents API returns whole")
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
    stale = {path: data for path, data in files.items()
             if current(args.repo, args.sha, path, api) != data}
    if not stale:
        return "current"
    body = {"query": MUTATION, "variables": {"input": commit_input(
        args.repo, args.branch, args.sha, stale)}}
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
