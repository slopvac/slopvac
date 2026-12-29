"""The nextest tiers: `ci-pr`, `ci` (the merge queue) and `nightly`.

Static checks only: they read the parsed `.config/nextest.toml` and the parsed workflows, need no
cargo and no nextest, and run in the offline `ci-tier-contracts` pre-commit hook. The three
filters are built from one base and two lists (see `[profile.ci]`); the tests pin that algebra and
the workflow steps. Two nextest-backed tests are the authority on behaviour: the heavy legs'
nightly step runs for real in tests/test_nextest_tiers_run.py (the `tools` lane), and
tests/contract/test_nextest_tier_membership.py lists the real `slopvac-plugins::it` binary under
each profile (the `contracts` lane).
"""

from __future__ import annotations

import importlib.util
import re
import subprocess
import sys
import tomllib
from pathlib import Path
from typing import Any

import yaml

from tests.workflow_expr import evaluate
from tests.workflow_files import load

ROOT = Path(__file__).resolve().parents[1]
PROFILES = tomllib.loads((ROOT / ".config" / "nextest.toml").read_text())["profile"]
STRESS = "(binary_id(slopvac-plugins::it) & test(/^runner_start::stress::/))"

SPEC = importlib.util.spec_from_file_location("release_gate", ROOT / "scripts" / "release_gate.py")
assert SPEC is not None and SPEC.loader is not None
gate = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = gate
SPEC.loader.exec_module(gate)
# The release gate's `perf-budgets` selector: `perf_budget::` first, or after one module.
PERF_BUDGET = gate.TRUSTED_COMMANDS["perf-budgets"][-1]


def split(filterset: str) -> tuple[str, list[str]]:
    """The text before the first group, and each group that opens on a lone `(` line.

    A group runs from that `(` to its balanced `)`; every filter paren is balanced, regexes
    included.
    """
    lines = filterset.split("\n")
    starts = [sum(len(x) + 1 for x in lines[:i]) for i, line in enumerate(lines) if line == "("]
    groups = []
    for start in starts:
        depth = 0
        for end in range(start, len(filterset)):
            depth += {"(": 1, ")": -1}.get(filterset[end], 0)
            if depth == 0:
                groups.append(filterset[start : end + 1])
                break
    return filterset[: starts[0] - 1], groups


def parts() -> tuple[str, str, str]:
    """The base, the heavy list and the queue list, read from the `nightly` filter."""
    base, (heavy, queue) = split(PROFILES["nightly"]["default-filter"])
    return base, heavy, queue


def steps_of(workflow: str, job: str) -> dict[str, dict[str, Any]]:
    return {s["name"]: s for s in load(workflow)["jobs"][job]["steps"]}


def words(run: str) -> list[str]:
    return [w for line in run.splitlines() if not line.lstrip().startswith("#") for w in line.split()]


def test_the_three_profiles_are_one_base_and_two_lists():
    base, heavy, queue = parts()
    assert base.endswith(") &")
    assert PROFILES["nightly"]["default-filter"] == f"{base}\n{heavy}\n& not\n{queue}\n"
    assert PROFILES["ci"]["default-filter"] == f"{base}\nnot (\n{heavy}\n& not\n{queue}\n)\n"
    assert PROFILES["ci-pr"]["default-filter"] == f"{base}\nnot\n{heavy}\n"
    for name in ("ci-pr", "nightly"):
        assert PROFILES[name]["inherits"] == "ci"


def test_the_heavy_list_holds_the_stress_test_and_the_queue_list_names_exact_tests():
    _, heavy, queue = parts()
    assert STRESS + " |" in heavy
    entries = [line.strip() for line in queue.splitlines()[1:-1] if "test(" in line]
    assert entries
    assert all("test(=" in e and "test(/" not in e for e in entries)
    assert "runner_start::stress" not in queue


def source_functions() -> set[tuple[str, str]]:
    """Each (package, function name) of the crates' Rust sources, tracked files only."""
    done = subprocess.run(
        ["git", "grep", "-oE", r"\bfn +[A-Za-z0-9_]+", "--", "crates/*.rs"],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=True,
    )
    return {(line.split("/")[1], line.split()[-1]) for line in done.stdout.splitlines()}


# An rstest case (`case_2_x`) or `#[values]` argument (`config_1___legacy__`) part of a test name.
RSTEST_PART = re.compile(r"case_\d+(_\w+)?|\w+?_\d+___\w*__")


def without_function(
    selectors: set[tuple[str, str]], functions: set[tuple[str, str]]
) -> list[tuple[str, str]]:
    """The selectors whose test function, the last non-rstest part, their package does not hold."""
    missing = []
    for binary, name in selectors:
        parts = name.split("::")
        while len(parts) > 1 and RSTEST_PART.fullmatch(parts[-1]):
            parts.pop()
        if (binary.split("::")[0], parts[-1]) not in functions:
            missing.append((binary, name))
    return sorted(missing)


def test_a_module_or_another_packages_function_does_not_stand_for_a_renamed_function():
    functions = {("a", "module"), ("a", "kept"), ("b", "gone")}
    kept = ("a::it", "module::kept::case_1_x")
    values = ("a::it", "module::kept::config_1___x__::profile_2___y__")
    gone = ("a::it", "module::gone::case_1_x")
    assert without_function({kept, values, gone}, functions) == [gone]


