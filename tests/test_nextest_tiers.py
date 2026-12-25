"""The nextest tiers: `ci-pr`, `ci` (the merge queue) and `nightly`.

Read from the parsed `.config/nextest.toml` and the parsed workflows. The three filters are built
from one base and two lists (see `[profile.ci]`); the tests pin that algebra, and the regression
below runs the workflow's own nightly step on a throwaway crate. The selection itself is proved
with `cargo nextest list` (the PR body records the comparison).
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tomllib
from pathlib import Path
from typing import Any

import yaml

from tests.workflow_expr import evaluate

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


def test_a_full_leg_fails_when_the_nightly_tier_selects_nothing():
    argv = words(steps_of("heavy.yml", "rust")["Test (nightly tier)"]["run"])
    assert "--no-tests=fail" in argv
    assert not [w for w in argv if w.startswith("--no-tests=") and w != "--no-tests=fail"]
    assert "continue-on-error" not in steps_of("heavy.yml", "rust")["Test (nightly tier)"]


def throwaway_crate(root: Path, nightly_filter: str) -> None:
    (root / "src").mkdir(parents=True)
    _ = (root / "Cargo.toml").write_text('[package]\nname = "tier"\nversion = "0.0.0"\nedition = "2021"\n')
    _ = (root / "src" / "lib.rs").write_text("#[test]\nfn one() {}\n")
    _ = shutil.copy(ROOT / "rust-toolchain.toml", root / "rust-toolchain.toml")
    (root / ".config").mkdir()
    _ = (root / ".config" / "nextest.toml").write_text(
        f'[profile.ci]\n[profile.nightly]\ninherits = "ci"\ndefault-filter = "{nightly_filter}"\n'
    )


def run_nightly_step(root: Path, target: Path) -> subprocess.CompletedProcess[str]:
    step = steps_of("heavy.yml", "rust")["Test (nightly tier)"]
    env = {**os.environ, "PARTITION": "", "EXCLUDE": "", "CARGO_TARGET_DIR": str(target)}
    return subprocess.run(
        ["bash", "-c", step["run"]],
        cwd=root,
        env=env,
        capture_output=True,
        text=True,
        check=False,
        timeout=300,
    )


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


def test_an_empty_nightly_tier_fails_the_gate_and_no_candidate_publishes(tmp_path):
    target = tmp_path / "target"
    results = {}
    for name, nightly_filter in (("empty", "none()"), ("one", "all()")):
        crate = tmp_path / name
        throwaway_crate(crate, nightly_filter)
        _ = subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=crate, check=True, timeout=120)
        results[name] = run_nightly_step(crate, target)
    assert results["one"].returncode == 0, results["one"].stderr
    assert results["empty"].returncode != 0
    assert "no tests to run" in results["empty"].stderr
    # A failed step fails its leg; the gate then fails and the candidate does not publish.
    (gate,) = load("heavy.yml")["jobs"]["heavy-gate"]["steps"]
    needs = json.dumps({"rust": {"result": "failure", "outputs": {}}})
    proc = subprocess.run(["bash", "-c", gate["run"]], env={**os.environ, "NEEDS": needs}, check=False)
    assert proc.returncode != 0
    assert candidate_publishes("failure") is False
    assert candidate_publishes("success") is True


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
