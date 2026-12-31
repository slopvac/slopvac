"""test.yml routing: the Tests gate's plan and the workflow's shell steps behave as classified.

The plan (scripts/ci/ci_plan.py) and the `run:` steps run as subprocesses. Other test modules
import the path-class and `if:` helpers defined here.
"""

from __future__ import annotations

import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from dataclasses import dataclass
from pathlib import Path

import pytest
import yaml

from tests.ci_plan_runner import (
    UNCHANGED_RELEASE,
    WHOLE,
    run_plan,
    run_plan_outputs,
    unnarrowed_mode,
)
from tests.workflow_expr import evaluate as evaluate_expr
from tests.workflow_expr import render
from tests.workflow_files import load

pytest_plugins = ["real_binary"]  # the real-binary fixtures

ROOT = Path(__file__).resolve().parents[1]
WORKFLOWS = ROOT / ".github" / "workflows"
# BaseLoader keeps every scalar a string, so `on` stays a key and not a boolean.
TEST = yaml.load((WORKFLOWS / "test.yml").read_text(), Loader=yaml.BaseLoader)
CLASSES = yaml.safe_load((ROOT / ".github" / "ci-paths.yml").read_text())
JOBS = TEST["jobs"]
GATE_NEEDS = JOBS["ci-gate"]["needs"]
# The plan keys: every gated job. ci-gate also needs the planner and the fast gate.
PLAN_KEYS = set(GATE_NEEDS) - {"changes"}
# --- path classes -----------------------------------------------------------


def glob_to_regex(pattern: str) -> re.Pattern[str]:
    """Translate a picomatch-style glob, as dorny/paths-filter evaluates it.

    Assumed semantics (picomatch with dot=true): `**/` matches zero or more
    directories, a bare `**` matches anything including `/`, `*` and `?` stay
    inside one path segment, and dotfiles are matched like any other file.
    """
    out, i = [], 0
    while i < len(pattern):
        if pattern.startswith("**/", i):
            out.append("(?:.*/)?")
            i += 3
        elif pattern.startswith("**", i):
            out.append(".*")
            i += 2
        elif pattern[i] == "*":
            out.append("[^/]*")
            i += 1
        elif pattern[i] == "?":
            out.append("[^/]")
            i += 1
        else:
            out.append(re.escape(pattern[i]))
            i += 1
    return re.compile("".join(out) + r"\Z")


def globs(entries: list, status: str = "modified") -> list[str]:
    """The globs of a class that apply to a file with change `status`.

    paths-filter reads an entry `added|renamed: 'glob'` as a glob for those statuses only.
    """
    out = []
    for entry in entries:
        if isinstance(entry, str):
            out.append(entry)
            continue
        for statuses, pattern in entry.items():
            if status in statuses.split("|"):
                out.append(pattern)
    return out


def in_class(klass: str, path: str, status: str = "modified") -> bool:
    return any(glob_to_regex(p).match(path) for p in globs(CLASSES[klass], status))


# --- job conditions ---------------------------------------------------------

TERM = re.compile(r"needs\.changes\.outputs(?:\.(\w+)|\['([\w-]+)'\]) == 'true'")


def evaluate(
    condition: str,
    true_outputs: set[str],
    event: str = "pull_request",
    leg: str | None = None,
    row: dict | None = None,
    mode: str | None = None,
    extra: dict | None = None,
    status: str = "success",
) -> bool:
    """Evaluate a test.yml job or step `if` with the shared Actions evaluator.

    `needs.changes.outputs.X == 'true'` terms become literal comparisons from
    `true_outputs`; `github.event_name` and `matrix.name` read `event` and `leg`.
    A matrix `row` also supplies `matrix.part` and `matrix.parts` when it has them.
    `mode` is the Rust test selection, by default the one no path narrows. `extra` adds
    context keys, such as the step outcomes a step condition reads.
    """
    expr = TERM.sub(
        lambda m: (
            "'true' == 'true'"
            if (m.group(1) or m.group(2)) in true_outputs
            else "'false' == 'true'"
        ),
        " ".join(condition.split()),
    )
    context = {
        "github.event_name": event,
        "needs.changes.result": "success",
        "needs.changes.outputs.rust_tests_mode": mode
        or unnarrowed_mode(
            {
                "EVENT_NAME": event,
                "FORCE_ALL": "true" if "force_all" in true_outputs else "false",
                "RUST": "true" if "rust" in true_outputs else "false",
            }
        ),
    }
    if leg is not None:
        context["matrix.name"] = leg
    for key in ("part", "parts"):
        if row is not None and key in row:
            context[f"matrix.{key}"] = row[key]
    context.update(extra or {})
    return evaluate_expr(expr, context, status=status)


def job_step(job: str, name: str) -> dict:
    (found,) = [s for s in JOBS[job]["steps"] if s.get("name") == name]
    return found


def classes_of(paths: list[str]) -> set[str]:
    return {klass for klass in CLASSES for path in paths if in_class(klass, path)}


def lanes_for(paths: list[str], event: str = "pull_request") -> set[str]:
    """The pytest lanes the plan selects for a change to `paths`."""
    return selected_lanes(classes_of(paths), event)


def run_fallback_build(script: str, tmp: Path) -> Path:
    """Run a build step's `run` script with a stub `cargo`; return the runner temp dir.

    The stub writes an executable at target/debug/slopvac, as `cargo build -p slopvac` does.
    """
    stub_dir = tmp / "stub"
    stub_dir.mkdir()
    stub = stub_dir / "cargo"
    stub.write_text(
        "#!/bin/sh\n"
        "mkdir -p target/debug && printf '#!/bin/sh\\n' > target/debug/slopvac"
        " && chmod 0755 target/debug/slopvac\n"
    )
    stub.chmod(0o755)
    work, runner_temp = tmp / "work", tmp / "runner-temp"
    work.mkdir()
    runner_temp.mkdir()
    env = {
        "PATH": f"{stub_dir}:{os.environ['PATH']}",
        "RUNNER_TEMP": str(runner_temp),
        "HOME": str(tmp),
    }
    subprocess.run(
        ["bash", "-eo", "pipefail", "-c", script],
        cwd=work,
        env=env,
        check=True,
        capture_output=True,
        text=True,
    )
    return runner_temp


def fallback_builds() -> list:
    """The two fallback build steps, each with the binary restore step of its job."""
    jobs = [
        (JOBS["fast-checks"]["steps"], "docs: build the slopvac binary"),
        (load("markdown-audit.yml")["jobs"]["warm-cache"]["steps"], "Build the slopvac binary"),
    ]
    found = []
    for position, (steps, build_name) in enumerate(jobs):
        (build,) = [s for s in steps if s.get("name") == build_name]
        # fast-checks also restores pinact's aqua registry (tests/test_aqua_registry_cache.py).
        (restore,) = [
            s
            for s in steps
            if s.get("uses", "").startswith("actions/cache/restore@")
            and "slopvac-bin" in s["with"]["path"]
        ]
        found.append(pytest.param(build, restore, id=f"build-{position}"))
    return found


