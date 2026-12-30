"""test.yml routing: path classes, job conditions and the Tests gate behave as classified.

Three layers are exercised by behaviour, not by text:

* path classes in .github/ci-paths.yml, evaluated against sample paths;
* each routed job's `if:` expression, evaluated as a truth table;
* the gate's plan (scripts/ci/ci_plan.py), run as a subprocess, against each gated
  job's own condition and the shared ci-gate's inputs.
"""

from __future__ import annotations

import fnmatch
import functools
import importlib.util
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import tomllib
from dataclasses import dataclass
from pathlib import Path

import pytest
import yaml

from tests.ci_plan_runner import run_plan, run_plan_outputs, unnarrowed_mode
from tests.workflow_expr import evaluate as evaluate_expr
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


@pytest.mark.parametrize(
    ("pattern", "path", "matches"),
    [
        ("evals/**", "evals/gate.py", True),
        ("evals/**", "evalsx/gate.py", False),
        ("**/*.md", "README.md", True),
        ("**/*.md", "docs/a/b.md", True),
        ("*.toml", "crates/Cargo.toml", False),
        ("**", ".github/ci-paths.yml", True),
    ],
)
def test_glob_translation_matches_picomatch_semantics(pattern, path, matches):
    assert bool(glob_to_regex(pattern).match(path)) is matches


@pytest.mark.skipif(shutil.which("mise") is None, reason="mise is not installed")
def test_mise_resolves_the_pins_of_the_directory_the_install_runs_in(tmp_path):
    # The merge checkout and the release head pin different versions: an install that runs
    # in the working directory the step names reads the head's pin, not the checkout's.
    merge, head = tmp_path / "merge", tmp_path / "hooks-tree"
    for tree, version in ((merge, "0.10.0"), (head, "0.11.0")):
        tree.mkdir()
        (tree / "mise.toml").write_text(f'[tools]\nshellcheck = "{version}"\n')
    (tmp_path / "global.toml").write_text("")
    env = {
        **os.environ,
        "MISE_GLOBAL_CONFIG_FILE": str(tmp_path / "global.toml"),
        "MISE_TRUSTED_CONFIG_PATHS": str(tmp_path),
    }

    def requested(directory: Path) -> str:
        done = subprocess.run(
            ["mise", "tool", "shellcheck", "--requested"],
            cwd=directory, env=env, capture_output=True, text=True, check=True,
        )  # fmt: skip
        return done.stdout.strip()

    assert requested(merge) == "0.10.0"
    assert requested(head) == "0.11.0"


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


def steps_passed(job: str) -> dict:
    """Every step of `job` with an id passed: the outcomes its later steps may read."""
    return {
        f"steps.{s['id']}.outcome": "success" for s in JOBS[job]["steps"] if "id" in s
    }


def job_step(job: str, name: str) -> dict:
    (found,) = [s for s in JOBS[job]["steps"] if s.get("name") == name]
    return found


# The jobs that hold parts, with a check step of each part and the `changes` outputs that
# must all be true to select it (none: the part runs whenever its job does). The SDK and
# contracts parts read the plan's lane outputs.
PARTS = {
    ("fast-checks", "Ruff"): (),
    ("fast-checks", "hooks: prek"): (),
    ("fast-checks", "markdownlint"): ("lint", "docs"),
    ("fast-checks", "markdown audit: audit tracked Markdown"): ("docs",),
    ("fast-checks", "generated: regenerate and compare"): ("generated",),
    ("fast-checks", "release-workflow: install dist"): ("release-workflow",),
    ("fast-checks", "release-workflow: regenerate and compare"): ("release-workflow",),
    ("rust-build-checks", "musl: build"): ("rust",),
    ("rust-build-checks", "macOS: check"): ("rust",),
    ("pytest", "Run the sdk pytest lane"): ("test-sdk",),
    ("pytest", "Run the contracts pytest lane"): ("test-contracts",),
    ("pytest", "Run the live diagram adapter test"): ("diagram-adapter",),
}


