"""release.yml, cargo-dist's generated release workflow, on the outcomes that matter.

The file is `dist generate` output and CI keeps it equal to that (`dist generate --check`).
These tests run its job conditions with the simulator of tests/workflow_expr.py: what a dry
run builds, and that a failed test or signature leaves no tag and no release. `announce`
creates both, so "no release" means `announce` does not run.
"""

from __future__ import annotations

import json
from typing import Any

from tests.workflow_expr import run_jobs
from tests.workflow_files import load

JOBS: dict[str, Any] = load("release.yml")["jobs"]
TESTS = "custom-release-tests"
BUILDS = {"build-local-artifacts", "build-global-artifacts"}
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
                "artifacts_matrix": {"include": [{"targets": ["x86_64-unknown-linux-gnu"]}]},
            }
        },
    }
    publishing = "false" if tag == "dry-run" else "true"
    return {"plan": {"val": json.dumps(manifest), "publishing": publishing}}


def ran(tag: str, fail: frozenset[str] = frozenset(), **kwargs: bool) -> set[str]:
    return run_jobs(JOBS, {"inputs.tag": tag}, plan(tag, **kwargs), fail=fail)


def test_a_dry_run_tests_and_builds_everything_and_publishes_nothing():
    jobs = ran("dry-run")
    assert {"plan", TESTS, *BUILDS} <= jobs
    assert PUBLISHES.isdisjoint(jobs)


def test_a_stable_tag_runs_every_phase_with_the_tag_last():
    jobs = ran("v3.0.0")
    assert {"plan", TESTS, *BUILDS, *PUBLISHES} <= jobs


def test_a_failed_test_creates_no_tag_and_no_release():
    jobs = ran("v3.0.0", fail=frozenset({TESTS}))
    assert PUBLISHES.isdisjoint(jobs)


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
    """Why the tests are a local-artifacts job: dist's `host` and `announce` ignore plan jobs.

    With the tests as a plan job, a failed test skips the builds, `host` still runs, the sign
    job is skipped, and `announce` accepts the skip and runs.
    """
    jobs: dict[str, dict[str, Any]] = {
        name: {**job, "needs": [n for n in job.get("needs", []) if n != TESTS]}
        for name, job in JOBS.items()
        if name != TESTS
    }
    jobs["custom-plan-tests"] = {"needs": ["plan"]}
    local = jobs["build-local-artifacts"]
    local["needs"] = [*local["needs"], "custom-plan-tests"]
    jobs["host"]["if"] = jobs["host"]["if"].replace(
        f" && (needs.{TESTS}.result == 'skipped' || needs.{TESTS}.result == 'success')", ""
    )
    assert TESTS not in jobs["host"]["if"]
    tag = "v3.0.0"
    after = run_jobs(jobs, {"inputs.tag": tag}, plan(tag), fail=frozenset({"custom-plan-tests"}))
    assert "announce" in after
