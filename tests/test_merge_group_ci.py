"""What CI steps do in a merge queue run and in a pull request run.

A queue entry runs on ``refs/heads/gh-readonly-queue/main/pr-N-<sha>`` with a
``merge_group`` payload: no ``pull_request`` object, and the diff base is
``merge_group.base_sha``.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path

import pytest

from tests.ci_plan_runner import run_plan_outputs
from tests.workflow_expr import render
from tests.workflow_files import load

PULL_REQUEST = {
    "event_name": "pull_request",
    "ref": "refs/pull/7/merge",
    "event": {"pull_request": {"number": 7}},
}
MERGE_GROUP = {
    "event_name": "merge_group",
    "ref": "refs/heads/gh-readonly-queue/main/pr-7-aaaa",
    "event": {"merge_group": {"base_sha": "b" * 40, "head_sha": "c" * 40}},
}


def flat(context: dict) -> dict:
    """The `github` context as the dotted keys that tests/workflow_expr.py reads."""
    found: dict = {}

    def walk(prefix: str, value: object) -> None:
        found[prefix] = value
        if isinstance(value, dict):
            for key, inner in value.items():
                walk(f"{prefix}.{key}", inner)

    walk("github", context)
    return found


# --- per-event matrices -------------------------------------------------------

def planned_rust(
    event: str, affected: str = "--workspace", mode: str | None = None, packages: str = ""
) -> dict[str, str]:
    """The Rust matrix outputs that ci_plan.py writes for `event` (a push writes none).

    `mode` is the Rust test selection; None leaves the unnarrowed mode for the flags.
    `packages` are the ones a filtered selection builds, by default `affected`.
    """
    packages = packages or affected
    scope = "all" if affected == "--workspace" else "scoped"
    selection = {}
    if mode is not None:
        selection = {
            "RUST_TESTS_MODE": mode,
            "RUST_TESTS_FILTER": "rdeps(=a)" if mode == "filtered" else "",
            "RUST_TESTS_PACKAGES": packages if mode == "filtered" else "",
        }
    written, printed = run_plan_outputs(
        {
            "EVENT_NAME": event,
            "FORCE_ALL": "true" if scope == "all" else "false",
            "RUST": "true",
            "RUST_SCOPE": scope,
            "RUST_MODIFIED": affected,
            "RUST_AFFECTED": affected,
            **selection,
        }
    )
    assert written is not None, printed
    return written


@pytest.mark.parametrize(
    ("event", "affected", "mode", "parts", "profile"),
    [
        ("pull_request", "--workspace", "all", 6, "ci-pr"),
        # A selection narrowed to a few crates runs one leg: every leg restores the cache
        # and builds the same packages again.
        ("pull_request", "-p a", "filtered", 1, "ci-pr"),
        ("pull_request", "-p a -p b -p c", "filtered", 1, "ci-pr"),
        ("pull_request", "-p a -p b -p c -p d", "filtered", 6, "ci-pr"),
        # The count is of the packages the selection builds, not of cargo-delta's crates.
        ("pull_request", "-p a", ("filtered", "-p a -p b -p c -p d"), 6, "ci-pr"),
        # A selection of every test runs every leg, however few crates cargo-delta named.
        ("pull_request", "-p a", "all", 6, "ci-pr"),
        ("merge_group", "--workspace", "all", 6, "ci"),
        ("workflow_dispatch", "--workspace", "all", 6, "ci-pr"),
        ("schedule", "--workspace", "all", 6, "ci-pr"),
    ],
)
def test_the_plan_sizes_the_rust_shards_and_picks_the_profile(
    event, affected, mode, parts, profile
):
    mode, packages = mode if isinstance(mode, tuple) else (mode, "")
    written = planned_rust(event, affected, mode, packages)
    assert json.loads(written["rust_parts"]) == list(range(1, parts + 1))
    assert written["rust_parts_total"] == str(parts)
    assert written["rust_profile"] == profile


# --- schema additive-only check ------------------------------------------------

SCHEMA_STEP = next(
    s
    for s in load("test.yml")["jobs"]["test-tools"]["steps"]
    if s.get("name") == "Schema additive-only check"
)


def run_schema_step(tmp_path: Path, context: dict) -> tuple[list[str], list[str]]:
    """Run the step's script with stub ``git`` and ``uv``; return both call logs."""
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    calls = tmp_path / "calls"
    git = bin_dir / "git"
    git.write_text(
        f'#!/bin/sh\necho "git $*" >> "{calls}"\n'
        'if [ "$1" = merge-base ]; then echo MERGEBASE; fi\n'
    )
    git.chmod(0o755)
    python = bin_dir / "uv"
    python.write_text(f'#!/bin/sh\necho "uv $*" >> "{calls}"\n')
    python.chmod(0o755)
    env = {
        key: render(value, flat(context)) for key, value in SCHEMA_STEP["env"].items()
    }
    done = subprocess.run(
        ["bash", "-c", SCHEMA_STEP["run"]],
        env={**os.environ, **env, "PATH": f"{bin_dir}:{os.environ['PATH']}"},
        capture_output=True,
        text=True,
        check=False,
    )
    assert done.returncode == 0, done.stderr
    lines = calls.read_text().splitlines()
    return [x for x in lines if x.startswith("git")], [
        x for x in lines if x.startswith("uv")
    ]