@pytest.mark.parametrize(
    ("condition", "outputs", "expected"),
    [
        (
            "needs.changes.outputs.a == 'true' || needs.changes.outputs.b == 'true'",
            {"a"},
            True,
        ),
        (
            "needs.changes.outputs.a == 'true' || needs.changes.outputs.b == 'true'",
            set(),
            False,
        ),
        (
            "needs.changes.outputs.a == 'true' && needs.changes.outputs['b'] == 'true'",
            {"a"},
            False,
        ),
        (
            "needs.changes.outputs.a == 'true' && needs.changes.outputs['b'] == 'true'",
            {"a", "b"},
            True,
        ),
    ],
)
def test_evaluator_distinguishes_or_from_and(condition, outputs, expected):
    assert evaluate(condition, outputs) is expected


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
    """The three fallback build steps, each with the binary restore step of its job."""
    jobs = [
        (JOBS["fast-checks"]["steps"], "docs: build the slopvac binary"),
        (load("markdown-audit.yml")["jobs"]["warm-cache"]["steps"], "Build the slopvac binary"),
        (
            load("markdown-audit.yml")["jobs"]["inventory-and-audit"]["steps"],
            "Build the slopvac binary",
        ),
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


@pytest.mark.parametrize(("build", "restore"), fallback_builds())
def test_a_fallback_build_without_the_copy_leaves_no_binary(build, restore, tmp_path):
    # The check above must be able to fail: the same script without its `install` line
    # builds into target/ and leaves nothing at the restore path.
    lines = build["run"].splitlines()
    kept = [line for line in lines if not line.lstrip().startswith("install ")]
    assert len(kept) == len(lines) - 1
    runner_temp = run_fallback_build("\n".join(kept), tmp_path)
    assert not restore_path(runner_temp, restore).exists()


def test_the_task_pin_has_a_checksum_for_every_ci_platform_in_the_lock_file():
    # `mise install --locked task` rejects a pin that mise.lock lacks.
    pin = tomllib.loads((ROOT / "mise.toml").read_text("utf-8"))["tools"]["task"]
    entries = tomllib.loads((ROOT / "mise.lock").read_text("utf-8"))["tools"]["task"]
    entry = next(e for e in entries if e["version"] == pin)
    platforms = {
        k.removeprefix("platforms."): v
        for k, v in entry.items()
        if k.startswith("platforms.")
    }
    assert set(platforms) == {"linux-x64", "linux-arm64", "macos-arm64"}
    assert all(v["checksum"].startswith("sha256:") for v in platforms.values())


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
# has no diff, so it skips them, and the heavy tier runs the accuracy ratchet there.
CLASS_ROUTED = {"accuracy"}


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
        # The fuzz-lock check, the generated files, the lint suites and the Markdown audit
        # are parts of fast-checks, which always runs.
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


@pytest.mark.parametrize("event", ["pull_request", "merge_group", "workflow_dispatch"])
def test_a_forced_run_selects_every_gated_job_of_its_event(event):
    assert selected({"force_all"}, event) == every_suite(event)
    for job, only in EVENT_ONLY.items():
        assert (job in selected({"force_all"}, event)) is (event == only)


def plan_outputs_file(env: dict[str, str]) -> dict[str, str]:
    """The `key=value` lines ci_plan.py writes to GITHUB_OUTPUT for `env`."""
    with tempfile.TemporaryDirectory() as where:
        out = Path(where) / "github-output"
        out.write_text("")
        env = {**env, "GITHUB_OUTPUT": str(out)}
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
        env = {k: "false" for k in FLAG_ENV}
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


def step_runs_on(
    step: dict,
    event: str,
    leg: str | None = None,
    row: dict | None = None,
    job: str | None = None,
) -> bool:
    """Whether the step runs in a forced run whose earlier steps passed."""
    if "if" not in step:
        return True
    passed = steps_passed(job) if job is not None and "steps" in JOBS.get(job, {}) else {}
    return evaluate(step["if"], {"force_all"}, event, leg, row, extra=passed)


@pytest.mark.parametrize(
    ("condition", "leg", "runs"),
    [
        (
            "github.event_name != 'push' || matrix.name == 'macos-arm64'",
            "macos-arm64",
            True,
        ),
        (
            "github.event_name != 'push' || matrix.name == 'macos-arm64'",
            "linux-x64",
            False,
        ),
        # Actions compares strings case-insensitively, so this spelling still matches.
        (
            "github.event_name != 'push' || matrix.name == 'Linux-X64'",
            "linux-x64",
            True,
        ),
        (
            "github.event_name != 'push' || matrix.name == 'MACOS-ARM64'",
            "macos-arm64",
            True,
        ),
    ],
)
def test_a_step_condition_matches_a_leg_name_in_any_case(condition, leg, runs):
    assert step_runs_on({"if": condition}, "push", leg) is runs


@pytest.mark.parametrize("event", ["merge_group", "push", "workflow_dispatch"])
def test_gate_expects_every_suite_to_succeed_on_the_queue_and_main(event, tmp_path):
    forced = force_all_for(event, False, tmp_path) == "force_all=true"
    assert forced
    assert selected({"force_all"}, event) == every_suite(event)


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


def selection_jobs() -> dict[str, dict]:
    """The Rust shards, with `changes` as their only producer."""
    jobs = {"changes": {}}
    for name in ("rust",):
        job = JOBS[name]
        jobs[name] = {"needs": job["needs"], "if": job["if"]}
    return jobs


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
    ("env", "mode"),
    [
        ({"EVENT_NAME": "pull_request", "FORCE_ALL": "false", "RUST": "false"}, "none"),
        ({"EVENT_NAME": "pull_request", "FORCE_ALL": "true", "RUST": "false"}, "all"),
        ({"EVENT_NAME": "pull_request", "FORCE_ALL": "false", "RUST": "true"}, "all"),
        ({"EVENT_NAME": "merge_group", "FORCE_ALL": "false", "RUST": "false"}, "all"),
    ],
)
def test_the_test_helpers_write_the_mode_the_selection_writes(env, mode):
    # The plan helpers fill in RUST_TESTS_MODE for the flags; it must be the script's.
    assert unnarrowed_mode(env) == mode
    selection = rust_test_filter.select(
        env["EVENT_NAME"],
        env["FORCE_ALL"] == "true",
        env["RUST"] == "true",
        [],
        CRATE_MAP,
        GRAPH,
    )
    assert selection.mode == mode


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


def test_build_tree_binaries_match_the_filter_and_exist():
    named = set(
        re.findall(r"binary_id\(([^:)]+)::([^)]+)\)", TEST["env"]["BUILD_TREE_TESTS"])
    )
    assert named == BUILD_TREE_BINARIES
    for package, test in BUILD_TREE_BINARIES:
        tests = ROOT / "crates" / package / "tests"
        assert (tests / f"{test}.rs").is_file() or (tests / test / "main.rs").is_file()


