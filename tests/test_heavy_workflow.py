"""The heavy test tier: heavy.yml, and the three workflows that call it.

heavy.yml holds the Rust platform legs that left pull requests and the merge queue. Its
callers each name the calling job `heavy`, so the gate is `heavy / heavy-gate` in every
run (sjors-agentic/ci-workflows docs/test-tiers.md).
"""

from __future__ import annotations

import json
import os
import subprocess
from pathlib import Path

import pytest
import yaml

from tests.workflow_expr import evaluate
from tests.workflow_expr import value as expression_value

ROOT = Path(__file__).resolve().parents[1]
WORKFLOWS = ROOT / ".github" / "workflows"
V1_9_0 = "8aeb68ea667aff69bbf8be6d42bab298a31d6041"
POOL_LARGE = '["self-hosted","linux","x64","pool-x86-large"]'


def load(name: str) -> dict:
    # BaseLoader builds no objects and keeps every scalar a string, so `on` stays a key.
    loader = yaml.BaseLoader((WORKFLOWS / name).read_text())
    try:
        return loader.get_single_data()
    finally:
        loader.dispose()


HEAVY = load("heavy.yml")
JOBS = HEAVY["jobs"]
RUST = JOBS["rust"]
ROWS = RUST["strategy"]["matrix"]["include"]
# Each linux-x64-musl partition and the heavy.yml input it takes its runner from. No caller
# sets an input, so every leg takes its hosted default.
INPUTS = {"1": "runs-on-musl", "2": "runs-on-musl-2"}
ROUTERS = dict.fromkeys(INPUTS.values())
CALLERS = ("test.yml", "nightly.yml", "publish-pypi.yml")
HOSTED = '"ubuntu-latest"'


def test_heavy_yml_is_only_called_and_takes_a_runner_per_musl_partition():
    assert set(HEAVY["on"]) == {"workflow_call"}
    inputs = HEAVY["on"]["workflow_call"]["inputs"]
    assert set(inputs) == set(ROUTERS)
    assert all(spec["default"] == HOSTED for spec in inputs.values())
    assert set(JOBS) == {"rust", "heavy-gate"}
    assert HEAVY["permissions"] == {}


@pytest.mark.parametrize("workflow", CALLERS)
def test_every_caller_names_its_job_heavy_and_leaves_both_runners_at_their_default(workflow):
    body = load(workflow)["jobs"]["heavy"]
    assert body["uses"] == "./.github/workflows/heavy.yml"
    assert body["permissions"] == {"contents": "read"}
    assert "with" not in body
    assert "!cancelled()" in body["if"]


def test_no_other_workflow_calls_heavy_yml():
    callers = {
        (path.name, name)
        for path in WORKFLOWS.glob("*.yml")
        for name, body in load(path.name)["jobs"].items()
        if body.get("uses") == "./.github/workflows/heavy.yml"
    }
    assert callers == {(workflow, "heavy") for workflow in CALLERS}


def runner(row: dict, inputs: dict[str, str]) -> object:
    context = {f"matrix.{key}": item for key, item in row.items()}
    context |= {f"inputs.{key}": item for key, item in inputs.items()}
    return expression_value(RUST["runs-on"], context)


@pytest.mark.parametrize("row", ROWS, ids=lambda r: f"{r['name']}-{r.get('part', '')}")
def test_each_musl_partition_takes_the_pool_from_its_own_input_only(row):
    for key in ROUTERS:
        inputs = {k: (POOL_LARGE if k == key else HOSTED) for k in ROUTERS}
        mine = row["os"] == "ubuntu-latest" and INPUTS[row["part"]] == key
        expected = json.loads(POOL_LARGE) if mine else row["os"]
        assert runner(row, inputs) == expected, key


@pytest.mark.parametrize("row", ROWS, ids=lambda r: f"{r['name']}-{r.get('part', '')}")
def test_every_leg_falls_back_to_its_hosted_runner_without_an_input(row):
    assert runner(row, {}) == row["os"]
    assert runner(row, dict.fromkeys(ROUTERS, "")) == row["os"]


def test_only_the_x64_musl_legs_are_routed():
    # The pool is x64 Linux only: the glibc and musl legs, each in two partitions.
    routed = {(r["name"], r.get("part")) for r in ROWS if r["os"] == "ubuntu-latest"}
    assert routed == {
        ("linux-x64", "1"),
        ("linux-x64", "2"),
        ("linux-x64-musl", "1"),
        ("linux-x64-musl", "2"),
    }