def test_schema_check_compares_a_queue_entry_with_the_group_base(tmp_path):
    _, python = run_schema_step(tmp_path, MERGE_GROUP)
    assert python == [f"uv run --no-sync python scripts/contract/schema_compat.py --base {'b' * 40}"]


def test_schema_check_compares_a_pull_request_with_its_merge_base(tmp_path):
    pull = {**PULL_REQUEST, "base_ref": "main"}
    git, python = run_schema_step(tmp_path, pull)
    assert "git merge-base origin/main HEAD" in git
    assert python == ["uv run --no-sync python scripts/contract/schema_compat.py --base MERGEBASE"]


# --- Rust scope: only pull requests narrow ------------------------------------

SCOPE_SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "ci" / "rust_scope.py"
CHANGES_STEPS = load("test.yml")["jobs"]["changes"]["steps"]
FORCE_STEP = next(s for s in CHANGES_STEPS if s.get("id") == "force")
def changes_scope(event: str, routing_changed: bool, tmp_path: Path) -> dict[str, str]:
    """Run the force step, then the scope script with a cargo-delta that must not run."""
    out = tmp_path / "force_output"
    out.touch()
    subprocess.run(
        ["bash", "-c", FORCE_STEP["run"]],
        env={
            **os.environ,
            "EVENT_NAME": event,
            "ROUTING_CHANGED": "true" if routing_changed else "false",
            "GITHUB_OUTPUT": str(out),
        },
        check=True,
    )
    forced = out.read_text().strip() == "force_all=true"
    tripwire = tmp_path / "ran"
    stub = tmp_path / "stub"
    stub.write_text(f"#!/bin/sh\ntouch {tripwire}\nexit 1\n")
    stub.chmod(0o755)
    scope_out = tmp_path / "scope_output"
    scope_out.touch()
    subprocess.run(
        [sys.executable, str(SCOPE_SCRIPT), "--delta", str(stub)],
        env={
            **os.environ,
            "EVENT_NAME": event,
            "BASE_REF": "main",
            # The workflow passes `force_all || rust != 'true'`; with Rust routed it is force_all.
            "FORCE_ALL": "true" if forced else "false",
            "GITHUB_OUTPUT": str(scope_out),
        },
        check=True,
        capture_output=True,
    )
    result = dict(line.split("=", 1) for line in scope_out.read_text().splitlines())
    result["asked_cargo_delta"] = str(tripwire.exists())
    return result


@pytest.mark.parametrize("event", ["merge_group", "push"])
def test_the_queue_and_main_run_the_whole_workspace_without_cargo_delta(
    event, tmp_path
):
    assert changes_scope(event, False, tmp_path) == {
        "rust_scope": "all",
        "rust_modified": "--workspace",
        "rust_affected": "--workspace",
        "asked_cargo_delta": "False",
    }


def test_editing_the_routing_runs_the_whole_workspace_even_on_a_pull_request(tmp_path):
    outputs = changes_scope("pull_request", True, tmp_path)
    assert outputs["rust_scope"] == "all"
    assert outputs["asked_cargo_delta"] == "False"


def test_a_pull_request_asks_cargo_delta_and_a_failing_answer_widens_to_all(tmp_path):
    outputs = changes_scope("pull_request", False, tmp_path)
    assert outputs["asked_cargo_delta"] == "True"
    assert outputs["rust_scope"] == "all"


# --- the TypeScript SDK workflow reports one required check ---------------------

def _ts_sdk() -> dict:
    return load("ts-sdk.yml")


def test_ts_sdk_verdict_always_runs_and_fails_only_on_a_failed_or_cancelled_job():
    jobs = _ts_sdk()["jobs"]
    verdict = jobs["verdict"]
    (step,) = verdict["steps"]
    script = step["run"]

    def run(results: str) -> int:
        env = {**os.environ, "RESULTS": results}
        return subprocess.run(["bash", "-ec", script], env=env, capture_output=True, check=False).returncode

    assert run("success skipped skipped skipped") == 0
    assert run("success success success skipped") == 0
    assert run("skipped skipped skipped skipped") == 0
    assert run("success failure skipped skipped") == 1
    assert run("success cancelled skipped skipped") == 1
