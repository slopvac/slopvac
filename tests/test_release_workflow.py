"""release.yml, cargo-dist's generated release workflow, on the outcomes that matter.

The file is `dist generate` output and CI keeps it equal to that (`dist generate --check`).
These tests run its job conditions with the simulator of tests/workflow_expr.py: what a dry
run runs, and that a failed fetch of the verified build or a failed signature leaves no tag and no
release. The run builds and tests no archive: release-verified.yml hands it the archives that the
release PR's merge-queue entry built and tested for this commit. The `tag` job of
release-sign.yml creates the tag after the signatures and the tap pull request, and `announce`
creates the release on it, so "no release" means `announce` does not run.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
from pathlib import Path
from typing import Any

import pytest

from tests.ci_plan_runner import WHOLE, run_plan
from tests.workflow_expr import evaluate, render, run_jobs
from tests.workflow_files import load

JOBS: dict[str, Any] = load("release.yml")["jobs"]
VERIFIED = "custom-release-verified"
BUILDS = {"build-global-artifacts"}
PUBLISHES = {"host", "custom-release-sign", "announce", "custom-release-after"}


def plan(tag: str, *, prerelease: bool = False) -> dict[str, dict[str, object]]:
    """The plan job's outputs for a dispatch with `tag`, with the fields release.yml reads."""
    manifest = {
        "announcement_tag": "" if tag == "dry-run" else tag,
        "announcement_is_prerelease": prerelease,
        "publish_prereleases": True,
        "ci": {
            "github": {
                "pr_run_mode": "skip",
                "artifacts_matrix": {
                    "include": [{"targets": ["x86_64-unknown-linux-gnu"]}]
                },
            }
        },
    }
    publishing = "false" if tag == "dry-run" else "true"
    return {"plan": {"val": json.dumps(manifest), "publishing": publishing}}


def ran(tag: str, fail: frozenset[str] = frozenset(), **kwargs: bool) -> set[str]:
    return run_jobs(JOBS, {"inputs.tag": tag}, plan(tag, **kwargs), fail=fail)


def assert_blocks(failed: str, blocked: set[str]) -> None:
    """The jobs in ``blocked`` run for a stable tag, and none of them runs once ``failed`` fails."""
    assert blocked <= ran("v3.0.0"), "the proof expects a clean run to run them"
    assert blocked.isdisjoint(ran("v3.0.0", fail=frozenset({failed}))), failed


def test_a_dry_run_fetches_the_verified_build_and_publishes_nothing():
    jobs = ran("dry-run")
    assert {"plan", VERIFIED, *BUILDS} <= jobs
    assert PUBLISHES.isdisjoint(jobs)


def test_the_dist_run_builds_no_archive_of_its_own():
    """Build and test once: dist's local build job is off, and the global build (the formula and
    sha256.sum) waits for the hand-over of the merge queue's archives."""
    assert "build-local-artifacts" not in JOBS
    assert VERIFIED in JOBS["build-global-artifacts"]["needs"]
    assert_blocks(VERIFIED, {"build-global-artifacts"})


def test_a_failed_fetch_of_the_verified_build_creates_no_tag_and_no_release():
    assert_blocks(VERIFIED, PUBLISHES)


def test_host_never_runs_after_a_skipped_fetch():
    """dist's `host` and `announce` accept a skipped local-artifacts job, and a skipped fetch
    would skip the sign job too, which `announce` also accepts. So the fetch must run whenever
    `host` can: both conditions read the plan's `publishing`, for a stable tag, a prerelease and
    a dry run alike."""
    for tag, prerelease in (("v3.0.0", False), ("v3.0.0-rc.1", True), ("dry-run", False)):
        jobs = ran(tag, prerelease=prerelease)
        assert "host" not in jobs or VERIFIED in jobs, tag


def test_a_failed_build_creates_no_tag_and_no_release():
    for build in BUILDS:
        assert_blocks(build, PUBLISHES)


def test_a_failed_sign_job_creates_no_tag_and_no_release():
    assert_blocks("custom-release-sign", {"announce", "custom-release-after"})