def restore_path(runner_temp: Path, step: dict) -> Path:
    declared = step["with"]["path"]
    assert declared.startswith("${{ runner.temp }}/")
    return runner_temp / declared.removeprefix("${{ runner.temp }}/")


@pytest.mark.parametrize(("build", "restore"), fallback_builds())
def test_a_fallback_build_leaves_an_executable_where_the_restore_reads_it(
    build, restore, tmp_path
):
    runner_temp = run_fallback_build(build["run"], tmp_path)
    binary = restore_path(runner_temp, restore)
    assert binary.is_file()
    assert os.access(binary, os.X_OK)


# --- workflow triggers and permissions ---------------------------------------


def test_pages_permissions_exist_only_on_the_main_deploy_job():
    holders = []
    for name in ("docs-site.yml", "docs-deploy.yml"):
        for job_name, job in load(name)["jobs"].items():
            perms = job.get("permissions") or {}
            if "pages" in perms or "id-token" in perms:
                holders.append((name, job_name, job["if"]))
    assert len(holders) == 1
    name, job_name, condition = holders[0]
    assert (name, job_name) == ("docs-deploy.yml", "deploy")
    assert "github.ref == 'refs/heads/main'" in condition


# --- the Tests gate ---------------------------------------------------------

FLAG_ENV = {
    "FORCE_ALL": "force_all",
    "CODE": "code",
    "PY_SDK": "py-sdk",
    "PY_TOOLS": "py-tools",
    "PY_CONTRACTS": "py-contracts",
    "RUST": "rust",
    "FUZZ_LOCKS": "fuzz-locks",
    "GENERATED": "generated",
    "ACTION": "action",
    "LINT": "lint",
    "DOCS": "docs",
    "DOCS_SITE": "docs-site",
    "DIAGRAM_ADAPTER": "diagram-adapter",
    "PLUGINS": "plugins",
    "A11Y": "a11y",
    "ACCURACY": "accuracy",
    "RELEASE_BUILD": "release-build",
}
# The gated jobs that run on every pull request, merge group and dispatch, whatever the diff.
ALWAYS = {
    "fast-checks",
    "static-checks",
    "hygiene",
}
# Gated jobs that run on one event only, whatever the classification.
EVENT_ONLY = {
    "codeql": "workflow_dispatch",
    "heavy": "workflow_dispatch",
    "rust-cache-warm": "push",
}
# Gated jobs that the changed files route on every event, forced or not: the OS-surface legs
# (scripts/ci/os_surface.py; tests/test_ci_os_surface.py checks their routing).
DIFF_ROUTED = {"rust-os"}
# Gated jobs that only their own path class routes: a forced run does not select them. A dispatch
# has no diff, so it skips them, and the heavy tier runs the accuracy ratchet there. The release
# build runs on a merge group of its class only.
CLASS_ROUTED = {"accuracy", "release-build"}


def every_suite(event: str) -> set[str]:
    """The gated jobs a forced run selects on `event`."""
    jobs = set(PLAN_KEYS) - DIFF_ROUTED - CLASS_ROUTED
    jobs -= {job for job, only in EVENT_ONLY.items() if only != event}
    return jobs


def plan_env(
    flags: set[str],
    event: str,
    scope: tuple[str, str, str] = ("all", "--workspace", "--workspace"),
) -> dict[str, str]:
    """The environment of the `plan` step when the classification set `flags`."""
    env = {k: "true" if v in flags else "false" for k, v in FLAG_ENV.items()}
    env["EVENT_NAME"] = event
    env["RUST_SCOPE"], env["RUST_MODIFIED"], env["RUST_AFFECTED"] = scope
    return env


def plan_for(
    flags: set[str],
    event: str = "pull_request",
    scope: tuple[str, str, str] = ("all", "--workspace", "--workspace"),
) -> tuple[dict | None, str]:
    """The plan the `changes` job writes when the classification set `flags`."""
    return run_plan(plan_env(flags, event, scope))


def selected(flags: set[str], event: str = "pull_request") -> set[str]:
    plan, printed = plan_for(flags, event)
    assert plan is not None, printed
    return {job for job, runs in plan.items() if runs}


def selected_lanes(flags: set[str], event: str = "pull_request") -> set[str]:
    """The pytest lanes whose `changes` output the plan writes as true."""
    written, printed = run_plan_outputs(
        plan_env(flags, event, ("all", "--workspace", "--workspace"))
    )
    assert written is not None, printed
    return {lane for lane in LANES if written[lane] == "true"}


def test_the_plan_names_every_gated_job():
    plan, printed = plan_for({"force_all"})
    assert plan is not None, printed
    assert set(plan) == PLAN_KEYS


@pytest.mark.parametrize(
    "path",
    [
        "examples/github-workflow-fork-comment.yml",
        "examples/github-workflow-fork-lint.yml",
        "examples/github-workflow-lint.yml",
        "examples/github-workflow-reviewdog.yml",
    ],
)
def test_an_example_workflow_alone_selects_the_docs_site_build(path):
    assert "docs-site" in selected(classes_of([path]))


LANES = {"test-sdk", "test-tools", "test-contracts"}
RUST_JOBS = {
    "rust-static",
    "rust",
    "rust-doctests",
    "rust-build-checks",
}


@pytest.mark.parametrize(
    ("flags", "jobs"),
    [
        (set(), set()),
        ({"docs-site"}, {"docs-site"}),
        ({"action"}, {"action-contract"}),
        ({"diagram-adapter"}, {"pytest"}),
        # The plugin checks are steps of fast-checks, which always runs.
        ({"plugins"}, set()),
        ({"a11y"}, {"a11y"}),
        ({"accuracy"}, {"accuracy"}),
        # The fuzz-lock check, the generated files and the lint suites are parts of
        # fast-checks, which always runs.
        ({"fuzz-locks"}, set()),
        ({"generated"}, set()),
        ({"docs"}, set()),
        ({"lint"}, set()),
        ({"rust"}, RUST_JOBS),
        ({"code"}, {"pytest", "test-tools"}),
        ({"py-sdk"}, {"pytest"}),
        ({"py-tools"}, {"test-tools"}),
        ({"py-contracts"}, {"pytest"}),
        ({"code", "py-tools"}, {"test-tools"}),
    ],
)
def test_the_plan_selects_the_jobs_of_each_matched_class(flags, jobs):
    assert selected(flags) == ALWAYS | jobs


@pytest.mark.parametrize("event", ["pull_request", "merge_group", "push", "workflow_dispatch"])
def test_a_forced_run_selects_every_gated_job_of_its_event(event):
    assert selected({"force_all"}, event) == every_suite(event)
    for job, only in EVENT_ONLY.items():
        assert (job in selected({"force_all"}, event)) is (event == only)


