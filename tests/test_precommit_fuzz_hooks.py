"""The local prek hooks that cover the fuzz crate before a push.

The fuzz crate sits outside the workspace, so `cargo fmt --all` does not reach it, and the
routing hook runs a `-k` slice of tests/test_ci_routing.py. These read the parsed
`.pre-commit-config.yaml`: no cargo, no network.
"""

from __future__ import annotations

import re
import shlex
from pathlib import Path

import pytest
import yaml
from _pytest.mark.expression import Expression

ROOT = Path(__file__).resolve().parents[1]
HOOKS = {
    h["id"]: h
    for repo in yaml.safe_load((ROOT / ".pre-commit-config.yaml").read_text(encoding="utf-8"))[
        "repos"
    ]
    for h in repo.get("hooks", [])
}
FUZZ_ROUTING_TESTS = (
    "test_the_fuzz_crate_step_runs_only_for_the_fuzz_crate_class",
    "test_only_the_fuzz_crate_sources_route_to_the_fuzz_crate_class",
    "test_the_fuzz_crate_step_fails_when_no_unit_test_runs",
)


def _selects(hook_id: str, name: str) -> bool:
    argv = shlex.split(HOOKS[hook_id]["entry"])
    expression = Expression.compile(argv[argv.index("-k") + 1])
    return expression.evaluate(lambda word, **_: word.lower() in name.lower())


@pytest.mark.parametrize("name", FUZZ_ROUTING_TESTS)
def test_the_routing_hook_runs_the_fuzz_crate_tests(name: str) -> None:
    assert _selects("ci-gate-routing", name)


@pytest.mark.parametrize(
    ("path", "runs"),
    [
        (".github/ci-paths.yml", True),
        (".github/workflows/test.yml", True),
        (".github/workflows/docs-site.yml", False),
    ],
)
def test_the_routing_hook_runs_on_the_fuzz_crate_route(path: str, runs: bool) -> None:
    assert bool(re.search(HOOKS["ci-gate-routing"]["files"], path)) is runs


# The offline routing of the accuracy gate: its class against the ratchet's input closure, and
# the job and the plan for each event. Neither builds Rust nor fetches anything.
ACCURACY_ROUTING_TESTS = (
    "test_every_crate_the_accuracy_ratchet_builds_routes_to_the_accuracy_gate",
    "test_every_path_the_accuracy_ratchet_reads_routes_to_the_accuracy_gate",
    "test_every_build_input_of_the_accuracy_job_routes_to_the_accuracy_gate",
    "test_the_accuracy_job_and_the_plan_follow_the_accuracy_class",
    "test_a_dispatch_runs_and_requires_the_accuracy_gate",
)


@pytest.mark.parametrize("name", ACCURACY_ROUTING_TESTS)
def test_the_routing_hook_runs_the_accuracy_routing_tests(name: str) -> None:
    assert _selects("ci-gate-routing", name)


@pytest.mark.parametrize(
    "path",
    [
        ".github/ci-paths.yml",
        ".github/workflows/test.yml",
        ".github/workflows/accuracy.yml",
        "scripts/ci/ci_plan.py",
        # A new workspace dependency changes the closure the class must cover.
        "crates/slopvac-text/Cargo.toml",
        "crates/slopvac-engine/Cargo.toml",
        "Cargo.toml",
        # A source names the files it embeds, so a source change can widen the closure.
        "crates/slopvac-text/src/lib.rs",
        "crates/slopvac-model/build.rs",
        "crates/slopvac-engine/tests/it/diff_scope.rs",
        "test-support/child_writer.rs",
    ],
)
def test_the_routing_hook_runs_on_the_accuracy_route(path: str) -> None:
    assert re.search(HOOKS["ci-gate-routing"]["files"], path)


def test_the_fuzz_fmt_hook_checks_the_fuzz_manifest() -> None:
    argv = shlex.split(HOOKS["cargo-fmt-fuzz"]["entry"])
    assert argv == ["cargo", "fmt", "--manifest-path", "fuzz/Cargo.toml", "--check"]


@pytest.mark.parametrize(
    ("path", "runs"),
    [
        ("fuzz/src/lsp_wire.rs", True),
        ("fuzz/fuzz_targets/lsp_wire.rs", True),
        ("fuzz/Cargo.toml", True),
        ("fuzz/seeds/lsp_wire/a.rs", False),
        ("crates/slopvac/src/main.rs", False),
    ],
)
def test_the_fuzz_fmt_hook_runs_on_the_fuzz_sources(path: str, runs: bool) -> None:
    assert bool(re.search(HOOKS["cargo-fmt-fuzz"]["files"], path)) is runs


def test_the_hook_contract_hook_runs_this_file_when_the_config_changes() -> None:
    hook = HOOKS["precommit-fuzz-hooks"]
    assert shlex.split(hook["entry"])[-1] == "tests/test_precommit_fuzz_hooks.py"
    assert hook["pass_filenames"] is False
    for path in (".pre-commit-config.yaml", "tests/test_precommit_fuzz_hooks.py"):
        assert re.search(hook["files"], path)
    assert not re.search(hook["files"], "tests/test_ci_routing.py")


# The roster of the fuzz campaign: the tests of tests/test_rust_fuzz_workflow.py that read
# budgets.toml, the fuzz manifests and the seed tree, and run no planner.
ROSTER_TESTS = (
    "test_budgets_list_every_campaign_target_of_the_spec",
    "test_a_budget_is_its_cpu_hours_divided_by_the_workers",
    "test_every_fuzz_binary_has_a_budget",
    "test_every_seed_directory_belongs_to_a_target",
    "test_the_engine_targets_have_a_small_seed_set",
)


@pytest.mark.parametrize("name", ROSTER_TESTS)
def test_the_roster_hook_runs_the_campaign_roster_tests(name: str) -> None:
    assert _selects("fuzz-campaign-roster", name)


def test_the_roster_hook_runs_no_planner_test() -> None:
    assert not _selects("fuzz-campaign-roster", "test_the_nightly_plan_runs_each_existing_target")


@pytest.mark.parametrize(
    ("path", "runs"),
    [
        ("fuzz/budgets.toml", True),
        ("fuzz/Cargo.toml", True),
        ("fuzz/seeds/term_pattern_work/lookbehind", True),
        ("crates/slopvac-comments/fuzz/Cargo.toml", True),
        ("tests/test_rust_fuzz_workflow.py", True),
        ("fuzz/src/term_work.rs", False),
        (".github/workflows/rust-fuzz.yml", False),
    ],
)
def test_the_roster_hook_runs_on_the_roster_inputs(path: str, runs: bool) -> None:
    assert bool(re.search(HOOKS["fuzz-campaign-roster"]["files"], path)) is runs