def test_dist_runs_the_sign_job_for_a_prerelease_too():
    """With `publish-prereleases`, a prerelease cannot skip the sign job and announce unsigned."""
    assert "custom-release-sign" in ran("v3.0.0-rc.1", prerelease=True)


SIGN_JOBS: dict[str, Any] = load("release-sign.yml")["jobs"]


def test_the_tag_comes_after_the_signatures_and_the_tap_pull_request():
    """The tag job runs last in release-sign.yml, so a failed signature or tap job leaves no tag."""
    assert "tag" in run_jobs(SIGN_JOBS, {}, {})
    for job in ("sign", "homebrew"):
        assert "tag" not in run_jobs(SIGN_JOBS, {}, {}, fail=frozenset({job})), job


def test_the_tag_is_written_with_the_app_token_at_the_release_commit():
    """Structural: the v* creation ruleset admits only the release App, and announce's
    GITHUB_TOKEN cannot create the tag, so the tag job mints the App token for the write."""
    steps = {s.get("name"): s for s in SIGN_JOBS["tag"]["steps"]}
    mint = steps["Mint the release token"]
    assert mint["uses"].startswith("actions/create-github-app-token@")
    assert mint["with"]["permission-contents"] == "write"
    env = steps["Create the tag at the release commit"]["env"]
    assert env["TAG_TOKEN"] == "${{ steps.release-token.outputs.token }}"
    assert env["RELEASE_SHA"] == "${{ github.sha }}"
    assert env["GH_TOKEN"] == "${{ github.token }}"


def test_the_app_made_stable_tag_starts_no_publish_pypi_run():
    """An App token's tag push starts workflows. release-after.yml dispatches the one stable
    PyPI run after announce, so publish-pypi.yml must not also start on the push of vX.Y.Z."""
    assert load("publish-pypi.yml")["on"]["push"]["tags"] == ["rc/v*"]


VERIFIED_JOBS: dict[str, Any] = load("release-verified.yml")["jobs"]


def test_the_hand_over_waits_for_the_verified_fetch():
    """No fetched build, no archives for dist: the hand-over job needs the fetch to succeed."""
    assert {"verified", "archives"} <= run_jobs(VERIFIED_JOBS, {}, {})
    assert "archives" not in run_jobs(VERIFIED_JOBS, {}, {}, fail=frozenset({"verified"}))


def test_the_verified_build_is_the_merge_queue_release_build_of_this_commit():
    """The fetch reads test.yml's merge_group run for the commit the dist run releases."""
    fetch = VERIFIED_JOBS["verified"]
    assert fetch["uses"].startswith(
        "sjors-agentic/ci-workflows/.github/workflows/release-verified-run.yml@"
    )
    assert fetch["with"] == {"workflow": "test.yml", "name": "release-dist"}


# --- The relabel picks the release PR of the released commit ----------------------------

AFTER_JOBS: dict[str, Any] = load("release-after.yml")["jobs"]
RELABEL_STEP = "Relabel the merged release PR"
# A `gh` stand-in: `pr list` prints $FAKE_PRS through its --jq filter, as gh does, and
# `pr edit` records its arguments.
FAKE_GH = """#!/usr/bin/env bash
set -euo pipefail
if [ "$1 $2" = "pr list" ]; then
  jq_filter=.
  while [ $# -gt 0 ]; do
    if [ "$1" = --jq ]; then jq_filter="$2"; fi
    shift
  done
  jq -r "$jq_filter" <<<"$FAKE_PRS"
elif [ "$1 $2" = "pr edit" ]; then
  printf '%s\\n' "$*" >> "$EDITS"
else
  exit 2
fi
"""


def relabel(tmp_path: Path, prs: list[dict[str, object]], sha: str) -> tuple[int, list[str]]:
    """Run the relabel step for the run of ``sha``; return its exit status and the PR edits."""
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    _ = (bin_dir / "gh").write_text(FAKE_GH)
    (bin_dir / "gh").chmod(0o755)
    edits = tmp_path / "edits"
    step = next(s for s in AFTER_JOBS["tagged"]["steps"] if s.get("name") == RELABEL_STEP)
    env = {key: render(value, {"github.sha": sha}) for key, value in step["env"].items()}
    done = subprocess.run(
        ["bash", "-e", "-c", step["run"]],
        env={
            "PATH": f"{bin_dir}:{os.environ['PATH']}",
            "GITHUB_REPOSITORY": "slopvac/slopvac",
            "GITHUB_SHA": sha,
            "FAKE_PRS": json.dumps(prs),
            "EDITS": str(edits),
            **env,
        },
        capture_output=True,
        text=True,
        check=False,
    )
    return done.returncode, edits.read_text().splitlines() if edits.exists() else []


