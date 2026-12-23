"""The TypeScript SDK referee runs where its tools are, and every release needs it.

slopvac-plugin-node::conformance runs the examples compiled with `bun build --compile`. The
heavy tier (heavy.yml, the `ci` nextest profile) installs no Bun, so `ci` leaves the binary
out, and `.github/workflows/ts-sdk-referee.yml` runs it under the `ts-referee` profile, whose
setup script builds the examples once. ts-sdk.yml calls that workflow nightly, and the
release gate calls it for every release candidate and release. The release gate also runs
the generators, one of which is the TypeScript SDK's pinned json-schema-to-typescript, so it
installs that with the same locked step as the generated part of test.yml's `fast-checks` job.
"""

from __future__ import annotations

import tomllib
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
WORKFLOWS = ROOT / ".github" / "workflows"
REFEREE = "./.github/workflows/ts-sdk-referee.yml"
BINARY = "binary_id(slopvac-plugin-node::conformance)"


def load(name: str) -> dict:
    # BaseLoader keeps every scalar a string, so the `on` key is not read as a boolean.
    return yaml.load(
        (WORKFLOWS / name).read_text(encoding="utf-8"), Loader=yaml.BaseLoader
    )


def nextest() -> dict:
    return tomllib.loads((ROOT / ".config" / "nextest.toml").read_text(encoding="utf-8"))


def test_the_ci_profile_leaves_the_referee_binary_out():
    # heavy.yml runs `--profile ci` on runners without Bun.
    assert f"& not {BINARY} &" in nextest()["profile"]["ci"]["default-filter"]


def test_the_ts_referee_profile_selects_only_the_referee_binary_and_builds_first():
    config = nextest()
    assert config["profile"]["ts-referee"]["default-filter"] == BINARY
    assert {"filter": BINARY, "setup": "build-ts-examples"} in config["profile"][
        "default"
    ]["scripts"]
    assert (
        config["scripts"]["setup"]["build-ts-examples"]["command"]
        == "bash scripts/ci/build-ts-examples.sh"
    )


def test_test_yml_neither_provisions_bun_nor_builds_the_ts_examples():
    # Every test.yml profile leaves the referee out, so its runs need no Bun, npm or examples.
    doc = load("test.yml")
    assert BINARY not in doc["env"]["BUILD_TREE_TESTS"]
    for name, job in doc["jobs"].items():
        for step in job.get("steps", []):
            assert "bun" not in step.get("with", {}).get("install_args", ""), name
            assert "build-ts-examples" not in step.get("run", ""), name


def test_the_referee_workflow_runs_the_ts_referee_profile_when_called():
    # The hosted run of this workflow is the proof that it provisions the referee's tools.
    doc = load("ts-sdk-referee.yml")
    assert set(doc["on"]) == {"workflow_call"}
    (job,) = doc["jobs"].values()
    runs = [s.get("run", "") for s in job["steps"]]
    assert any(
        "cargo nextest run -p slopvac-plugin-node --test conformance" in r
        and "--profile ts-referee" in r
        for r in runs
    )


def test_ts_sdk_calls_the_referee_nightly_and_on_a_dispatch_only():
    doc = load("ts-sdk.yml")
    assert "schedule" in doc["on"]
    callers = [j for j in doc["jobs"].values() if j.get("uses") == REFEREE]
    assert len(callers) == 1
    assert callers[0]["if"] == (
        "github.event_name == 'schedule' || github.event_name == 'workflow_dispatch'"
    )


def test_the_release_gate_calls_the_referee():
    # publish-pypi.yml (every candidate) and release.yml (every release) need the job
    # `release-gate`, which fails when any job of release-gate.yml fails.
    jobs = load("release-gate.yml")["jobs"]
    job = jobs["ts-sdk-referee"]
    assert job["uses"] == REFEREE
    assert job["permissions"] == {"contents": "read"}
    assert job["if"] == "github.event.pull_request.draft != true"
    assert "secrets" not in job


def test_the_release_gate_installs_the_ts_generator_as_test_yml_does_before_generating():
    generated = load("test.yml")["jobs"]["fast-checks"]["steps"]
    install = next(s for s in generated if "packages/slopvac-plugin-ts" in s.get("run", ""))
    steps = load("release-gate.yml")["jobs"]["release-gate"]["steps"]
    runs = [s.get("run", "") for s in steps]
    assert install["run"] in runs
    assert runs.index(install["run"]) < runs.index("python3 scripts/generated.py")


def test_the_required_ts_sdk_check_has_a_name_no_other_job_shares():
    # The ruleset matches a required check by its context, the job's `name`. A bare `verdict`
    # would also be satisfied by a same-named job in another workflow. GitHub runs both
    # `.yml` and `.yaml` files. The C loader keeps the scan inside the PR test budget and,
    # like `BaseLoader`, reads every scalar as a string.
    loader = getattr(yaml, "CBaseLoader", yaml.BaseLoader)
    name = load("ts-sdk.yml")["jobs"]["verdict"]["name"]
    assert name == "TypeScript SDK verdict"
    others = [
        (wf.name, key)
        for wf in sorted([*WORKFLOWS.glob("*.yml"), *WORKFLOWS.glob("*.yaml")])
        if wf.name != "ts-sdk.yml"
        for key, job in (
            yaml.load(wf.read_text(encoding="utf-8"), Loader=loader).get("jobs") or {}
        ).items()
        if job.get("name", key) == name
    ]
    assert others == []