def test_build_tree_modules_are_declared_in_their_binary():
    # A term that narrows a binary to a module, `binary_id(P::T) & test(/^M::/)` or
    # `test(=M::...)`, selects nothing once M moves: the binary's root must declare `mod M;`.
    scoped = re.findall(
        r"binary_id\(([^:)]+)::([^)]+)\)\s*&\s*test\((?:=|/\^)(\w+)::",
        TEST["env"]["BUILD_TREE_TESTS"],
    )
    assert ("slopvac-comments", "it", "scanners") in scoped
    for package, test, module in scoped:
        root = (ROOT / "crates" / package / "tests" / test / "main.rs").read_text()
        assert re.search(rf"^mod {module};$", root, re.MULTILINE), (package, test, module)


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


# The examples each setup script builds, in config order: (package, test file, the test that
# needs them or None for the whole binary, examples).
PLUGIN_OTHER_EXAMPLES = (
    "extractor",
    "fixer",
    "provider",
    "recipe",
    "reporter",
    "scorer",
    "tagger",
)
# Crates whose integration tests are one binary, `it`, with a module per former test file.
CONSOLIDATED = {"slopvac", "slopvac-engine", "slopvac-plugins"}

EXAMPLE_SETUPS = [
    (
        "slopvac-plugin",
        "conformance",
        "the_binary_extractor_example_passes_the_referee",
        ("binary_extractor",),
    ),
    (
        "slopvac-plugin",
        "conformance",
        "nightly_every_other_example_passes_the_referee",
        PLUGIN_OTHER_EXAMPLES,
    ),
    ("slopvac-engine", "diagram_eval_example", None, ("diagram_eval",)),
    ("slopvac-terms", "reference_example", None, ("slopvac_terms_reference",)),
]

# The tests that run the Python SDK as installed: the setup script builds the repository's uv
# environment, with the SDK's native module, before the first of them starts.
PY_ENV_SETUP = "build-plugin-py-env"
PY_ENV_TESTS = (
    "binary_id(slopvac-plugin-py::conformance) | (binary_id(slopvac-plugins::it) & test(/^sdk_hooks::/)) | "
    "(binary_id(slopvac::it) & test(/^managed_python::live_/)) | "
    "(binary_id(slopvac-plugins::it) & "
    "test(=trust::unix_only::the_python_sdk_example_tags_through_the_host_behind_the_trust_gate))"
)


def example_assignments(config: dict) -> list[dict]:
    """The setup assignments that build examples, in config order."""
    return [a for a in config["profile"]["ci"]["scripts"] if a["setup"] != PY_ENV_SETUP]


def test_the_sdk_environment_setup_runs_for_every_test_of_the_installed_sdk():
    config = nextest_config()
    (assignment,) = [
        a for a in config["profile"]["ci"]["scripts"] if a["setup"] == PY_ENV_SETUP
    ]
    assert assignment["filter"] == PY_ENV_TESTS
    command = shlex.split(config["scripts"]["setup"][PY_ENV_SETUP]["command"])
    assert command == ["bash", "scripts/ci/build-plugin-py-env.sh"]
    script = (ROOT / command[1]).read_text()
    assert "exec uv sync --locked --extra dev --all-packages" in script
    # Each of those tests runs where the build tree is, never in a shard.
    build_tree = TEST["env"]["BUILD_TREE_TESTS"]
    for term in re.findall(r"binary_id\([^)]*\)", PY_ENV_TESTS):
        assert term in build_tree
    trust_case = "the_python_sdk_example_tags_through_the_host_behind_the_trust_gate"
    assert (
        f"fn {trust_case}()"
        in (ROOT / "crates/slopvac-plugins/tests/it/trust.rs").read_text()
    )
    assert f"test(=trust::unix_only::{trust_case})" in build_tree


def example_source_and_filter(package, test_file, test):
    """The test source file and the nextest filter that select an example consumer.

    A consolidated crate holds the file as a module of its `it` binary.
    """
    tests = ROOT / "crates" / package / "tests"
    if package not in CONSOLIDATED:
        selected = f"binary_id({package}::{test_file})"
        return tests / f"{test_file}.rs", (
            selected if test is None else f"{selected} & test(={test})"
        )
    selected = f"binary_id({package}::it) & test(/^{test_file}::/)"
    if test is not None:
        selected = f"binary_id({package}::it) & test(={test_file}::{test})"
    return tests / "it" / f"{test_file}.rs", selected


def test_each_example_has_its_own_binary_filtered_setup_script():
    # The shards build no example in a step; a setup script per example set builds it once per
    # run, and only when a selected test needs it, so no test pays for the compile.
    for job in ("rust", "rust-doctests"):
        assert "Build the examples" not in [s.get("name") for s in JOBS[job]["steps"]]
    config = nextest_config()
    assert config["experimental"] == ["setup-scripts"]
    assignments = example_assignments(config)
    assert len(assignments) == len(EXAMPLE_SETUPS)
    for assignment, (package, test_file, test, built) in zip(assignments, EXAMPLE_SETUPS):
        command = config["scripts"]["setup"][assignment["setup"]]["command"]
        assert shlex.split(command)[:3] == [
            "bash",
            "scripts/ci/build-examples.sh",
            package,
        ]
        assert tuple(shlex.split(command)[3:]) == built
        source, selected = example_source_and_filter(package, test_file, test)
        if test is not None:
            assert f"fn {test}()" in source.read_text()
        assert assignment["filter"] in (selected, f"({selected})")
        for example in built:
            assert list(ROOT.glob(f"crates/{package}/examples/{example}.rs"))
        assert source.is_file()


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


