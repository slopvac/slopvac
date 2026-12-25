"""The nextest tiers: `ci-pr`, `ci` (the merge queue) and `nightly`.

Read from the parsed `.config/nextest.toml` and the parsed workflows. The three filters are built
from one base and two lists (see `[profile.ci]`); the tests pin that algebra, and evaluate each
filter on named tests with `selects` below, so they need no cargo and no nextest. The full
selection is compared with `cargo nextest list` by hand (the PR body records the comparison).
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import tomllib
from pathlib import Path
from typing import Any

import yaml

from tests.workflow_expr import evaluate

ROOT = Path(__file__).resolve().parents[1]
PROFILES = tomllib.loads((ROOT / ".config" / "nextest.toml").read_text())["profile"]
STRESS = "(binary_id(slopvac-plugins::it) & test(/^runner_start::stress::/))"
STRESS_SOURCE = ROOT / "crates" / "slopvac-plugins" / "tests" / "it" / "runner_start.rs"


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


def tokens(filterset: str) -> list[str]:
    """`(`, `)`, `&`, `|`, `not` and each `binary_id(...)` or `test(...)` predicate.

    A `test(/.../)` regex may hold parens, so a predicate ends at its balanced `)`.
    """
    out, i = [], 0
    while i < len(filterset):
        if filterset[i].isspace():
            i += 1
        elif filterset[i] in "()&|":
            out.append(filterset[i])
            i += 1
        elif filterset.startswith("not", i) and not filterset[i + 3 : i + 4].isalnum():
            out.append("not")
            i += 3
        else:
            name = re.match(r"(binary_id|test)\(", filterset[i:])
            assert name, f"unsupported filterset syntax at {filterset[i : i + 40]!r}"
            depth, start = 0, i + name.end() - 1
            end = start
            for end in range(start, len(filterset)):
                depth += {"(": 1, ")": -1}.get(filterset[end], 0)
                if depth == 0:
                    break
            out.append(filterset[i : end + 1])
            i = end + 1
    return out


def matches(predicate: str, binary: str, name: str) -> bool:
    kind, arg = predicate.split("(", 1)
    arg = arg[:-1]
    if kind == "binary_id":
        # nextest's binary_id default matcher is a glob; these filters use no glob characters.
        assert not set(arg) & set("*?[]{}"), predicate
        return binary == arg
    if arg.startswith("="):
        return name == arg[1:]
    assert arg.startswith("/") and arg.endswith("/"), predicate
    return re.search(arg[1:-1], name) is not None


def selects(filterset: str, binary: str, name: str) -> bool:
    """Whether `filterset` selects test `name` of binary `binary`.

    nextest's precedence: `not` binds tightest, then `&`, then `|`.
    """
    toks = tokens(filterset)
    pos = 0

    def take(tok: str) -> None:
        nonlocal pos
        assert toks[pos] == tok, (pos, toks[pos], tok)
        pos += 1

    def atom() -> bool:
        nonlocal pos
        tok = toks[pos]
        if tok == "not":
            pos += 1
            return not atom()
        if tok == "(":
            pos += 1
            value = either()
            take(")")
            return value
        pos += 1
        return matches(tok, binary, name)

    def both() -> bool:
        nonlocal pos
        value = atom()
        while pos < len(toks) and toks[pos] == "&":
            pos += 1
            value = atom() and value
        return value

    def either() -> bool:
        nonlocal pos
        value = both()
        while pos < len(toks) and toks[pos] == "|":
            pos += 1
            value = both() or value
        return value

    result = either()
    assert pos == len(toks), f"trailing tokens from {toks[pos]!r}"
    return result


def stress_tests() -> list[str]:
    """The full names of the `#[test]` functions in the `stress` module of runner_start.rs."""
    source = STRESS_SOURCE.read_text()
    start = source.index("\nmod stress {\n")
    body = source[start : source.index("\n}\n", start)]
    names = re.findall(r"#\[test\]\s*fn (\w+)\(", body)
    return [f"runner_start::stress::{n}" for n in names]


def queue_tests(queue: str) -> list[tuple[str, str]]:
    """Each (binary, exact test name) of the queue list."""
    pairs, binary = [], None
    for line in queue.splitlines():
        found = re.search(r"binary_id\(([^)]+)\)", line)
        binary = found.group(1) if found else binary
        pairs += [(binary, n) for n in re.findall(r"test\(=([^)]+)\)", line)]
    return pairs


def test_the_evaluator_reads_precedence_and_both_test_matchers():
    assert selects("binary_id(a) | binary_id(b) & test(=x)", "a", "y")
    assert not selects("(binary_id(a) | binary_id(b)) & test(=x)", "a", "y")
    assert selects("not binary_id(b) & test(/^m::(p|q)::/)", "a", "m::q::t")
    assert not selects("not (binary_id(a) & test(/^m::/))", "a", "m::t")
    for name in PROFILES:
        if "default-filter" in PROFILES[name]:
            _ = selects(PROFILES[name]["default-filter"], "none", "none")


def test_the_nightly_tier_selects_the_stress_and_queue_tests_and_the_queue_tier_does_not():
    _, _, queue = parts()
    stress = stress_tests()
    assert stress
    queued = queue_tests(queue)
    assert len(queued) == sum(line.count("test(=") for line in queue.splitlines())
    nightly, ci, ci_pr = (PROFILES[p]["default-filter"] for p in ("nightly", "ci", "ci-pr"))
    for name in stress:
        assert selects(nightly, "slopvac-plugins::it", name), name
        assert not selects(ci, "slopvac-plugins::it", name), name
        assert not selects(ci_pr, "slopvac-plugins::it", name), name
    for binary, name in queued:
        assert not selects(nightly, binary, name), (binary, name)
        assert selects(ci, binary, name), (binary, name)
        assert not selects(ci_pr, binary, name), (binary, name)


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


def test_an_empty_nightly_tier_fails_the_gate_and_no_candidate_publishes():
    # The nightly filter selects tests (above), and the step runs with --no-tests=fail, so a
    # filter that selects nothing fails its leg. A failed leg fails the gate, and then the
    # candidate does not publish.
    argv = words(steps_of("heavy.yml", "rust")["Test (nightly tier)"]["run"])
    assert "--no-tests=fail" in argv
    (gate,) = load("heavy.yml")["jobs"]["heavy-gate"]["steps"]
    for result, code in (("failure", 1), ("success", 0)):
        needs = json.dumps({"rust": {"result": result, "outputs": {}}})
        proc = subprocess.run(["bash", "-c", gate["run"]], env={**os.environ, "NEEDS": needs}, check=False)
        assert proc.returncode == code, result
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
