"""test.yml routing: path classes, job conditions and the Tests gate behave as classified.

Three layers are exercised by behaviour, not by text:

* path classes in .github/ci-paths.yml, evaluated against sample paths;
* each routed job's `if:` expression, evaluated as a truth table;
* the gate's plan (scripts/ci/ci_plan.py), run as a subprocess, and the shared
  ci-gate verdict over it (tests/ci_gate_model.py).
"""

from __future__ import annotations

import json
import os
import re
import shlex
import subprocess
import sys
import tempfile
import tomllib
from collections.abc import Mapping
from pathlib import Path
from typing import NamedTuple

import pytest
import yaml

from tests.ci_gate_model import run_plan, verdict
from tests.workflow_expr import evaluate as evaluate_expr
from tests.workflow_expr import render, run_jobs
from tests.workflow_expr import value as expression_value

ROOT = Path(__file__).resolve().parents[1]
WORKFLOWS = ROOT / ".github" / "workflows"
# BaseLoader keeps every scalar a string, so `on` stays a key and not a boolean.
TEST = yaml.load((WORKFLOWS / "test.yml").read_text(), Loader=yaml.BaseLoader)
CLASSES = yaml.safe_load((ROOT / ".github" / "ci-paths.yml").read_text())
JOBS = TEST["jobs"]
GATE_NEEDS = JOBS["ci-gate"]["needs"]
# The shared workflows test.yml calls, pinned to one ci-workflows release.
SHARED = "srobroek/ci-workflows/.github/workflows/"


def load(name: str) -> dict:
    return yaml.load((WORKFLOWS / name).read_text(), Loader=yaml.BaseLoader)


def test_every_path_class_is_a_changes_output_and_vice_versa():
    scope_outputs = {"force_all", "rust_scope", "rust_modified", "rust_affected", "plan"}
    assert set(JOBS["changes"]["outputs"]) - scope_outputs == set(CLASSES)


def test_gate_needs_every_job_except_the_routers_and_the_required_context_shims():
    # ci-gate needs the planner and every gated job, never a router or the trust check.
    shims = {"gate", "lint-gate-compat", "security-gate-compat"}
    routers = {name for name in JOBS if name in SELECTORS or name == TRUST}
    assert set(GATE_NEEDS) == set(JOBS) - {"ci-gate"} - shims - routers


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


def in_class(klass: str, path: str) -> bool:
    return any(glob_to_regex(p).match(path) for p in CLASSES[klass])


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


@pytest.mark.parametrize(
    "path",
    [
        "schemas/v3/common.schema.json",
        "docs/contract/policies.md",
        "evals/gate.py",
        "packages/slopvac-lint/src/slopvac/cli.py",
        "packages/slopvac-lint/vale/styles-verified/x.yml",
        "scripts/install_vale.py",
        ".github/workflows/evals-ratchet.yml",
    ],
)
def test_evals_class_includes(path):
    assert in_class("evals", path)


@pytest.mark.parametrize("event", ["pull_request", "merge_group"])
def test_the_hooks_run_on_every_pull_request_and_merge_group(event, tmp_path):
    # The shared lint block runs prek on a pull request's changed files, so no path class
    # selects the hooks: a change to any hook input (ruff's trees, the actionlint and zizmor
    # pins, the yamllint config) reaches its hook.
    plan, _ = run_plan({"EVENT_NAME": event}, tmp_path)
    assert plan["hooks"] is True
    hooks = JOBS["hooks"]
    assert hooks["uses"].startswith(SHARED + "lint.yml@")
    assert hooks["with"]["parts"] == '["prek"]'
    assert evaluate_expr(
        hooks["if"], {"github.event_name": event, "needs.changes.result": "success"}
    )


@pytest.mark.parametrize("path", ["CLA.md", "tests/test_cla_text.py"])
def test_code_class_runs_the_cla_text_test(path):
    # tests/test_cla_text.py hashes CLA.md, so a change to the agreement text must run the tests.
    assert in_class("code", path)


@pytest.mark.parametrize(
    "path",
    [
        "tests/test_user_text_literal_files.py",
        "ast-grep/rules/user-text-literal.yml",
        "ast-grep/tests/user-text-literal-test.yml",
    ],
)
def test_rust_class_runs_the_user_text_literal_coverage_test(path):
    # The test needs ast-grep, which only the Rust static job has, so the pytest job skips it.
    # A change to the test or to the rule must select the job that runs it.
    assert in_class("rust", path)


@pytest.mark.parametrize(
    "path",
    [
        "site/astro.config.mjs",
        "docs/site.toml",
        "docs/site-lint.toml",
        "scripts/docs/build_site.py",
        "tests/docs/test_build.py",
        "schemas/v3/common.schema.json",
        "crates/slopvac-engine/src/lib.rs",
        "Cargo.lock",
        "rust-toolchain.toml",
        "mise.toml",
        ".github/workflows/docs-site.yml",
    ],
)
def test_docs_site_class_includes(path):
    assert in_class("docs-site", path)


@pytest.mark.parametrize(
    "path", ["README.md", "site-notes.txt", "docs/design/x.md", "action.yml"]
)
def test_evals_class_excludes_unrelated_paths(path):
    assert not in_class("evals", path)


@pytest.mark.parametrize(
    "path",
    [
        "README.md",
        "evals/gate.py",
        "docs/contract/policies.md",
        "packages/slopvac-lint/src/slopvac/cli.py",
        "scripts/install_vale.py",
    ],
)
def test_docs_site_class_excludes_unrelated_paths(path):
    assert not in_class("docs-site", path)


# --- job conditions ---------------------------------------------------------

TERM = re.compile(r"needs\.changes\.outputs(?:\.(\w+)|\['([\w-]+)'\]) == 'true'")


def evaluate(
    condition: str,
    true_outputs: set[str],
    event: str = "pull_request",
    leg: str | None = None,
    row: dict | None = None,
) -> bool:
    """Evaluate a test.yml job or step `if` with the shared Actions evaluator.

    `needs.changes.outputs.X == 'true'` terms become literal comparisons from
    `true_outputs`; `github.event_name` and `matrix.name` read `event` and `leg`.
    A matrix `row` also supplies `matrix.part` and `matrix.parts` when it has them.
    """
    expr = TERM.sub(
        lambda m: (
            "'true' == 'true'"
            if (m.group(1) or m.group(2)) in true_outputs
            else "'false' == 'true'"
        ),
        " ".join(condition.split()),
    )
    context = {"github.event_name": event, "needs.changes.result": "success"}
    if leg is not None:
        context["matrix.name"] = leg
    for key in ("part", "parts"):
        if row is not None and key in row:
            context[f"matrix.{key}"] = row[key]
    return evaluate_expr(expr, context)


@pytest.mark.parametrize(
    ("job", "klass"),
    [
        ("evals-ratchet", "evals"),
        ("docs-site", "docs-site"),
        ("action-contract", "action"),
        ("diagram-adapter", "diagram-adapter"),
        ("plugins", "plugins"),
        ("a11y", "a11y"),
        ("fuzz-locks", "fuzz-locks"),
    ],
)
@pytest.mark.parametrize(
    ("true_outputs", "runs"),
    [
        (set(), False),
        ({"force_all"}, True),
        ({"__class__"}, True),
        ({"code", "rust", "docs", "package"}, False),
    ],
)
def test_folded_job_runs_exactly_when_routed(job, klass, true_outputs, runs):
    outputs = {klass if o == "__class__" else o for o in true_outputs}
    assert evaluate(JOBS[job]["if"], outputs) is runs


@pytest.mark.parametrize(
    ("job", "other"), [("evals-ratchet", "docs-site"), ("docs-site", "evals")]
)
def test_folded_job_ignores_the_other_class(job, other):
    assert evaluate(JOBS[job]["if"], {other}) is False


@pytest.mark.parametrize(
    "path",
    [
        "crates/slopvac-diagrams/src/mermaid.rs",
        "crates/slopvac-engine/src/lint.rs",
        "evals/diagrams.py",
        "tests/test_evals_diagrams.py",
        "tests/fixtures/diagram_eval_output.json",
    ],
)
def test_live_adapter_path_also_runs_the_python_suite(path):
    # Main classifies these paths as `code`, so the Python suite runs with the adapter.
    outputs = classes_of([path])
    assert {"diagram-adapter", "code"} <= outputs
    assert evaluate(JOBS["diagram-adapter"]["if"], outputs) is True
    assert evaluate(JOBS["test"]["if"], outputs) is True


def test_adapter_class_alone_runs_the_adapter_and_not_the_python_suite():
    # The gates are isolated: the adapter job fires on its own class, and the
    # Python suite does not fire on it.
    outputs = {"diagram-adapter"}
    assert evaluate(JOBS["diagram-adapter"]["if"], outputs) is True
    assert evaluate(JOBS["test"]["if"], outputs) is False


@pytest.mark.parametrize("path", ["README.md", "docs/design/slopvac-3.md"])
def test_prose_change_runs_neither_the_adapter_nor_the_python_suite(path):
    outputs = classes_of([path])
    assert evaluate(JOBS["diagram-adapter"]["if"], outputs) is False
    assert evaluate(JOBS["test"]["if"], outputs) is False


def test_live_diagram_adapter_pytest_step_requires_the_real_engine():
    step = next(
        step
        for step in JOBS["diagram-adapter"]["steps"]
        if "pytest" in step.get("run", "")
    )
    assert step.get("env", {}).get("SLOPVAC_EVALS_LIVE_ENGINE") == "1"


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


DOCS_ONLY = ["README.md", "docs/design/slopvac-3.md", "packages/slopvac-lint/README.md"]
PYTHON_ONLY = [
    "packages/slopvac-lint/src/slopvac/report.py",
    "packages/slopvac-lint/tests/test_report.py",
    "tests/test_release_please_config.py",
]
HEAVY = [
    "rust-static",
    "rust",
    "rust-msrv",
    "rust-macos-check",
    "test",
]


@pytest.mark.parametrize(
    ("paths", "expected"),
    [
        (DOCS_ONLY, dict.fromkeys(HEAVY, False)),
        (PYTHON_ONLY, {**dict.fromkeys(HEAVY, False), "test": True}),
    ],
    ids=["docs-only", "python-only"],
)
def test_docs_and_python_changes_skip_the_rust_legs(paths, expected):
    outputs = classes_of(paths)
    assert {job: evaluate(JOBS[job]["if"], outputs) for job in HEAVY} == expected


def test_a_starter_config_only_change_reaches_the_prose_gate():
    # test.yml runs the reusable lint workflow, passes it `docs`, and lint.yml's prose
    # job runs only when `docs` is set.
    outputs = classes_of(["crates/slopvac/templates/slopvac.toml"])
    lint = JOBS["lint"]
    assert evaluate(lint["if"], outputs) is True
    docs = evaluate(lint["with"]["docs"], outputs)
    prose = load("lint.yml")["jobs"]["prose"]
    assert evaluate_expr(prose["if"], {"inputs.docs": docs}) is True


