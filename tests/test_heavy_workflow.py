"""The heavy test tier: heavy.yml, and the three workflows that call it.

heavy.yml holds the Rust platform legs that left pull requests and the merge queue. Its
callers each name the calling job `heavy`, so the gate is `heavy / heavy-gate` in every
run (sjors-agentic/ci-workflows docs/test-tiers.md).
"""

from __future__ import annotations

import json
import os
import shlex
import subprocess
import tomllib
from pathlib import Path

import pytest

from tests.workflow_expr import evaluate, run_jobs
from tests.workflow_expr import value as expression_value
from tests.workflow_files import load

ROOT = Path(__file__).resolve().parents[1]
WORKFLOWS = ROOT / ".github" / "workflows"
V3_10_1 = "e88509901a94a20ed66b45d4e8c72f76304d3209"


HEAVY = load("heavy.yml")
JOBS = HEAVY["jobs"]
RUST = JOBS["rust"]
ROWS = RUST["strategy"]["matrix"]["include"]
CALLERS = ("test.yml", "nightly.yml", "publish-pypi.yml")


def test_heavy_yml_is_only_called_and_takes_the_gate_and_scope_inputs():
    assert set(HEAVY["on"]) == {"workflow_call"}
    # `gate: false` skips the gate job; test.yml's ci-gate judges the tier in its own step.
    inputs = HEAVY["on"]["workflow_call"]["inputs"]
    assert set(inputs) == {"gate", "scope", "no-runner"}
    assert inputs["no-runner"] == {"type": "string", "default": "report"}
    assert inputs["gate"]["type"] == "boolean"
    assert inputs["gate"]["default"] == "true"
    # `surface` narrows the legs other than linux-x64 to their OS surface.
    assert inputs["scope"] == {"type": "string", "default": "surface"}
    assert set(JOBS) == {"rust", "heavy-gate"}
    assert HEAVY["permissions"] == {}
    assert JOBS["heavy-gate"]["permissions"] == {"actions": "read", "contents": "read"}


@pytest.mark.parametrize("workflow", CALLERS)
def test_every_caller_names_its_job_heavy_and_passes_only_its_inputs(workflow):
    body = load(workflow)["jobs"]["heavy"]
    assert body["uses"] == "./.github/workflows/heavy.yml"
    # `actions: read` lets the gate job list the run's jobs, so it must be granted here.
    assert body["permissions"] == {"actions": "read", "contents": "read"}
    # test.yml folds the gate into ci-gate; the other callers keep `heavy / heavy-gate`.
    # A release candidate runs the whole suite on every shipped target.
    if workflow == "test.yml":
        assert body["with"] == {"gate": "false"}
    elif workflow == "publish-pypi.yml":
        # A release candidate needs every leg to have run.
        assert body["with"] == {"scope": "full", "no-runner": "fail"}
    else:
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


@pytest.mark.parametrize("row", ROWS, ids=lambda r: f"{r['name']}-{r.get('part', '')}")
def test_every_leg_runs_on_the_hosted_image_its_row_names(row):
    context = {f"matrix.{key}": item for key, item in row.items()}
    assert expression_value(RUST["runs-on"], context) == row["os"]


def test_every_leg_tests_the_whole_workspace():
    # The heavy tier takes no path filter.
    steps = {step["name"]: step for step in RUST["steps"]}
    words = [w for w in steps["Test"]["run"].split() if not w.startswith("#")]
    cargo = words[words.index("cargo") :]
    # The whole workspace in the `ci` selection runs here, not the PR tier's `ci-pr`.
    assert cargo[:7] == [
        "cargo",
        "nextest",
        "run",
        "--workspace",
        "$EXCLUDE",
        "--locked",
        "--profile",
    ]
    assert cargo[7] == "ci"
    doctests = [w for w in steps["Doctests"]["run"].split() if not w.startswith("#")]
    assert doctests[doctests.index("cargo") :] == [
        "cargo",
        "test",
        "--workspace",
        "$EXCLUDE",
        "--doc",
        "--locked",
    ]
    assert "RUST_AFFECTED" not in json.dumps(RUST)


NEXTEST = tomllib.loads((ROOT / ".config" / "nextest.toml").read_text(encoding="utf-8"))

