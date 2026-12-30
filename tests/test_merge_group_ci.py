"""What CI steps do in a merge queue run and in a pull request run.

A queue entry runs on ``refs/heads/gh-readonly-queue/main/pr-N-<sha>`` with a
``merge_group`` payload: no ``pull_request`` object, and the diff base is
``merge_group.base_sha``.
"""

from __future__ import annotations

import json
import math
import os
import re
import subprocess
import sys
from pathlib import Path

import pytest

from tests.ci_plan_runner import run_plan_outputs
from tests.workflow_files import load

# --- a typed subset of the Actions expression language -------------------------
#
# Semantics follow docs.github.com/en/actions/reference/workflows-and-actions/
# expressions: values keep their types (null, boolean, number, string, object).
# `==` and `!=` compare strings case-insensitively; operands of different types are
# both coerced to numbers (null 0, false 0, true 1, a string is parsed as a number,
# '' is 0, anything else is NaN, which equals nothing). `a || b` and `a && b`
# return an operand, not a boolean. A missing property is null. Interpolation
# writes null as '', booleans as 'true'/'false'.

_TOKEN = re.compile(
    r"\s*(?:(?P<str>'(?:[^']|'')*')|(?P<num>-?\d+(?:\.\d+)?)"
    r"|(?P<op>\|\||&&|==|!=|!|\(|\)|,)|(?P<call>startsWith)\(|(?P<name>[A-Za-z_][\w.-]*))"
)


def _tokens(text: str) -> list[tuple[str, str]]:
    out, pos, text = [], 0, text.strip()
    while pos < len(text):
        m = _TOKEN.match(text, pos)
        assert m and m.end() > pos and m.lastgroup, (
            f"unsupported expression at {text[pos:]!r}"
        )
        out.append((m.lastgroup, m.group(m.lastgroup)))
        pos = m.end()
    return out


class _Parser:
    def __init__(self, text: str, context: dict):
        self.tokens, self.i, self.context = _tokens(text), 0, context

    def peek(self) -> str | None:
        return self.tokens[self.i][1] if self.i < len(self.tokens) else None

    def take(self) -> tuple[str, str]:
        self.i += 1
        return self.tokens[self.i - 1]

    def parse(self):
        value = self.or_()
        assert self.i == len(self.tokens), f"trailing tokens {self.tokens[self.i :]}"
        return value

    def or_(self):
        value = self.and_()
        while self.peek() == "||":
            self.take()
            right = self.and_()
            value = value if truthy(value) else right
        return value

    def and_(self):
        value = self.compare()
        while self.peek() == "&&":
            self.take()
            right = self.compare()
            value = right if truthy(value) else value
        return value

    def compare(self):
        value = self.unary()
        if self.peek() in ("==", "!="):
            op = self.take()[1]
            equal = loose_equal(value, self.unary())
            value = equal if op == "==" else not equal
        return value

    def unary(self):
        if self.peek() == "!":
            self.take()
            return not truthy(self.unary())
        return self.primary()

    def primary(self):
        kind, text = self.take()
        if kind == "call":
            left = self.or_()
            assert self.take()[1] == ","
            right = self.or_()
            assert self.take()[1] == ")"
            return str(left or "").casefold().startswith(str(right or "").casefold())
        if text == "(":
            value = self.or_()
            assert self.take()[1] == ")"
            return value
        if kind == "str":
            return text[1:-1].replace("''", "'")
        if kind == "num":
            return float(text) if "." in text else int(text)
        assert kind == "name", text
        if text in ("true", "false", "null"):
            return {"true": True, "false": False, "null": None}[text]
        value = self.context
        for key in text.split("."):
            value = value.get(key) if isinstance(value, dict) else None
        return value


def _number(value) -> float:
    if value is None:
        return 0.0
    if isinstance(value, bool):
        return float(value)
    if isinstance(value, (int, float)):
        return float(value)
    if isinstance(value, str):
        if value.strip() == "":
            return 0.0
        if re.fullmatch(r"\s*-?\d+(\.\d+)?([eE][-+]?\d+)?\s*", value):
            return float(value)
    return math.nan


def loose_equal(left, right) -> bool:
    if type(left) is type(right) or (
        isinstance(left, (int, float))
        and isinstance(right, (int, float))
        and not isinstance(left, bool)
        and not isinstance(right, bool)
    ):
        if isinstance(left, str) and isinstance(right, str):
            return left.casefold() == right.casefold()
        if isinstance(left, (dict, list)):
            return left is right
        return left == right
    return _number(left) == _number(right)


def truthy(value) -> bool:
    if isinstance(value, float) and math.isnan(value):
        return False
    return value not in (None, False, 0, "")