def test_a_missing_nextest_fails_when_it_is_required(monkeypatch, tmp_path):
    # A cargo that has no nextest subcommand: the fixture must fail, not skip, in CI.
    fake = tmp_path / "cargo"
    fake.write_text("#!/bin/sh\necho 'error: no such command: nextest' >&2\nexit 101\n")
    fake.chmod(0o755)
    monkeypatch.setenv("PATH", str(tmp_path))
    monkeypatch.setenv("SLOPVAC_REQUIRE_NEXTEST", "1")
    with pytest.raises(pytest.fail.Exception, match="no such command: nextest"):
        require_nextest()
    monkeypatch.delenv("SLOPVAC_REQUIRE_NEXTEST")
    with pytest.raises(pytest.skip.Exception):
        require_nextest()


def test_nextest_builds_only_the_examples_the_selected_tests_need(nextest_fixture):
    result, builds, executed = nextest_fixture.run(
        "binary_id(slopvac-terms::reference_example)"
    )
    assert result.returncode == 0, result.stderr
    assert builds == ["build --locked -p slopvac-terms --example slopvac_terms_reference"]
    assert executed == ["reference_example"]


def test_nextest_builds_no_example_for_the_page_only_terms_tests(nextest_fixture):
    result, builds, executed = nextest_fixture.run(
        "test(=every_builtin_term_appears_with_its_variants_and_mode)"
    )
    assert result.returncode == 0, result.stderr
    assert builds == []
    assert executed == ["reference"]


def test_nextest_builds_every_example_once_when_all_are_selected(nextest_fixture):
    result, builds, _executed = nextest_fixture.run("all()")
    assert result.returncode == 0, result.stderr
    assert sorted(builds) == [
        "build --locked -p slopvac-engine --example diagram_eval",
        "build --locked -p slopvac-plugin --example binary_extractor",
        "build --locked -p slopvac-plugin "
        + " ".join(f"--example {e}" for e in PLUGIN_OTHER_EXAMPLES),
        "build --locked -p slopvac-terms --example slopvac_terms_reference",
    ]


def test_nextest_builds_only_the_binary_extractor_for_the_pull_request_conformance_case(
    nextest_fixture,
):
    result, builds, executed = nextest_fixture.run(
        "test(=the_binary_extractor_example_passes_the_referee)"
    )
    assert result.returncode == 0, result.stderr
    assert builds == ["build --locked -p slopvac-plugin --example binary_extractor"]
    assert executed == ["conformance"]


def test_nextest_builds_no_example_when_no_selected_test_needs_one(nextest_fixture):
    result, builds, executed = nextest_fixture.run(
        "(binary_id(slopvac-engine::it) & test(/^unrelated::/))"
    )
    assert result.returncode == 0, result.stderr
    assert builds == []
    assert executed == ["it::unrelated"]


def test_a_failing_example_build_fails_the_run_and_runs_no_test(nextest_fixture):
    result, builds, executed = nextest_fixture.run(
        "(binary_id(slopvac-engine::it) & test(/^diagram_eval_example::/))", build_exit=1
    )
    assert result.returncode != 0
    assert builds == ["build --locked -p slopvac-engine --example diagram_eval"]
    assert executed == []


# --- inputs the Rust crates embed or read from outside crates/ ----------------

INCLUDE = re.compile(
    r"include_(?:str|bytes)!\(\s*"
    r'(?:"(?P<plain>[^"]+)"'
    r'|concat!\(\s*env!\("CARGO_MANIFEST_DIR"\)\s*,\s*"(?P<tail>[^"]+)"\s*,?\s*\))',
)
PARENT_LITERAL = re.compile(r'"(?P<path>(?:\.\./)+[\w./-]+)"')
MODULE_PATH = re.compile(r'#\[path\s*=\s*"(?P<path>[^"]+)"')


def crate_sources() -> list[Path]:
    listed = subprocess.run(
        ["git", "ls-files", "--", "crates/*.rs"],
        cwd=ROOT,
        check=True,
        capture_output=True,
        text=True,
    ).stdout.split()
    return [ROOT / name for name in listed]


def crate_of(source: Path) -> Path:
    return ROOT / "crates" / source.relative_to(ROOT / "crates").parts[0]


def _included(source: Path, crate: Path) -> list[Path]:
    """The targets of `include_str!`/`include_bytes!` in a source."""
    return [
        source.parent / m["plain"] if m["plain"] else crate / m["tail"].lstrip("/")
        for m in INCLUDE.finditer(source.read_text(encoding="utf-8"))
    ]


def _in_repository(resolved: list[Path]) -> set[str]:
    found = set()
    for path in resolved:
        normal = Path(os.path.normpath(path))
        if normal != ROOT and normal.exists():
            found.add(normal.relative_to(ROOT).as_posix())
    return found


def named_paths(source: Path, crate: Path | None = None) -> set[str]:
    """The repository paths that a Rust source embeds or reads by a relative literal.

    `include_str!`/`include_bytes!` resolve against the including file; other `../` literals
    (manifest-dir reads in tests and build scripts) resolve against `crate`, the crate
    directory, which a source outside crates/ must be given.
    """
    crate = crate or crate_of(source)
    text = source.read_text(encoding="utf-8")
    literals = [crate / m["path"] for m in PARENT_LITERAL.finditer(text)]
    return _in_repository(_included(source, crate) + literals)


def compiled_paths(source: Path, crate: Path) -> set[str]:
    """The repository paths that compiling a Rust source reads: what it includes and the
    module files it names by `#[path]`."""
    text = source.read_text(encoding="utf-8")
    modules = [source.parent / m["path"] for m in MODULE_PATH.finditer(text)]
    return _in_repository(_included(source, crate) + modules)


def embedded_inputs() -> set[str]:
    """Repository paths outside crates/ that a crate source embeds or reads (`named_paths`)."""
    return {
        path
        for source in crate_sources()
        for path in named_paths(source)
        if not path.startswith("crates/")
    }


