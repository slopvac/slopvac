"""The heavy test tier: heavy.yml, and the three workflows that call it.

heavy.yml holds the Rust platform legs that left pull requests and the merge queue. Its
callers each name the calling job `heavy`, so the gate is `heavy / heavy-gate` in every
run (sjors-agentic/ci-workflows docs/test-tiers.md).
"""

from __future__ import annotations

import json
import os
import re
import subprocess
from pathlib import Path

import pytest
import yaml

from tests.workflow_expr import evaluate, run_jobs
from tests.workflow_expr import value as expression_value

ROOT = Path(__file__).resolve().parents[1]
WORKFLOWS = ROOT / ".github" / "workflows"
SELECT = "sjors-agentic/ci-workflows/.github/workflows/select-runner.yml@"
PIN = re.compile(r"[0-9a-f]{40}")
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
# Each linux-x64-musl partition, the heavy.yml input it takes its runner from, and the
# router in nightly.yml and publish-pypi.yml that feeds that input. test.yml has no router
# job: its route step answers the same inputs under the keys of ROUTE_KEYS.
INPUTS = {"1": "runs-on-musl", "2": "runs-on-musl-2"}
ROUTERS = {"runs-on-musl": "select-heavy-musl", "runs-on-musl-2": "select-heavy-musl-2"}
ROUTE_KEYS = {"runs-on-musl": "heavy-musl", "runs-on-musl-2": "heavy-musl-2"}
CALLERS = ("test.yml", "nightly.yml", "publish-pypi.yml")
ROUTER_CALLERS = ("nightly.yml", "publish-pypi.yml")
HOSTED = '"ubuntu-latest"'


def test_heavy_yml_is_only_called_and_takes_a_runner_per_musl_partition():
    assert set(HEAVY["on"]) == {"workflow_call"}
    inputs = HEAVY["on"]["workflow_call"]["inputs"]
    assert set(inputs) == set(ROUTERS)
    assert all(spec["default"] == HOSTED for spec in inputs.values())
    # No router in here: a failed router job would fail the whole call.
    assert set(JOBS) == {"rust", "heavy-gate"}
    assert HEAVY["permissions"] == {}


@pytest.mark.parametrize("workflow", CALLERS)
def test_every_caller_names_its_job_heavy_and_feeds_both_partitions(workflow):
    body = load(workflow)["jobs"]["heavy"]
    assert body["uses"] == "./.github/workflows/heavy.yml"
    assert body["permissions"] == {"contents": "read"}
    assert set(body["with"]) == set(ROUTERS)
    if workflow in ROUTER_CALLERS:
        assert set(ROUTERS.values()) <= set(body["needs"])
    else:
        assert "changes" in body["needs"]
        assert not [n for n in body["needs"] if n.startswith("select-")]
    assert "!cancelled()" in body["if"]


def test_no_other_workflow_calls_heavy_yml():
    callers = {
        (path.name, name)
        for path in WORKFLOWS.glob("*.yml")
        for name, body in load(path.name)["jobs"].items()
        if body.get("uses") == "./.github/workflows/heavy.yml"
    }
    assert callers == {(workflow, "heavy") for workflow in CALLERS}


@pytest.mark.parametrize("workflow", ROUTER_CALLERS)
@pytest.mark.parametrize("router", sorted(ROUTERS.values()))
def test_the_nightly_and_candidate_routers_are_heavy_selectors(workflow, router):
    # The selector checks trust and POOL_FORCE itself, and reads the merge queue
    # with pull-requests: read. These two callers keep their selector jobs: neither has a
    # job of its own that could host the route step before the heavy tier starts.
    jobs = load(workflow)["jobs"]
    job = jobs[router]
    assert job["uses"].startswith(SELECT)
    assert PIN.fullmatch(job["uses"].removeprefix(SELECT))
    assert job["permissions"] == {"contents": "read", "pull-requests": "read"}
    # No force, no untrusted, no Blacksmith: this is a public repository.
    # A heavy router names its own job key, so the two partitions split independently.
    # `min-idle` and `app-private-key` are ignored since v1.7.0, so the call passes neither.
    assert job["with"] == {"class": "heavy", "job-key": router}
    assert "secrets" not in job


@pytest.mark.parametrize("workflow", ROUTER_CALLERS)
@pytest.mark.parametrize("router", sorted(ROUTERS.values()))
def test_a_caller_feeds_each_input_from_its_own_router_with_a_hosted_default(workflow, router):
    heavy = load(workflow)["jobs"]["heavy"]
    (key,) = [k for k, r in ROUTERS.items() if r == router]
    assert heavy["with"][key] == "${{ needs." + router + ".outputs.runs-on || '" + HOSTED + "' }}"