def value_of(expression: str, context: dict):
    """The typed value of one expression, with or without its `${{ }}` wrapper."""
    text = " ".join(expression.split())
    if m := re.fullmatch(r"\$\{\{(.*)\}\}", text):
        text = m.group(1)
    return _Parser(text, context).parse()


def condition(expression: str, context: dict) -> bool:
    """Whether an `if:` with this expression runs."""
    return truthy(value_of(expression, context))


def _interpolate(value) -> str:
    if value is None:
        return ""
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, float) and value.is_integer():
        return str(int(value))
    return str(value)


def evaluate(template: str, context: dict) -> str:
    """Interpolate every `${{ }}` in a template, as Actions writes it to a string."""
    assert "${{" in template, template
    return re.sub(
        r"\$\{\{(.*?)\}\}",
        lambda m: _interpolate(_Parser(m.group(1), context).parse()),
        template,
        flags=re.DOTALL,
    )


@pytest.mark.parametrize(
    ("expression", "context", "expected"),
    [
        ("x == 'true'", {"x": True}, False),
        ("x != 'true'", {"x": True}, True),
        ("x == true", {"x": True}, True),
        ("x != true", {}, True),
        ("x == false", {}, True),
        ("x == 'TRUE'", {"x": "true"}, True),
        ("x == 0", {"x": ""}, True),
        ("x == '3.14'", {"x": 3.14}, True),
        ("x == 3.14", {"x": "3.14"}, True),
        ("x == 3.1", {"x": "3.10"}, True),
        ("x == '3.1'", {"x": "3.10"}, False),
        ("x == 'abc'", {"x": 0}, False),
        ("x || 'b'", {"x": ""}, "b"),
        ("x && 'b'", {"x": 0}, 0),
        ("!(x == 'a') && y", {"x": "b", "y": "c"}, "c"),
    ],
)
def test_evaluator_models_actions_types_and_coercion(expression, context, expected):
    assert value_of(expression, context) == expected


PULL_REQUEST = {
    "event_name": "pull_request",
    "ref": "refs/pull/7/merge",
    "event": {"pull_request": {"number": 7}},
}
MERGE_GROUP = {
    "event_name": "merge_group",
    "ref": "refs/heads/gh-readonly-queue/main/pr-7-aaaa",
    "event": {"merge_group": {"base_sha": "b" * 40, "head_sha": "c" * 40}},
}
def ctx(context: dict) -> dict:
    return {"github": context}


PUSH_MAIN = {"event_name": "push", "ref": "refs/heads/main", "sha": "1" * 40}
def rust_cache_steps() -> dict[tuple[str, str], dict]:
    found = {}
    for workflow in ("test.yml", "heavy.yml", "docs-site.yml", "action-test.yml"):
        for name, job in load(workflow)["jobs"].items():
            for step in job.get("steps", []):
                if step.get("uses", "").startswith("Swatinem/rust-cache@"):
                    # fast-checks holds two caches: the generated part's and the plugin checks'.
                    part = ":plugins" if step.get("name", "").startswith("Plugins:") else ""
                    found[(workflow, name + part)] = step
    return found


# Parsed once: the inventory, the save policy and the shared-key checks read the same steps.
RUST_CACHE_STEPS = rust_cache_steps()


def test_every_rust_cache_step_is_checked():
    assert set(RUST_CACHE_STEPS) == {
        ("test.yml", "rust-static"),
        ("test.yml", "rust-cache-warm"),
        ("test.yml", "rust"),
        ("test.yml", "rust-doctests"),
        ("test.yml", "rust-build-checks"),
        ("heavy.yml", "rust"),
        ("test.yml", "rust-os"),
        ("test.yml", "rust-os-macos"),
        ("test.yml", "pytest"),
        ("test.yml", "fast-checks"),
        ("test.yml", "fast-checks:plugins"),
        ("docs-site.yml", "build"),
        ("action-test.yml", "action"),
    }


# --- per-event matrices -------------------------------------------------------
# (the partition-aware cache guard is test_rust_cache_saved_by_one_row_per_platform below)

def planned_rust(
    event: str, affected: str = "--workspace", mode: str | None = None, packages: str = ""
) -> dict[str, str]:
    """The Rust matrix outputs that ci_plan.py writes for `event` (a push writes none).

    `mode` is the Rust test selection; None leaves the unnarrowed mode for the flags.
    `packages` are the ones a filtered selection builds, by default `affected`.
    """
    packages = packages or affected
    scope = "all" if affected == "--workspace" else "scoped"
    selection = {}
    if mode is not None:
        selection = {
            "RUST_TESTS_MODE": mode,
            "RUST_TESTS_FILTER": "rdeps(=a)" if mode == "filtered" else "",
            "RUST_TESTS_PACKAGES": packages if mode == "filtered" else "",
        }
    written, printed = run_plan_outputs(
        {
            "EVENT_NAME": event,
            "FORCE_ALL": "true" if scope == "all" else "false",
            "RUST": "true",
            "RUST_SCOPE": scope,
            "RUST_MODIFIED": affected,
            "RUST_AFFECTED": affected,
            **selection,
        }
    )
    assert written is not None, printed
    return written