@pytest.mark.parametrize("path", ["docs/new-guide.md", "docs/design/x.md", "README.md"])
def test_any_markdown_change_routes_to_the_docs_class(path):
    # The prose job lints the whole `docs` tree, so a new doc must reach it.
    assert in_class("docs", path)


def test_the_generated_error_codes_file_routes_to_rust():
    # `slopvac-schemas check` regenerates the file from the message registry in the Rust job.
    assert in_class("rust", "docs/reference/error-codes.json")


def test_the_generated_rules_reference_routes_to_rust():
    # crates/slopvac/tests/reference.rs compares the committed file in the Rust job.
    assert in_class("rust", "docs/reference/rules.md")


def test_the_generated_codes_file_routes_to_rust_and_the_docs_site():
    # `slopvac-schemas check` regenerates the file in the Rust job, and the site reads it.
    path = "docs/reference/plugin-protocol-codes.json"
    assert in_class("rust", path)
    assert in_class("docs-site", path)


@pytest.mark.parametrize(
    "path",
    [
        "schemas/v3/tagger.schema.json",
        "schemas/v3/conformance/blocklist/invalid/cases.toml",
    ],
)
def test_schema_changes_route_to_rust(path):
    # Rust crates load the schema files and the corpus, so a schema-only change must run Rust CI.
    assert in_class("rust", path)


@pytest.mark.parametrize(
    "path",
    [
        "crates/slopvac-engine/tests/fixtures/x.json",
        "crates/slopvac-rules/tests/fixtures/x.json",
        "crates/slopvac-plugin-loader/core/categories/x.json",
    ],
)
def test_fixtures_read_by_contract_tests_run_the_full_suite(path):
    outputs = classes_of([path])
    assert "code" in outputs
    assert evaluate(JOBS["test"]["if"], outputs) is True


@pytest.mark.parametrize(
    "path", ["crates/slopvac/src/main.rs", "crates/slopvac-config/src/lib.rs"]
)
def test_a_cli_crate_change_alone_runs_the_full_suite(path):
    # The CLI crates hold behaviour that the Python suites drive through the binary.
    outputs = classes_of([path])
    assert "code" in outputs
    assert evaluate(JOBS["test"]["if"], outputs) is True


def test_a_download_script_change_runs_the_full_suite():
    # tests/test_ci_tool_downloads.py reads scripts/*.sh.
    outputs = classes_of(["scripts/install_release_archive.sh"])
    assert "code" in outputs
    assert evaluate(JOBS["test"]["if"], outputs) is True


@pytest.mark.parametrize(
    "path",
    [
        "crates/slopvac-report/src/lib.rs",
        "crates/slopvac-engine/src/lib.rs",
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
    ],
)
def test_a_change_to_the_binary_sources_runs_the_real_binary_suites(path):
    outputs = classes_of([path])
    assert {"code", "action"} <= outputs
    assert evaluate(JOBS["test"]["if"], outputs) is True
    assert evaluate(JOBS["action-contract"]["if"], outputs) is True


def test_a_change_to_the_action_alone_runs_its_contract_tests():
    # tests/test_action_v3.py reads action.yml, so the full suite must run.
    outputs = classes_of(["action.yml"])
    assert {"code", "action"} <= outputs
    assert evaluate(JOBS["test"]["if"], outputs) is True
    assert evaluate(JOBS["action-contract"]["if"], outputs) is True


@pytest.mark.parametrize("path", ["README.md", "docs/design/x.md"])
def test_prose_only_changes_skip_the_action_contract_job(path):
    assert evaluate(JOBS["action-contract"]["if"], classes_of([path])) is False


def test_the_pytest_job_builds_the_binary_before_it_runs_the_suites():
    steps = JOBS["test"]["steps"]
    build = next(s for s in steps if s["name"] == "Build the slopvac binary")
    assert build["run"] == "cargo build --locked -p slopvac"
    assert JOBS["test"]["env"]["SLOPVAC_BIN"].endswith("/target/debug/slopvac")
    names = [s["name"] for s in steps]
    assert names.index("Build the slopvac binary") < names.index(
        "Run every discovered pytest suite"
    )


def test_the_rust_job_allows_user_namespaces_before_the_tests_run():
    steps = JOBS["rust"]["steps"]
    names = [s["name"] for s in steps]
    step = steps[
        names.index("Allow unprivileged user namespaces for the network-sandbox test")
    ]
    assert names.index(step["name"]) < names.index("Test")
    assert step["if"] == "runner.os == 'Linux'"
    assert "kernel.apparmor_restrict_unprivileged_userns=0" in step["run"]
    assert "unshare --user --map-root-user --net true" in step["run"]


def run_namespace_step(tmp_path, *, fails_until_sudo: bool, always_fails: bool = False):
    """Run the namespace step's script with stub `unshare` and `sudo` first on PATH."""
    steps = JOBS["rust"]["steps"]
    step = next(s for s in steps if s.get("name", "").startswith("Allow unprivileged user"))
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    log = tmp_path / "log"
    remedied = tmp_path / "remedied"
    (bin_dir / "unshare").write_text(
        "#!/bin/sh\necho unshare >> \"$LOG\"\n"
        + ("exit 1\n" if always_fails else
           '[ -e "$REMEDIED" ] || ' + ("exit 1\n" if fails_until_sudo else "true\n"))
    )
    (bin_dir / "sudo").write_text(
        '#!/bin/sh\necho "sudo $*" >> "$LOG"\ntouch "$REMEDIED"\n'
    )
    for stub in bin_dir.iterdir():
        stub.chmod(0o755)
    env = {
        **os.environ,
        "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}",
        "LOG": str(log),
        "REMEDIED": str(remedied),
    }
    proc = subprocess.run(
        ["bash", "-e", "-c", step["run"]], env=env, capture_output=True, text=True, check=False
    )
    return proc, (log.read_text() if log.exists() else "")


def test_a_working_namespace_skips_the_sysctl(tmp_path):
    proc, log = run_namespace_step(tmp_path, fails_until_sudo=False)
    assert proc.returncode == 0, proc.stderr
    assert "sudo" not in log


def test_a_blocked_namespace_is_remedied_with_the_sysctl_then_proved(tmp_path):
    proc, log = run_namespace_step(tmp_path, fails_until_sudo=True)
    assert proc.returncode == 0, proc.stderr
    assert "sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0" in log
    assert log.rstrip().endswith("unshare")


def test_a_namespace_that_still_fails_after_the_remedy_fails_the_step(tmp_path):
    proc, log = run_namespace_step(tmp_path, fails_until_sudo=True, always_fails=True)
    assert proc.returncode != 0
    assert "sudo sysctl" in log


@pytest.mark.parametrize(
    ("job", "workflow"),
    [
        ("evals-ratchet", "evals-ratchet.yml"),
        ("docs-site", "docs-site.yml"),
        ("action-contract", "action-test.yml"),
    ],
)
def test_folded_job_calls_its_workflow_with_read_only_token(job, workflow):
    call = JOBS[job]
    assert call["uses"] == f"./.github/workflows/{workflow}"
    assert call["permissions"] == {"contents": "read"}


# --- workflow triggers and permissions ---------------------------------------


@pytest.mark.parametrize(
    "workflow", ["evals-ratchet.yml", "docs-site.yml", "action-test.yml"]
)
def test_folded_workflow_has_no_standalone_pr_or_push_trigger(workflow):
    triggers = load(workflow)["on"]
    assert "workflow_call" in triggers
    assert not {"pull_request", "pull_request_target", "push"} & set(triggers)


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


def test_docs_deploy_runs_on_pushes_to_main():
    assert load("docs-deploy.yml")["on"]["push"]["branches"] == ["main"]


def test_docs_deploy_never_runs_on_pull_requests():
    assert "pull_request" not in load("docs-deploy.yml")["on"]


# --- the Tests gate ---------------------------------------------------------

GATE = JOBS["ci-gate"]
PLAN_STEP = next(s for s in JOBS["changes"]["steps"] if s.get("id") == "plan")
FLAG_ENV = {
    "FORCE_ALL": "force_all",
    "CODE": "code",
    "PACKAGE": "package",
    "RUST": "rust",
    "FUZZ_LOCKS": "fuzz-locks",
    "ACTION": "action",
    "LINT": "lint",
    "DOCS": "docs",
    "EVALS": "evals",
    "DOCS_SITE": "docs-site",
    "DIAGRAM_ADAPTER": "diagram-adapter",
    "PLUGINS": "plugins",
    "A11Y": "a11y",
}
# The runner routers: every test.yml job that calls the shared select-runner workflow.
SELECT_WORKFLOW = SHARED + "select-runner.yml@"
SELECTORS = {
    name: job for name, job in JOBS.items() if job.get("uses", "").startswith(SELECT_WORKFLOW)
}
# The merge-group trust check: it routes merge groups, and the gate never needs it.
TRUST = "queue-trust"
# The gated jobs that run on every pull request and merge group, whatever the diff.
ALWAYS = {"changes", "quick-lint", "hooks", "supply-chain", "workflow-security", "secrets-scan"}


def run_gate(
    flags: set[str],
    results: dict[str, str],
    *,
    draft: bool = False,
    event: str = "pull_request",
    scope: tuple[str, str, str] = ("all", "--workspace", "--workspace"),
) -> subprocess.CompletedProcess:
    """The plan for `flags`, then ci-gate's verdict over `results` (absent: skipped).

    A plan that fails fails the `changes` job, which ci-gate reports as its planner's result.
    """
    env = {k: "true" if v in flags else "false" for k, v in FLAG_ENV.items()}
    env["EVENT_NAME"] = event
    env["RUST_SCOPE"], env["RUST_MODIFIED"], env["RUST_AFFECTED"] = scope
    with tempfile.TemporaryDirectory() as where:
        plan, printed = run_plan(env, Path(where))
    needs = {name: {"result": results.get(name, "skipped")} for name in GATE_NEEDS}
    if plan is None:
        needs["changes"] = {"result": "failure"}
    problems = verdict(needs, plan, draft=draft)
    stdout = printed + "".join(f"::error::{problem}\n" for problem in problems)
    return subprocess.CompletedProcess(["ci-gate"], 1 if problems else 0, stdout, "")


def ok(*names: str) -> dict[str, str]:
    return {name: "success" for name in (*ALWAYS, *names)}