def pending(number: int, sha: str) -> dict[str, object]:
    return {"number": number, "mergeCommit": {"oid": sha}}


def test_the_relabel_marks_the_release_pr_whose_merge_was_released(tmp_path):
    """A merged release PR from an earlier failed release can still be pending; only the PR
    whose merge commit this run released is marked tagged."""
    status, edits = relabel(tmp_path, [pending(7, "a" * 40), pending(9, "b" * 40)], "b" * 40)
    assert status == 0
    assert [e.split()[2] for e in edits] == ["9"]


def test_the_relabel_touches_no_pr_for_a_commit_no_release_pr_merged(tmp_path):
    status, edits = relabel(tmp_path, [pending(9, "b" * 40)], "c" * 40)
    assert status != 0
    assert edits == []


# --- The run releases the commit that moved the version, and no later one --------------

BUMP_STEP = "Require the commit that moved the version to the tag"
GIT_ENV = {
    "GIT_CONFIG_GLOBAL": os.devnull,
    "GIT_CONFIG_NOSYSTEM": "1",
    "GIT_AUTHOR_NAME": "t",
    "GIT_AUTHOR_EMAIL": "t@example.invalid",
    "GIT_COMMITTER_NAME": "t",
    "GIT_COMMITTER_EMAIL": "t@example.invalid",
}


def git(repo: Path, *args: str) -> str:
    done = subprocess.run(
        ["git", "-C", str(repo), *args],
        env={"PATH": os.environ["PATH"], **GIT_ENV},
        capture_output=True,
        text=True,
        check=True,
    )
    return done.stdout.strip()


@pytest.fixture
def history(tmp_path: Path) -> tuple[Path, dict[str, str]]:
    """main after a release PR: the last candidate, the merge that moved the root package to
    3.0.0, then a later merge that keeps 3.0.0."""
    repo = tmp_path / "repo"
    repo.mkdir()
    _ = git(repo, "init", "-q", "-b", "main")
    commits: dict[str, str] = {}
    for name, version in (("rc", "3.0.0-rc.16"), ("bump", "3.0.0"), ("later", "3.0.0")):
        manifest = {".": version, "packages/slopvac-plugin": "0.2.1"}
        _ = (repo / ".release-please-manifest.json").write_text(json.dumps(manifest))
        _ = (repo / "README.md").write_text(name)
        _ = git(repo, "add", "-A")
        _ = git(repo, "commit", "-q", "-m", name)
        commits[name] = git(repo, "rev-parse", "HEAD")
    return repo, commits


def bump_check(repo: Path, sha: str, tag: str) -> subprocess.CompletedProcess[str]:
    """Run the hand-over's commit check at ``sha`` for a dispatch with ``tag``, as dist plans it."""
    _ = git(repo, "checkout", "-q", "--detach", sha)
    step = next(s for s in VERIFIED_JOBS["archives"]["steps"] if s.get("name") == BUMP_STEP)
    # A dry run plans the version in Cargo.toml, so its plan still names a tag.
    announced = "v3.0.0" if tag == "dry-run" else tag
    context = {
        "inputs.plan": json.dumps({"announcement_tag": announced}),
        "github.event.inputs.tag": tag,
    }
    env = {key: render(value, context) for key, value in step["env"].items()}
    return subprocess.run(
        ["bash", "-e", "-c", step["run"]],
        cwd=repo,
        env={"PATH": os.environ["PATH"], **GIT_ENV, **env},
        capture_output=True,
        text=True,
        check=False,
    )


def test_the_run_releases_the_merge_that_moved_the_version(history):
    repo, commits = history
    done = bump_check(repo, commits["bump"], "v3.0.0")
    assert done.returncode == 0, done.stdout + done.stderr