# The snapshot readers that `--unreferenced=reject` judges, as (package, test binary): pinned
# here, not read from the step, so a selector dropped from both the step and the profile fails.
SNAPSHOT_BINARIES = [
    ("slopvac", "it"),
    ("slopvac-rules", "it"),
]
SNAPSHOT_FILTER = (
    "(binary_id(slopvac-rules::it) & test(/^core_rules::/)) | "
    "(binary_id(slopvac-rules::it) & test(/^token_spans::/)) | "
    "(binary_id(slopvac::it) & ("
    "test(=cli::version_json_snapshot) | "
    "test(/^conformance_output::conformance::every_severity_and_verdict_is_a_word_once_the_escapes_are_stripped::/) | "
    "test(=format_shorthands::help_lists_each_shorthand_with_its_description) | "
    "test(/^golden::/) | "
    "test(/^migration_e2e::migration_e2e::write_produces_the_reviewed_tree::/) | "
    "test(/^rules_output_bytes::/) | "
    "test(=testing_toolkit::help_text_snapshot)"
    "))"
)


def test_the_snapshot_tier_selects_its_tests_through_a_nextest_profile():
    """cargo-insta 1.49 puts the arguments after `--` behind nextest's own `--`.

    nextest takes only test-name filters there, so `-- -E <filterset>` fails with
    "arguments are unsupported" (run 51744276909). The filterset lives in a nextest profile.
    """
    step = step_named("Snapshot tier (nightly)")
    words = shlex.split(step["run"])
    assert words[:3] == ["cargo", "insta", "test"]
    assert "--" not in words
    assert not {"-E", "--filterset", "--filter-expr"} & set(words)
    assert words[words.index("--test-runner") + 1] == "nextest"
    assert "--unreferenced=reject" in words
    profile = NEXTEST["profile"][words[words.index("--nextest-profile") + 1]]
    selection = " ".join(profile["default-filter"].split())
    packages = [words[i + 1] for i, w in enumerate(words) if w == "-p"]
    binaries = [words[i + 1] for i, w in enumerate(words) if w == "--test"]
    assert sorted(packages) == sorted({package for package, _ in SNAPSHOT_BINARIES})
    assert sorted(binaries) == sorted({binary for _, binary in SNAPSHOT_BINARIES})
    # The `it` binaries hold more than the snapshot readers: only the tests above read a
    # snapshot file of slopvac-rules or slopvac.
    assert selection == SNAPSHOT_FILTER


def test_the_snapshot_tier_runs_once_on_the_docutils_leg():
    """The RST snapshots need docutils, which only the linux-x64 legs install."""
    step = step_named("Snapshot tier (nightly)")
    rows = [r for r in ROWS if runs_on_row(step, r)]
    assert [(r["name"], str(r.get("part"))) for r in rows] == [("linux-x64", "1")]
    assert runs_on_row(step_named("Install the pinned docutils for the RST tests"), rows[0])


@pytest.mark.parametrize("row", ROWS, ids=lambda r: f"{r['name']}-{r.get('part', '')}")
def test_only_the_musl_legs_leave_out_the_python_binding(row):
    """The binding is a cdylib, which a musl target cannot build; wheels.yml covers musl."""
    context = {f"matrix.{key}": item for key, item in row.items()}
    want = "--exclude slopvac-plugin-py" if row.get("musl") else ""
    for name in ("Test", "Doctests"):
        assert expression_value(step_named(name)["env"]["EXCLUDE"], context) == want


def step_named(name: str) -> dict:
    (step,) = [s for s in RUST["steps"] if s["name"] == name]
    return step


def runs_on_row(step: dict, row: dict, scope: str = "full") -> bool:
    context = {f"matrix.{key}": item for key, item in row.items()}
    context["inputs.scope"] = scope
    context["runner.os"] = "macOS" if row["os"].startswith("macos-") else "Linux"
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
        "linux-x64-musl": [""],
        "linux-arm64-musl": [""],
        "macos-arm64": [""],
    }
    assert "$PARTITION" in test["run"]
    assert doctest_runs == dict.fromkeys(partitions, 1)