def test_the_plan_step_passes_every_flag_and_the_scope():
    declared = set(FLAG_ENV) | {"EVENT_NAME", "RUST_SCOPE", "RUST_MODIFIED", "RUST_AFFECTED"}
    assert set(PLAN_STEP["env"]) == declared
    for key, output in FLAG_ENV.items():
        if key != "FORCE_ALL":
            assert PLAN_STEP["env"][key] == "${{ steps.filter.outputs." + output + " }}"
    assert PLAN_STEP["run"] == "python3 scripts/ci/ci_plan.py"
    assert JOBS["changes"]["outputs"]["plan"] == "${{ steps.plan.outputs.plan }}"


def test_ci_gate_reads_the_plan_of_the_changes_job():
    assert GATE["uses"].startswith(SHARED + "ci-gate.yml@")
    assert GATE["with"] == {
        "needs": "${{ toJSON(needs) }}",
        "plan": "${{ needs.changes.outputs.plan }}",
        "planner": "changes",
    }
    assert GATE["permissions"] == {}


WHOLE = {"RUST_SCOPE": "all", "RUST_MODIFIED": "--workspace", "RUST_AFFECTED": "--workspace"}


def test_the_plan_names_every_gated_job(tmp_path):
    plan, _ = run_plan({"EVENT_NAME": "pull_request", "FORCE_ALL": "true", **WHOLE}, tmp_path)
    assert set(plan) == set(GATE_NEEDS) - {"changes"}


def test_gate_needs_include_the_folded_jobs():
    assert {"evals-ratchet", "docs-site"} <= set(GATE_NEEDS)


@pytest.mark.parametrize(
    ("flags", "results"),
    [
        (set(), ok()),
        ({"evals"}, ok("evals-ratchet")),
        ({"docs-site"}, ok("docs-site")),
        ({"action"}, ok("action-contract")),
        ({"evals", "docs-site"}, ok("evals-ratchet", "docs-site")),
        ({"diagram-adapter"}, ok("diagram-adapter")),
        ({"plugins"}, ok("plugins")),
        ({"a11y"}, ok("a11y")),
        ({"fuzz-locks"}, ok("fuzz-locks")),
        ({"force_all"}, ok(*(set(GATE_NEEDS) - ALWAYS))),
    ],
)
def test_gate_accepts_runs_and_skips_matching_the_classification(flags, results):
    proc = run_gate(flags, results)
    assert proc.returncode == 0, proc.stdout + proc.stderr


@pytest.mark.parametrize(
    ("flags", "results", "message"),
    [
        ({"evals"}, ok(), "evals-ratchet: selected, result skipped"),
        ({"docs-site"}, ok(), "docs-site: selected, result skipped"),
        ({"action"}, ok(), "action-contract: selected, result skipped"),
        (set(), ok("action-contract"), "action-contract: not selected, result success"),
        ({"diagram-adapter"}, ok(), "diagram-adapter: selected, result skipped"),
        (set(), ok("diagram-adapter"), "diagram-adapter: not selected, result success"),
        (
            {"diagram-adapter"},
            {**ok(), "diagram-adapter": "failure"},
            "diagram-adapter: selected, result failure",
        ),
        (set(), ok("evals-ratchet"), "evals-ratchet: not selected, result success"),
        (set(), ok("docs-site"), "docs-site: not selected, result success"),
        ({"a11y"}, ok(), "a11y: selected, result skipped"),
        ({"fuzz-locks"}, ok(), "fuzz-locks: selected, result skipped"),
        (set(), ok("fuzz-locks"), "fuzz-locks: not selected, result success"),
        (set(), ok("a11y"), "a11y: not selected, result success"),
        ({"plugins"}, ok(), "plugins: selected, result skipped"),
        (set(), ok("plugins"), "plugins: not selected, result success"),
        ({"plugins"}, {**ok(), "plugins": "failure"}, "plugins: selected, result failure"),
        (
            {"evals"},
            {**ok(), "evals-ratchet": "failure"},
            "evals-ratchet: selected, result failure",
        ),
        (
            {"docs-site"},
            {**ok(), "docs-site": "cancelled"},
            "docs-site: selected, result cancelled",
        ),
        ({"evals"}, ok("evals-ratchet", "docs-site"), "docs-site: not selected"),
        (set(), {**ok(), "changes": "failure"}, "changes: failure"),
        (set(), {**ok(), "quick-lint": "skipped"}, "quick-lint: selected, result skipped"),
        (set(), {**ok(), "hooks": "failure"}, "hooks: selected, result failure"),
        (set(), {**ok(), "supply-chain": "failure"}, "supply-chain: selected, result failure"),
        (
            set(),
            {**ok(), "secrets-scan": "cancelled"},
            "secrets-scan: selected, result cancelled",
        ),
    ],
)
def test_gate_rejects_mismatches_failures_and_cancellations(flags, results, message):
    proc = run_gate(flags, results)
    assert proc.returncode == 1
    assert message in proc.stdout


@pytest.mark.parametrize("event", ["schedule", "workflow_dispatch"])
def test_the_shared_scans_run_in_nightly_yml_on_the_schedule_and_a_dispatch(event, tmp_path):
    plan, _ = run_plan({"EVENT_NAME": event, "FORCE_ALL": "true", **WHOLE}, tmp_path)
    scans = {"supply-chain", "workflow-security", "secrets-scan"}
    assert {job for job in scans if plan[job]} == set()
    for job in scans:
        assert not evaluate_expr(JOBS[job]["if"], {"github.event_name": event})
        assert evaluate_expr(JOBS[job]["if"], {"github.event_name": "merge_group"})
        assert evaluate_expr(JOBS[job]["if"], {"github.event_name": "pull_request"})
    nightly = load("nightly.yml")
    assert set(nightly["on"]) == {"schedule", "workflow_dispatch"}
    assert nightly["jobs"]["supply-chain"]["with"]["mode"] == "full"
    for job in ("supply-chain", "security", "secrets-scan", "codeql"):
        assert nightly["jobs"][job]["uses"].startswith(SHARED)


# --- runner selection ------------------------------------------------------

ROUTING = {name: JOBS[name] for name in (TRUST, "select-runner", "quick-lint")}
READY = {"github.event_name": "pull_request", "github.event.pull_request.draft": False}
EVENTS = ["pull_request", "merge_group", "push", "schedule", "workflow_dispatch"]
POOL = '["self-hosted","linux","x64","pool-x86"]'
POOL_LARGE = '["self-hosted","linux","x64","pool-x86-large"]'
REPOSITORY = "slopvac/slopvac"
# The repository variable that skips every router and names the pool labels directly.
FORCED = {"vars.POOL_FORCE": "true", "github.repository": REPOSITORY}
SAME_REPO_PR = {
    "github.event_name": "pull_request",
    "github.event.pull_request": {"number": 7},
    "github.event.pull_request.head.repo.full_name": REPOSITORY,
}
# Runs that select-runner keeps off the pool (its `untrusted` default). POOL_FORCE must
# leave them on the hosted fallback too.
UNTRUSTED = {
    "dependabot": {**SAME_REPO_PR, "github.actor": "dependabot[bot]"},
    "fork": {
        **SAME_REPO_PR,
        "github.event.pull_request.head.repo.full_name": "someone/slopvac",
    },
    "deleted-fork": {
        "github.event_name": "pull_request",
        "github.event.pull_request": {"number": 7},
    },
    # GitHub can send a fork pull request with an empty payload: no head to compare.
    "empty-payload": {"github.event_name": "pull_request"},
    "fork-review": {
        **SAME_REPO_PR,
        "github.event_name": "pull_request_review",
        "github.event.pull_request.head.repo.full_name": "someone/slopvac",
    },
    "pull_request_target": {**SAME_REPO_PR, "github.event_name": "pull_request_target"},
    # A merge group with a fork PR in it, and one whose trust check failed or was skipped.
    "fork-queue": {
        "github.event_name": "merge_group",
        "needs.queue-trust.outputs.trusted": "false",
    },
    "unchecked-queue": {"github.event_name": "merge_group"},
}
TRUSTED = {
    "same-repo-pr": SAME_REPO_PR,
    "queue": {
        "github.event_name": "merge_group",
        "needs.queue-trust.outputs.trusted": "true",
    },
    "nightly": {"github.event_name": "schedule"},
}


# Routing is best-effort: a failed or skipped selection leaves the gate's verdict to the
# jobs it routes.
@pytest.mark.parametrize("selector", sorted(SELECTORS))
@pytest.mark.parametrize("result", ["failure", "cancelled", "skipped"])
def test_gate_ignores_the_runner_selection_result(selector, result):
    proc = run_gate(set(), {**ok(), selector: result})
    assert proc.returncode == 0, proc.stdout + proc.stderr
    everything = ok(*(set(GATE_NEEDS) - ALWAYS))
    proc = run_gate({"force_all"}, {**everything, selector: result}, event="merge_group")
    assert proc.returncode == 0, proc.stdout + proc.stderr


@pytest.mark.parametrize("fail", [frozenset(), frozenset({"select-runner"})])
def test_quick_lint_runs_on_a_ready_pull_request_even_when_selection_failed(fail):
    assert "quick-lint" in run_jobs(ROUTING, READY, {}, fail=fail)


@pytest.mark.parametrize(
    "context",
    [
        {**READY, "github.event.pull_request.draft": True},
        {"github.event_name": "push"},
    ],
    ids=["draft", "push"],
)
def test_quick_lint_and_its_runner_selection_skip_a_draft_and_a_push(context):
    assert run_jobs(ROUTING, context, {}) == set()


@pytest.mark.parametrize(
    "event", ["pull_request", "merge_group", "schedule", "workflow_dispatch"]
)
def test_every_event_quick_lint_runs_on_goes_through_the_router(event):
    context = {**READY, "github.event_name": event}
    trust = {TRUST} if event in ("merge_group", "workflow_dispatch") else set()
    assert run_jobs(ROUTING, context, {}) == {"select-runner", "quick-lint", *trust}


def test_the_routers_are_the_listed_ones():
    assert set(SELECTORS) == {
        "select-runner",
        "select-rust-static",
        "select-rust-msrv",
        "select-rust-macos-check",
        "select-rust-x64",
        "select-rust-musl",
        "select-rust-musl-2",
        "select-test",
        "select-python",
        "select-docs",
    }


# One router per heavy job. The light classes keep one router per class.
HEAVY_SELECTORS = {
    "select-rust-static",
    "select-rust-msrv",
    "select-rust-macos-check",
    "select-rust-x64",
    "select-rust-musl",
    "select-rust-musl-2",
    "select-test",
}


def pool_of(selector: str) -> str:
    return POOL_LARGE if selector in HEAVY_SELECTORS else POOL


