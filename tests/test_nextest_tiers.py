"""The nextest tiers: the tests of 1 s or more run in the `nightly` profile and nowhere else.

Read from the parsed `.config/nextest.toml` and `.github/workflows/heavy.yml`. The selection
itself is proved with `cargo nextest list` (the PR body records the comparison).
"""

from __future__ import annotations

import tomllib
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
PROFILES = tomllib.loads((ROOT / ".config" / "nextest.toml").read_text())["profile"]
STRESS = "(binary_id(slopvac-plugins::it) & test(/^runner_start::stress::/))"


def heavy_body(filterset: str) -> str:
    """The heavy list: the text after the lone `(` line, which opens it in both profiles."""
    lines = filterset.strip().split("\n")
    return "\n".join(lines[lines.index("(") :])


def load_heavy() -> dict:
    loader = yaml.BaseLoader((ROOT / ".github" / "workflows" / "heavy.yml").read_text())
    try:
        return loader.get_single_data()
    finally:
        loader.dispose()


def test_the_nightly_profile_builds_on_ci_and_holds_the_heavy_list():
    nightly = PROFILES["nightly"]
    assert nightly["inherits"] == "ci"
    assert STRESS in nightly["default-filter"]


def test_ci_and_nightly_split_the_heavy_list_with_one_body():
    ci = PROFILES["ci"]["default-filter"]
    nightly = PROFILES["nightly"]["default-filter"]
    assert ci.strip().split("\n")[-len(heavy_body(ci).split("\n")) - 1] == "not"
    assert heavy_body(ci) == heavy_body(nightly)
    assert STRESS + " |" in heavy_body(ci)


def test_the_pr_profile_selects_what_ci_selects():
    ci_pr = PROFILES["ci-pr"]
    assert ci_pr["inherits"] == "ci"
    assert "default-filter" not in ci_pr


def test_the_manual_profiles_are_out_of_both_tiers():
    for name in ("ci", "nightly"):
        text = PROFILES[name]["default-filter"]
        assert "not test(/^perf_budget::/)" in text
        assert "not binary_id(slopvac-plugin-node::conformance)" in text
        assert "not (binary_id(slopvac::it) & test(/^validation_plugins::/))" in text


def test_the_heavy_workflow_runs_the_nightly_tier_after_ci_on_every_leg():
    steps = {s["name"]: s for s in load_heavy()["jobs"]["rust"]["steps"]}
    whole = steps["Test (nightly tier)"]
    assert "--profile nightly" in whole["run"]
    assert "$PARTITION" in whole["run"]
    assert whole["if"] == steps["Test"]["if"]
    surface = steps["Test the OS surface (nightly tier)"]
    assert "--profile nightly" in surface["run"]
    assert surface["if"] == steps["Test the OS surface"]["if"]
    names = list(steps)
    assert names.index("Test") < names.index("Test (nightly tier)")
    assert names.index("Test the OS surface") < names.index(
        "Test the OS surface (nightly tier)"
    )