def plan_outputs_file(env: dict[str, str]) -> dict[str, str]:
    """The `key=value` lines ci_plan.py writes to GITHUB_OUTPUT for `env`."""
    with tempfile.TemporaryDirectory() as where:
        out = Path(where) / "github-output"
        out.write_text("")
        env = {**UNCHANGED_RELEASE, **env, "GITHUB_OUTPUT": str(out)}
        env["RUST_TESTS_MODE"] = unnarrowed_mode(env)
        subprocess.run(
            [sys.executable, str(ROOT / "scripts" / "ci" / "ci_plan.py")],
            env={**os.environ, **env},
            capture_output=True,
            check=True,
        )
        lines = out.read_text().splitlines()
    return dict(line.split("=", 1) for line in lines if "=" in line)


# The expected values are written out, not derived from the plan: a planner that always
# answered false would let ci-gate accept skipped OS jobs.
@pytest.mark.parametrize("event", ["pull_request", "merge_group"])
@pytest.mark.parametrize(
    ("os_legs", "runs"),
    [("[]", False), ("", False), ('[{"name":"linux-arm64"}]', True)],
    ids=["empty-matrix", "no-matrix", "one-leg"],
)
def test_rust_os_runs_exactly_when_the_os_matrix_has_a_leg(event, os_legs, runs):
    env = plan_env(set(), event) | {"OS_LEGS": os_legs}
    plan, printed = run_plan(env)
    assert plan is not None, printed
    assert plan["rust-os"] is runs
    # The output the `rust-os` job condition reads (`needs.changes.outputs['rust-os']`).
    assert plan_outputs_file(env)["rust-os"] == ("true" if runs else "false")


# --- the heavy tier ----------------------------------------------------------


def heavy_output(event: str) -> str:
    """The `heavy` line ci_plan.py writes to GITHUB_OUTPUT."""
    with tempfile.TemporaryDirectory() as where:
        out = Path(where) / "github-output"
        out.write_text("")
        env = {k: "false" for k in FLAG_ENV} | UNCHANGED_RELEASE
        env |= {
            "EVENT_NAME": event,
            "RUST_SCOPE": "all",
            "RUST_MODIFIED": "--workspace",
            "RUST_AFFECTED": "--workspace",
            "GITHUB_OUTPUT": str(out),
        }
        env["RUST_TESTS_MODE"] = unnarrowed_mode(env)
        subprocess.run(
            [sys.executable, str(ROOT / "scripts" / "ci" / "ci_plan.py")],
            env={**os.environ, **env},
            capture_output=True,
            check=True,
        )
        (line,) = [e for e in out.read_text().splitlines() if e.startswith("heavy=")]
    return line.removeprefix("heavy=")


@pytest.mark.parametrize(
    ("event", "runs"),
    [
        ("pull_request", False),
        ("merge_group", False),
        ("workflow_dispatch", True),
    ],
)
def test_the_heavy_tier_runs_on_a_dispatch_only(event, runs):
    # A pull request and the merge queue never run it; nightly.yml calls it on its schedule.
    plan, printed = plan_for({"force_all"}, event)
    assert plan is not None, printed
    assert plan["heavy"] is runs
    assert heavy_output(event) == ("true" if runs else "false")


# --- full suite on the queue and main ---------------------------------------

FORCE_STEP = next(s for s in JOBS["changes"]["steps"] if s.get("id") == "force")
def force_all_for(event: str, routing_changed: bool, tmp_path: Path) -> str:
    out = tmp_path / "output"
    out.touch()
    env = {
        **os.environ,
        "EVENT_NAME": event,
        "ROUTING_CHANGED": "true" if routing_changed else "false",
        "GITHUB_OUTPUT": str(out),
    }
    subprocess.run(["bash", "-c", FORCE_STEP["run"]], env=env, check=True)
    return out.read_text().strip()


@pytest.mark.parametrize(
    ("event", "routing_changed", "expected"),
    [
        ("merge_group", False, "force_all=true"),
        ("push", False, "force_all=true"),
        ("schedule", False, "force_all=true"),
        ("workflow_dispatch", False, "force_all=true"),
        ("pull_request", True, "force_all=true"),
        ("pull_request", False, "force_all=false"),
    ],
)
def test_force_all_is_set_for_the_queue_main_and_routing_edits(
    event, routing_changed, expected, tmp_path
):
    assert force_all_for(event, routing_changed, tmp_path) == expected


# --- Rust scope in the plan ------------------------------------------------

SCOPED = ("scoped", "-p slopvac-fs", "-p slopvac -p slopvac-fs")


@pytest.mark.parametrize(
    ("flags", "event", "scope"),
    [
        ({"rust"}, "pull_request", SCOPED),
        ({"rust"}, "pull_request", ("all", "--workspace", "--workspace")),
        ({"rust", "force_all"}, "merge_group", ("all", "--workspace", "--workspace")),
        ({"rust", "force_all"}, "push", ("all", "--workspace", "--workspace")),
    ],
)
def test_the_plan_accepts_the_scopes_each_event_may_use(flags, event, scope):
    plan, printed = plan_for(flags, event, scope)
    assert plan is not None, printed
    assert all(plan[job] for job in RUST_JOBS)


@pytest.mark.parametrize(
    ("flags", "event", "scope", "message"),
    [
        # A queue or main run must never test less than the whole workspace.
        ({"rust", "force_all"}, "merge_group", SCOPED, "scoped where the whole"),
        ({"rust", "force_all"}, "push", SCOPED, "scoped where the whole"),
        ({"rust"}, "push", SCOPED, "scoped where the whole"),
        # A routing edit forces everything even on a pull request.
        ({"rust", "force_all"}, "pull_request", SCOPED, "scoped where the whole"),
        # Scope outputs that are missing or contradict each other fail the gate.
        ({"rust"}, "pull_request", ("", "", ""), "expected all or scoped"),
        (
            {"rust"},
            "pull_request",
            ("all", "-p slopvac-fs", "-p slopvac-fs"),
            "arguments are not --workspace",
        ),
        (
            {"rust"},
            "pull_request",
            ("scoped", "--workspace", "-p slopvac-fs"),
            "scoped where the whole",
        ),
    ],
)
def test_the_plan_fails_a_scope_that_narrows_what_must_run_in_full(
    flags, event, scope, message
):
    # A failed plan fails `changes`, and ci-gate fails a run whose planner failed.
    plan, printed = plan_for(flags, event, scope)
    assert plan is None
    assert message in printed


def nextest_config() -> dict:
    return tomllib.loads((ROOT / ".config" / "nextest.toml").read_text())


# --- every Rust shard restores the warm cache and builds for itself ----------