@pytest.mark.parametrize("selector", sorted(SELECTORS))
def test_every_router_calls_the_shared_selector_with_no_grant_and_the_app_key(selector):
    # The shared select-runner.yml runs its one job on ubuntu-latest for 5 minutes with
    # `permissions: {}`, sets continue-on-error on the select step and exports `runs-on`.
    job = SELECTORS[selector]
    assert job["uses"] == SELECT_WORKFLOW + "27d979ef9ecb8f83dadc5ff693a66b48b36ec86d"
    assert job["permissions"] == {}
    assert job["secrets"] == {"app-private-key": "${{ secrets.RUNNER_SELECT_APP_KEY }}"}
    heavy = selector in HEAVY_SELECTORS
    assert job["with"]["class"] == ("heavy" if heavy else "light")


@pytest.mark.parametrize("selector", sorted(SELECTORS))
def test_every_router_routes_automatically_on_every_event(selector):
    # No `force`: the merge queue routes like every other event, and POOL_FORCE skips the
    # router instead. Fork pull requests and Dependabot keep the action's default for
    # `untrusted`: the fallback.
    assert set(SELECTORS[selector]["with"]) == {"class", "min-idle"}


@pytest.mark.parametrize("selector", sorted(SELECTORS))
def test_every_router_asks_for_one_idle_runner(selector):
    assert SELECTORS[selector]["with"]["min-idle"] == "1"


# Each routed job, listed by hand: a job that gains or loses a router fails here.
ROUTED = {
    ("test.yml", "quick-lint"): {"select-runner"},
    ("test.yml", "rust-static"): {"select-rust-static"},
    ("test.yml", "rust-msrv"): {"select-rust-msrv"},
    ("test.yml", "rust-macos-check"): {"select-rust-macos-check"},
    ("test.yml", "rust"): {"select-rust-x64", "select-rust-musl", "select-rust-musl-2"},
    ("test.yml", "test"): {"select-test"},
    ("test.yml", "golden"): {"select-runner"},
    ("test.yml", "lint-package"): {"select-python"},
    ("test.yml", "hooks"): {"select-runner"},
    ("lint.yml", "lychee"): {"select-docs"},
    ("lint.yml", "prose"): {"select-docs"},
    ("markdown-audit.yml", "inventory-and-audit"): {"select-docs"},
}
# How the shared lint.yml (ci-workflows v1.2.0, .github/workflows/lint.yml:133) turns its
# `runs-on` input into the job's runner.
SHARED_RUNS_ON = (
    "${{ (startsWith(inputs.runs-on, '[') || startsWith(inputs.runs-on, '{') || "
    "startsWith(inputs.runs-on, '\"')) && fromJSON(inputs.runs-on) || inputs.runs-on }}"
)
# The router of each x64 Linux row of the Rust matrix, by (name, part). The other rows
# keep their hosted runner.
RUST_ROW_ROUTER = {
    ("linux-x64", None): "select-rust-x64",
    ("linux-x64-musl", None): "select-rust-musl",
    ("linux-x64-musl", "1"): "select-rust-musl",
    ("linux-x64-musl", "2"): "select-rust-musl-2",
}
NEEDS_OUTPUT = re.compile(r"needs\.([\w-]+)\.outputs\.runs-on")


class Routed(NamedTuple):
    routers: frozenset[str]
    caller: str  # the test.yml job that needs the routers
    key: str | None  # the reusable workflow input the caller sets, if any
    runs_on: str  # the routed job's own runs-on
    body: dict


def routed_jobs() -> dict[tuple[str, str], Routed]:
    """(workflow, job) -> its routing, for each routed job.

    A test.yml job is routed when its runs-on reads a router's output. A reusable
    workflow's job is routed when its runs-on reads the input that a test.yml caller
    sets from a router's output.
    """
    found = {}
    for name, job in JOBS.items():
        runs_on = " ".join(str(job.get("runs-on", "")).split())
        if routers := frozenset(NEEDS_OUTPUT.findall(runs_on)):
            found[("test.yml", name)] = Routed(routers, name, None, runs_on, job)
        for key, value in (job.get("with") or {}).items():
            if routers := frozenset(NEEDS_OUTPUT.findall(str(value))):
                if job["uses"].startswith(SHARED):
                    found[("test.yml", name)] = Routed(routers, name, key, SHARED_RUNS_ON, job)
                    continue
                workflow = Path(job["uses"]).name
                for job_id, body in load(workflow)["jobs"].items():
                    inner = " ".join(str(body.get("runs-on", "")).split())
                    if f"inputs.{key} " in inner:
                        routing = Routed(routers, name, key, inner, body)
                        found[(workflow, job_id)] = routing
    return found


ROUTED_JOBS_FOUND = routed_jobs()


def rows_of(where: tuple[str, str]) -> list[dict | None]:
    """The distinct matrix rows of a routed job; None for a job with one runner."""
    if where != ("test.yml", "rust"):
        return [None]
    every = [row for rows in RUST_ROWS.values() for row in rows]
    rows = {json.dumps(row, sort_keys=True) for row in every}
    return [json.loads(row) for row in sorted(rows)]


def router_of(where: tuple[str, str], row: dict | None) -> str | None:
    """The router a row takes its runner from; None for a row that stays hosted."""
    if row is None:
        (router,) = ROUTED[where]
        return router
    return RUST_ROW_ROUTER.get((row["name"], row.get("part")))


def resolve(
    where: tuple[str, str],
    outputs: Mapping[str, str | None],
    row: dict | None = None,
    context: dict | None = None,
) -> object:
    """The runner a routed job gets, as Actions resolves its real runs-on expression.

    `outputs` holds each router's runs-on output; a router left out was skipped and
    has none. A reusable workflow's job reads the input its test.yml caller sets.
    """
    routed = ROUTED_JOBS_FOUND[where]
    scope = dict(context or {})
    for router, output in outputs.items():
        if output is not None:
            scope[f"needs.{router}.outputs.runs-on"] = output
    for key, value in (row or {}).items():
        scope[f"matrix.{key}"] = value
    if routed.key is not None:
        passed = JOBS[routed.caller]["with"][routed.key]
        scope = {f"inputs.{routed.key}": render(passed, scope)}
    return expression_value(routed.runs_on, scope)


def os_of(row: dict | None) -> str:
    """The hosted runner a matrix row names for itself."""
    assert row is not None, "a job with one runner has no row of its own"
    return row["os"]


def hosted(where: tuple[str, str], row: dict | None) -> object:
    return "ubuntu-latest" if router_of(where, row) else os_of(row)


def fallback_of(selector: str) -> str:
    # The shared selector's fallback is ubuntu-latest unless the call sets `fallback` or
    # turns Blacksmith on; this public repository does neither.
    passed = SELECTORS[selector]["with"]
    return passed.get("fallback") or (
        "blacksmith" if passed.get("blacksmith") == "true" else "ubuntu-latest"
    )


def test_the_routed_jobs_are_the_listed_ones():
    found = {where: set(found.routers) for where, found in ROUTED_JOBS_FOUND.items()}
    assert found == ROUTED


@pytest.mark.parametrize("where", sorted(ROUTED))
def test_every_routed_job_needs_its_routers(where):
    routed = ROUTED_JOBS_FOUND[where]
    needs = JOBS[routed.caller]["needs"]
    assert routed.routers <= set([needs] if isinstance(needs, str) else needs)


@pytest.mark.parametrize("where", sorted(ROUTED))
def test_every_routed_job_falls_back_on_an_empty_output(where):
    for router in ROUTED[where]:
        assert fallback_of(router) == "ubuntu-latest"
    for row in rows_of(where):
        for output in ("", None):
            outputs = dict.fromkeys(ROUTED[where], output)
            assert resolve(where, outputs, row) == hosted(where, row)


@pytest.mark.parametrize("where", sorted(ROUTED))
def test_every_routed_job_takes_the_pool_from_its_own_router_only(where):
    # With per-job routers, a row that reads another router's output would take a pool
    # runner that router saw for its own job.
    for row in rows_of(where):
        for router in ROUTED[where]:
            outputs = {r: (pool_of(r) if r == router else "") for r in ROUTED[where]}
            mine = router_of(where, row) == router
            expected = json.loads(pool_of(router)) if mine else hosted(where, row)
            assert resolve(where, outputs, row) == expected, (row, router)


def test_every_x64_linux_rust_row_has_a_router():
    for row in rows_of(("test.yml", "rust")):
        routed = router_of(("test.yml", "rust"), row) is not None
        assert routed is (os_of(row) == "ubuntu-latest"), row


def test_a_comma_separated_label_output_does_not_resolve():
    with pytest.raises(json.JSONDecodeError):
        labels = "self-hosted, linux, x64, pool-x86"
        resolve(("test.yml", "quick-lint"), {"select-runner": labels})


@pytest.mark.parametrize(
    ("output", "expected"),
    [
        (None, "ubuntu-latest"),
        ("", "ubuntu-latest"),
        ('"ubuntu-latest"', "ubuntu-latest"),
        (POOL, ["self-hosted", "linux", "x64", "pool-x86"]),
    ],
    ids=["absent", "empty", "hosted", "self-hosted"],
)
def test_quick_lint_resolves_each_router_output_to_a_runner(output, expected):
    assert resolve(("test.yml", "quick-lint"), {"select-runner": output}) == expected


# A routed job that a gate requires must still run when its router failed or was
# skipped: its test.yml caller names `!cancelled()`, so it does not inherit the router's
# result.
@pytest.mark.parametrize("where", sorted(ROUTED))
@pytest.mark.parametrize("outcome", ["failure", "skipped"])
def test_every_routed_job_runs_when_its_router_fails_or_is_skipped(where, outcome):
    routed = ROUTED_JOBS_FOUND[where]
    assert "!cancelled()" in " ".join(str(JOBS[routed.caller]["if"]).split())
    jobs = {"changes": {}, TRUST: JOBS[TRUST], routed.caller: JOBS[routed.caller]}
    for router in routed.routers:
        jobs[router] = {"if": "false"} if outcome == "skipped" else SELECTORS[router]
    context = {"github.event_name": "schedule"}
    fail = routed.routers if outcome == "failure" else frozenset()
    ran = run_jobs(jobs, context, {"changes": {"force_all": "true"}}, fail=fail)
    assert routed.caller in ran


def test_a_ready_pull_request_runs_the_linux_x64_leg_while_the_musl_routers_skip():
    routers = ROUTED[("test.yml", "rust")]
    jobs = {"changes": {}, TRUST: JOBS[TRUST], "rust": JOBS["rust"]}
    jobs |= {r: SELECTORS[r] for r in routers}
    ran = run_jobs(jobs, READY, {"changes": {"force_all": "true"}})
    assert ran == {"changes", "rust", "select-rust-x64"}


@pytest.mark.parametrize("where", sorted(ROUTED))
def test_a_cancelled_run_skips_every_routed_job(where):
    routed = ROUTED_JOBS_FOUND[where]
    status = "cancelled"
    assert not evaluate_expr(
        str(JOBS[routed.caller]["if"]),
        {"github.event_name": "schedule", "needs.changes.outputs.force_all": "true"},
        status=status,
    )


