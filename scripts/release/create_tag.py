"""Create the stable release tag vX.Y.Z at the release commit, after every earlier job passed.

The ``tag`` job of ``release-sign.yml``, the last cargo-dist publish job, runs this before
cargo-dist's ``announce`` creates the GitHub Release::

    python3 scripts/release/create_tag.py vX.Y.Z SHA --repo O/R --run-id N --run-attempt N

1. It lists the jobs of this run attempt with ``GH_TOKEN``, the workflow token with
   ``actions: read``. Each job of ``REQUIRED_JOBS``, and every local build job (at least one),
   must be listed once and have succeeded: dist's ``host`` accepts a skipped test or build job,
   so the job graph alone does not prove that they ran. Any other finished job must have
   concluded success or skipped. Jobs that have not finished, this one and the later
   ``announce`` among them, do not count.
2. It reads ``refs/tags/vX.Y.Z``, peeling an annotated tag to its commit. A tag at ``SHA``
   passes, so a rerun of the job is safe. A tag at any other commit fails.
3. With no tag, it creates the ref with the token in ``TAG_TOKEN``, the release App's token, the
   one actor the ``v*`` creation ruleset admits. It then reads the ref back. When the create
   fails, the ref read decides: the tag at ``SHA`` passes, anything else fails.

Exit 0 when the tag points at ``SHA``, and 1 with the reason on stderr otherwise.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
from collections.abc import Callable, Sequence

# argv, and the environment variable whose token the call runs with (None: GH_TOKEN as given).
Runner = Callable[[Sequence[str], "str | None"], str]

_NUM = r"(?:0|[1-9][0-9]*)"
_STABLE_TAG = re.compile(rf"v{_NUM}\.{_NUM}\.{_NUM}")
_SHA = re.compile(r"[0-9a-f]{40}")
_PASSED = frozenset({"success", "skipped"})
# The jobs whose success the tag needs, as the run names them: dist's jobs of release.yml, the
# verdict of the release build that release-tests.yml calls (it fails on any failed or skipped
# test), and the sign and tap jobs of release-sign.yml. A test keeps them equal to the workflows.
REQUIRED_JOBS = frozenset(
    {
        "plan",
        "build-global-artifacts",
        "host",
        "custom-release-tests / release-build / Release build verdict",
        "custom-release-sign / Sign the release artifacts",
        "custom-release-sign / Open the formula pull request on the tap",
    }
)
# dist's matrix job, one per target: `build-local-artifacts (<targets>)`.
LOCAL_BUILD_PREFIX = "build-local-artifacts ("
TAG_JOB = "Create the release tag"
PER_PAGE = 100
MAX_PAGES = 10
# An annotated tag can point at another tag object; GitHub's own chains stay short.
MAX_PEEL = 5


def gh(argv: Sequence[str], token_var: str | None) -> str:
    """Run ``gh`` with ``argv``; with ``token_var``, as the token in that variable."""
    env = dict(os.environ)
    if token_var is not None:
        env["GH_TOKEN"] = os.environ[token_var]
    done = subprocess.run(argv, capture_output=True, check=False, env=env, timeout=120)
    if done.returncode != 0:
        stderr = done.stderr.decode("utf-8", errors="replace").strip()
        raise RuntimeError(f"{' '.join(argv[:3])} failed: {stderr}")
    return done.stdout.decode("utf-8")


def _json(text: str, what: str) -> object:
    try:
        return json.loads(text)
    except json.JSONDecodeError as err:
        raise ValueError(f"{what} is not JSON: {err}") from err


def run_jobs(repo: str, run_id: str, attempt: str, run: Runner) -> list[dict]:
    """Every job of the run attempt, page by page; fails closed on a short or malformed list."""
    url = f"repos/{repo}/actions/runs/{run_id}/attempts/{attempt}/jobs"
    jobs: list[dict] = []
    for page in range(1, MAX_PAGES + 1):
        data = _json(run(["gh", "api", f"{url}?per_page={PER_PAGE}&page={page}"], None), url)
        if not isinstance(data, dict):
            raise ValueError(f"{url} page {page} is not an object")
        batch = data.get("jobs")
        if not isinstance(batch, list) or not all(isinstance(j, dict) for j in batch):
            raise ValueError(f"{url} page {page} holds no job list")
        jobs.extend(batch)
        if len(batch) < PER_PAGE:
            if data.get("total_count") != len(jobs):
                raise ValueError(
                    f"{url} lists {len(jobs)} jobs but total_count is {data.get('total_count')!r}"
                )
            return jobs
    raise ValueError(f"{url} lists more than {MAX_PAGES * PER_PAGE} jobs; refusing to guess")


def _succeeded(job: dict) -> bool:
    return job.get("status") == "completed" and job.get("conclusion") == "success"


def job_problems(jobs: Sequence[dict]) -> list[str]:
    """Why the run may not be tagged: a required job that did not succeed, no local build, or a
    finished job that concluded anything but success or skipped. Empty when it may."""
    problems = [
        f"{job.get('name')!r} concluded {job.get('conclusion')}"
        for job in jobs
        if job.get("status") == "completed" and job.get("conclusion") not in _PASSED
    ]
    for name in sorted(REQUIRED_JOBS):
        found = [job for job in jobs if job.get("name") == name]
        if len(found) != 1 or not _succeeded(found[0]):
            states = [f"{j.get('status')}/{j.get('conclusion')}" for j in found] or ["missing"]
            problems.append(f"required job {name!r} did not succeed ({', '.join(states)})")
    local = [job for job in jobs if str(job.get("name", "")).startswith(LOCAL_BUILD_PREFIX)]
    if not local or not all(_succeeded(job) for job in local):
        problems.append(f"the {LOCAL_BUILD_PREFIX}...) jobs did not all succeed ({len(local)} listed)")
    return problems


def tag_commit(repo: str, tag: str, run: Runner) -> str | None:
    """The commit ``refs/tags/<tag>`` points at, peeled; None when the tag does not exist."""
    url = f"repos/{repo}/git/matching-refs/tags/{tag}"
    refs = _json(run(["gh", "api", url], None), url)
    if not isinstance(refs, list):
        raise ValueError(f"{url} holds no ref list")
    exact = [r for r in refs if isinstance(r, dict) and r.get("ref") == f"refs/tags/{tag}"]
    if not exact:
        return None
    obj = exact[0].get("object")
    for _ in range(MAX_PEEL):
        if not isinstance(obj, dict):
            raise ValueError(f"{tag} has no target object")
        if obj.get("type") == "commit":
            return str(obj.get("sha"))
        if obj.get("type") != "tag":
            raise ValueError(f"{tag} points at a {obj.get('type')}, not a commit")
        tag_url = f"repos/{repo}/git/tags/{obj.get('sha')}"
        data = _json(run(["gh", "api", tag_url], None), tag_url)
        obj = data.get("object") if isinstance(data, dict) else None
    raise ValueError(f"{tag} is a chain of more than {MAX_PEEL} tag objects")


def create_tag(tag: str, sha: str, *, repo: str, run_id: str, attempt: str, run: Runner) -> None:
    """Make ``refs/tags/<tag>`` point at ``sha``, or raise ValueError with the reason."""
    if not _STABLE_TAG.fullmatch(tag):
        raise ValueError(f"not a stable tag (expected vX.Y.Z): {tag}")
    if not _SHA.fullmatch(sha):
        raise ValueError(f"not a full lowercase commit sha: {sha}")
    problems = job_problems(run_jobs(repo, run_id, attempt, run))
    if problems:
        raise ValueError("an earlier job of this run did not pass: " + "; ".join(problems))
    current = tag_commit(repo, tag, run)
    if current is None:
        argv = ["gh", "api", "--method", "POST", f"repos/{repo}/git/refs"]
        argv += ["-f", f"ref=refs/tags/{tag}", "-f", f"sha={sha}"]
        failure: RuntimeError | None = None
        try:
            run(argv, "TAG_TOKEN")
        except RuntimeError as err:
            failure = err
        current = tag_commit(repo, tag, run)
        if current is None:
            raise ValueError(f"could not create {tag}: {failure}")
    if current != sha:
        raise ValueError(f"{tag} exists at {current}, not at the release commit {sha}")


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Create the stable release tag.")
    parser.add_argument("tag")
    parser.add_argument("sha")
    parser.add_argument("--repo", required=True)
    parser.add_argument("--run-id", required=True)
    parser.add_argument("--run-attempt", required=True)
    args = parser.parse_args(argv)
    try:
        create_tag(
            args.tag,
            args.sha,
            repo=args.repo,
            run_id=args.run_id,
            attempt=args.run_attempt,
            run=gh,
        )
    except (ValueError, RuntimeError) as err:
        print(f"create_tag: {err}", file=sys.stderr)
        return 1
    print(f"{args.tag} points at {args.sha}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