def test_the_scan_finds_the_known_embedded_inputs():
    # Guards the scanner itself: a broken regex would make the routing tests vacuous.
    assert {
        "keys/slopvac-release.pub",
        "docs/contract/compat/profiles/legacy-strict.toml",
        "tests/fixtures/blocklist.toml",
        "tests/fixtures/workflow-escape-vectors.json",
        "docs/site.toml",
        "docs/reference/error-codes.lock",
        "Cargo.lock",
    } <= embedded_inputs()


# --- the prime prose gate --------------------------------------------------

PRIME_GATE_SCRIPT = "scripts/ci/gate_prime_prose.sh"
OPERATORS = {"&&", "||", ";", "|", "&"}
# A redirect does not start a command, so its words stay with the command they follow.
REDIRECTS = {"<", ">", ">>", "<<", "<<<"}


# The commands the gate tests look for: a line that names one must use readable syntax.
WATCHED = re.compile(r"cargo\s+build|gate_prime_prose")


_OPERATOR_CHARS = ";&|<>()"
_HIDDEN = str.maketrans({c: chr(0xE000 + i) for i, c in enumerate(_OPERATOR_CHARS)})
_SHOWN = {ord(v): k for k, v in _HIDDEN.items()}


def _hide_quoted_operators(line: str) -> str:
    """Replace the operator characters inside quotes with private-use characters."""
    out: list[str] = []
    quote = ""
    escaped = False
    for c in line:
        if escaped:
            escaped = False
        elif c == "\\" and quote != "'":
            escaped = True
        elif quote:
            if c == quote:
                quote = ""
        elif c in "'\"":
            quote = c
        out.append(c.translate(_HIDDEN) if quote and c != quote else c)
    return "".join(out)


def _code_part(line: str) -> str:
    """The line up to an unquoted `#` that starts a word, which begins a shell comment."""
    quote = ""
    escaped = False
    for i, c in enumerate(line):
        if escaped:
            escaped = False
        elif c == "\\" and quote != "'":
            escaped = True
        elif quote:
            if c == quote:
                quote = ""
        elif c in "'\"":
            quote = c
        elif c == "#" and (i == 0 or line[i - 1].isspace()):
            return line[:i]
    return line


def simple_commands(line: str) -> list[list[str]]:
    """The commands of one line, or ValueError for syntax that is not a simple command list."""
    line = _code_part(line)
    if "`" in line or "$(" in line:
        raise ValueError(f"unsupported command substitution: {line!r}")
    # A lexer in POSIX mode keeps a word and its quotes together (`"a".bak` is one word),
    # but returns a quoted `&&` the same as a bare one. Hide the operator characters inside
    # quotes first, so only a bare operator ends a command.
    lexer = shlex.shlex(_hide_quoted_operators(line), posix=True, punctuation_chars=True)
    lexer.whitespace_split = True
    found: list[list[str]] = []
    words: list[str] = []
    for raw in [*lexer, ";"]:
        if raw in OPERATORS:
            if words:
                found.append(words)
            words = []
        elif raw and all(c in "();<>|&" for c in raw) and raw not in REDIRECTS:
            raise ValueError(f"unsupported shell syntax {raw!r} in {line!r}")
        else:
            words.append(raw.translate(_SHOWN))
    return found


def commands(run: str) -> list[list[str]]:
    """The commands of a `run:` block, each as its words.

    Comments are dropped, a trailing backslash joins lines, and `&&`, `||`, `;` and `|`
    end a command. An `echo` line is a command named `echo`, so its arguments never read
    as a command of their own.
    A quoted separator is an argument. A line that names `cargo build` or the gate script
    and uses other syntax (a subshell, a substitution) raises `ValueError`.
    """
    found: list[list[str]] = []
    for line in re.sub(r"\\\n", " ", run).splitlines():
        try:
            found.extend(simple_commands(line))
        except ValueError:
            # Other languages inside a step, such as an inline script, are not shell.
            # A line that names a command this gate looks for must be readable.
            if WATCHED.search(line):
                raise
    return found


def runs_script(step: dict) -> bool:
    """True when the step runs the gate script: `bash <script>`, `sh <script>` or `<script>`."""
    for words in commands(step.get("run", "")):
        if words[:2] in (["bash", PRIME_GATE_SCRIPT], ["sh", PRIME_GATE_SCRIPT]):
            return True
        if words[0] == PRIME_GATE_SCRIPT:
            return True
    return False


def builds_the_binary(step: dict) -> bool:
    """True when the step runs `cargo build` for the `slopvac` package."""
    for words in commands(step.get("run", "")):
        if words[:2] != ["cargo", "build"] or "--release" in words:
            continue
        packages = [
            words[i + 1] for i, w in enumerate(words[:-1]) if w in {"-p", "--package"}
        ]
        if "slopvac" in packages:
            return True
    return False


@pytest.mark.parametrize(
    ("run", "expected"),
    [
        (
            "cargo build --locked -p slopvac",
            [["cargo", "build", "--locked", "-p", "slopvac"]],
        ),
        ("# cargo build -p slopvac", []),
        ("echo cargo build -p slopvac", [["echo", "cargo", "build", "-p", "slopvac"]]),
        (
            "make && cargo build \\\n  -p slopvac",
            [["make"], ["cargo", "build", "-p", "slopvac"]],
        ),
        ("ls | grep x  # not cargo build", [["ls"], ["grep", "x"]]),
        # A substitution inside a comment is not executed, so it does not make the line unreadable.
        (
            "cargo build --locked -p slopvac # build `slopvac`",
            [["cargo", "build", "--locked", "-p", "slopvac"]],
        ),
        ("cargo build -p slopvac # $(not run)", [["cargo", "build", "-p", "slopvac"]]),
        ("echo 'a # b' $HOME", [["echo", "a # b", "$HOME"]]),
        # A quoted separator is an argument, so the echo never counts as a build.
        (
            'echo "&&" cargo build -p slopvac',
            [["echo", "&&", "cargo", "build", "-p", "slopvac"]],
        ),
        (
            "echo ';' cargo build -p slopvac",
            [["echo", ";", "cargo", "build", "-p", "slopvac"]],
        ),
    ],
)
def test_commands_reads_executable_commands_only(run, expected):
    assert commands(run) == expected