def test_a_later_merge_of_the_same_version_is_never_released(history):
    """A merge after the release PR's, dispatched or rerun on main, holds the same version and
    may have its own queue build; the hand-over refuses it, so host, the tap pull request, the
    tag, the release and the relabel never run for it."""
    repo, commits = history
    done = bump_check(repo, commits["later"], "v3.0.0")
    assert done.returncode != 0
    assert commits["later"] in done.stdout
    assert_blocks(VERIFIED, PUBLISHES)


def test_a_tag_the_merge_did_not_move_to_is_refused(history):
    repo, commits = history
    assert bump_check(repo, commits["bump"], "v3.0.1").returncode != 0


def test_a_dry_run_hands_over_any_commit(history):
    repo, commits = history
    done = bump_check(repo, commits["later"], "dry-run")
    assert done.returncode == 0, done.stdout + done.stderr


def test_the_hand_over_checks_out_the_parent_commit_too():
    """Structural: the check reads the version at the parent, which a depth-1 checkout lacks."""
    checkout = VERIFIED_JOBS["archives"]["steps"][0]
    assert checkout["uses"].startswith("actions/checkout@")
    assert checkout["with"]["fetch-depth"] == "2"
    names = [s.get("name") for s in VERIFIED_JOBS["archives"]["steps"]]
    assert names.index(BUMP_STEP) < names.index("Attest build provenance")


# --- Every pull request runs `dist plan`, and ci-gate fails with it ---------------------

TEST_JOBS: dict[str, Any] = load("test.yml")["jobs"]
DIST_PLAN_STEP = "release-workflow: dist plan"
STATUS_FUNCTION = re.compile(r"\b(?:always|cancelled|success|failure)\(\)")


DIST_STEPS = ("release-workflow: install dist", DIST_PLAN_STEP)


def dist_steps_on_an_unrelated_pr(fail: frozenset[str] = frozenset()) -> tuple[str, set[str]]:
    """Run the conditions of the `dist` steps of `fast-checks` for a pull request that no path
    class matched, after the checkout and the setup steps succeeded.

    Every `needs.changes.outputs` key reads as null, as for a change to an unrelated file. A
    step named in ``fail`` fails, and the job's status follows it.
    """
    context: dict[str, object] = {
        "github.event_name": "pull_request",
        **{f"steps.{id_}.outcome": "success" for id_ in ("checkout", "rust", "uv")},
    }
    by_name = {s.get("name"): s for s in TEST_JOBS["fast-checks"]["steps"]}
    status, ran = "success", set()
    for name in DIST_STEPS:
        step = by_name[name]
        condition = str(step.get("if", "success()")).strip()
        if not STATUS_FUNCTION.search(condition):
            bare = condition.removeprefix("${{").removesuffix("}}")
            condition = f"success() && ({bare})"
        outcome = "skipped"
        if evaluate(condition, context, status=status):
            ran.add(name)
            outcome = "failure" if name in fail else "success"
            if outcome == "failure" and step.get("continue-on-error", "false") != "true":
                status = "failure"
        if "id" in step:
            context[f"steps.{step['id']}.outcome"] = outcome
    return status, ran


def test_every_pull_request_runs_dist_plan():
    """The owner's rule: `dist plan` checks dist's config on every pull request, not only on
    a change to the release workflow."""
    status, ran = dist_steps_on_an_unrelated_pr()
    assert status == "success"
    assert set(DIST_STEPS) <= ran
    step = next(s for s in TEST_JOBS["fast-checks"]["steps"] if s.get("name") == DIST_PLAN_STEP)
    assert step["run"].split()[:2] == ["dist", "plan"]


def test_a_failed_dist_plan_fails_the_ci_gate_verdict():
    """`fast-checks` is in every plan, so ci-gate / verdict requires it to succeed."""
    status, _ = dist_steps_on_an_unrelated_pr(frozenset({DIST_PLAN_STEP}))
    assert status == "failure"
    assert "fast-checks" in TEST_JOBS["ci-gate"]["needs"]
    plan, printed = run_plan({"EVENT_NAME": "pull_request", **WHOLE})
    assert plan is not None, printed
    assert plan["fast-checks"] is True
