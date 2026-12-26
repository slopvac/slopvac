"""The lint suites of test.yml's `fast-checks` job: each suite runs on its own class and setup.

The job folds the lint suites, with the other fast checks, into one runner. A run is
simulated step by step with the conditions as written: a step that fails is reported to the
later conditions through `failure()` and its own `steps.<id>.outcome`, so a failed setup must
stop only the suites that need it. The `lint` class selects the part and each suite has a
class of its own (`changes` outputs). Steps are found by the command or action they run,
never by label.
"""

from __future__ import annotations

import re
from pathlib import Path

import pytest
import yaml

from tests.workflow_expr import evaluate

TEST = Path(__file__).resolve().parents[1] / ".github" / "workflows" / "test.yml"
STEPS = yaml.safe_load(TEST.read_text(encoding="utf-8"))["jobs"]["fast-checks"]["steps"]
INPUTS = ("docs", "ci", "shell", "complexity", "action")
# The `changes` outputs that the other parts of the job read; the suites must not depend on them.
OTHER_CLASSES = ("generated", "plugins", "fuzz-locks", "fuzz-crate")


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
TREE_SCAN = find("gitleaks dir .")
DEPENDENCY_REVIEW = find("actions/dependency-review-action@")
HISTORY = find("git fetch --no-tags --unshallow origin")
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
(AQUA_RESTORE,) = [
    i
    for i, step in enumerate(STEPS)
    if step.get("uses", "").startswith("actions/cache/restore@")
    and "aquaproj-aqua" in step["with"]["path"]
]
COMPLEXITY = find("uvx lizard")
SHELLCHECK = find("shellcheck --severity")
PROSE_SCOPE = find("docs_scope.py")
# The job's other restore is pinact's aqua registry (tests/test_aqua_registry_cache.py).
(PROSE_RESTORE,) = [
    i
    for i, step in enumerate(STEPS)
    if step.get("uses", "").startswith("actions/cache/restore@")
    and "slopvac-bin" in step["with"]["path"]
]
# The job's other cargo cache, "Plugins: Cache cargo artifacts", belongs to the plugin checks.
(PROSE_CACHE,) = [
    i
    for i, step in enumerate(STEPS)
    if step.get("name") == "Cache cargo artifacts" and "rust-cache@" in step.get("uses", "")
]
PROSE_BUILD = find("cargo build --locked -p slopvac")
PROSE_GATE = find('"$SLOPVAC_BIN" lint')

# What each step needs: the inputs that select it and the earlier steps that must succeed.
# The setup steps serve every part of the job, so they run whatever the classes; None marks it.
NEEDS: dict[int, tuple[set[str] | None, set[int]]] = {
    HISTORY: (None, set()),
    RUST: (None, set()),
    PYTHON: (None, set()),
    UV: (None, set()),
    BINSTALL: ({"ci", "docs"}, {RUST}),
    AGNIX_INSTALL: ({"ci"}, {RUST, BINSTALL}),
    AGNIX_HOOK: ({"ci"}, {PYTHON, AGNIX_INSTALL}),
    AGNIX_INPUTS: ({"ci"}, {PYTHON, AGNIX_INSTALL, HISTORY}),
    LYCHEE_INSTALL: ({"docs"}, {RUST, BINSTALL}),
    LYCHEE: ({"docs"}, {LYCHEE_INSTALL}),
    MARKDOWNLINT: ({"docs"}, set()),
    PINACT: ({"ci", "action"}, set()),
    COMPLEXITY: ({"complexity"}, {UV}),
    SHELLCHECK: ({"shell"}, set()),
    PROSE_SCOPE: ({"docs"}, {HISTORY}),
    PROSE_RESTORE: ({"docs"}, set()),
    PROSE_GATE: ({"docs"}, {PROSE_SCOPE, PROSE_RESTORE}),
}
# A binary that the cache missed needs the toolchain and the build.
MISS_ONLY: dict[int, tuple[set[str], set[int]]] = {
    PROSE_CACHE: ({"docs"}, {RUST, PROSE_RESTORE}),
    PROSE_BUILD: ({"docs"}, {RUST, PROSE_RESTORE}),
}
TRACKED = {*NEEDS, *MISS_ONLY}


def runs(condition: str, context: dict[str, object], broken: bool) -> bool:
    """Whether a step runs. A condition with no status function gets Actions' `success()`."""
    if not re.search(r"\b(?:always|cancelled|success|failure)\(\)", condition) and broken:
        return False
    # `outputs['fuzz-locks']` reads the same output as `outputs.fuzz-locks`.
    condition = re.sub(r"\['([\w-]+)'\]", r".\1", condition)
    return evaluate(condition, context, status="failure" if broken else "success")


def simulate(
    inputs: set[str],
    failing: frozenset[int] = frozenset(),
    cache_hit: bool = False,
    lint: bool = True,
) -> set[int]:
    """The tracked steps that run, with these classes on and these steps failing."""
    outputs = {"lint": lint, **{name: name in inputs for name in (*INPUTS, *OTHER_CLASSES)}}
    context: dict[str, object] = {
        f"needs.changes.outputs.{name}": "true" if on else "false" for name, on in outputs.items()
    }
    context["needs.changes.outputs.force_all"] = "false"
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
    return ran & TRACKED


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
        if (selected is None or selected & inputs) and needs <= (ran - failing):
            ran.add(i)
    return ran


SETUP = {i for i, (selected, _) in NEEDS.items() if selected is None}


FULL: set[str] = set(INPUTS)


def test_every_suite_runs_when_nothing_fails():
    assert simulate(FULL) == expected(FULL, frozenset())
    assert PINACT in simulate(FULL) and COMPLEXITY in simulate(FULL)


@pytest.mark.parametrize("name", INPUTS)
def test_each_input_selects_exactly_its_own_steps(name):
    assert simulate({name}) == expected({name}, frozenset())
    assert simulate(set()) == SETUP


def test_no_suite_runs_when_the_lint_class_is_off():
    # The binary steps serve the Markdown audit too, which reads the `docs` class alone.
    assert simulate(FULL, lint=False) - SETUP == {PROSE_RESTORE, PROSE_CACHE, PROSE_BUILD}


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
    # checked-out revision first: only the tree scan, the dependency review and the restore of
    # aqua's registry outside the checkout, which run no code from it, come between them.
    order = [CHECKOUT, TREE_SCAN, DEPENDENCY_REVIEW, AQUA_RESTORE, PINACT]
    assert order == list(range(CHECKOUT, CHECKOUT + 5))
    assert STEPS[AQUA_RESTORE]["with"]["path"] == "~/.local/share/aquaproj-aqua/registries"
    assert STEPS[PINACT]["with"]["fix"] == "false"