def test_every_exact_test_of_the_tier_lists_still_has_its_function_in_the_source():
    """A renamed or removed test function leaves its entry behind, and the test then runs in pull
    requests.

    This offline check sees only the function. The exact name, rstest case included, is checked
    against the discovered tests in tests/contract/test_nextest_tier_membership.py.
    """
    selectors = {
        selector
        for profile in ("ci", "ci-pr", "nightly")
        for selector in exact_selectors(PROFILES[profile]["default-filter"])
    }
    assert len(selectors) > 700
    assert without_function(selectors, source_functions()) == []


def test_a_rust_only_rename_runs_the_function_check_in_pre_commit():
    config = yaml.safe_load((ROOT / ".pre-commit-config.yaml").read_text())
    check = test_every_exact_test_of_the_tier_lists_still_has_its_function_in_the_source.__name__
    node = f"tests/test_nextest_tiers.py::{check}"
    [hook] = [h for repo in config["repos"] for h in repo["hooks"] if node in h.get("entry", "")]
    assert re.search(hook["files"], "crates/slopvac/tests/it/lint_synced_plugins.rs")


def test_the_manual_profiles_are_out_of_every_tier():
    base, _, _ = parts()
    assert f"not {PERF_BUDGET}" in base
    assert "not binary_id(slopvac-plugin-node::conformance)" in base
    assert "not (binary_id(slopvac::it) & test(/^validation_plugins::/))" in base


def test_the_perf_profile_and_the_serial_overrides_use_the_release_gate_selector():
    assert PERF_BUDGET == "test(/^([a-z0-9_]+::)?perf_budget::/)"
    assert PROFILES["perf"]["default-filter"] == PERF_BUDGET
    serial = {"filter": PERF_BUDGET, "test-group": "perf-serial", "threads-required": "num-cpus"}
    for name in ("default", "perf"):
        assert serial in PROFILES[name]["overrides"], name


def test_the_heavy_workflow_runs_the_nightly_tier_after_ci_on_every_leg():
    steps = steps_of("heavy.yml", "rust")
    whole = steps["Test (nightly tier)"]
    argv = words(whole["run"])
    assert argv[argv.index("--profile") + 1] == "nightly"
    assert "$PARTITION" in argv
    assert whole["if"] == steps["Test"]["if"]
    surface = steps["Test the OS surface (nightly tier)"]
    assert "--profile nightly" in surface["run"]
    assert surface["if"] == steps["Test the OS surface"]["if"]
    names = list(steps)
    assert names.index("Test") < names.index("Test (nightly tier)")
    assert names.index("Test the OS surface") < names.index("Test the OS surface (nightly tier)")


def test_a_full_leg_fails_when_the_nightly_tier_selects_nothing():
    argv = words(steps_of("heavy.yml", "rust")["Test (nightly tier)"]["run"])
    assert "--no-tests=fail" in argv
    assert not [w for w in argv if w.startswith("--no-tests=") and w != "--no-tests=fail"]
    assert "continue-on-error" not in steps_of("heavy.yml", "rust")["Test (nightly tier)"]


def exact_selectors(filterset: str) -> list[tuple[str, str]]:
    """Each (binary ID, test name) that a `test(=...)` of the filter text names."""
    pairs, binary = [], None
    for line in filterset.splitlines():
        found = re.search(r"binary_id\(([^)]+)\)", line)
        binary = found.group(1) if found else binary
        pairs += [(binary, n) for n in re.findall(r"test\(=([^)]+)\)", line)]
    return pairs


def candidate_publishes(heavy: str) -> bool:
    publish = load("publish-pypi.yml")["jobs"]["publish"]
    assert "heavy" in publish["needs"]
    context = {
        "needs.validate.outputs.publish": "true",
        "needs.validate.outputs.active": "true",
        "needs.validate.outputs.stable": "false",
        "needs.heavy.result": heavy,
        **{
            f"needs.{job}.result": "success"
            for job in ("release-gate", "evals", "wheels", "archives", "sign")
        },
    }
    return evaluate(publish["if"], context)


def test_coverage_reports_both_tiers_but_the_stress_test():
    steps = steps_of("rust-coverage.yml", "coverage")
    runs = [words(steps[n]["run"]) for n in ("Run the tests with coverage", "Run the nightly tier with coverage")]
    assert [r[r.index("--profile") + 1] for r in runs] == ["ci", "nightly"]
    for argv in runs:
        assert argv[:3] == ["cargo", "llvm-cov", "nextest"]
        assert "--no-report" in argv
        assert "--no-tests=fail" in argv
    expr = runs[1][runs[1].index("-E") + 1 :]
    assert " ".join(expr) == f"'not {STRESS}'"
    report = words(steps["Write the lcov report"]["run"])
    assert report[:3] == ["cargo", "llvm-cov", "report"]
    assert "--lcov" in report
    names = list(steps)
    assert names.index("Run the nightly tier with coverage") < names.index("Write the lcov report")
    assert names.index("Write the lcov report") < names.index("Summarise")