# --- POOL_FORCE --------------------------------------------------------------


@pytest.mark.parametrize("event", EVENTS)
@pytest.mark.parametrize("selector", sorted(SELECTORS))
def test_pool_force_skips_every_router(selector, event):
    context = {**FORCED, "github.event_name": event}
    assert not evaluate_expr(SELECTORS[selector]["if"], context)


@pytest.mark.parametrize("trusted", sorted(TRUSTED))
@pytest.mark.parametrize("where", sorted(ROUTED))
def test_pool_force_sends_every_routed_job_to_its_pool(where, trusted):
    # Every router skipped, so no output: the job names its pool labels itself.
    context = {**FORCED, **TRUSTED[trusted]}
    for row in rows_of(where):
        router = router_of(where, row)
        expected = json.loads(pool_of(router)) if router else os_of(row)
        assert resolve(where, {}, row, context) == expected, row


@pytest.mark.parametrize("untrusted", sorted(UNTRUSTED))
@pytest.mark.parametrize("where", sorted(ROUTED))
def test_pool_force_leaves_an_untrusted_run_on_the_fallback(where, untrusted):
    context = {**FORCED, **UNTRUSTED[untrusted]}
    for row in rows_of(where):
        assert resolve(where, {}, row, context) == hosted(where, row), row


@pytest.mark.parametrize("event", ["pull_request", "merge_group", "schedule"])
@pytest.mark.parametrize("where", sorted(ROUTED))
def test_every_routed_job_still_runs_when_pool_force_skips_its_routers(where, event):
    routed = ROUTED_JOBS_FOUND[where]
    context = {**FORCED, **READY, "github.event_name": event}
    jobs = {"changes": {}, TRUST: JOBS[TRUST], routed.caller: JOBS[routed.caller]}
    jobs |= {router: SELECTORS[router] for router in routed.routers}
    ran = run_jobs(jobs, context, {"changes": {"force_all": "true"}})
    assert not ran & routed.routers
    caller_runs = evaluate(JOBS[routed.caller]["if"], {"force_all"}, event)
    assert (routed.caller in ran) is caller_runs


# --- manual dispatch -----------------------------------------------------------

# A maintainer can dispatch CI on any ref, and a branch can hold changes staged from a
# fork. Only a dispatch that queue-trust finds on the default branch may use the pool, in
# either routing mode.
DISPATCH = {"github.event_name": "workflow_dispatch"}


def routing_mode(mode: str, where: tuple[str, str]) -> tuple[dict, dict]:
    """The context and the router outputs of a run in `mode`.

    Automatic routing: every router saw an idle pool runner. POOL_FORCE: every router
    skipped, so none has an output.
    """
    if mode == "force":
        return dict(FORCED), {}
    return {}, {router: pool_of(router) for router in ROUTED[where]}


@pytest.mark.parametrize("mode", ["auto", "force"])
@pytest.mark.parametrize("where", sorted(ROUTED))
def test_a_dispatch_on_the_default_branch_may_use_the_pool(where, mode):
    context, outputs = routing_mode(mode, where)
    context |= {**DISPATCH, "needs.queue-trust.outputs.trusted": "true"}
    for row in rows_of(where):
        router = router_of(where, row)
        expected = json.loads(pool_of(router)) if router else os_of(row)
        assert resolve(where, outputs, row, context) == expected, row


# "false": another ref. "": the check failed. None: the check was skipped.
@pytest.mark.parametrize("trusted", ["false", "", None])
@pytest.mark.parametrize("mode", ["auto", "force"])
@pytest.mark.parametrize("where", sorted(ROUTED))
def test_a_dispatch_not_proven_on_the_default_branch_stays_hosted(where, mode, trusted):
    context, outputs = routing_mode(mode, where)
    context |= DISPATCH
    if trusted is not None:
        context["needs.queue-trust.outputs.trusted"] = trusted
    for row in rows_of(where):
        assert resolve(where, outputs, row, context) == hosted(where, row), row


# --- merge group trust ---------------------------------------------------------

QUEUE_TRUST = JOBS[TRUST]
_TRUST_FOUND = re.search(
    r"python3 - <<'PY'\n(.*?)\nPY\n", QUEUE_TRUST["steps"][0]["run"], re.DOTALL
)
assert _TRUST_FOUND, "the merge group trust step has no python3 heredoc"
TRUST_SCRIPT = _TRUST_FOUND.group(1)
HEAD_SHA = "56c0c0b78f013e0543f8f491a090b87f7a58cb39"
BASE_SHA = "000627e5db9e265cc44a4a47c130c342eed36d06"
QUEUE_REF = f"refs/heads/gh-readonly-queue/main/pr-1363-{BASE_SHA}"


def entry(position: int, number: int, fork: bool = False, oid: str = "0" * 40) -> dict:
    return {
        "position": position,
        "headCommit": {"oid": oid},
        "pullRequest": {"number": number, "isCrossRepository": fork},
    }


def queue_answer(*nodes: dict, more: bool = False) -> str:
    entries = {"pageInfo": {"hasNextPage": more}, "nodes": list(nodes)}
    return json.dumps({"data": {"repository": {"mergeQueue": {"entries": entries}}}})


def run_trust(
    tmp_path: Path,
    answer: str,
    *,
    exit_code: int = 0,
    head_ref: str = QUEUE_REF,
    event: str = "merge_group",
    ref: str = QUEUE_REF,
    default_branch: str = "main",
) -> tuple[str, str, list[str]]:
    """Run the trust step against a fake gh; return its output, its log and gh's args."""
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    gh = bin_dir / "gh"
    gh.write_text(
        '#!/bin/sh\nprintf "%s\\n" "$@" > "$FAKE_GH_ARGS"\n'
        'cat "$FAKE_GH_ANSWER"\nexit "$FAKE_GH_EXIT"\n'
    )
    gh.chmod(0o755)
    (tmp_path / "answer").write_text(answer)
    out = tmp_path / "output"
    out.touch()
    env = {
        "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}",
        "FAKE_GH_ARGS": str(tmp_path / "args"),
        "FAKE_GH_ANSWER": str(tmp_path / "answer"),
        "FAKE_GH_EXIT": str(exit_code),
        "GITHUB_OUTPUT": str(out),
        "GH_TOKEN": "unused",
        "EVENT_NAME": event,
        "REF": ref,
        "DEFAULT_BRANCH": default_branch,
        "REPO": REPOSITORY,
        "BASE_REF": "refs/heads/main",
        "HEAD_REF": head_ref,
        "HEAD_SHA": HEAD_SHA,
    }
    proc = subprocess.run(
        [sys.executable, "-c", TRUST_SCRIPT],
        env=env,
        capture_output=True,
        text=True,
        check=True,
    )
    args_file = tmp_path / "args"
    args = args_file.read_text().splitlines() if args_file.exists() else []
    return out.read_text(), proc.stdout, args


def test_the_trust_check_runs_hosted_with_a_read_only_token():
    assert QUEUE_TRUST["if"] == (
        "github.event_name == 'merge_group' || github.event_name == 'workflow_dispatch'"
    )
    assert QUEUE_TRUST["runs-on"] == "ubuntu-latest"
    assert QUEUE_TRUST["timeout-minutes"] == "5"
    assert QUEUE_TRUST["permissions"] == {"contents": "read", "pull-requests": "read"}
    assert QUEUE_TRUST["outputs"] == {"trusted": "${{ steps.trust.outputs.trusted }}"}
    # No checkout and no action: nothing from the queued tree runs in the check.
    (step,) = QUEUE_TRUST["steps"]
    assert "uses" not in step
    assert step["id"] == "trust"


@pytest.mark.parametrize("event", EVENTS)
def test_the_trust_check_runs_exactly_on_a_merge_group_and_a_dispatch(event):
    ran = run_jobs({TRUST: QUEUE_TRUST}, {"github.event_name": event}, {})
    checked = event in ("merge_group", "workflow_dispatch")
    assert ran == ({TRUST} if checked else set())


def test_a_dispatch_on_the_default_branch_is_trusted_without_a_query(tmp_path):
    output, log, args = run_trust(
        tmp_path, "unused", event="workflow_dispatch", ref="refs/heads/main"
    )
    assert output == "trusted=true\n", log
    assert args == []


@pytest.mark.parametrize(
    ("ref", "default_branch"),
    [
        ("refs/heads/staged-fork-change", "main"),
        # Git refs are case-sensitive; an Actions expression would match these.
        ("refs/heads/Main", "main"),
        ("refs/heads/MAIN", "main"),
        ("refs/heads/main-backport", "main"),
        ("refs/tags/v3.0.0", "main"),
        ("refs/tags/main", "main"),
        # A payload with no default branch fails closed.
        ("refs/heads/main", ""),
        ("refs/heads/", ""),
    ],
)
def test_a_dispatch_on_another_ref_stays_hosted(tmp_path, ref, default_branch):
    output, log, args = run_trust(
        tmp_path,
        "unused",
        event="workflow_dispatch",
        ref=ref,
        default_branch=default_branch,
    )
    assert output == "trusted=false\n", log
    assert args == []


@pytest.mark.parametrize("where", sorted(ROUTED))
def test_every_routed_job_needs_the_trust_check(where):
    needs = JOBS[ROUTED_JOBS_FOUND[where].caller]["needs"]
    assert TRUST in ([needs] if isinstance(needs, str) else needs)


@pytest.mark.parametrize("trusted", ["false", "", None])
@pytest.mark.parametrize("where", sorted(ROUTED))
def test_an_untrusted_merge_group_ignores_its_routers(where, trusted):
    # Automatic routing: a router that saw an idle pool runner does not send a group with a
    # fork PR in it, or a group whose check failed, to the pool.
    context = {"github.event_name": "merge_group"}
    if trusted is not None:
        context["needs.queue-trust.outputs.trusted"] = trusted
    for row in rows_of(where):
        outputs = {router: pool_of(router) for router in ROUTED[where]}
        assert resolve(where, outputs, row, context) == hosted(where, row), row


@pytest.mark.parametrize("where", sorted(ROUTED))
def test_a_trusted_merge_group_takes_the_pool_its_routers_picked(where):
    context = {
        "github.event_name": "merge_group",
        "needs.queue-trust.outputs.trusted": "true",
    }
    for row in rows_of(where):
        outputs = {router: pool_of(router) for router in ROUTED[where]}
        router = router_of(where, row)
        expected = json.loads(pool_of(router)) if router else os_of(row)
        assert resolve(where, outputs, row, context) == expected, row


@pytest.mark.parametrize("where", sorted(ROUTED))
def test_pool_force_leaves_a_merge_group_with_a_fork_pr_on_the_fallback(where):
    context = {
        **FORCED,
        "github.event_name": "merge_group",
        "needs.queue-trust.outputs.trusted": "false",
    }
    for row in rows_of(where):
        assert resolve(where, {}, row, context) == hosted(where, row), row