@pytest.mark.parametrize(
    "run",
    [
        "(cargo build -p slopvac)",
        "echo $(cargo build -p slopvac)",
        "echo `cargo build -p slopvac`",
        "cargo build -p slopvac |& tee out.log",
    ],
)
def test_commands_rejects_syntax_it_does_not_read(run):
    with pytest.raises(ValueError, match="unsupported"):
        commands(run)


@pytest.mark.parametrize(
    "run",
    [
        "# cargo build -p slopvac",
        "echo cargo build -p slopvac",
        "cargo build --release -p slopvac",
        "cargo build -p other",
        "cargo check -p slopvac",
    ],
)
def test_only_a_cargo_build_of_the_slopvac_package_builds_the_binary(run):
    assert builds_the_binary({"run": run}) is False
    assert builds_the_binary({"run": "cargo build --locked -p slopvac"}) is True


@pytest.mark.parametrize(
    "run",
    ["# bash scripts/ci/gate_prime_prose.sh", "echo scripts/ci/gate_prime_prose.sh"],
)
def test_a_comment_or_an_echo_does_not_run_the_gate_script(run):
    assert runs_script({"run": run}) is False
    assert runs_script({"run": f"bash {PRIME_GATE_SCRIPT} a b c"}) is True


@pytest.mark.parametrize(
    "run",
    [
        'bash "scripts/ci/gate_prime_prose.sh".bak a b c',
        "bash 'scripts/ci/gate_prime_prose.sh'.bak a b c",
    ],
)
def test_a_quoted_word_with_a_suffix_is_not_the_gate_script(run):
    assert not runs_script({"run": run})


def test_a_quoted_word_with_a_suffix_is_not_a_build():
    assert not builds_the_binary({"run": 'cargo "build"-p slopvac'})


def test_a_quoted_word_alone_is_still_read():
    assert runs_script({"run": 'bash "scripts/ci/gate_prime_prose.sh" a b c'})
    assert builds_the_binary({"run": 'cargo "build" -p slopvac'})
    assert commands('echo "a && b" ; ls') == [["echo", "a && b"], ["ls"]]


