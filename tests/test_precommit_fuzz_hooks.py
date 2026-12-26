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