@pytest.mark.parametrize(
    "nodes",
    [
        [entry(1, 1363, oid=HEAD_SHA)],
        [entry(1, 1360), entry(2, 1363, oid=HEAD_SHA)],
        # A fork PR queued behind the group is not in it.
        [entry(1, 1363, oid=HEAD_SHA), entry(2, 1370, fork=True)],
    ],
    ids=["alone", "behind-same-repo", "fork-behind"],
)
def test_an_all_same_repository_group_may_use_the_pool(tmp_path, nodes):
    output, log, args = run_trust(tmp_path, queue_answer(*nodes))
    assert output == "trusted=true\n", log
    assert args[:2] == ["api", "graphql"]
    assert {"owner=slopvac", "name=slopvac", "branch=main"} <= set(args)


@pytest.mark.parametrize(
    "answer",
    [
        # A fork PR ahead of this one, and the group's own PR from a fork.
        queue_answer(entry(1, 1360, fork=True), entry(2, 1363, oid=HEAD_SHA)),
        queue_answer(entry(1, 1363, fork=True, oid=HEAD_SHA)),
        # The flag missing or null, as a partial GraphQL answer gives it.
        queue_answer(
            {
                "position": 1,
                "headCommit": {"oid": HEAD_SHA},
                "pullRequest": {"number": 1363},
            }
        ),
        queue_answer({**entry(1, 1363, oid=HEAD_SHA), "pullRequest": None}),
        # No entry for this group: the PR at another head, or another PR at this head.
        queue_answer(entry(1, 1363)),
        queue_answer(entry(1, 1364, oid=HEAD_SHA)),
        queue_answer(),
        # Two entries match, or one entry has no position.
        queue_answer(entry(1, 1363, oid=HEAD_SHA), entry(2, 1363, oid=HEAD_SHA)),
        queue_answer({**entry(1, 1360), "position": None}, entry(2, 1363, oid=HEAD_SHA)),
        # A queue longer than one page.
        queue_answer(entry(1, 1363, oid=HEAD_SHA), more=True),
        # No merge queue, a GraphQL error, and output that is not JSON.
        json.dumps({"data": {"repository": {"mergeQueue": None}}}),
        json.dumps({"errors": [{"message": "Resource not accessible by integration"}]}),
        "not json",
    ],
    ids=[
        "fork-ahead",
        "fork-self",
        "flag-missing",
        "pull-request-null",
        "other-head",
        "other-pr",
        "empty-queue",
        "ambiguous",
        "no-position",
        "second-page",
        "no-queue",
        "graphql-error",
        "not-json",
    ],
)
def test_a_group_that_is_not_proven_same_repository_stays_hosted(tmp_path, answer):
    output, log, _ = run_trust(tmp_path, answer)
    assert output == "trusted=false\n", log
    assert "::notice::the run takes the hosted runners" in log


def test_a_failed_queue_query_keeps_the_group_hosted(tmp_path):
    answer = queue_answer(entry(1, 1363, oid=HEAD_SHA))
    output, log, _ = run_trust(tmp_path, answer, exit_code=1)
    assert output == "trusted=false\n", log
    assert "query failed" in log


@pytest.mark.parametrize(
    "head_ref",
    [
        "refs/heads/main",
        f"refs/heads/gh-readonly-queue/release/pr-1363-{BASE_SHA}",
        "refs/heads/gh-readonly-queue/main/pr-1363-short",
        "",
    ],
)
def test_a_ref_that_is_not_this_queue_keeps_the_group_hosted(tmp_path, head_ref):
    answer = queue_answer(entry(1, 1363, oid=HEAD_SHA))
    output, log, args = run_trust(tmp_path, answer, head_ref=head_ref)
    assert output == "trusted=false\n", log
    assert args == []  # no query without a well-formed queue ref


def python_legs(event: str) -> int:
    axis = JOBS["lint-package"]["strategy"]["matrix"]["python"]
    lists = [json.loads(t) for t in re.findall(r"'(\[.*?\])'", axis, re.DOTALL)]
    by_event = {"pull_request": lists[0], "merge_group": lists[1]}
    return len(by_event.get(event, lists[2]))


def legs(where: tuple[str, str], router: str, event: str) -> int:
    """The jobs that `where` sends through `router` on `event`, matrix legs included."""
    if where == ("test.yml", "lint-package"):
        return python_legs(event)
    if where == ("test.yml", "rust"):
        rows = RUST_ROWS[event if event in RUST_ROWS else "schedule"]
        return sum(router_of(where, row) == router for row in rows)
    matrix = (ROUTED_JOBS_FOUND[where].body.get("strategy") or {}).get("matrix") or {}
    return len(matrix["language"]) if "language" in matrix else 1


def consumer_runs(where: tuple[str, str], event: str) -> bool:
    """Whether the job runs on `event` when every path class matched."""
    routed = ROUTED_JOBS_FOUND[where]
    if not evaluate(JOBS[routed.caller]["if"], {"force_all"}, event):
        return False
    if where[0] == "test.yml" or "if" not in routed.body:
        return True
    triggers = load(where[0])["on"]["workflow_call"]["inputs"]
    context = {"github.event_name": event, **{f"inputs.{k}": True for k in triggers}}
    return evaluate_expr(routed.body["if"], context)


def class_size(selector: str, event: str) -> int:
    return sum(
        legs(where, selector, event)
        for where, routers in ROUTED.items()
        if selector in routers and consumer_runs(where, event)
    )


@pytest.mark.parametrize("event", EVENTS)
@pytest.mark.parametrize("selector", sorted(HEAVY_SELECTORS))
def test_every_heavy_router_routes_at_most_one_job(selector, event):
    # min-idle 1 sees one idle runner, so a heavy router sends one job to it.
    assert class_size(selector, event) <= 1


@pytest.mark.parametrize("event", EVENTS)
@pytest.mark.parametrize("selector", sorted(SELECTORS))
def test_every_router_runs_exactly_on_the_events_its_class_runs_on(selector, event):
    context = {"github.event_name": event}
    runs = evaluate_expr(SELECTORS[selector]["if"], context)
    assert runs is (class_size(selector, event) > 0)


def test_the_merge_queue_routes_every_class():
    routed = {s for s in SELECTORS if class_size(s, "merge_group") > 0}
    assert routed == set(SELECTORS)


def test_only_the_x64_linux_rust_legs_are_routed_to_the_heavy_pool():
    # Every Linux leg runs the network-sandbox test, which needs `unshare --user
    # --map-root-user --net`; a heavy pool container allows it. The arm64 and macOS legs
    # are not x64 Linux and keep their hosted runner.
    where = ("test.yml", "rust")
    outputs = dict.fromkeys(ROUTED[where], POOL_LARGE)
    for row in rows_of(where):
        expected = json.loads(POOL_LARGE) if os_of(row) == "ubuntu-latest" else os_of(row)
        assert resolve(where, outputs, row) == expected, row
    assert "unshare --user --map-root-user --net true" in " ".join(
        step.get("run", "") for step in JOBS["rust"]["steps"]
    )


ROOT_SKIP = re.compile(r"geteuid\(\)\s*==\s*0|getuid\(\)\s*==\s*0|skipif\([^)]*\broot\b")
# The test directories each Python-class job runs through pytest.
PYTEST_DIRS = {
    "test": ["tests", "packages/*/tests"],
    "lint-package": ["packages/slopvac-lint/tests"],
}


def root_skipping_tests(patterns: list[str]) -> set[str]:
    found = set()
    for pattern in patterns:
        for directory in ROOT.glob(pattern):
            for path in directory.rglob("*.py"):
                if path != Path(__file__).resolve() and ROOT_SKIP.search(path.read_text()):
                    found.add(str(path.relative_to(ROOT)))
    return found


def test_the_root_skip_scan_finds_the_known_permission_tests():
    found = root_skipping_tests(PYTEST_DIRS["test"])
    assert {"tests/test_prime_prose_gate.py", "tests/test_tree_snapshot.py"} <= found


@pytest.mark.parametrize("job", sorted(PYTEST_DIRS))
def test_every_pytest_job_is_routed_to_the_pool(job):
    # The pool image runs jobs as the non-root `runner` user, so tests guarded by
    # geteuid() == 0 run there instead of skipping. Routed is best-effort: a hosted
    # fallback runs them as the hosted non-root user too.
    runs_on = " ".join(str(JOBS[job]["runs-on"]).split())
    assert NEEDS_OUTPUT.search(runs_on)


def test_the_full_suite_fails_when_it_runs_as_root():
    # The permission-refusal tests skip under root, and a skip passes. The guard must come
    # before pytest, run on the same events, and reject uid 0.
    steps = JOBS["test"]["steps"]
    names = [step.get("name") for step in steps]
    guard = steps[names.index("Check that the job does not run as root")]
    pytest_step = steps[names.index("Run every discovered pytest suite")]
    assert names.index(guard["name"]) < names.index(pytest_step["name"])
    assert guard["if"] == pytest_step["if"]
    assert 'test "$(id -u)" -ne 0' in guard["run"]


def test_the_full_suite_has_its_own_heavy_class():
    assert ROUTED[("test.yml", "test")] == {"select-test"}
    passed = SELECTORS["select-test"]["with"]
    assert passed == {"class": "heavy", "min-idle": "1"}


def test_the_rust_routers_ask_for_the_heavy_pool():
    checks = {"select-rust-static", "select-rust-msrv", "select-rust-macos-check"}
    for selector in ROUTED[("test.yml", "rust")] | checks:
        assert SELECTORS[selector]["with"]["class"] == "heavy"


def test_the_golden_check_shares_the_light_class_with_quick_lint():
    # Both are light checks on every event but a push, so one router serves them.
    assert ROUTED[("test.yml", "golden")] == {"select-runner"}
    assert ROUTED[("test.yml", "quick-lint")] == {"select-runner"}


# --- draft pull requests ----------------------------------------------------


@pytest.mark.parametrize(
    ("flags", "results"),
    [
        # What a draft run produces: every routed job skipped.
        (set(), {}),
        # Even a run where every suite succeeded is not a pass for a draft.
        ({"force_all"}, ok(*(set(GATE_NEEDS) - ALWAYS))),
    ],
    ids=["skipped", "all-green"],
)
def test_gate_fails_a_draft(flags, results):
    proc = run_gate(flags, results, draft=True)
    assert proc.returncode == 1
    assert "draft PR: CI did not run" in proc.stdout


# A skipped job reports success to branch protection, so the required checks
# must run on a draft to fail it. Only a push to main skips them: no branch
# protection applies there, and the queue run already passed the gates.
REQUIRED = {"gate": "Tests gate", "lint-gate-compat": "gate", "security-gate-compat": "security-gate"}


