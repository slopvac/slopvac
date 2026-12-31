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
from typing import Any

from tests.workflow_expr import run_jobs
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


def test_a_dry_run_fetches_the_verified_build_and_publishes_nothing():
    jobs = ran("dry-run")
    assert {"plan", VERIFIED, *BUILDS} <= jobs
    assert PUBLISHES.isdisjoint(jobs)


def test_a_stable_tag_runs_every_phase_with_the_tag_last():
    jobs = ran("v3.0.0")
    assert {"plan", VERIFIED, *BUILDS, *PUBLISHES} <= jobs


def test_the_dist_run_builds_no_archive_of_its_own():
    """Build and test once: dist's local build job is off, and the global build (the formula and
    sha256.sum) waits for the hand-over of the merge queue's archives."""
    assert "build-local-artifacts" not in JOBS
    assert VERIFIED in JOBS["build-global-artifacts"]["needs"]
    assert "build-global-artifacts" not in ran("v3.0.0", fail=frozenset({VERIFIED}))


def test_a_failed_fetch_of_the_verified_build_creates_no_tag_and_no_release():
    jobs = ran("v3.0.0", fail=frozenset({VERIFIED}))
    assert PUBLISHES.isdisjoint(jobs)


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
        assert PUBLISHES.isdisjoint(ran("v3.0.0", fail=frozenset({build}))), build


def test_a_failed_sign_job_creates_no_tag_and_no_release():
    jobs = ran("v3.0.0", fail=frozenset({"custom-release-sign"}))
    assert {"announce", "custom-release-after"}.isdisjoint(jobs)


def test_dist_runs_the_sign_job_for_a_prerelease_too():
    """With `publish-prereleases`, a prerelease cannot skip the sign job and announce unsigned."""
    assert "custom-release-sign" in ran("v3.0.0-rc.1", prerelease=True)


def test_a_plan_job_would_not_stop_the_release():
    """Why the fetch is a local-artifacts job: dist's `host` and `announce` ignore plan jobs.

    With the fetch as a plan job, a failed fetch skips the global build, `host` still runs, the
    sign job is skipped, and `announce` accepts the skip and runs.
    """
    jobs: dict[str, dict[str, Any]] = {
        name: {**job, "needs": [n for n in job.get("needs", []) if n != VERIFIED]}
        for name, job in JOBS.items()
        if name != VERIFIED
    }
    jobs["custom-plan-verified"] = {"needs": ["plan"]}
    build = jobs["build-global-artifacts"]
    build["needs"] = [*build["needs"], "custom-plan-verified"]
    jobs["host"]["if"] = jobs["host"]["if"].replace(
        f" && (needs.{VERIFIED}.result == 'skipped' || needs.{VERIFIED}.result == 'success')",
        "",
    )
    assert VERIFIED not in jobs["host"]["if"]
    tag = "v3.0.0"
    after = run_jobs(
        jobs, {"inputs.tag": tag}, plan(tag), fail=frozenset({"custom-plan-verified"})
    )
    assert "announce" in after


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
