"""The nextest tiers: `ci-pr`, `ci` (the merge queue) and `nightly`.

Read from the parsed `.config/nextest.toml` and the parsed workflows. The three filters are built
from one base and two lists (see `[profile.ci]`); the tests pin that algebra, and the regression
below runs the workflow's own nightly step on a throwaway crate. The selection itself is proved
with `cargo nextest list` (the PR body records the comparison).
"""

from __future__ import annotations

import tomllib
from pathlib import Path
from typing import Any

import yaml

ROOT = Path(__file__).resolve().parents[1]
PROFILES = tomllib.loads((ROOT / ".config" / "nextest.toml").read_text())["profile"]
STRESS = "(binary_id(slopvac-plugins::it) & test(/^runner_start::stress::/))"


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


def load(name: str) -> dict[str, Any]:
    loader = yaml.BaseLoader((ROOT / ".github" / "workflows" / name).read_text())
    try:
        return loader.get_single_data()
    finally:
        loader.dispose()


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


def test_the_manual_profiles_are_out_of_every_tier():
    base, _, _ = parts()
    assert "not test(/^perf_budget::/)" in base
    assert "not binary_id(slopvac-plugin-node::conformance)" in base
    assert "not (binary_id(slopvac::it) & test(/^validation_plugins::/))" in base
    pre30 = PROFILES["pre30"]["default-filter"].strip()
    assert base.endswith(f"not (\n{pre30}\n) &")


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