_filter_spec = importlib.util.spec_from_file_location(
    "rust_test_filter", ROOT / "scripts" / "ci" / "rust_test_filter.py"
)
assert _filter_spec and _filter_spec.loader
rust_test_filter = importlib.util.module_from_spec(_filter_spec)
sys.modules.setdefault(_filter_spec.name, rust_test_filter)
_filter_spec.loader.exec_module(rust_test_filter)
WORKSPACE = json.loads((ROOT / "tests" / "fixtures" / "ci-workspace.json").read_text())
CRATE_MAP = WORKSPACE["crates"]
GRAPH = WORKSPACE["dependencies"]
# Records each cargo invocation as its arguments and an END line; runs nothing.
RECORDING_CARGO_CALLS = """#!/usr/bin/env bash
printf '%s\\n' "$@" END >> "$CARGO_ARGS"
"""


def shard_test_run(
    mode: str, selection: str, packages: str = ""
) -> tuple[int, list[list[str]]]:
    """Run the shard's Test step with a recording cargo; return its exit and each call."""
    (step,) = [s for s in JOBS["rust"]["steps"] if s.get("name") == "Test"]
    with tempfile.TemporaryDirectory() as scratch:
        root = Path(scratch)
        (root / "bin").mkdir()
        cargo = root / "bin" / "cargo"
        cargo.write_text(RECORDING_CARGO_CALLS)
        cargo.chmod(0o755)
        args = root / "args"
        env = {
            **os.environ,
            "PATH": f"{root / 'bin'}{os.pathsep}{os.environ['PATH']}",
            "CARGO_ARGS": str(args),
            "BUILD_TREE_TESTS": TEST["env"]["BUILD_TREE_TESTS"],
            "PROFILE": "ci-pr",
            "PART": "2",
            "PARTS": "6",
            "TESTS_MODE": mode,
            "TESTS_FILTER": selection,
            "TESTS_PACKAGES": packages,
        }
        # The shell GitHub runs a `run:` block in on Linux.
        result = subprocess.run(
            ["bash", "--noprofile", "--norc", "-eo", "pipefail", "-c", step["run"]],
            cwd=root,
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        calls: list[list[str]] = [[]]
        for word in args.read_text().splitlines() if args.exists() else []:
            if word == "END":
                calls.append([])
            else:
                calls[-1].append(word)
    return result.returncode, calls[:-1]


@pytest.mark.parametrize(
    ("mode", "selection", "packages", "scope", "filterset"),
    [
        ("all", "", "", ["--workspace"], "not ({tree})"),
        ("filtered", "rdeps(=slopvac-update) | rdeps(=slopvac-office)",
         "-p slopvac -p slopvac-office -p slopvac-update",
         ["-p", "slopvac", "-p", "slopvac-office", "-p", "slopvac-update"],
         "(rdeps(=slopvac-update) | rdeps(=slopvac-office)) & not ({tree})"),
    ],
)  # fmt: skip
def test_a_shard_builds_and_runs_only_the_selected_tests(
    mode, selection, packages, scope, filterset
):
    code, calls = shard_test_run(mode, selection, packages)
    assert code == 0
    expr = filterset.format(tree=TEST["env"]["BUILD_TREE_TESTS"])
    # The build compiles only what the run can match, with the run's filterset.
    assert calls == [
        ["nextest", "run", "--no-run", *scope, "--locked", "-E", expr],
        ["nextest", "run", *scope, "--locked", "-E", expr,
         "--profile", "ci-pr", "--no-tests=pass", "--partition", "hash:2/6"],
    ]  # fmt: skip


@pytest.mark.parametrize(
    ("mode", "packages"),
    [
        ("none", ""),
        ("", ""),
        ("everything", ""),
        ("filtered", ""),
        ("filtered", "--workspace x"),
    ],
)
def test_a_shard_refuses_a_selection_it_does_not_know(mode, packages):
    # A shard never runs for `none`: its job condition skips it. Any other mode, and a
    # filtered selection without its packages, fails the step before cargo runs, so an
    # unexpected value cannot pass as an empty run or build the wrong set.
    code, calls = shard_test_run(mode, "rdeps(=a)", packages)
    assert code != 0
    assert calls == []


@pytest.mark.parametrize(
    ("changes", "mode"),
    [
        # The toolchain pins and a new root file open the gate and run every test.
        ([("mise.lock", "modified")], "all"),
        ([("mise.toml", "modified")], "all"),
        ([("new-root-file.toml", "added")], "all"),
        # The reviewed mixed case: a schema source change beside its contract.
        (
            [
                ("crates/slopvac-schemas/src/lib.rs", "modified"),
                ("docs/contract/lint-report.md", "modified"),
            ],
            "all",
        ),
        ([("crates/slopvac-update/src/lock.rs", "modified")], "filtered"),
        # The gate stays closed where it was: docs and Python only.
        ([("docs/guide/start.md", "modified")], "none"),
        ([("README.md", "modified")], "none"),
        ([("tests/test_style_presets.py", "modified")], "none"),
    ],
)
def test_the_selection_decides_whether_the_rust_test_jobs_run(changes, mode):
    paths = [path for path, _ in changes]
    classes = {
        k for k in CLASSES for path, status in changes if in_class(k, path, status)
    }
    selection = rust_test_filter.select(
        "pull_request", False, "rust" in classes, paths, CRATE_MAP, GRAPH
    )
    assert selection.mode == mode
    env = plan_env(classes, "pull_request")
    env["RUST_TESTS_MODE"] = selection.mode
    env["RUST_TESTS_FILTER"] = selection.filterset
    env["RUST_TESTS_PACKAGES"] = selection.cargo_packages
    plan, printed = run_plan(env)
    assert plan is not None, printed
    assert plan["rust"] is (mode != "none")


@pytest.mark.parametrize(
    ("event", "force_all", "rust", "mode", "accepted"),
    [
        ("pull_request", "false", "true", "filtered", True),
        ("pull_request", "false", "true", "all", True),
        ("pull_request", "false", "false", "none", True),
        # The selection and the path class disagree: the jobs would skip what the gate
        # opened, or run what it closed.
        ("pull_request", "false", "true", "none", False),
        ("pull_request", "false", "false", "all", False),
        ("pull_request", "false", "true", "", False),
        ("pull_request", "true", "true", "filtered", False),
        ("pull_request", "true", "false", "none", False),
        ("merge_group", "true", "true", "filtered", False),
        ("merge_group", "true", "true", "none", False),
        ("merge_group", "true", "true", "all", True),
        ("workflow_dispatch", "true", "true", "filtered", False),
        ("schedule", "true", "true", "filtered", False),
    ],
)
def test_only_a_pull_request_narrows_the_rust_tests(
    event, force_all, rust, mode, accepted
):
    # A push to main runs no plan and no shard; rust-cache-warm only builds there.
    written, printed = run_plan_outputs(
        {
            "EVENT_NAME": event,
            "FORCE_ALL": force_all,
            "RUST": rust,
            "RUST_SCOPE": "all",
            "RUST_MODIFIED": "--workspace",
            "RUST_AFFECTED": "--workspace",
            "RUST_TESTS_MODE": mode,
            "RUST_TESTS_FILTER": "rdeps(=slopvac-text)" if mode == "filtered" else "",
            "RUST_TESTS_PACKAGES": "-p slopvac-text" if mode == "filtered" else "",
        }
    )
    assert (written is not None) is accepted, printed


@pytest.mark.parametrize(
    ("mode", "packages", "accepted"),
    [
        ("filtered", "-p slopvac-text", True),
        # A filtered shard without its packages would build nothing it can name.
        ("filtered", "", False),
        ("filtered", "--workspace", False),
        ("all", "-p slopvac-text", False),
    ],
)
def test_the_plan_refuses_packages_that_disagree_with_the_selection(
    mode, packages, accepted
):
    written, printed = run_plan_outputs(
        {
            "EVENT_NAME": "pull_request",
            "FORCE_ALL": "false",
            "RUST": "true",
            "RUST_SCOPE": "scoped",
            "RUST_MODIFIED": "-p slopvac-text",
            "RUST_AFFECTED": "-p slopvac-text",
            "RUST_TESTS_MODE": mode,
            "RUST_TESTS_FILTER": "rdeps(=slopvac-text)" if mode == "filtered" else "",
            "RUST_TESTS_PACKAGES": packages,
        }
    )
    assert (written is not None) is accepted, printed


def test_the_shards_and_the_doctests_job_split_the_profile_selection():
    # The shards run the profile's selection without the binaries that need the build
    # tree; rust-doctests runs exactly those. Together they run what the profile selects.
    # Every selection a shard builds and runs leaves out the build-tree binaries.
    build_tree = TEST["env"]["BUILD_TREE_TESTS"]
    for mode, selection in (("all", ""), ("filtered", "rdeps(=slopvac-update)")):
        code, runs = shard_test_run(mode, selection, "-p slopvac-update -p slopvac")
        assert code == 0
        for args in runs:
            assert args[args.index("-E") + 1].endswith(f"not ({build_tree})")
    run = build_tree_run("--workspace").cargo
    assert run is not None
    assert run[run.index("-E") + 1] == TEST["env"]["BUILD_TREE_TESTS"]
    assert run[run.index("--profile") + 1] == "ci-pr"


BUILD_TREE_SCRIPT = "scripts/ci/build-tree-tests.sh"

# The binaries in BUILD_TREE_TESTS, as (package, test target).
BUILD_TREE_BINARIES = {
    ("slopvac-engine", "it"),
    ("slopvac-terms", "reference_example"),
    ("slopvac-messages", "ui"),
    ("slopvac-comments", "it"),
    ("slopvac-plugin", "conformance"),
    ("slopvac-plugin-py", "conformance"),
    ("slopvac-plugins", "it"),
    ("slopvac", "it"),
}

RECORDING_CARGO = """#!/usr/bin/env bash
printf '%s\\n' "$@" > "$CARGO_ARGS"
"""


@dataclass
class BuildTreeRun:
    returncode: int
    stdout: str
    stderr: str
    cargo: list[str] | None


def build_tree_run(affected: str) -> BuildTreeRun:
    """Run the build-tree script with a cargo that records its arguments and builds nothing."""
    with tempfile.TemporaryDirectory() as scratch:
        root = Path(scratch)
        (root / "bin").mkdir()
        cargo = root / "bin" / "cargo"
        cargo.write_text(RECORDING_CARGO)
        cargo.chmod(0o755)
        args = root / "args"
        env = {
            **os.environ,
            "PATH": f"{root / 'bin'}{os.pathsep}{os.environ['PATH']}",
            "CARGO_ARGS": str(args),
            "RUST_AFFECTED": affected,
            "BUILD_TREE_TESTS": TEST["env"]["BUILD_TREE_TESTS"],
        }
        result = subprocess.run(
            ["bash", str(ROOT / BUILD_TREE_SCRIPT), "ci-pr"],
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        recorded = args.read_text().splitlines() if args.exists() else None
    return BuildTreeRun(result.returncode, result.stdout, result.stderr, recorded)


def cargo_targets(argv: list[str]) -> set[tuple[str, str]]:
    """The (package, test target) pairs cargo builds for a `nextest run` argument list.

    cargo builds every test target of the selected packages unless a target selector
    names some; -E only filters what nextest runs. So the arguments before the first
    other option must be `-p PACKAGE --test TARGET` pairs and nothing else."""
    assert argv[:2] == ["nextest", "run"], argv
    selectors = argv[2 : argv.index("--locked")]
    assert len(selectors) % 4 == 0, selectors
    pairs = set()
    for i in range(0, len(selectors), 4):
        flag, package, test_flag, test = selectors[i : i + 4]
        assert (flag, test_flag) == ("-p", "--test"), selectors
        pairs.add((package, test))
    rest = argv[argv.index("--locked") :]
    for option in (
        "--workspace",
        "-p",
        "--package",
        "--tests",
        "--all-targets",
        "--lib",
        "--bins",
    ):
        assert option not in rest, rest
    return pairs


@pytest.mark.parametrize(
    ("affected", "expected"),
    [
        ("--workspace", BUILD_TREE_BINARIES),
        (
            "-p slopvac-terms -p slopvac",
            {("slopvac-terms", "reference_example"), ("slopvac", "it")},
        ),
        (
            "-p slopvac-messages -p slopvac-comments -p slopvac-cli",
            {("slopvac-messages", "ui"), ("slopvac-comments", "it")},
        ),
    ],
)
def test_the_build_tree_step_builds_only_the_affected_build_tree_targets(
    affected, expected
):
    run = build_tree_run(affected)
    assert run.returncode == 0, run.stderr
    assert run.cargo is not None
    assert cargo_targets(run.cargo) == expected


def test_the_build_tree_step_builds_nothing_without_an_affected_build_tree_package():
    run = build_tree_run("-p slopvac-cli -p slopvac-lsp")
    assert run.returncode == 0, run.stderr
    assert run.cargo is None


@pytest.mark.parametrize("affected", ["-p", "slopvac-terms", "-p slopvac-terms --tests"])
def test_the_build_tree_step_rejects_a_malformed_scope(affected):
    run = build_tree_run(affected)
    assert run.returncode == 2
    assert run.cargo is None


# Crates whose integration tests are one binary, `it`, with a module per former test file.
CONSOLIDATED = {"slopvac", "slopvac-engine", "slopvac-plugins"}

# The tests that run the Python SDK as installed: the setup script builds the repository's uv
# environment, with the SDK's native module, before the first of them starts.
PY_ENV_SETUP = "build-plugin-py-env"
def example_assignments(config: dict) -> list[dict]:
    """The setup assignments that build examples, in config order."""
    return [a for a in config["profile"]["ci"]["scripts"] if a["setup"] != PY_ENV_SETUP]


STUB_CARGO = """#!/usr/bin/env bash
if [ "${1:-}" = build ]; then
  echo "$*" >> "$BUILD_LOG"
  exit "${BUILD_EXIT:-0}"
fi
exec "$REAL_CARGO" "$@"
"""

# Each fixture test appends its name to $EXEC_LOG, so a case can prove which tests ran.
FIXTURE_TEST = (
    "#[test]\nfn {name}() {{\n"
    '    if let Ok(p) = std::env::var("EXEC_LOG") {{\n'
    "        use std::io::Write;\n"
    "        let mut f = std::fs::OpenOptions::new().append(true).create(true).open(p).unwrap();\n"
    '        writeln!(f, "{{}}", module_path!()).unwrap();\n'
    "    }}\n}}\n"
)

# Fixture test binaries per crate: the example consumers, the page-only reference binary
# and an unrelated one.
FIXTURE_FILES = {
    "slopvac-engine": {
        "diagram_eval_example": "it",
        "unrelated": "it",
    },
    "slopvac-terms": {
        "reference_example": "it",
        "reference": "every_builtin_term_appears_with_its_variants_and_mode",
        "unrelated": "it",
    },
    "slopvac-plugin": {
        "conformance": (
            "the_binary_extractor_example_passes_the_referee",
            "nightly_every_other_example_passes_the_referee",
        ),
    },
}


class NextestFixture:
    """A two-crate fixture workspace, compiled once, run many times with a recording stub."""

    def __init__(self, root: Path, real_cargo: str):
        self.root = root
        self.real_cargo = real_cargo
        self.work = root / "work"
        self.runs = 0

    def run(self, selection: str, build_exit: int = 0):
        """Return the finished process, the `cargo build` lines the setup scripts ran and
        the module paths of the tests that executed. Every call has its own logs."""
        self.runs += 1
        log = self.root / f"builds-{self.runs}.log"
        executed = self.root / f"executed-{self.runs}.log"
        log.touch()
        executed.touch()
        env = {
            **os.environ,
            "PATH": f"{self.root / 'bin'}{os.pathsep}{os.environ['PATH']}",
            "REAL_CARGO": self.real_cargo,
            "BUILD_LOG": str(log),
            "EXEC_LOG": str(executed),
            "BUILD_EXIT": str(build_exit),
            "CARGO_TARGET_DIR": str(self.root / "target"),
        }
        env.pop("CARGO", None)
        result = subprocess.run(
            [
                "cargo",
                "nextest",
                "run",
                "--profile",
                "ci",
                "--no-tests",
                "fail",
                "-E",
                selection,
            ],
            cwd=self.work,
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        return result, log.read_text().splitlines(), executed.read_text().splitlines()


def build_nextest_fixture(root: Path, real_cargo: str) -> NextestFixture:
    work = root / "work"
    for package, files in FIXTURE_FILES.items():
        crate = work / "crates" / package
        (crate / "tests").mkdir(parents=True)
        (crate / "src").mkdir()
        (crate / "src" / "lib.rs").write_text("")
        (crate / "Cargo.toml").write_text(
            f'[package]\nname = "{package}"\nversion = "0.0.0"\nedition = "2021"\n'
        )
        tests = crate / "tests" / "it" if package in CONSOLIDATED else crate / "tests"
        tests.mkdir(parents=True, exist_ok=True)
        if package in CONSOLIDATED:
            (tests / "main.rs").write_text("".join(f"mod {f};\n" for f in files))
        for test_file, names in files.items():
            names = (names,) if isinstance(names, str) else names
            body = "".join(FIXTURE_TEST.format(name=name) for name in names)
            (tests / f"{test_file}.rs").write_text(body)
    (work / "Cargo.toml").write_text(
        '[workspace]\nresolver = "2"\nmembers = ["crates/*"]\n'
    )
    (work / ".config").mkdir()
    # Only the example wiring of the real config: its other filters name binaries the fixture
    # does not have, and nextest rejects a filter that matches no binary.
    config = nextest_config()
    lines = ['experimental = ["setup-scripts"]']
    for name, script in config["scripts"]["setup"].items():
        if name == PY_ENV_SETUP:
            continue
        lines += [f"[scripts.setup.{name}]", f"command = {json.dumps(script['command'])}"]
    for assignment in example_assignments(config):
        lines += [
            "[[profile.ci.scripts]]",
            f"filter = {json.dumps(assignment['filter'])}",
            f"setup = {json.dumps(assignment['setup'])}",
        ]
    (work / ".config" / "nextest.toml").write_text("\n".join(lines) + "\n")
    (work / "scripts" / "ci").mkdir(parents=True)
    shutil.copy(ROOT / "scripts" / "ci" / "build-examples.sh", work / "scripts" / "ci")
    (root / "bin").mkdir()
    stub = root / "bin" / "cargo"
    stub.write_text(STUB_CARGO)
    stub.chmod(0o755)
    fixture = NextestFixture(root, real_cargo)
    # Compile every test binary once; the cases below only run them.
    warm = fixture.run("all()")[0]
    assert warm.returncode == 0, warm.stderr
    return fixture


def require_nextest() -> str:
    """Return the cargo path; skip when nextest is optional and missing, fail when required."""
    real_cargo = shutil.which("cargo")
    probe = (
        subprocess.run(
            [real_cargo, "nextest", "--version"],
            capture_output=True,
            text=True,
            check=False,
        )
        if real_cargo
        else None
    )
    if probe is None or probe.returncode:
        detail = "cargo is not on PATH" if probe is None else probe.stderr.strip()
        if os.environ.get("SLOPVAC_REQUIRE_NEXTEST"):
            pytest.fail(
                f"SLOPVAC_REQUIRE_NEXTEST is set but cargo-nextest is unusable: {detail}"
            )
        pytest.skip("cargo-nextest is not installed")
    assert real_cargo is not None
    return real_cargo


@pytest.fixture(scope="module")
def nextest_fixture(tmp_path_factory):
    return build_nextest_fixture(
        tmp_path_factory.mktemp("nextest-fixture"), require_nextest()
    )


def test_a_failing_example_build_fails_the_run_and_runs_no_test(nextest_fixture):
    result, builds, executed = nextest_fixture.run(
        "(binary_id(slopvac-engine::it) & test(/^diagram_eval_example::/))", build_exit=1
    )
    assert result.returncode != 0
    assert builds == ["build --locked -p slopvac-engine --example diagram_eval"]
    assert executed == []


FAST_KEYS = frozenset(
    {
        "fast-checks",
        "rust-static",
        "static-checks",
        "hygiene",
    }
)
STAGE_EVENTS = ["pull_request", "merge_group", "workflow_dispatch", "schedule", "push"]


def load_ci_plan():
    spec = importlib.util.spec_from_file_location(
        "ci_plan", ROOT / "scripts" / "ci" / "ci_plan.py"
    )
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def stages_written(flags: set[str], event: str) -> tuple[dict, dict]:
    """The `plan` and `stages` outputs of ci_plan.py, parsed."""
    written, printed = run_plan_outputs(plan_env(flags, event))
    assert written is not None, printed
    return json.loads(written["plan"]), json.loads(written["stages"])


def test_ci_plan_stages_names_each_key_by_its_stage():
    stages = load_ci_plan().stages
    assert stages({"fast-checks": False, "rust": True, "heavy": False}) == {
        "fast-checks": "fast",
        "rust": "slow",
        "heavy": "slow",
    }


@pytest.mark.parametrize("event", STAGE_EVENTS)
@pytest.mark.parametrize("flags", [set(), {"force_all"}], ids=["none", "force_all"])
def test_the_stages_output_names_every_plan_key_fast_or_slow(flags, event):
    plan, stages = stages_written(flags, event)
    assert set(stages) == set(plan)
    assert set(stages.values()) == {"fast", "slow"}
    assert {job for job, stage in stages.items() if stage == "fast"} == FAST_KEYS
    assert {job for job, stage in stages.items() if stage == "slow"} == set(
        plan
    ) - FAST_KEYS


def test_the_stages_do_not_depend_on_what_the_plan_selects():
    assert (
        stages_written(set(), "pull_request")[1]
        == stages_written({"force_all"}, "merge_group")[1]
    )


def test_the_plan_and_stages_are_written_side_by_side():
    written, printed = run_plan_outputs(plan_env({"force_all"}, "pull_request"))
    assert written is not None, printed
    assert set(written) == {
        "plan",
        "stages",
        "heavy",
        "rust-os",
        "release-pr",
        "release-build",
        *LANES,
        "rust_parts",
        "rust_parts_total",
        "rust_profile",
    }
    assert written["stages"] == json.dumps(
        json.loads(written["stages"]), separators=(",", ":"), sort_keys=True
    )


CHECK = ROOT / "scripts" / "check_release_workflow.sh"
GENERATED = {
    ".github/workflows/release.yml": "name: release\n",
    "scripts/release_workflow_pins.json": "{}\n",
    "dist-workspace.toml": "[dist]\n",
}


def _git(cwd: Path, *args: str) -> None:
    env = {**os.environ, "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_SYSTEM": os.devnull}
    identity = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"]
    subprocess.run(
        ["git", *identity, *args], cwd=cwd, env=env, check=True, capture_output=True
    )


def _release_repo(tmp_path: Path) -> tuple[Path, Path]:
    """A committed repository and a stand-in generator that rewrites the three files."""
    repo = tmp_path / "repo"
    for name, text in GENERATED.items():
        (repo / name).parent.mkdir(parents=True, exist_ok=True)
        (repo / name).write_text(text)
    _git(repo, "init", "-q")
    _git(repo, "add", "-A")
    _git(repo, "commit", "-q", "-m", "base")
    generator = tmp_path / "generate.sh"
    # Like the real generator, write each file back with a trailing newline, creating it when
    # it is missing.
    body = "".join(
        f"mkdir -p $(dirname {name}); printf '%s\\n' {text.strip()!r} > {name}\n"
        for name, text in GENERATED.items()
    )
    generator.write_text("#!/usr/bin/env bash\nset -e\n" + body)
    return repo, generator


def _worktrees(repo: Path) -> int:
    out = subprocess.run(
        ["git", "worktree", "list", "--porcelain"],
        cwd=repo,
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    return out.count("worktree ")


def _run_check(repo: Path, generator: Path) -> subprocess.CompletedProcess[str]:
    env = {**os.environ, "DIST_GENERATE": str(generator)}
    return subprocess.run(
        ["bash", str(CHECK)],
        cwd=repo,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )


def test_the_release_workflow_check_passes_on_a_clean_tree(tmp_path):
    repo, generator = _release_repo(tmp_path)
    assert _run_check(repo, generator).returncode == 0


@pytest.mark.parametrize("name", sorted(GENERATED))
def test_the_release_workflow_check_fails_on_a_modified_committed_file(tmp_path, name):
    repo, generator = _release_repo(tmp_path)
    (repo / name).write_text("hand edited\n")
    _git(repo, "commit", "-q", "-am", "edit")
    assert _run_check(repo, generator).returncode != 0


@pytest.mark.parametrize("name", sorted(GENERATED))
def test_the_release_workflow_check_fails_when_a_generated_file_is_deleted_in_a_commit(
    tmp_path, name
):
    repo, generator = _release_repo(tmp_path)
    _git(repo, "rm", "-q", name)
    _git(repo, "commit", "-q", "-m", "delete")
    result = _run_check(repo, generator)
    assert result.returncode != 0
    assert f"{name} is not committed" in result.stderr
    # The generator never ran in this tree, so it did not recreate the file as untracked.
    assert not (repo / name).exists()


def test_the_release_workflow_check_leaves_an_unstaged_edit_alone(tmp_path):
    repo, generator = _release_repo(tmp_path)
    workflow = repo / ".github/workflows/release.yml"
    workflow.write_text("name: unstaged edit\n")
    result = _run_check(repo, generator)
    # The edit is not committed, so the committed file still matches the generator.
    assert result.returncode == 0
    assert workflow.read_text() == "name: unstaged edit\n"
    assert _worktrees(repo) == 1


@pytest.mark.parametrize(
    ("report", "code"),
    [
        ("test result: ok. 3 passed; 0 failed; 0 ignored", 0),
        ("test result: ok. 0 passed; 0 failed; 0 ignored", 1),
        ("", 1),
    ],
    ids=["tests-ran", "no-test-ran", "no-report"],
)
def test_the_fuzz_crate_step_fails_when_no_unit_test_runs(tmp_path, report, code):
    # `cargo test` passes on a crate with no test, so the step itself must fail then, as
    # nextest's `--no-tests=fail` does. A fake cargo prints `report` for the test command.
    fake = tmp_path / "cargo"
    fake.write_text(
        f'#!/bin/sh\n[ "$1" = test ] && printf "%s\\n" "{report}"\nexit 0\n', encoding="utf-8"
    )
    fake.chmod(0o755)
    script = job_step("fast-checks", "Fuzz crate fmt, clippy and unit tests")["run"]
    done = subprocess.run(
        ["bash", "-c", script],
        cwd=tmp_path,
        env={"PATH": f"{tmp_path}:/usr/bin:/bin", "RUNNER_TEMP": str(tmp_path)},
        capture_output=True,
        text=True,
        check=False,
    )
    assert (done.returncode != 0) == bool(code)


PLAN_STEP = next(s for s in JOBS["changes"]["steps"] if s.get("id") == "plan")


# One event, read by the planner and by each job or step that skips on a release-please pull
# request. GitHub's `startsWith` ignores case and Python's does not, so only the planner
# classifies: the others read its `release-pr` output. The cases are the event payloads.
RELEASE_PR_EVENTS = {
    "release PR": ("pull_request", "release-please--branches--main", "slopvac/slopvac", True),
    "mixed-case branch": ("pull_request", "Release-Please--test", "slopvac/slopvac", False),
    "fork named like a release PR": (
        "pull_request", "release-please--test", "someone/slopvac", False,
    ),
    "feature branch": ("pull_request", "feat/x", "slopvac/slopvac", False),
    "merge queue": ("merge_group", "", "", False),
}  # fmt: skip


def release_pr_context(event: str, head_ref: str, head_repo: str) -> dict[str, object]:
    return {
        "github.event_name": event,
        "github.head_ref": head_ref,
        "github.event.pull_request.head.repo.full_name": head_repo or None,
        "github.repository": "slopvac/slopvac",
    }


@pytest.mark.parametrize(
    ("event", "head_ref", "head_repo", "release_pr"),
    list(RELEASE_PR_EVENTS.values()),
    ids=list(RELEASE_PR_EVENTS),
)
def test_the_planner_and_the_jobs_agree_on_a_release_pull_request(
    event, head_ref, head_repo, release_pr
):
    context = release_pr_context(event, head_ref, head_repo)
    env = {key: render(PLAN_STEP["env"][key], context) for key in ("HEAD_REF", "HEAD_REPO", "REPO")}
    env |= {"EVENT_NAME": event, "ACTION": "true", "FORCE_ALL": str(event != "pull_request").lower()}
    # The queue forces every suite, so it also passes the whole-workspace Rust scope.
    written, printed = run_plan_outputs({**env, **WHOLE} if event != "pull_request" else env)
    assert written is not None, printed
    assert written["release-pr"] == str(release_pr).lower()
    planned = json.loads(written["plan"])["action-contract"]
    needs = {
        "needs.changes.result": "success",
        "needs.changes.outputs.action": "true",
        "needs.changes.outputs.force_all": env["FORCE_ALL"],
        "needs.changes.outputs.release-pr": written["release-pr"],
    }
    job = evaluate_expr(JOBS["action-contract"]["if"], {**context, **needs})
    assert (planned, job) == (not release_pr, not release_pr)
    (hand_json,) = [s for s in JOBS["rust-static"]["steps"] if s.get("name") == "No-hand-json allow list"]
    assert evaluate_expr(hand_json["if"], {**context, **needs}) is not release_pr


def test_no_job_of_the_release_pr_exception_reads_the_branch_name_itself():
    # The concurrency group, `changes` and the carry route metadata-only events; they keep
    # their own test of the ref, which predates the exception and never skips a check.
    readers = {
        "action-contract": JOBS["action-contract"]["if"],
        "no-hand-json": next(
            s["if"] for s in JOBS["rust-static"]["steps"] if s.get("name") == "No-hand-json allow list"
        ),
        "hooks": str(next(s for s in JOBS["fast-checks"]["steps"] if s.get("id") == "hooks-tree")),
    }
    assert {name: "head_ref" in text or "release-please--" in text for name, text in readers.items()} == (
        dict.fromkeys(readers, False)
    )
    assert JOBS["changes"]["outputs"]["release-pr"] == "${{ steps.plan.outputs.release-pr }}"


@pytest.mark.parametrize("event", ["pull_request", "merge_group", "push", "workflow_dispatch"])
@pytest.mark.parametrize("matched", [True, False])
def test_only_a_merge_group_of_the_release_build_class_runs_the_release_build(event, matched):
    written, printed = run_plan_outputs(
        plan_env({"release-build"} if matched else set(), event) | {"FORCE_ALL": "true"}
    )
    assert written is not None, printed
    runs = event == "merge_group" and matched
    assert json.loads(written["plan"])["release-build"] is runs
    assert written["release-build"] == json.dumps(runs)
    # The release build relies on the queue's accuracy gate.
    assert json.loads(written["plan"])["accuracy"] is runs
    needs = {"needs.changes.result": "success", "needs.changes.outputs.release-build": written["release-build"]}
    assert evaluate_expr(JOBS["release-build"]["if"], needs) is runs


@pytest.mark.parametrize(
    ("paths", "base_tag", "runs"),
    [
        # rc.15 -> rc.16: the root package's version moves.
        ([".release-please-manifest.json", "Cargo.toml", "CHANGELOG.md"], "rc/v3.0.0-rc.15", True),
        # A plugin's release moves only its own key of the shared manifest.
        ([".release-please-manifest.json", "plugins/terms/slopvac-plugin.toml"], "rc/v3.0.0-rc.16", False),
        # A change to the release build itself, the version unchanged.
        ([".github/workflows/release-build.yml"], "rc/v3.0.0-rc.16", True),
    ],
)
def test_a_merge_group_runs_the_release_build_when_the_root_version_or_a_release_workflow_changes(
    paths, base_tag, runs
):
    tags = {"RELEASE_TAG": "rc/v3.0.0-rc.16", "BASE_RELEASE_TAG": base_tag}
    plan, printed = run_plan(plan_env(classes_of(paths), "merge_group") | {"FORCE_ALL": "true"} | tags)
    assert plan is not None, printed
    assert plan["release-build"] is runs


@pytest.mark.parametrize("missing", ["RELEASE_BUILD", "RELEASE_TAG", "BASE_RELEASE_TAG"])
def test_a_merge_group_without_the_release_classification_fails_the_plan(missing):
    # The plan step fails, so `changes` fails and ci-gate with it, instead of skipping the build.
    env = plan_env(set(), "merge_group") | {"FORCE_ALL": "true", "RELEASE_TAG": "t", "BASE_RELEASE_TAG": "t"}
    plan, printed = run_plan(env | {missing: ""})
    assert plan is None
    assert f"::error::{missing}" in printed


@pytest.mark.parametrize(
    ("base", "head"), [("3.0.0-rc.15", "3.0.0-rc.16"), ("3.0.0-rc.16", "3.0.0-rc.16")]
)
def test_the_release_version_step_reads_the_root_tag_of_the_entry_and_of_its_base(tmp_path, base, head):
    step = job_step("changes", "Read the release version of the entry and its base")
    repo = tmp_path / "repo"
    repo.mkdir()
    (repo / "scripts").symlink_to(ROOT / "scripts")
    git = ["git", "-C", str(repo), "-c", "user.name=t", "-c", "user.email=t@t"]
    manifest = repo / ".release-please-manifest.json"
    subprocess.run([*git[:3], "init", "-q"], check=True)
    manifest.write_text(json.dumps({".": base, "plugins/terms": "0.1.0"}))
    subprocess.run([*git, "add", manifest.name], check=True)
    subprocess.run([*git, "commit", "-qm", "base"], check=True)
    sha = subprocess.run([*git, "rev-parse", "HEAD"], check=True, capture_output=True, text=True).stdout.strip()
    manifest.write_text(json.dumps({".": head, "plugins/terms": "0.1.1"}))
    output = tmp_path / "output"
    env = {"PATH": os.environ["PATH"], "BASE_SHA": sha, "RUNNER_TEMP": str(tmp_path), "GITHUB_OUTPUT": str(output)}
    subprocess.run(["bash", "-c", step["run"]], cwd=repo, env=env, check=True)
    written = dict(line.split("=", 1) for line in output.read_text().splitlines())
    assert written == {"base-tag": f"rc/v{base}", "tag": f"rc/v{head}"}