@pytest.mark.parametrize("job", sorted(REQUIRED))
def test_required_checks_are_never_skipped(job):
    assert JOBS[job]["if"] == "always() && github.event_name != 'push'"
    assert JOBS["ci-gate"]["if"] == "${{ always() && github.event_name != 'push' }}"


@pytest.mark.parametrize(("job", "context"), sorted(REQUIRED.items()))
def test_each_required_context_mirrors_ci_gate(job, context):
    # The main ruleset requires these three names; each one only mirrors ci-gate.
    assert JOBS[job]["name"] == context
    assert JOBS[job]["needs"] == "ci-gate"
    assert JOBS[job]["steps"][0]["env"] == {"RESULT": "${{ needs.ci-gate.result }}"}


@pytest.mark.parametrize(
    ("result", "code"), [("success", 0), ("failure", 1), ("skipped", 1), ("cancelled", 1)]
)
@pytest.mark.parametrize("job", sorted(REQUIRED))
def test_compat_checks_pass_only_when_the_gate_passed(job, result, code):
    step = JOBS[job]["steps"][0]
    proc = subprocess.run(
        ["bash", "-c", step["run"]], env={**os.environ, "RESULT": result}, check=False
    )
    assert proc.returncode == code


# --- full suite on the queue and main ---------------------------------------

FORCE_STEP = next(s for s in JOBS["changes"]["steps"] if s.get("id") == "force")
ROUTED_JOBS = sorted(set(GATE_NEEDS) - ALWAYS - {"changes"})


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


def test_changes_job_exposes_the_forced_flag_not_the_raw_routing_filter():
    assert JOBS["changes"]["outputs"]["force_all"] == (
        "${{ steps.force.outputs.force_all }}"
    )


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


@pytest.mark.parametrize("job", ROUTED_JOBS)
def test_every_routed_job_runs_on_the_queue_with_no_class_matched(job, tmp_path):
    forced = force_all_for("merge_group", False, tmp_path) == "force_all=true"
    outputs = {"force_all"} if forced else set()
    assert evaluate(JOBS[job]["if"], outputs, "merge_group") is True


# These jobs warm a cache that only main saves; the merge-group run already tested the
# same tree, and the nightly run scans main, so every other routed job skips on push.
PUSH_JOBS = {
    "test",
    "rust-static",
    "rust",
    "rust-msrv",
    "rust-macos-check",
    "action-contract",
    "docs-site",
}


@pytest.mark.parametrize("job", ROUTED_JOBS)
def test_main_push_runs_only_the_cache_warming_jobs(job, tmp_path):
    forced = force_all_for("push", False, tmp_path) == "force_all=true"
    outputs = {"force_all"} if forced else set()
    assert evaluate(JOBS[job]["if"], outputs, "push") is (job in PUSH_JOBS)


SUITE_COMMAND = re.compile(r"\bpytest\b|\bcargo (?:nextest run|test)\b")


def matrix_rows(job: str) -> dict[str, list[dict]]:
    """The rows of each event's `include` list, in the order the expression gives them."""
    include = JOBS[job]["strategy"]["matrix"]["include"]
    lists = [json.loads(text) for text in re.findall(r"'(\[.*?\])'", include, re.DOTALL)]
    assert len(lists) == 4, include
    events = ["pull_request", "merge_group", "push", "schedule"]
    return dict(zip(events, lists, strict=True))


RUST_ROWS = matrix_rows("rust")
# One name per row, so a split leg appears once per partition.
RUST_LEGS = {event: [row["name"] for row in rows] for event, rows in RUST_ROWS.items()}
# Distinct leg names, for checks that do not depend on the partition.
PUSH_LEGS = RUST_LEGS["push"]


def test_the_rust_matrix_has_the_legs_each_event_is_meant_to_test():
    # Listed by hand: a dropped leg must fail here, not silently shrink the matrix.
    assert RUST_LEGS == {
        "pull_request": ["linux-x64"],
        "merge_group": [
            "linux-x64",
            "linux-arm64",
            "linux-x64-musl",
            "linux-x64-musl",
            "linux-arm64-musl",
            "macos-x64",
            "macos-x64",
        ],
        "schedule": [
            "linux-x64",
            "linux-arm64",
            "linux-x64-musl",
            "linux-x64-musl",
            "linux-arm64-musl",
            "macos-arm64",
            "macos-x64",
            "macos-x64",
        ],
        # A push builds each platform once: no partitions.
        "push": [
            "linux-x64",
            "linux-arm64",
            "linux-x64-musl",
            "linux-arm64-musl",
            "macos-x64",
        ],
    }
    assert all("part" not in row for row in RUST_ROWS["push"])
    assert all("part" not in row for row in RUST_ROWS["pull_request"])
    for event in ("merge_group", "schedule"):
        parts = [
            (row["name"], row["part"], row["parts"])
            for row in RUST_ROWS[event]
            if "part" in row
        ]
        assert parts == [
            ("linux-x64-musl", "1", "2"),
            ("linux-x64-musl", "2", "2"),
            ("macos-x64", "1", "2"),
            ("macos-x64", "2", "2"),
        ]


def steps_of(job: str) -> list[tuple[str, str, dict]]:
    """(workflow, job id, step) for the job, following a `uses: ./.github/workflows/x.yml` call."""
    uses = JOBS[job].get("uses", "")
    if not uses:
        return [("test.yml", job, step) for step in JOBS[job]["steps"]]
    name = Path(uses).name
    return [
        (name, job_id, step)
        for job_id, body in load(name)["jobs"].items()
        for step in body.get("steps", [])
    ]


def step_runs_on(
    step: dict, event: str, leg: str | None = None, row: dict | None = None
) -> bool:
    return evaluate(step["if"], set(), event, leg, row) if "if" in step else True


def discovered_suites() -> list[tuple[str, str, dict]]:
    return [
        (workflow, job_id, step)
        for job in sorted(PUSH_JOBS)
        for workflow, job_id, step in steps_of(job)
        if SUITE_COMMAND.search(step.get("run", "")) and "--no-run" not in step["run"]
    ]


def rust_rows(event: str, job_id: str) -> list[dict | None]:
    return list(RUST_ROWS[event]) if job_id == "rust" else [None]


def running_suites(event: str) -> list[tuple[str, str, str, str | None, str | None]]:
    """(workflow, job id, step name, leg, partition) of each suite step that runs.

    Each matrix row is evaluated on its own, with its `part` and `parts`. A list, so a
    step that appears twice shows up twice.
    """
    return [
        (
            workflow,
            job_id,
            step["name"],
            row["name"] if row else None,
            row.get("part") if row else None,
        )
        for workflow, job_id, step in discovered_suites()
        for row in rust_rows(event, job_id)
        if step_runs_on(step, event, row["name"] if row else None, row)
    ]


# Every suite a pull request and the queue must run, listed by hand. Deleting a suite
# step, or adding one that is not listed here, fails the inventory test.
REQUIRED_SUITES = {
    ("test.yml", "test", "Run every discovered pytest suite"),
    ("test.yml", "rust", "Test"),
    ("test.yml", "rust", "Doctests"),
    ("test.yml", "rust-static", "No-hand-json checker tests"),
    ("test.yml", "rust-static", "User-text-literal coverage tests"),
    ("docs-site.yml", "build", "Test the generator"),
}


def test_the_jobs_that_run_on_push_hold_exactly_the_listed_suites():
    found = [(w, j, step["name"]) for w, j, step in discovered_suites()]
    assert len(found) == len(REQUIRED_SUITES)
    assert set(found) == REQUIRED_SUITES


@pytest.mark.parametrize("event", ["pull_request", "merge_group", "schedule"])
def test_every_suite_step_runs_on_a_pull_request_the_queue_and_nightly(event):
    expected = {
        (workflow, job_id, name, row and row["name"], row and row.get("part"))
        for workflow, job_id, name in REQUIRED_SUITES
        for row in rust_rows(event, job_id)
        # Doctests are not partitioned, so only the first partition of a split leg runs them.
        if not (name == "Doctests" and row and row.get("part") not in (None, "1"))
    }
    running = running_suites(event)
    assert len(running) == len(expected)
    assert set(running) == expected


@pytest.mark.parametrize("event", ["merge_group", "schedule"])
def test_doctests_run_on_partition_one_only_and_tests_on_every_partition(event):
    running = running_suites(event)
    for leg in ("linux-x64-musl", "macos-x64"):
        doctests = [r[4] for r in running if r[2] == "Doctests" and r[3] == leg]
        tests = [r[4] for r in running if r[2] == "Test" and r[3] == leg]
        assert doctests == ["1"]
        assert tests == ["1", "2"]
    for leg in ("linux-x64", "linux-arm64", "linux-arm64-musl"):
        assert [r[4] for r in running if r[2] == "Doctests" and r[3] == leg] == [None]


def test_a_push_to_main_runs_no_suite():
    # The merge-group run tested the tree, and the nightly run tests macos-arm64.
    assert running_suites("push") == []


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


def warm_up_step(job: str, name: str) -> dict:
    (step,) = [step for _, _, step in steps_of(job) if step["name"] == name]
    return step


@pytest.mark.parametrize("leg", PUSH_LEGS)
def test_a_push_to_main_compiles_the_rust_tests_on_every_leg_that_does_not_run_them(
    leg,
):
    step = warm_up_step("rust", "Build the tests")
    assert step_runs_on(step, "push", leg) is True


@pytest.mark.parametrize(
    ("job", "step_name"),
    [("test", "Build the slopvac binary"), ("docs-site", "Build the site")],
)
def test_a_push_to_main_keeps_the_other_cache_warming_builds(job, step_name):
    assert step_runs_on(warm_up_step(job, step_name), "push") is True


@pytest.mark.parametrize(
    "event", ["merge_group", "push", "schedule", "workflow_dispatch"]
)
def test_gate_expects_every_suite_to_succeed_on_the_queue_and_main(event, tmp_path):
    forced = force_all_for(event, False, tmp_path) == "force_all=true"
    flags = {"force_all"} if forced else set()
    everything = ok(*(set(GATE_NEEDS) - ALWAYS))
    assert run_gate(flags, everything).returncode == 0
    skipped = {**everything, "test": "skipped"}
    assert run_gate(flags, skipped).returncode == 1


# --- Rust scope in the plan -------------------------------------------

SCOPED = ("scoped", "-p slopvac-fs", "-p slopvac -p slopvac-fs")
RUST_RUN = ok("rust-static", "rust", "rust-msrv", "rust-macos-check")