@pytest.mark.parametrize("workflow", ROUTER_CALLERS)
@pytest.mark.parametrize("router", sorted(ROUTERS.values()))
def test_a_failed_router_still_runs_the_heavy_tier(workflow, router):
    jobs = load(workflow)["jobs"]
    if workflow == "nightly.yml":
        names, context, outputs = ("since",), {"github.event_name": "schedule"}, {}
    else:
        names = ("validate", "release-gate")
        context = {}
        outputs = {"validate": {"active": "true", "stable": "false"}}
    subset = {n: jobs[n] for n in (*names, *ROUTERS.values(), "heavy")}
    subset |= {n: {} for n in names if n == "release-gate"}
    assert "heavy" in run_jobs(subset, context, outputs, fail=frozenset({router}))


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
    # The pool is x64 Linux only.
    routed = {(r["name"], r.get("part")) for r in ROWS if r["os"] == "ubuntu-latest"}
    assert routed == {("linux-x64-musl", "1"), ("linux-x64-musl", "2")}


# --- test.yml routes the partitions as its other routed jobs do ------------------

TEST_JOBS = load("test.yml")["jobs"]
ROUTE_STEP = TEST_JOBS["changes"]["steps"][0]


def heavy_input(key: str, routes: str | None) -> object:
    scope = {"needs.changes.outputs.routes": routes}
    return json.loads(str(expression_value(TEST_JOBS["heavy"]["with"][key], scope)))


def test_test_yml_routes_both_partitions_as_heavy_keys_of_its_route_step():
    classes = json.loads(" ".join(ROUTE_STEP["with"]["routes"].split()))
    for key in ROUTE_KEYS.values():
        assert classes[key] == "heavy"
    # Each partition has a key of its own, so the two split independently.
    assert len(set(ROUTE_KEYS.values())) == len(ROUTE_KEYS)


@pytest.mark.parametrize("key", sorted(ROUTE_KEYS))
@pytest.mark.parametrize(
    ("answer", "expected"),
    [(POOL_LARGE, json.loads(POOL_LARGE)), (HOSTED, "ubuntu-latest")],
    ids=["pool", "hosted"],
)
def test_test_yml_reads_each_partition_from_its_own_route_key(key, answer, expected):
    routes = json.dumps({ROUTE_KEYS[key]: answer})
    assert heavy_input(key, routes) == expected


@pytest.mark.parametrize("key", sorted(ROUTE_KEYS))
@pytest.mark.parametrize("routes", [None, "", "{}"], ids=["skipped", "empty", "no-key"])
def test_test_yml_falls_back_to_hosted_without_a_route_answer(key, routes):
    assert heavy_input(key, routes) == "ubuntu-latest"


@pytest.mark.parametrize("key", sorted(ROUTE_KEYS))
def test_test_yml_ignores_the_other_partitions_route_key(key):
    other = next(k for k in ROUTE_KEYS if k != key)
    routes = json.dumps({ROUTE_KEYS[other]: POOL_LARGE})
    assert heavy_input(key, routes) == "ubuntu-latest"


@pytest.mark.parametrize(
    ("context", "runs"),
    [
        ({"needs.changes.outputs.heavy": "true"}, True),
        ({"needs.changes.outputs.heavy": "false"}, False),
        # A failed fast job skips the heavy tier: its slow stage never starts.
        ({"needs.changes.outputs.heavy": "true", "needs.quick-lint.result": "failure"}, False),
        ({"needs.changes.outputs.heavy": "true", "needs.quick-lint.result": "cancelled"}, False),
    ],
    ids=["pass", "not-heavy", "fast-failed", "fast-cancelled"],
)
def test_test_yml_runs_the_heavy_tier_only_when_the_plan_calls_it(context, runs):
    job = TEST_JOBS["heavy"]
    scope = {f"needs.{n}.result": "success" for n in job["needs"]} | context
    assert evaluate(job["if"], scope) is runs


def test_every_leg_tests_the_whole_workspace():
    # The heavy tier takes no path filter.
    steps = {step["name"]: step for step in RUST["steps"]}
    assert "cargo nextest run --workspace --locked --profile ci" in steps["Test"]["run"]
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


def test_the_gate_needs_every_leg_and_no_router():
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
    prefix = "sjors-agentic/ci-workflows/.github/workflows/nightly-since.yml@"
    assert since["uses"].startswith(prefix)
    assert PIN.fullmatch(since["uses"].removeprefix(prefix))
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