FAST_KEYS = frozenset(
    {
        "fast-checks",
        "rust-static",
        "static-checks",
        "hygiene",
    }
)
SLOW_KEYS = frozenset(
    {
        "rust-cache-warm",
        "rust",
        "rust-doctests",
        "pytest",
        "test-tools",
        "rust-build-checks",
        "docs-site",
        "a11y",
        "accuracy",
        "action-contract",
        "codeql",
        "rust-os",
        "heavy",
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


def test_the_fast_and_slow_keys_cover_the_plan_exactly():
    assert FAST_KEYS | SLOW_KEYS == PLAN_KEYS
    assert not FAST_KEYS & SLOW_KEYS


def test_ci_plan_marks_exactly_the_listed_keys_fast():
    assert load_ci_plan().FAST == FAST_KEYS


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
        *LANES,
        "rust_parts",
        "rust_parts_total",
        "rust_profile",
    }
    assert written["stages"] == json.dumps(
        json.loads(written["stages"]), separators=(",", ":"), sort_keys=True
    )


def test_ci_gate_needs_every_plan_key_and_the_planner():
    assert len(GATE_NEEDS) == len(set(GATE_NEEDS))
    # PLAN_KEYS comes from GATE_NEEDS, so compare with the plan the script writes.
    plan, printed = plan_for({"force_all"})
    assert plan is not None, printed
    assert set(GATE_NEEDS) == set(plan) | {"changes"}


HEAVY_TIER = {"heavy"}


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


# --- ci-gate-carry: metadata-only events carry the verdict (ci-workflows docs/ci-gate-carry.md) ---

CARRY = JOBS["ci-gate-carry"]
PR = {
    "github.event_name": "pull_request",
    "github.head_ref": "feature/x",
    "github.repository": "slopvac/slopvac",
    "github.event.pull_request.head.repo.full_name": "slopvac/slopvac",
}
CARRY_FIXTURE = ROOT / "tests" / "fixtures" / "ci-gate-carry.e88509901a94a20ed66b45d4e8c72f76304d3209.txt"


@functools.cache
def carry_fixture() -> dict:
    """The pinned carry's input defaults and event validator, from the offline excerpt in
    `CARRY_FIXTURE` (ci-workflows ci-gate-carry.yml): the SHA in its header, the `inputs` block and
    the code of `not_metadata_only` and `is_release_pr`."""
    text = CARRY_FIXTURE.read_text(encoding="utf-8")
    header = text.splitlines()[0]
    (inputs_text, code) = re.split(r"^## validator\n", text.split("## inputs\n", 1)[1], flags=re.MULTILINE)
    scope = {"Any": object, "glob_match": lambda pattern, name: fnmatch.fnmatchcase(name, pattern)}
    body = [line for line in code.splitlines() if not line.startswith("from ciwf.")]  # glob_match is in scope
    exec("from __future__ import annotations\n" + "\n".join(body), scope)
    inputs = yaml.safe_load(inputs_text)
    sha = re.findall(r"\b[0-9a-f]{40}\b", header)
    return {"sha": sha[0] if sha else "", "inputs": inputs, "check": scope["not_metadata_only"]}


def carry_effective_inputs() -> dict:
    """What the called workflow sees: each input default, overridden by what the caller passes in
    `with`. A caller value that is an expression (the bot login var) is unknown here and reads blank."""
    inputs = {name: spec.get("default", "") for name, spec in carry_fixture()["inputs"].items()}
    for name, value in CARRY.get("with", {}).items():
        inputs[name] = "" if "${{" in str(value) else value
    return inputs


def callee_rejects(context: dict) -> str:
    """Why the pinned carry fails this event, or "" when it carries it. Runs the vendored
    `not_metadata_only` (ci-workflows ci-gate-carry.yml at e88509901, lines 131-157) on the payload
    the context describes, with the effective inputs: it keys the PRESENCE of `changes.title` and
    `changes.base`, and a `labeled` event named `heavy-label` (default `ci:heavy`) fails. Its lookup
    (`candidates` and `look`, lines 170-209) lists runs in GITHUB_REPOSITORY and filters them by
    head_repository, and fails a run that names no PR, which a fork PR's run does not, so a fork
    PR cannot carry."""
    if context.get("github.event.pull_request.head.repo.full_name") != context.get("github.repository"):
        return "the lookup finds no run of a fork PR that names the PR"
    effective = carry_effective_inputs()
    payload = {
        "action": context.get("github.event.action"),
        "pull_request": {"head": {"ref": context.get("github.head_ref", "")}},
        "changes": {k: v for k in ("title", "base") if (v := context.get(f"github.event.changes.{k}")) is not None},
    }
    if "github.event.label.name" in context:
        payload["label"] = {"name": context["github.event.label.name"]}
    return carry_fixture()["check"](
        context.get("github.event_name", ""),
        payload,
        bot_login=effective["bot-login"],
        release_pr_head_ref=effective["release-pr-head-ref"],
        heavy_label=effective["heavy-label"],
    )


def test_the_carry_fixture_is_the_sha_test_yml_pins():
    # A new pin forces a refresh of the fixture: its excerpt is the pinned workflow or it is stale.
    pin = CARRY["uses"].rsplit("@", 1)[1]
    assert (CARRY["uses"].split("@")[0], carry_fixture()["sha"]) == (
        "sjors-agentic/ci-workflows/.github/workflows/ci-gate-carry.yml",
        pin,
    )
    assert len(pin) == 40


def test_the_callee_default_makes_a_ci_heavy_label_addition_fail_the_carry():
    # The caller omits `heavy-label`, so the callee default applies.
    assert "heavy-label" not in CARRY.get("with", {})
    assert carry_effective_inputs()["heavy-label"] == "ci:heavy"
    heavy = {**PR, "github.event.action": "labeled", "github.event.label.name": "ci:heavy"}
    assert callee_rejects(heavy) == "the label is ci:heavy, which starts the heavy tier"
    # The control: the validator copy rejects it directly, whatever the caller's `if` does.
    assert callee_rejects({**heavy, "github.event.label.name": "documentation"}) == ""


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


def _generated_entry(name: str):
    spec = importlib.util.spec_from_file_location(
        "generated_for_routing", ROOT / "scripts" / "generated.py"
    )
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module  # dataclasses resolve their module by name
    spec.loader.exec_module(module)
    return next(e for e in module.ENTRIES if e.name == name)


# What scripts/contract/compat_matrix.py reads and writes: a change to any of them can make
# matrix.json or matrix.md drift.
COMPAT_MATRIX_PATHS = (
    "docs/contract/compat/sources/click-2x.json",
    "docs/contract/compat/sources/action-2x.yml",
    "docs/contract/compat/dispositions.toml",
    "docs/contract/compat/pending.toml",
    "docs/contract/compat/matrix.json",
    "docs/contract/compat/matrix.md",
    "scripts/contract/compat_matrix.py",
    "scripts/contract/rust_markers.py",
    "scripts/release_gate.py",
    "action.yml",
    ".pre-commit-hooks.yaml",
    "pyproject.toml",
    "crates/slopvac/tests/it/cli_run_bytes.rs",
    "tests/contract/test_compat_matrix.py",
)


@pytest.mark.parametrize("path", COMPAT_MATRIX_PATHS)
def test_a_compat_matrix_input_or_output_wakes_the_pre_push_filter(path):
    entry = _generated_entry("compat-matrix")
    assert any(
        path == p or path.startswith(p.rstrip("/") + "/")
        for p in (*entry.inputs, *entry.outputs)
    )


# --- the offline accuracy gate --------------------------------------------------

# The crate whose `it` test binary holds the ratchet; accuracy.yml runs it with `-p`.
ACCURACY_CRATE = "slopvac-engine"
# The fixtures that integration targets share by `#[path]`. The nextest filter selects the test
# that runs, not the modules that compile: the whole `it` binary builds, with its crate's
# tests/ directory and these.
TEST_SUPPORT = "test-support"
# Files that only a dependency's unit tests embed: the ratchet builds that crate as a library,
# without `cfg(test)`, so its build never reads them.
DEPENDENCY_UNIT_TEST_INPUTS = {"docs/guides/diagram-rules.md"}
# The modules of that binary whose code the ratchet runs; the others only compile.
RATCHET_SOURCES = tuple(
    f"crates/{ACCURACY_CRATE}/tests/it/{name}"
    for name in ("main.rs", "common/", "accuracy.rs", "accuracy/")
)
# The directories of a crate that no library target builds from.
NOT_LIBRARY = ("tests/", "benches/", "examples/", "proptest-regressions/")
CARGO_METADATA = json.loads(
    subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1", "--locked"],
        cwd=ROOT,
        check=True,
        capture_output=True,
        text=True,
    ).stdout
)