def test_every_leg_tests_the_whole_workspace():
    # The heavy tier takes no path filter.
    steps = {step["name"]: step for step in RUST["steps"]}
    words = [w for w in steps["Test"]["run"].split() if not w.startswith("#")]
    cargo = words[words.index("cargo") :]
    # The whole workspace in the `ci` selection runs here, not the PR tier's `ci-pr`.
    assert cargo[:6] == ["cargo", "nextest", "run", "--workspace", "--locked", "--profile"]
    assert cargo[6] == "ci"
    assert steps["Doctests"]["run"] == "cargo test --workspace --doc --locked"
    assert "RUST_AFFECTED" not in json.dumps(RUST)


def step_named(name: str) -> dict:
    (step,) = [s for s in RUST["steps"] if s["name"] == name]
    return step


def runs_on_row(step: dict, row: dict) -> bool:
    context = {f"matrix.{key}": item for key, item in row.items()}
    return evaluate(step["if"], context) if "if" in step else True


def test_each_split_leg_runs_both_partitions_and_its_doctests_once():
    test, doctests = step_named("Test"), step_named("Doctests")
    partitions: dict[str, list[str]] = {}
    doctest_runs: dict[str, int] = {}
    for row in ROWS:
        context = {f"matrix.{key}": item for key, item in row.items()}
        assert runs_on_row(test, row)
        partitions.setdefault(row["name"], []).append(
            str(expression_value(test["env"]["PARTITION"], context))
        )
        doctest_runs[row["name"]] = doctest_runs.get(row["name"], 0) + runs_on_row(doctests, row)
    split = ["--partition hash:1/2", "--partition hash:2/2"]
    assert partitions == {
        "linux-x64": split,
        "linux-arm64": [""],
        "linux-x64-musl": split,
        "linux-arm64-musl": [""],
        "macos-arm64": [""],
        "macos-x64": split,
    }
    assert "$PARTITION" in test["run"]
    assert doctest_runs == dict.fromkeys(partitions, 1)


def test_a_pull_request_tests_its_head_commit():
    (checkout,) = [s for s in RUST["steps"] if s["name"] == "Checkout"]
    assert checkout["with"]["ref"] == "${{ github.event.pull_request.head.sha || github.sha }}"


def test_the_gate_needs_every_leg():
    gate = JOBS["heavy-gate"]
    assert gate["if"] == "${{ always() }}"
    assert gate["needs"] == ["rust"]
    assert gate["runs-on"] == "ubuntu-latest"
    assert gate["permissions"] == {}


@pytest.mark.parametrize(
    ("results", "passes"),
    [
        ({"rust": "success"}, True),
        ({"rust": "failure"}, False),
        ({"rust": "skipped"}, False),
        ({"rust": "cancelled"}, False),
    ],
)
def test_the_gate_passes_only_when_every_leg_succeeded(results, passes):
    (step,) = JOBS["heavy-gate"]["steps"]
    needs = {job: {"result": result, "outputs": {}} for job, result in results.items()}
    proc = subprocess.run(
        ["bash", "-c", step["run"]],
        env={**os.environ, "NEEDS": json.dumps(needs)},
        capture_output=True,
        check=False,
    )
    assert (proc.returncode == 0) is passes


# --- nightly.yml -------------------------------------------------------------

NIGHTLY = load("nightly.yml")["jobs"]


def test_the_nightly_run_reads_the_last_green_nightly_first():
    since = NIGHTLY["since"]
    assert since["uses"] == (
        "sjors-agentic/ci-workflows/.github/workflows/nightly-since.yml@" + V1_9_0
    )
    assert since["permissions"] == {"contents": "read", "actions": "read"}
    assert "since" in NIGHTLY["heavy"]["needs"]


@pytest.mark.parametrize(
    ("event", "changed", "runs"),
    [
        ("schedule", "true", True),
        ("schedule", "false", False),
        # A failed or skipped `since` job leaves no output: run the heavy tier.
        ("schedule", "", True),
        ("workflow_dispatch", "false", True),
        ("workflow_dispatch", "true", True),
    ],
)
def test_the_nightly_heavy_tier_skips_only_a_schedule_with_no_new_commit(event, changed, runs):
    context = {"github.event_name": event, "needs.since.outputs.changed": changed}
    assert evaluate(NIGHTLY["heavy"]["if"], context) is runs