def test_the_surface_scope_runs_the_whole_suite_on_linux_x64_only():
    whole, surface = step_named("Test"), step_named("Test the OS surface")
    clippy, doctests = step_named("Clippy for macOS"), step_named("Doctests")
    for row in ROWS:
        on_surface = row["name"] != "linux-x64"
        assert runs_on_row(whole, row, "surface") is not on_surface
        assert runs_on_row(surface, row, "surface") is on_surface
        assert runs_on_row(surface, row, "full") is False
        assert runs_on_row(clippy, row, "surface") is (row["name"] == "macos-arm64")
        if on_surface:
            assert runs_on_row(doctests, row, "surface") is False
    assert surface["run"].startswith("python3 scripts/ci/os_surface.py run")


def test_a_pull_request_tests_its_head_commit():
    (checkout,) = [s for s in RUST["steps"] if s["name"] == "Checkout"]
    assert checkout["with"]["ref"] == "${{ github.event.pull_request.head.sha || github.sha }}"


def test_the_gate_needs_every_leg():
    gate = JOBS["heavy-gate"]
    assert gate["if"] == "${{ always() && inputs.gate }}"
    assert gate["needs"] == ["rust"]
    assert gate["runs-on"] == "ubuntu-latest"
    assert gate["permissions"] == {"actions": "read", "contents": "read"}


@pytest.mark.parametrize(
    ("result", "jobs", "passes"),
    [
        ("success", [], True),
        ("failure", [{"name": "heavy / Rust (linux-arm64)", "conclusion": "failure"}], False),
        ("skipped", [], False),
        ("cancelled", [], False),
    ],
)
def test_the_gate_step_passes_on_success_and_otherwise_asks_the_jobs_api(
    result, jobs, passes, tmp_path
):
    step = next(s for s in JOBS["heavy-gate"]["steps"] if s["name"] == "Require every heavy leg")
    fake = tmp_path / "bin"
    fake.mkdir()
    lines = "\n".join(json.dumps(job) for job in jobs)
    (fake / "gh").write_text(f"#!/bin/sh\ncat <<'EOF'\n{lines}\nEOF\n", encoding="utf-8")
    (fake / "gh").chmod(0o755)
    proc = subprocess.run(
        ["bash", "-c", step["run"]],
        cwd=ROOT,
        env={
            **os.environ,
            "PATH": f"{fake}:{os.environ['PATH']}",
            "RESULT": result,
            "NO_RUNNER": "report",
            "GH_REPO": "o/r",
            "RUN_ID": "1",
            "ATTEMPT": "1",
            "RUNNER_TEMP": str(tmp_path),
            "GITHUB_STEP_SUMMARY": str(tmp_path / "summary"),
        },
        capture_output=True,
        check=False,
    )
    assert (proc.returncode == 0) is passes


# --- nightly.yml -------------------------------------------------------------

NIGHTLY = load("nightly.yml")["jobs"]


def test_the_nightly_run_reads_the_last_green_nightly_first():
    since = NIGHTLY["since"]
    assert since["uses"] == (
        "sjors-agentic/ci-workflows/.github/workflows/nightly-since.yml@" + V3_10_1
    )
    assert since["permissions"] == {"contents": "read", "actions": "read"}
    # An unchanged main skips the heavy tier, whatever the age of the last nightly run.
    assert {k: str(v) for k, v in since["with"].items()} == {"max-age-hours": "0"}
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


@pytest.mark.parametrize(
    ("event", "changed", "failed", "heavy_runs"),
    [
        ("schedule", "true", (), True),
        ("schedule", "false", (), False),
        # A failed `since` job leaves no output: the heavy tier runs, and runs the ratchet.
        ("schedule", "", ("since",), True),
        ("workflow_dispatch", "false", (), True),
        # A failed heavy tier reports the ratchet itself; the fallback stays skipped.
        ("schedule", "true", ("heavy",), True),
    ],
)
def test_the_nightly_accuracy_gate_runs_only_when_the_heavy_tier_is_skipped(
    event, changed, failed, heavy_runs
):
    # heavy.yml's nightly tier runs the same accuracy ratchet, so a second build of it on the
    # same night would repeat that work.
    outputs = {} if "since" in failed else {"since": {"changed": changed}}
    ran = run_jobs(NIGHTLY, {"github.event_name": event}, outputs, fail=frozenset(failed))
    assert ("heavy" in ran) is heavy_runs
    assert ("accuracy" in ran) is not heavy_runs


