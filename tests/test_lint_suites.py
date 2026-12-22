"""The `lint-suites` job of lint.yml: each suite runs on its own inputs and its own setup.

The job folds several lint suites into one runner. A run is simulated step by step with the
conditions as written: a step that fails is reported to the later conditions through
`failure()` and its own `steps.<id>.outcome`, so a failed setup must stop only the suites
that need it. Steps are found by the command or action they run, never by label.
"""

from __future__ import annotations

import re
from pathlib import Path

import pytest
import yaml

from tests.workflow_expr import evaluate

LINT = Path(__file__).resolve().parents[1] / ".github" / "workflows" / "lint.yml"
STEPS = yaml.safe_load(LINT.read_text(encoding="utf-8"))["jobs"]["lint-suites"]["steps"]
INPUTS = ("docs", "ci", "shell", "complexity", "action")


def find(*fragments: str) -> int:
    """The index of the one step whose command or action holds every fragment."""
    found = [
        i
        for i, step in enumerate(STEPS)
        if all(f in f"{step.get('run', '')} {step.get('uses', '')}" for f in fragments)
    ]
    assert len(found) == 1, (fragments, found)
    return found[0]


CHECKOUT = find("actions/checkout@")
# Setup steps.
RUST = find("install-rust-toolchain.sh")
PYTHON = find("actions/setup-python@")
BINSTALL = find("install_cargo_binstall.sh")
UV = find("astral-sh/setup-uv@")
# Suite steps.
AGNIX_INSTALL = find("cargo binstall agnix-cli")
AGNIX_HOOK = find("test-agnix-hook.py")
AGNIX_INPUTS = find("check-agnix-staged.py")
LYCHEE_INSTALL = find("cargo binstall lychee")
LYCHEE = find("lychee --config")
MARKDOWNLINT = find("markdownlint-cli2")
PINACT = find("suzuki-shunsuke/pinact-action@")
COMPLEXITY = find("uvx lizard")
SHELLCHECK = find("shellcheck --severity")
PROSE_SCOPE = find("docs_scope.py")
PROSE_RESTORE = find("actions/cache/restore@")
PROSE_CACHE = find("Swatinem/rust-cache@")
PROSE_BUILD = find("cargo build --locked -p slopvac")
PROSE_GATE = find("target/debug/slopvac lint")

# What each step needs: the inputs that select it and the earlier steps that must succeed.
NEEDS: dict[int, tuple[set[str], set[int]]] = {
    RUST: ({"ci", "docs"}, set()),
    PYTHON: ({"ci"}, set()),
    BINSTALL: ({"ci", "docs"}, {RUST}),
    UV: ({"complexity"}, set()),
    AGNIX_INSTALL: ({"ci"}, {RUST, BINSTALL}),
    AGNIX_HOOK: ({"ci"}, {PYTHON, AGNIX_INSTALL}),
    AGNIX_INPUTS: ({"ci"}, {PYTHON, AGNIX_INSTALL}),
    LYCHEE_INSTALL: ({"docs"}, {RUST, BINSTALL}),
    LYCHEE: ({"docs"}, {LYCHEE_INSTALL}),
    MARKDOWNLINT: ({"docs"}, set()),
    PINACT: ({"ci", "action"}, set()),
    COMPLEXITY: ({"complexity"}, {UV}),
    SHELLCHECK: ({"shell"}, set()),
    PROSE_SCOPE: ({"docs"}, set()),
    PROSE_RESTORE: ({"docs"}, set()),
    PROSE_GATE: ({"docs"}, {PROSE_SCOPE, PROSE_RESTORE}),
}
# A binary that the cache missed needs the toolchain and the build.
MISS_ONLY: dict[int, tuple[set[str], set[int]]] = {
    PROSE_CACHE: ({"docs"}, {RUST, PROSE_RESTORE}),
    PROSE_BUILD: ({"docs"}, {RUST, PROSE_RESTORE}),
}


def runs(condition: str, context: dict[str, object], broken: bool) -> bool:
    """Whether a step runs. A condition with no status function gets Actions' `success()`."""
    if not re.search(r"\b(?:always|cancelled|success|failure)\(\)", condition) and broken:
        return False
    return evaluate(condition, context, status="failure" if broken else "success")


def simulate(
    inputs: set[str],
    failing: frozenset[int] = frozenset(),
    cache_hit: bool = False,
) -> set[int]:
    """The steps that run, with these inputs on and these steps failing."""
    context: dict[str, object] = {f"inputs.{name}": name in inputs for name in INPUTS}
    context["github.event_name"] = "pull_request"
    ran: set[int] = set()
    broken = False
    for i, step in enumerate(STEPS):
        if i == CHECKOUT:
            outcome = "success"
        elif runs(str(step.get("if", "true")), context, broken):
            ran.add(i)
            outcome = "failure" if i in failing else "success"
        else:
            outcome = "skipped"
        broken = broken or outcome == "failure"
        if "id" in step:
            context[f"steps.{step['id']}.outcome"] = outcome
            context[f"steps.{step['id']}.conclusion"] = outcome
            context[f"steps.{step['id']}.outputs.cache-hit"] = "true" if cache_hit else ""
    return ran


def expected(
    inputs: set[str], failing: frozenset[int], cache_hit: bool = False
) -> set[int]:
    """The steps that should run, from the table above."""
    table = dict(NEEDS) | ({} if cache_hit else MISS_ONLY)
    ran: set[int] = set()
    for i in sorted(table):
        selected, needs = table[i]
        if i == PROSE_GATE and not cache_hit:
            needs = needs | {PROSE_BUILD}
        if selected & inputs and needs <= (ran - failing):
            ran.add(i)
    return ran


FULL: set[str] = set(INPUTS)


def test_every_suite_runs_when_nothing_fails():
    assert simulate(FULL) == expected(FULL, frozenset())
    assert PINACT in simulate(FULL) and COMPLEXITY in simulate(FULL)


@pytest.mark.parametrize("name", INPUTS)
def test_each_input_selects_exactly_its_own_steps(name):
    assert simulate({name}) == expected({name}, frozenset())
    assert simulate(set()) == set()


@pytest.mark.parametrize("failed", sorted({*NEEDS, *MISS_ONLY}), ids=lambda i: STEPS[i].get("id") or str(i))
def test_one_failed_step_stops_only_the_steps_that_need_it(failed):
    failing = frozenset({failed})
    assert simulate(FULL, failing) == expected(FULL, failing)


@pytest.mark.parametrize("failed", [RUST, PROSE_SCOPE])
def test_a_restored_binary_does_not_wait_for_the_toolchain_or_the_build(failed):
    failing = frozenset({failed})
    assert simulate(FULL, failing, cache_hit=True) == expected(FULL, failing, True)


def test_the_prose_gate_never_runs_without_a_binary():
    failing = frozenset({PROSE_RESTORE})
    assert PROSE_GATE not in simulate(FULL, failing)
    assert PROSE_GATE not in simulate(FULL, frozenset({PROSE_BUILD}))


def test_pinact_follows_the_checkout_before_any_script_from_it():
    # A script from the checkout can rewrite the worktree pinact reads, so it inspects the
    # checked-out revision first. The run is gated by status like every other first step.
    assert PINACT == CHECKOUT + 1
    assert STEPS[PINACT]["with"]["fix"] == "false"