EVERY_PYTHON = ["3.11", "3.12", "3.13", "3.14"]
@pytest.mark.parametrize(
    ("event", "affected", "mode", "parts", "profile"),
    [
        ("pull_request", "--workspace", "all", 6, "ci-pr"),
        # A selection narrowed to a few crates runs one leg: every leg restores the cache
        # and builds the same packages again.
        ("pull_request", "-p a", "filtered", 1, "ci-pr"),
        ("pull_request", "-p a -p b -p c", "filtered", 1, "ci-pr"),
        ("pull_request", "-p a -p b -p c -p d", "filtered", 6, "ci-pr"),
        # The count is of the packages the selection builds, not of cargo-delta's crates.
        ("pull_request", "-p a", ("filtered", "-p a -p b -p c -p d"), 6, "ci-pr"),
        # A selection of every test runs every leg, however few crates cargo-delta named.
        ("pull_request", "-p a", "all", 6, "ci-pr"),
        ("merge_group", "--workspace", "all", 6, "ci"),
        ("workflow_dispatch", "--workspace", "all", 6, "ci-pr"),
        ("schedule", "--workspace", "all", 6, "ci-pr"),
    ],
)
def test_the_plan_sizes_the_rust_shards_and_picks_the_profile(
    event, affected, mode, parts, profile
):
    mode, packages = mode if isinstance(mode, tuple) else (mode, "")
    written = planned_rust(event, affected, mode, packages)
    assert json.loads(written["rust_parts"]) == list(range(1, parts + 1))
    assert written["rust_parts_total"] == str(parts)
    assert written["rust_profile"] == profile


# --- draft pull requests -----------------------------------------------------

DRAFT_PR = {**PULL_REQUEST, "event": {"pull_request": {"number": 7, "draft": True}}}
READY_PR = {**PULL_REQUEST, "event": {"pull_request": {"number": 7, "draft": False}}}
TAG_PUSH = {"event_name": "push", "ref": "refs/tags/v3.0.0"}
NOT_DRAFT = [READY_PR, MERGE_GROUP, PUSH_MAIN, TAG_PUSH]
NOT_DRAFT_IDS = ["ready", "queue", "main", "tag"]


# The shared ci-gate (ci-workflows v3.10.1, ci-gate.yml) reads a draft from this expression.
GATE_DRAFT = "${{ github.event.pull_request.draft == true }}"


def test_the_gate_sees_a_draft():
    assert evaluate(GATE_DRAFT, ctx(DRAFT_PR)) == "true"


@pytest.mark.parametrize("context", NOT_DRAFT, ids=NOT_DRAFT_IDS)
def test_the_gate_sees_no_draft_otherwise(context):
    assert evaluate(GATE_DRAFT, ctx(context)) == "false"


@pytest.mark.parametrize("operator", ["!=", "=="])
def test_a_guard_comparing_draft_to_a_string_is_caught(operator):
    # draft is a boolean: `draft != 'true'` is true for a draft (true is coerced to 1,
    # 'true' to NaN), so such a guard would run the job. The root-job tests catch it.
    guard = f"github.event.pull_request.draft {operator} 'true'"
    assert condition(guard, ctx(DRAFT_PR)) is (operator == "!=")


# --- schema additive-only check ------------------------------------------------

SCHEMA_STEP = next(
    s
    for s in load("test.yml")["jobs"]["test-tools"]["steps"]
    if s.get("name") == "Schema additive-only check"
)


def run_schema_step(tmp_path: Path, context: dict) -> tuple[list[str], list[str]]:
    """Run the step's script with stub ``git`` and ``uv``; return both call logs."""
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    calls = tmp_path / "calls"
    git = bin_dir / "git"
    git.write_text(
        f'#!/bin/sh\necho "git $*" >> "{calls}"\n'
        'if [ "$1" = merge-base ]; then echo MERGEBASE; fi\n'
    )
    git.chmod(0o755)
    python = bin_dir / "uv"
    python.write_text(f'#!/bin/sh\necho "uv $*" >> "{calls}"\n')
    python.chmod(0o755)
    env = {
        key: evaluate(value, ctx(context)) for key, value in SCHEMA_STEP["env"].items()
    }
    done = subprocess.run(
        ["bash", "-c", SCHEMA_STEP["run"]],
        env={**os.environ, **env, "PATH": f"{bin_dir}:{os.environ['PATH']}"},
        capture_output=True,
        text=True,
        check=False,
    )
    assert done.returncode == 0, done.stderr
    lines = calls.read_text().splitlines()
    return [x for x in lines if x.startswith("git")], [
        x for x in lines if x.startswith("uv")
    ]