@pytest.mark.parametrize(
    ("flags", "event", "scope"),
    [
        ({"rust"}, "pull_request", SCOPED),
        ({"rust"}, "pull_request", ("all", "--workspace", "--workspace")),
        ({"rust", "force_all"}, "merge_group", ("all", "--workspace", "--workspace")),
        ({"rust", "force_all"}, "push", ("all", "--workspace", "--workspace")),
    ],
)
def test_gate_accepts_the_scopes_each_event_may_use(flags, event, scope):
    results = RUST_RUN if flags == {"rust"} else ok(*(set(GATE_NEEDS) - ALWAYS))
    proc = run_gate(flags, results, event=event, scope=scope)
    assert proc.returncode == 0, proc.stdout + proc.stderr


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
def test_gate_fails_a_scope_that_narrows_what_must_run_in_full(
    flags, event, scope, message
):
    results = RUST_RUN if flags == {"rust"} else ok(*(set(GATE_NEEDS) - ALWAYS))
    proc = run_gate(flags, results, event=event, scope=scope)
    assert proc.returncode == 1
    assert message in proc.stdout


# --- the Rust jobs take their scope from the changes job ---------------------


def step_runs(job: str) -> str:
    return "\n".join(s.get("run", "") for s in JOBS[job]["steps"])


@pytest.mark.parametrize(
    ("job", "variable", "output"),
    [
        ("rust-static", "RUST_MODIFIED", "rust_modified"),
        ("rust", "RUST_AFFECTED", "rust_affected"),
    ],
)
def test_rust_jobs_read_their_scope_from_the_changes_job(job, variable, output):
    assert JOBS[job]["env"][variable] == f"${{{{ needs.changes.outputs.{output} }}}}"
    assert f"${variable}" in step_runs(job)


# --- inputs the Rust crates embed or read from outside crates/ ----------------

INCLUDE = re.compile(
    r"include_(?:str|bytes)!\(\s*"
    r'(?:"(?P<plain>[^"]+)"'
    r'|concat!\(\s*env!\("CARGO_MANIFEST_DIR"\)\s*,\s*"(?P<tail>[^"]+)"\s*,?\s*\))',
)
PARENT_LITERAL = re.compile(r'"(?P<path>(?:\.\./)+[\w./-]+)"')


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


def embedded_inputs() -> set[str]:
    """Repository paths outside crates/ that a crate source embeds or reads.

    `include_str!`/`include_bytes!` resolve against the including file. Other
    `../` literals (manifest-dir reads in tests and build scripts) resolve
    against the crate directory.
    """
    found: set[str] = set()
    for source in crate_sources():
        text = source.read_text(encoding="utf-8")
        resolved: list[Path] = []
        for match in INCLUDE.finditer(text):
            if match["plain"]:
                resolved.append(source.parent / match["plain"])
            else:
                resolved.append(crate_of(source) / match["tail"].lstrip("/"))
        resolved += [crate_of(source) / m["path"] for m in PARENT_LITERAL.finditer(text)]
        for path in resolved:
            normal = Path(os.path.normpath(path))
            if (
                normal == ROOT
                or not normal.exists()
                or normal.is_relative_to(ROOT / "crates")
            ):
                continue
            found.add(normal.relative_to(ROOT).as_posix())
    return found


def covered(patterns: list[str], path: str) -> bool:
    # A directory is covered when a file inside it is.
    probe = f"{path}/x" if (ROOT / path).is_dir() else path
    return any(glob_to_regex(p).match(probe) for p in patterns)


def test_the_scan_finds_the_known_embedded_inputs():
    # Guards the scanner itself: a broken regex would make the routing tests vacuous.
    assert {
        "keys/slopvac-release.pub",
        "docs/contract/compat/profiles/legacy-strict.toml",
        "packages/slopvac-lint/examples/blocklist.toml",
        "tests/fixtures/workflow-escape-vectors.json",
        "docs/site.toml",
        "docs/reference/error-codes.lock",
        "Cargo.lock",
    } <= embedded_inputs()


@pytest.mark.parametrize("path", sorted(embedded_inputs()))
def test_every_input_a_crate_embeds_routes_to_rust(path):
    assert covered(CLASSES["rust"], path)


# The root manifest and lockfile are scoped by cargo-delta itself, by design.
SCOPED_BY_DELTA = {"Cargo.toml", "Cargo.lock"}


@pytest.mark.parametrize("path", sorted(embedded_inputs() - SCOPED_BY_DELTA))
def test_every_input_a_crate_embeds_trips_a_cargo_delta_wire(path):
    wires = tomllib.loads((ROOT / ".github" / "cargo-delta.toml").read_text())[
        "trip_wire_patterns"
    ]
    # cargo-delta follows include macros inside crates only, so outside paths need a wire.
    assert covered(wires, path)


@pytest.mark.parametrize(
    "path",
    [
        ".cargo/config.toml",
        "docs/contract/compat/dispositions.toml",
        "docs/contract/compat/removed-rules.toml",
        "packages/slopvac-lint/src/slopvac/rules/prose-craft.yaml",
        "packages/slopvac-lint/tests/fixtures/regression/issues/x.md",
        "docs/reference/cli.md",
        "docs/migrate-2-to-3.md",
        "docs/model-recommendations.md",
        "packages/slopvac-plugin/pyproject.toml",
        "scripts/revocation_list.py",
        "tests/golden/v3/inputs.toml",
        "evals/corpus/x.md",
        ".github/ISSUE_TEMPLATE/bug.yml",
    ],
)
def test_files_the_crate_tests_read_by_path_route_to_rust(path):
    # Reads built from CARGO_MANIFEST_DIR or a repository root are not include macros.
    assert in_class("rust", path)


def test_a_change_to_the_generated_rules_reference_alone_runs_its_drift_check():
    # The Markdown audit no longer runs `slopvac reference --check`, so the 2.x package job
    # is the only check that the committed reference matches the rules.
    path = "packages/slopvac-lint/docs/rules.md"
    outputs = classes_of([path])
    assert "package" in outputs
    assert evaluate(JOBS["lint-package"]["if"], outputs) is True
    commands = [step.get("run", "") for step in JOBS["lint-package"]["steps"]]
    assert any("slopvac reference --write" in c and "--check" in c for c in commands)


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


def runs_whole_pytest_suite(step: dict) -> bool:
    return any(w == ["python3", "-m", "pytest"] for w in commands(step.get("run", "")))


def gate_location() -> tuple[str, dict]:
    """The test.yml job that calls the job whose steps run the gate script, and that job."""
    for name, job in JOBS.items():
        uses = job.get("uses", "")
        if not uses.startswith("./.github/workflows/"):
            continue
        for called in load(uses.rsplit("/", 1)[1])["jobs"].values():
            if any(runs_script(s) for s in called.get("steps", [])):
                return name, called
    pytest.fail(f"no workflow called from test.yml runs {PRIME_GATE_SCRIPT}")


@pytest.mark.parametrize(
    "path",
    [
        # The topics and the messages they render.
        "crates/slopvac-agents/topics/review.md.j2",
        "crates/slopvac-agents/topics/write.md.j2",
        "crates/slopvac-agents/src/messages.rs",
        "crates/slopvac-agents/data/model-evals.json",
        # The command list of the base topic comes from the CLI crate.
        "crates/slopvac/src/owners.rs",
        # The config that `prime` reads, and the schemas that validate it.
        "crates/slopvac-config/src/schema.rs",
        "schemas/v3/config.schema.json",
        "schemas/v3/frontmatter.schema.json",
        "docs/contract/compat/profiles/legacy-normal.toml",
        # The ruleset that lints the rendered text.
        "crates/slopvac-plugin-loader/core/categories/ai-residue.json",
        "crates/slopvac-styles/presets/ste.toml",
        "crates/slopvac-engine/src/lib.rs",
        # The build: PCRE2 linking comes from .cargo/config.toml.
        ".cargo/config.toml",
        "docs/site.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        # The script and the fixture config.
        PRIME_GATE_SCRIPT,
        ".github/action-fixtures/slopvac-v3.toml",
    ],
)
def test_every_input_of_the_rendered_prime_text_runs_the_prime_gate(path):
    name, _ = gate_location()
    assert evaluate(JOBS[name]["if"], classes_of([path])) is True


@pytest.mark.parametrize(
    "path",
    [
        # Each changes the gate or what it renders, so its coverage tests must run too.
        PRIME_GATE_SCRIPT,
        "tests/test_prime_prose_gate.py",
        "crates/slopvac-agents/topics/review.md.j2",
        "crates/slopvac/src/owners.rs",
        ".cargo/config.toml",
        # build.rs of slopvac-report reads docs/site.toml, so it feeds the built binary.
        "docs/site.toml",
        # The `test` job builds the binary with the pinned toolchain this script installs.
        "scripts/ci/install-rust-toolchain.sh",
    ],
)
def test_every_input_of_the_prime_gate_runs_its_coverage_tests(path):
    # The `test` job runs the whole root pytest suite, tests/test_prime_prose_gate.py
    # included, against the built binary.
    assert any(runs_whole_pytest_suite(s) for s in JOBS["test"]["steps"])
    assert evaluate(JOBS["test"]["if"], classes_of([path])) is True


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


def test_the_3x_job_runs_the_gate_with_the_binary_it_built():
    _, job = gate_location()
    steps = job["steps"]
    gate = next(i for i, s in enumerate(steps) if runs_script(s))
    builds = [i for i, s in enumerate(steps) if builds_the_binary(s)]
    assert builds
    assert [i for i in builds if i < gate], "no build step runs before the gate"
    # The gate gets that build's output, and the files it names exist.
    run = steps[gate]["run"]
    assert '"$SLOPVAC_BIN"' in run
    assert job["env"]["SLOPVAC_BIN"].endswith("/target/debug/slopvac")
    assert (ROOT / PRIME_GATE_SCRIPT).is_file()
    assert (ROOT / ".github/action-fixtures/slopvac-v3.toml").is_file()
    assert ".github/action-fixtures/slopvac-v3.toml" in run


@pytest.mark.parametrize(
    "path",
    [
        "Cargo.lock",
        "Cargo.toml",
        "crates/frontmatter-spans/Cargo.toml",
        "crates/frontmatter-spans/fuzz/Cargo.lock",
        "fuzz/Cargo.toml",
        "fuzz/seeds/config_load/rv-panic-x",
        "scripts/ci/check_fuzz_locks.py",
    ],
)
def test_fuzz_lock_check_runs_for_the_lock_inputs(path):
    assert "fuzz-locks" in classes_of([path])


def test_a_seed_only_change_runs_the_lock_check_but_no_rust_job():
    # `fuzz/**` is a cargo-delta trip wire, so the rust class must not match it.
    outputs = classes_of(["fuzz/seeds/config_load/rv-panic-x"])
    assert "fuzz-locks" in outputs
    assert "rust" not in outputs


def test_the_fuzz_lock_job_needs_no_rust_cache_or_workspace_build():
    steps = JOBS["fuzz-locks"]["steps"]
    assert not any("rust-cache" in step.get("uses", "") for step in steps)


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