def accuracy_crates() -> dict[str, Path]:
    """The workspace crates the ratchet's test binary builds, by name, with their directories.

    The ratchet's crate brings its dev-dependencies; every crate brings its normal and build
    dependencies. A workspace dependency is one with a `path` in cargo metadata.
    """
    packages = {p["name"]: p for p in CARGO_METADATA["packages"]}
    seen: set[str] = set()
    todo = [ACCURACY_CRATE]
    while todo:
        name = todo.pop()
        if name in seen:
            continue
        seen.add(name)
        todo += [
            dep["name"]
            for dep in packages[name]["dependencies"]
            if "path" in dep and (dep["kind"] != "dev" or name == ACCURACY_CRATE)
        ]
    return {name: Path(packages[name]["manifest_path"]).parent for name in seen}


def tracked_under(directory: str) -> list[str]:
    return subprocess.run(
        ["git", "ls-files", "--", directory],
        cwd=ROOT,
        check=True,
        capture_output=True,
        text=True,
    ).stdout.split()


def accuracy_crate_files(name: str, directory: Path) -> list[str]:
    """The tracked files of a crate that the ratchet's build reads: its library, its build
    script and its manifest, and for the ratchet's crate everything its test binary builds."""
    crate = directory.relative_to(ROOT).as_posix()
    tracked = tracked_under(crate)
    if name != ACCURACY_CRATE:
        return [p for p in tracked if not p.removeprefix(f"{crate}/").startswith(NOT_LIBRARY)]
    not_built = tuple(d for d in NOT_LIBRARY if d != "tests/")
    built = [p for p in tracked if not p.removeprefix(f"{crate}/").startswith(not_built)]
    return built + tracked_under(TEST_SUPPORT)


def accuracy_source_inputs(path: str, crate: Path) -> set[str]:
    """What the accuracy job reads because of one source. A module that only compiles gives
    its compile-time inputs; a file its tests read at run time is not one."""
    compiled = compiled_paths(ROOT / path, crate)
    test_module = path.startswith(f"crates/{ACCURACY_CRATE}/tests/it/")
    if test_module and not path.startswith(RATCHET_SOURCES):
        return compiled
    return compiled | named_paths(ROOT / path, crate)


ACCURACY_CRATE_DIRS = dict(sorted(accuracy_crates().items()))
ACCURACY_CRATE_FILES = {
    name: accuracy_crate_files(name, directory) for name, directory in ACCURACY_CRATE_DIRS.items()
}
ACCURACY_NAMED_PATHS = sorted(
    {
        named
        for name, files in ACCURACY_CRATE_FILES.items()
        for path in files
        if path.endswith(".rs")
        for named in accuracy_source_inputs(path, ACCURACY_CRATE_DIRS[name])
    }
    - DEPENDENCY_UNIT_TEST_INPUTS
)


def test_the_accuracy_closure_holds_the_crates_the_ratchet_is_known_to_build():
    # Guards the walk itself: a broken walk would make the coverage tests below vacuous.
    assert {
        "slopvac-engine",
        "slopvac-rules",
        "slopvac-parse",
        "slopvac-text",
        "slopvac-config",
        "slopvac-model",
    } <= set(ACCURACY_CRATE_FILES)
    assert "slopvac-agents" not in ACCURACY_CRATE_FILES
    assert {
        "evals",
        "crates/slopvac-plugin-loader/core/categories",
        "crates/slopvac-engine/tests/fixtures/deflated-paragraphs.docx",
        "test-support/child_writer.rs",
    } <= set(ACCURACY_NAMED_PATHS)
    assert {
        "crates/slopvac-engine/tests/it/accuracy.rs",
        "crates/slopvac-engine/tests/it/diff_scope.rs",
        "test-support/child_writer.rs",
    } <= set(ACCURACY_CRATE_FILES[ACCURACY_CRATE])


def _is_vendored(root: Path, source: str) -> bool:
    """Whether the `[patch]` path `source` is a directory below `vendor/`, both as written with
    `..` collapsed and where its symlinks lead."""
    vendor = root.resolve() / "vendor"
    written = Path(os.path.normpath(root.resolve() / source))
    return vendor in written.parents and vendor in written.resolve().parents


@pytest.mark.parametrize(
    ("source", "vendored"),
    [
        ("vendor/copy", True),
        ("vendor/../outside", False),  # resolves beside vendor/
        ("vendor/out-link", False),  # a symlink that leaves vendor/
        ("in-link", False),  # written outside vendor/, so an edit of the link is unrouted
        ("vendor", False),
    ],
)
def test_a_patch_source_is_vendored_only_where_it_resolves(tmp_path, source, vendored):
    (tmp_path / "vendor" / "copy").mkdir(parents=True)
    (tmp_path / "outside").mkdir()
    (tmp_path / "vendor" / "out-link").symlink_to(tmp_path / "outside")
    (tmp_path / "in-link").symlink_to(tmp_path / "vendor" / "copy")
    assert _is_vendored(tmp_path, source) is vendored


def test_every_patched_crate_is_a_copy_under_vendor():
    # The routing below covers `vendor/**`, so a patch outside it would build unrouted.
    patches = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["patch"]
    paths = [spec["path"] for table in patches.values() for spec in table.values()]
    assert paths
    assert all(_is_vendored(ROOT, path) for path in paths), paths