def test_schema_check_compares_a_queue_entry_with_the_group_base(tmp_path):
    _, python = run_schema_step(tmp_path, MERGE_GROUP)
    assert python == [f"uv run --no-sync python scripts/contract/schema_compat.py --base {'b' * 40}"]


def test_schema_check_compares_a_pull_request_with_its_merge_base(tmp_path):
    pull = {**PULL_REQUEST, "base_ref": "main"}
    git, python = run_schema_step(tmp_path, pull)
    assert "git merge-base origin/main HEAD" in git
    assert python == ["uv run --no-sync python scripts/contract/schema_compat.py --base MERGEBASE"]


# --- Rust scope: only pull requests narrow ------------------------------------

SCOPE_SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "ci" / "rust_scope.py"
CHANGES_STEPS = load("test.yml")["jobs"]["changes"]["steps"]
FORCE_STEP = next(s for s in CHANGES_STEPS if s.get("id") == "force")
def changes_scope(event: str, routing_changed: bool, tmp_path: Path) -> dict[str, str]:
    """Run the force step, then the scope script with a cargo-delta that must not run."""
    out = tmp_path / "force_output"
    out.touch()
    subprocess.run(
        ["bash", "-c", FORCE_STEP["run"]],
        env={
            **os.environ,
            "EVENT_NAME": event,
            "ROUTING_CHANGED": "true" if routing_changed else "false",
            "GITHUB_OUTPUT": str(out),
        },
        check=True,
    )
    forced = out.read_text().strip() == "force_all=true"
    tripwire = tmp_path / "ran"
    stub = tmp_path / "stub"
    stub.write_text(f"#!/bin/sh\ntouch {tripwire}\nexit 1\n")
    stub.chmod(0o755)
    scope_out = tmp_path / "scope_output"
    scope_out.touch()
    subprocess.run(
        [sys.executable, str(SCOPE_SCRIPT), "--delta", str(stub)],
        env={
            **os.environ,
            "EVENT_NAME": event,
            "BASE_REF": "main",
            # The workflow passes `force_all || rust != 'true'`; with Rust routed it is force_all.
            "FORCE_ALL": "true" if forced else "false",
            "GITHUB_OUTPUT": str(scope_out),
        },
        check=True,
        capture_output=True,
    )
    result = dict(line.split("=", 1) for line in scope_out.read_text().splitlines())
    result["asked_cargo_delta"] = str(tripwire.exists())
    return result


@pytest.mark.parametrize("event", ["merge_group", "push"])
def test_the_queue_and_main_run_the_whole_workspace_without_cargo_delta(
    event, tmp_path
):
    assert changes_scope(event, False, tmp_path) == {
        "rust_scope": "all",
        "rust_modified": "--workspace",
        "rust_affected": "--workspace",
        "asked_cargo_delta": "False",
    }


def test_editing_the_routing_runs_the_whole_workspace_even_on_a_pull_request(tmp_path):
    outputs = changes_scope("pull_request", True, tmp_path)
    assert outputs["rust_scope"] == "all"
    assert outputs["asked_cargo_delta"] == "False"


def test_a_pull_request_asks_cargo_delta_and_a_failing_answer_widens_to_all(tmp_path):
    outputs = changes_scope("pull_request", False, tmp_path)
    assert outputs["asked_cargo_delta"] == "True"
    assert outputs["rust_scope"] == "all"


# --- the TypeScript SDK workflow reports one required check ---------------------

def _ts_sdk() -> dict:
    return load("ts-sdk.yml")


def test_ts_sdk_verdict_always_runs_and_fails_only_on_a_failed_or_cancelled_job():
    jobs = _ts_sdk()["jobs"]
    verdict = jobs["verdict"]
    (step,) = verdict["steps"]
    script = step["run"]

    def run(results: str) -> int:
        env = {**os.environ, "RESULTS": results}
        return subprocess.run(["bash", "-ec", script], env=env, capture_output=True, check=False).returncode

    assert run("success skipped skipped skipped") == 0
    assert run("success success success skipped") == 0
    assert run("skipped skipped skipped skipped") == 0
    assert run("success failure skipped skipped") == 1
    assert run("success cancelled skipped skipped") == 1