FAKE_UV = """#!/usr/bin/env bash
{ printf '%s\\n' "$@"; echo ---; env; } > "$UV_RECORD"
"""


def test_the_sdk_setup_builds_for_the_host_on_a_musl_leg(tmp_path):
    """A musl leg exports CARGO_BUILD_TARGET for the Rust tests; maturin must not inherit it.

    The tests of the installed SDK import `_core` with the host Python, so the setup script
    builds for the host: it drops the target and any target linker before `uv sync`.
    """
    (musl,) = [s for s in RUST["steps"] if s["name"] == "Add the musl target"]
    assert 'echo "CARGO_BUILD_TARGET=$TARGET" >> "$GITHUB_ENV"' in musl["run"]
    config = tomllib.loads((ROOT / ".config" / "nextest.toml").read_text())
    command = shlex.split(config["scripts"]["setup"]["build-plugin-py-env"]["command"])
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    (bin_dir / "uv").write_text(FAKE_UV)
    (bin_dir / "uv").chmod(0o755)
    record = tmp_path / "record"
    env = {
        "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}",
        "UV_RECORD": str(record),
        "CARGO_BUILD_TARGET": "x86_64-unknown-linux-musl",
        "CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER": "musl-gcc",
        "CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER": "musl-gcc",
        "CARGO_BUILD_JOBS": "2",
    }
    subprocess.run(command, cwd=ROOT, env=env, check=True, timeout=30)
    argv, _, environment = record.read_text().partition("---\n")
    assert argv.split() == [
        "sync",
        "--locked",
        "--extra",
        "dev",
        "--all-packages",
    ]
    names = {line.split("=", 1)[0] for line in environment.splitlines() if "=" in line}
    assert "CARGO_BUILD_TARGET" not in names
    assert not [n for n in names if n.startswith("CARGO_TARGET_") and n.endswith("_LINKER")]
    # Only the target goes: the rest of the build environment still reaches maturin.
    assert "CARGO_BUILD_JOBS=2" in environment.splitlines()


def _leg(name, conclusion, *, runner: str | None = "runner-1", steps: tuple[str, ...] | None = ("s",)):
    return {
        "name": f"heavy / Rust ({name})",
        "conclusion": conclusion,
        "runner_name": runner,
        "steps": steps if steps is None else list(steps),
    }


def _gate():
    import importlib.util

    spec = importlib.util.spec_from_file_location("heavy_gate", ROOT / "scripts/ci/heavy_gate.py")
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def test_the_gate_reports_a_leg_with_no_runner_and_fails_only_on_failure():
    gate = _gate()
    ok = _leg("linux-x64 1/2", "success")
    # run 52425930534: the macOS leg was abandoned with no runner and no step.
    lost = _leg("macos-arm64", "cancelled", runner="", steps=())
    passed, summary = gate.judge([ok, lost], strict=False)
    assert passed
    assert "no runner: heavy / Rust (macos-arm64)" in summary
    passed, _ = gate.judge([ok, lost, _leg("linux-arm64", "failure")], strict=False)
    assert not passed


def test_the_strict_gate_fails_on_a_leg_with_no_runner():
    lost = _leg("macos-arm64", "cancelled", runner="", steps=())
    passed, _ = _gate().judge([_leg("linux-arm64", "success"), lost], strict=True)
    assert not passed


@pytest.mark.parametrize(
    "job",
    [
        _leg("macos-arm64", "cancelled"),  # a runner ran it
        _leg("macos-arm64", "cancelled", runner=None, steps=None),  # fields missing: may have started
        _leg("macos-arm64", "skipped", runner="", steps=()),
        _leg("macos-arm64", "timed_out", runner="", steps=()),
    ],
)
def test_a_leg_that_may_have_started_still_fails_the_gate(job):
    passed, _ = _gate().judge([_leg("linux-arm64", "success"), job], strict=False)
    assert not passed


def test_a_tier_with_no_successful_leg_never_passes():
    lost = _leg("macos-arm64", "cancelled", runner="", steps=())
    assert not _gate().judge([lost], strict=False)[0]
    assert not _gate().judge([], strict=False)[0]
