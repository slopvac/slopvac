"""Required checks must mean the same thing in a merge queue run as in a PR run.

A queue entry runs on ``refs/heads/gh-readonly-queue/main/pr-N-<sha>`` with a
``merge_group`` payload: no ``pull_request`` object, and the diff base is
``merge_group.base_sha``.
"""

from __future__ import annotations

import fnmatch
import json
import math
import os
import re
import shlex
import subprocess
import sys
from pathlib import Path
from typing import cast

import pytest

from tests.ci_plan_runner import run_plan_outputs
from tests.workflow_expr import evaluate as evaluate_expr
from tests.workflow_expr import render
from tests.workflow_expr import value as expression_value
from tests.workflow_files import load

WORKFLOWS = Path(__file__).resolve().parents[1] / ".github" / "workflows"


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
OTHER_ENTRY = {
    "event_name": "merge_group",
    "ref": "refs/heads/gh-readonly-queue/main/pr-8-dddd",
    "event": {"merge_group": {"base_sha": "c" * 40, "head_sha": "e" * 40}},
}


def ctx(context: dict) -> dict:
    return {"github": context}


def flat(context: dict) -> dict:
    """The `github` context as the dotted keys that tests/workflow_expr.py reads."""
    found: dict = {}

    def walk(prefix: str, value: object) -> None:
        found[prefix] = value
        if isinstance(value, dict):
            for key, inner in value.items():
                walk(f"{prefix}.{key}", inner)

    walk("github", context)
    return found


def test_ci_runs_on_merge_group_checks_requested():
    assert load("test.yml")["on"]["merge_group"] == {"types": ["checks_requested"]}


PUSH_MAIN = {"event_name": "push", "ref": "refs/heads/main", "sha": "1" * 40}
NEXT_PUSH = {"event_name": "push", "ref": "refs/heads/main", "sha": "2" * 40}
NIGHTLY = {"event_name": "schedule", "ref": "refs/heads/main", "sha": "1" * 40}
MANUAL = {**NIGHTLY, "event_name": "workflow_dispatch"}


def test_concurrency_group_is_unique_per_run():
    template = load("test.yml")["concurrency"]["group"]
    # Every run but a pull request keys on its own run id, so two queue entries, two pushes
    # or two full runs on one commit never share a group.
    contexts = (
        PULL_REQUEST,
        {**MERGE_GROUP, "sha": "c" * 40, "run_id": 11},
        {**OTHER_ENTRY, "sha": "e" * 40, "run_id": 12},
        {**PUSH_MAIN, "run_id": 13},
        {**NEXT_PUSH, "run_id": 14},
        {**NIGHTLY, "run_id": 15},
        {**MANUAL, "run_id": 16},
    )
    groups = [render(template, flat(c)) for c in contexts]
    assert groups == [
        "ci-pr-7",
        "ci-merge_group-" + "c" * 40 + "-11",
        "ci-merge_group-" + "e" * 40 + "-12",
        "ci-push-" + "1" * 40 + "-13",
        "ci-push-" + "2" * 40 + "-14",
        "ci-schedule-" + "1" * 40 + "-15",
        "ci-workflow_dispatch-" + "1" * 40 + "-16",
    ]


def test_every_accuracy_run_has_a_group_of_its_own():
    # A pending run is replaced when a third run enters its group, cancel-in-progress or
    # not, so two pushes and a nightly call on main must never share one.
    concurrency = load("accuracy.yml")["concurrency"]
    contexts = (
        {**PUSH_MAIN, "run_id": 21},
        {**NEXT_PUSH, "run_id": 22},
        {**NIGHTLY, "run_id": 23},
    )
    groups = [render(concurrency["group"], flat(c)) for c in contexts]
    assert groups == ["accuracy-21", "accuracy-22", "accuracy-23"]
    assert concurrency["cancel-in-progress"] == "false"


@pytest.mark.parametrize(
    "action", ["opened", "synchronize", "reopened", "ready_for_review"]
)
def test_every_pull_request_run_keeps_the_group_of_its_pull_request(action):
    template = load("test.yml")["concurrency"]["group"]
    event = {"action": action, "pull_request": {"number": 7}}
    assert render(template, flat({**PULL_REQUEST, "event": event})) == "ci-pr-7"


# A false expression yields the boolean false, which Actions renders as 'false'.
@pytest.mark.parametrize(
    ("context", "cancels"),
    [(PULL_REQUEST, "true"), (MERGE_GROUP, "false"), (PUSH_MAIN, "false"), (NIGHTLY, "false")],
)
def test_only_pull_request_runs_cancel_a_superseded_run(context, cancels):
    template = load("test.yml")["concurrency"]["cancel-in-progress"]
    assert evaluate(template, ctx(context)) == cancels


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


# The shards, the doctests and the OS legs restore rust-cache-warm's entry and never save. The two caches of
# fast-checks save only on main, where nightly.yml writes the same keys (the job skips pushes).
RESTORE_ONLY = {
    ("test.yml", "rust-doctests"),
    ("test.yml", "rust"),
    ("test.yml", "rust-os"),
    ("test.yml", "rust-os-macos"),
}


@pytest.mark.parametrize(
    ("context", "saves"),
    [(PUSH_MAIN, "true"), (NIGHTLY, "true"), (PULL_REQUEST, "false"), (MERGE_GROUP, "false")],
)
@pytest.mark.parametrize("where", sorted(set(RUST_CACHE_STEPS) - RESTORE_ONLY))
def test_rust_cache_is_saved_only_from_main(where, context, saves):
    step = RUST_CACHE_STEPS[where]
    assert evaluate(step["with"]["save-if"], ctx(context)) == saves


def test_the_fast_checks_caches_use_the_keys_that_nightly_writes():
    generated = RUST_CACHE_STEPS[("test.yml", "fast-checks")]["with"]
    plugins = RUST_CACHE_STEPS[("test.yml", "fast-checks:plugins")]["with"]
    assert (generated["key"], plugins["key"]) == ("generated", "plugins")
    assert generated["add-job-id-key"] == plugins["add-job-id-key"] == "false"


def test_the_os_surface_job_only_restores_the_cache_heavy_yml_saves():
    step = RUST_CACHE_STEPS[("test.yml", "rust-os")]
    assert str(step["with"]["save-if"]).lower() == "false"


def test_the_shards_and_doctests_restore_the_cache_the_warm_up_job_saves():
    # The shards and rust-doctests never save; they read the cache rust-cache-warm saves on
    # main under the same shared key, so six shards never race to save it.
    warm = RUST_CACHE_STEPS[("test.yml", "rust-cache-warm")]["with"]
    assert warm["shared-key"] == "linux-x64"
    # A cache step that never executes warms nothing: no falsy step condition anywhere.
    for event, where in (
        ("push", ("test.yml", "rust-cache-warm")),
        ("pull_request", ("test.yml", "rust")),
        ("merge_group", ("test.yml", "rust")),
        ("pull_request", ("test.yml", "rust-doctests")),
        ("merge_group", ("test.yml", "rust-doctests")),
    ):
        step = RUST_CACHE_STEPS[where]
        if "if" in step:
            assert evaluate_expr(str(step["if"]).lower(), {"github.event_name": event}) is True, where
    for where in (("test.yml", "rust"), ("test.yml", "rust-doctests")):
        restore = RUST_CACHE_STEPS[where]["with"]
        assert restore["shared-key"] == warm["shared-key"]
        assert restore["save-if"] == "false"
    # Merge groups restore main's cache and never save.
    assert evaluate(warm["save-if"], ctx(MERGE_GROUP)) == "false"


# --- per-event matrices -------------------------------------------------------
# (the partition-aware cache guard is test_rust_cache_saved_by_one_row_per_platform below)

TEST_JOBS = load("test.yml")["jobs"]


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


def matrix_axis(job: str, axis: str, context: dict) -> list:
    template = " ".join(TEST_JOBS[job]["strategy"]["matrix"][axis].split())
    found = re.fullmatch(r"\$\{\{ fromJSON\((.*)\) \}\}", template)
    assert found, f"{job}.{axis} is not a fromJSON matrix: {template!r}"
    inner = found.group(1)
    outputs = {}
    if context["event_name"] != "push":
        outputs = planned_rust(context["event_name"])
    needs = {"changes": {"outputs": {"rust_parts": outputs.get("rust_parts", "")}}}
    return json.loads(evaluate("${{ " + inner + " }}", {**ctx(context), "needs": needs}))


# Leg name -> (runner, cross target). Copied from the static matrix this replaced.
EVERY_RUST_LEG = {
    "linux-x64": ("ubuntu-latest", None),
    "linux-arm64": ("ubuntu-24.04-arm", None),
    "linux-x64-musl": ("ubuntu-latest", "x86_64-unknown-linux-musl"),
    "linux-arm64-musl": ("ubuntu-24.04-arm", "aarch64-unknown-linux-musl"),
    "macos-arm64": ("macos-latest", None),
}
EVERY_PYTHON = ["3.11", "3.12", "3.13", "3.14"]
HEAVY_RUST = load("heavy.yml")["jobs"]["rust"]


def test_the_rust_shards_take_their_count_and_profile_from_the_plan():
    env = TEST_JOBS["rust"]["env"]
    assert env["PART"] == "${{ matrix.part }}"
    assert env["PARTS"] == "${{ needs.changes.outputs.rust_parts_total }}"
    assert env["PROFILE"] == "${{ needs.changes.outputs.rust_profile }}"
    test = next(s for s in TEST_JOBS["rust"]["steps"] if s.get("name") == "Test")
    words = test["run"].split()
    assert words[words.index("--partition") + 1] == '"hash:$PART/$PARTS"'
    assert words[words.index("--profile") + 1] == '"$PROFILE"'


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


def test_the_junit_report_is_uploaded_from_the_profile_that_ran():
    upload = next(s for s in TEST_JOBS["rust"]["steps"] if s.get("name") == "Upload JUnit report")
    assert upload["with"]["path"] == "target/nextest/${{ env.PROFILE }}/junit.xml"


def test_every_event_tests_rust_on_linux_x64_in_the_planned_shards():
    # The other platform legs are the heavy tier, in heavy.yml.
    strategy = TEST_JOBS["rust"]["strategy"]
    assert strategy["fail-fast"] == "false"
    for context in (PULL_REQUEST, NIGHTLY, MANUAL):
        assert matrix_axis("rust", "part", context) == [1, 2, 3, 4, 5, 6]
    assert matrix_axis("rust", "part", MERGE_GROUP) == [1, 2, 3, 4, 5, 6]


def rust_row(name, part=None):
    """The exact matrix row a leg must have; `part` is the nextest partition, if split."""
    runner, target = EVERY_RUST_LEG[name]
    row = {"name": name, "os": runner}
    if target:
        row["target"] = target
        row["musl"] = "true"
    if name != "linux-x64":
        row["surface"] = "true"
    if name.startswith("macos-"):
        row["timeout"] = "90"
    if part:
        row["part"], row["parts"] = part, "2"
    return row


def split(name):
    return [rust_row(name, "1"), rust_row(name, "2")]


HEAVY_ROWS = [
    *split("linux-x64"),
    rust_row("linux-arm64"),
    rust_row("linux-x64-musl"),
    rust_row("linux-arm64-musl"),
    rust_row("macos-arm64"),
]


def test_the_heavy_tier_runs_every_platform_leg():
    # Every row is compared whole, so a partition cannot lose its runner, target or timeout.
    assert HEAVY_RUST["strategy"]["matrix"]["include"] == HEAVY_ROWS
    assert HEAVY_RUST["strategy"]["fail-fast"] == "false"


def test_the_heavy_legs_get_60_minutes_and_macos_90():
    template = HEAVY_RUST["timeout-minutes"]
    assert evaluate(template, {"matrix": {"timeout": "90"}}) == "90"
    assert evaluate(template, {"matrix": {}}) == "60"


def rust_cache_save_if(where=("heavy.yml", "rust")) -> str:
    return RUST_CACHE_STEPS[where]["with"]["save-if"]


@pytest.mark.parametrize("context", [NIGHTLY, MANUAL], ids=["nightly", "manual"])
def test_heavy_rust_cache_saved_by_one_row_per_platform(context):
    # Both partitions of a split leg restore the cache; only partition 1 saves it.
    saved = [
        row
        for row in HEAVY_ROWS
        if evaluate(rust_cache_save_if(), {**ctx(context), "matrix": row}) == "true"
    ]
    assert sorted(r["name"] for r in saved) == sorted({r["name"] for r in HEAVY_ROWS})
    assert all(r.get("part", "1") == "1" for r in saved)


@pytest.mark.parametrize("context", [PULL_REQUEST, MERGE_GROUP], ids=["pr", "queue"])
def test_heavy_rust_cache_is_never_saved_off_main(context):
    for row in HEAVY_ROWS:
        got = evaluate(rust_cache_save_if(), {**ctx(context), "matrix": row})
        assert got == "false"


@pytest.mark.parametrize("workflow", ["test.yml", "nightly.yml"])
def test_no_job_condition_excludes_merge_group_by_ref_or_pull_request_only(workflow):
    for name, job in load(workflow)["jobs"].items():
        condition = str(job.get("if", ""))
        assert "refs/heads/main" not in condition, name
        # The metadata predicate (a body edit or a label) is pull_request only by design; the
        # root-job tests below show `changes` and `ci-gate` still run in the queue.
        if workflow == "test.yml" and name in ("changes", "ci-gate", "ci-gate-carry"):
            continue
        if "'pull_request'" in condition:
            assert "'merge_group'" in condition, name


def test_agnix_diff_base_uses_the_merge_group_base():
    lint = load("test.yml")["jobs"]["fast-checks"]
    env = next(
        s for s in lint["steps"] if s.get("name") == "workflow-lint: check the PR agnix inputs"
    )["env"]
    base = env["BASE_SHA"]
    assert evaluate(base, ctx(MERGE_GROUP)) == "b" * 40
    pr = {**PULL_REQUEST, "event": {"pull_request": {"base": {"sha": "a" * 40}}}}
    assert evaluate(base, ctx(pr)) == "a" * 40


# --- draft pull requests -----------------------------------------------------

DRAFT_PR = {**PULL_REQUEST, "event": {"pull_request": {"number": 7, "draft": True}}}
READY_PR = {**PULL_REQUEST, "event": {"pull_request": {"number": 7, "draft": False}}}
# A ready PR converted back to a draft.
CONVERTED = {
    **PULL_REQUEST,
    "event": {
        "action": "converted_to_draft",
        "pull_request": {"number": 7, "draft": True},
    },
}
TAG_PUSH = {"event_name": "push", "ref": "refs/tags/v3.0.0"}
NOT_DRAFT = [READY_PR, MERGE_GROUP, PUSH_MAIN, TAG_PUSH]
NOT_DRAFT_IDS = ["ready", "queue", "main", "tag"]


# codspeed.yml is report-only: it runs on a draft too, so the benchmark report shows before a
# pull request is ready, and it never runs in the merge queue. mutation.yml is report-only as
# well (no gate): its diff job skips a draft and it never runs in the queue. Each has its own
# test below.
REPORT_ONLY_WORKFLOWS = {"codspeed.yml", "mutation.yml"}
# publish-crates.yml only dry-runs `cargo publish` on a pull request (path-filtered, no secret,
# no gate, nothing needs it); the publish itself is a manual dispatch. Its types are the
# default three, so it runs on a draft and never in the queue, like codspeed.yml.
REPORT_ONLY_WORKFLOWS = REPORT_ONLY_WORKFLOWS | {"publish-crates.yml"}
# journeys-pty.yml runs pty_test.sh for a change to the journey pty wrapper (path-filtered, no
# secret, not a required check, nothing needs it). Its types are the default three, and it never
# runs in the queue.
REPORT_ONLY_WORKFLOWS = REPORT_ONLY_WORKFLOWS | {"journeys-pty.yml"}


def test_the_journeys_pty_workflow_is_path_filtered_and_never_runs_in_the_queue():
    workflow = load("journeys-pty.yml")
    assert "merge_group" not in workflow["on"]
    assert "types" not in workflow["on"]["pull_request"]
    assert workflow["on"]["pull_request"]["paths"]
    assert all("needs" not in job for job in workflow["jobs"].values())


def pull_request_workflows() -> dict[str, dict]:
    found = {}
    for path in sorted(WORKFLOWS.glob("*.yml")):
        if path.name in REPORT_ONLY_WORKFLOWS:
            continue
        workflow = load(path.name)
        triggers = workflow["on"]
        if "pull_request" in (
            triggers if isinstance(triggers, (dict, list)) else [triggers]
        ):
            found[path.name] = workflow
    return found


def runs(expression: str, context: dict) -> bool:
    return condition(expression, ctx(context))


def test_every_pull_request_workflow_runs_when_a_draft_is_marked_ready():
    workflows = pull_request_workflows()
    assert set(workflows) == {
        "release-gate.yml",
        "release-guards.yml",
        "release.yml",
        "test.yml",
        "ts-sdk.yml",
        "validation-plugins.yml",
        "wheels.yml",
    }
    # test.yml also listens for `edited`, `labeled` and `unlabeled`: a body edit or a label other
    # than `ci:heavy` and `no-hand-json-growth` is carried by `ci-gate-carry` (tests/test_ci_routing.py), the rest runs for real.
    for name, workflow in workflows.items():
        expected = [
            "opened",
            "synchronize",
            "reopened",
            "ready_for_review",
            "converted_to_draft",
        ]
        if name == "test.yml":
            expected = ["opened", "edited", *expected[1:], "labeled", "unlabeled"]
        # release-guards.yml reads the body, so an edit runs it again.
        if name == "release-guards.yml":
            expected = ["opened", "edited", *expected[1:]]
        assert workflow["on"]["pull_request"]["types"] == expected, name


def test_the_codspeed_workflow_reports_on_a_draft_and_never_runs_in_the_queue():
    workflow = load("codspeed.yml")
    assert "merge_group" not in workflow["on"]
    assert workflow["on"]["pull_request"]["types"] == [
        "opened",
        "synchronize",
        "reopened",
    ]
    # A pull request's runs share one group, so a push cancels the older run. Every other
    # event keys on its own run.
    group = workflow["concurrency"]["group"]
    assert render(group, flat(PULL_REQUEST)) == "codspeed-pr-7"
    assert render(group, flat({**PUSH_MAIN, "run_id": 13})) == "codspeed-run-13"
    # No other workflow or gate needs it: its own `plan` job is the only `needs`, and no
    # workflow needs it.
    assert workflow["permissions"] == {}
    for name, job in workflow["jobs"].items():
        if name == "plan":
            assert "needs" not in job
            assert job["permissions"] == {"contents": "read"}
            continue
        assert job["needs"] == "plan"
        assert job["permissions"] == {"contents": "read", "id-token": "write"}
    for path in WORKFLOWS.glob("*.yml"):
        for job in load(path.name)["jobs"].values():
            assert "codspeed" not in str(job.get("needs", ""))


def test_the_heavy_verdict_is_folded_into_ci_gate():
    jobs = load("test.yml")["jobs"]
    gate = jobs["ci-gate"]
    # BaseLoader keeps every scalar a string.
    assert gate["with"]["heavy-gate"] == "true"
    # No bot-login: a release PR skips the dispatch-only heavy tier, and must not fail for it.
    assert "bot-login" not in gate["with"]
    # ci-gate's `heavy-gate` step reads the job named by `heavy-job` (default `heavy`) out of
    # `needs` and fails the verdict unless its result is success; the step is skipped when
    # the job was. So heavy must be that job and be in `needs`, and heavy.yml's own gate job
    # must be off, or a second gate would judge the tier.
    assert gate["with"].get("heavy-job", "heavy") == "heavy"
    assert "heavy" in gate["needs"]
    assert jobs["heavy"]["uses"] == "./.github/workflows/heavy.yml"
    assert jobs["heavy"]["with"] == {"gate": "false"}
    called = load("heavy.yml")
    assert called["on"]["workflow_call"]["inputs"]["gate"]["default"] == "true"
    assert called["jobs"]["heavy-gate"]["if"] == "${{ always() && inputs.gate }}"


@pytest.mark.parametrize(
    ("context", "status", "runs"),
    [
        (MANUAL, "success", True),
        # An upstream failure skips the heavy tier; ci-gate then fails it, because the plan
        # selects heavy on a dispatch and a selected job that skipped is a failure.
        (MANUAL, "failure", False),
        (PULL_REQUEST, "success", False),
    ],
    ids=["dispatch", "dispatch-after-failure", "pull-request"],
)
def test_the_heavy_job_runs_on_a_dispatch_only(context, status, runs):
    heavy = load("test.yml")["jobs"]["heavy"]
    flags = {"needs.changes.outputs.heavy": "true" if context is MANUAL else "false"}
    assert evaluate_expr(heavy["if"], {**flat(context), **flags}, status=status) is runs


# Every other job needs one of these, so a draft that skips them skips it too
# (tests/test_ci_routing.py).
ROOT_JOBS = [
    ("release-gate.yml", "release-gate"),
    ("release-gate.yml", "a11y"),
    ("release-gate.yml", "ts-sdk-referee"),
    ("release-guards.yml", "release-guards"),
    ("release.yml", "route"),
    ("test.yml", "changes"),
    ("ts-sdk.yml", "changes"),
    ("validation-plugins.yml", "validation-plugins"),
    ("wheels.yml", "build"),
    ("wheels.yml", "plugin-sdk"),
]

# Root jobs that run off a pull request only (the schedule, a dispatch, a release), so no pull request runs them.
SCHEDULED_ROOT_JOBS = [("ts-sdk.yml", "referee")]

# The metadata-only twin of ci-gate: it runs on a body edit or a label, a draft included, and
# never in the queue (tests/test_ci_routing.py covers its predicate).
METADATA_ROOT_JOBS = [("test.yml", "ci-gate-carry")]

# Root jobs that run on a push, a tag and a dispatch but never on a pull request.
OFF_PULL_REQUEST_ROOT_JOBS = [("wheels.yml", "plugin-sdk-sdist")]


def test_every_job_that_needs_nothing_is_listed_as_a_root():
    roots = [
        (name, job)
        for name, workflow in pull_request_workflows().items()
        for job, spec in workflow["jobs"].items()
        if "needs" not in spec
    ]
    assert sorted(roots) == sorted(ROOT_JOBS + SCHEDULED_ROOT_JOBS + OFF_PULL_REQUEST_ROOT_JOBS + METADATA_ROOT_JOBS
    )


@pytest.mark.parametrize(
    "context", [DRAFT_PR, CONVERTED, *NOT_DRAFT], ids=["draft", "converted", *NOT_DRAFT_IDS]
)
@pytest.mark.parametrize(("workflow", "job"), SCHEDULED_ROOT_JOBS)
def test_scheduled_root_jobs_skip_every_pull_request_and_queue_run(workflow, job, context):
    assert not runs(load(workflow)["jobs"][job]["if"], context)


@pytest.mark.parametrize(
    "context", [DRAFT_PR, CONVERTED, READY_PR], ids=["draft", "converted", "ready"]
)
@pytest.mark.parametrize(("workflow", "job"), OFF_PULL_REQUEST_ROOT_JOBS)
def test_off_pull_request_root_jobs_skip_every_pull_request(workflow, job, context):
    assert not runs(load(workflow)["jobs"][job]["if"], context)


@pytest.mark.parametrize("context", [MERGE_GROUP, PUSH_MAIN, TAG_PUSH], ids=["queue", "main", "tag"])
@pytest.mark.parametrize(("workflow", "job"), OFF_PULL_REQUEST_ROOT_JOBS)
def test_off_pull_request_root_jobs_run_elsewhere(workflow, job, context):
    assert runs(load(workflow)["jobs"][job]["if"], context) is True


@pytest.mark.parametrize("context", [DRAFT_PR, CONVERTED], ids=["draft", "converted"])
@pytest.mark.parametrize(("workflow", "job"), ROOT_JOBS)
def test_root_jobs_skip_a_draft(workflow, job, context):
    assert not runs(load(workflow)["jobs"][job]["if"], context)


@pytest.mark.parametrize("context", NOT_DRAFT, ids=NOT_DRAFT_IDS)
@pytest.mark.parametrize(("workflow", "job"), ROOT_JOBS)
def test_root_jobs_run_for_everything_but_a_draft(workflow, job, context):
    assert runs(load(workflow)["jobs"][job]["if"], context) is True


# The shared ci-gate (ci-workflows v3.10.1, ci-gate.yml) reads a draft from this expression.
GATE_DRAFT = "${{ github.event.pull_request.draft == true }}"


def test_the_gate_sees_a_draft():
    assert evaluate(GATE_DRAFT, ctx(DRAFT_PR)) == "true"


@pytest.mark.parametrize("context", NOT_DRAFT, ids=NOT_DRAFT_IDS)
def test_the_gate_sees_no_draft_otherwise(context):
    assert evaluate(GATE_DRAFT, ctx(context)) == "false"


def literal_or_evaluated(value: str, context: dict) -> str:
    return evaluate(value, context) if "${{" in value else value




def test_converting_to_draft_replaces_the_ready_run_with_a_failing_one():
    concurrency = load("test.yml")["concurrency"]
    assert render(concurrency["group"], flat(CONVERTED)) == render(
        concurrency["group"], flat(READY_PR)
    )
    assert literal_or_evaluated(concurrency["cancel-in-progress"], ctx(CONVERTED)) == (
        "true"
    )
    # The converted run sees a draft, so the shared ci-gate fails it.
    assert evaluate(GATE_DRAFT, ctx(CONVERTED)) == "true"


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


@pytest.mark.parametrize(
    ("context", "runs"),
    [(PULL_REQUEST, True), (MERGE_GROUP, True), (PUSH_MAIN, False)],
    ids=["pull_request", "merge_group", "push"],
)
def test_schema_check_runs_on_pull_request_and_merge_group_only(context, runs):
    assert condition(SCHEMA_STEP["if"], ctx(context)) is runs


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
SCOPE_STEP = next(s for s in CHANGES_STEPS if s.get("id") == "scope")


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


def test_the_scope_step_forces_everything_unless_rust_is_routed_and_unforced():
    force = SCOPE_STEP["env"]["FORCE_ALL"]
    assert "steps.force.outputs.force_all == 'true'" in force
    assert "steps.filter.outputs.rust != 'true'" in force


def test_the_changes_job_fetches_history_for_the_diff_base():
    checkout = next(s for s in CHANGES_STEPS if s["name"] == "Checkout")
    assert checkout["with"]["fetch-depth"] == "0"
    assert SCOPE_STEP["env"]["BASE_REF"] == "${{ github.base_ref }}"


# --- the security checks of Fast checks ------------------------------------------

QUICK_STEPS = TEST_JOBS["fast-checks"]["steps"]
TREE_SCAN = [
    "gitleaks", "dir", ".", "--redact", "--no-banner", "--exit-code", "1",
    "--config", ".gitleaks.toml",
    "--gitleaks-ignore-path", "$RUNNER_TEMP/gitleaks/ignore",
]


def _checkout_index(steps: list[dict]) -> int:
    (checkout,) = [
        i for i, s in enumerate(steps) if s.get("uses", "").startswith("actions/checkout@")
    ]
    return checkout


def assert_scans_on_every_event(step: dict) -> None:
    # test.yml has no schedule, so the tree scan and its install have no event condition.
    assert "if" not in step, step["name"]


def test_dependency_review_compares_the_group_base_with_the_group_head():
    review = QUICK_STEPS[_checkout_index(QUICK_STEPS) + 2]
    refs = review["with"]
    assert evaluate(refs["base-ref"], ctx(MERGE_GROUP)) == "b" * 40
    assert evaluate(refs["head-ref"], ctx(MERGE_GROUP)) == "c" * 40


def test_the_security_checks_run_before_any_code_from_the_checkout():
    # A step from the checkout (a script, a tool install from the tree) could change the
    # files or the environment the checks read, so none runs before them: gitleaks installs
    # before the checkout, and the tree scan and the merge-group dependency review follow it
    # directly. The steps are matched by what they run, not only their names, so a renamed
    # or replaced scan cannot pass for one.
    checkout = _checkout_index(QUICK_STEPS)
    restore, install = QUICK_STEPS[:checkout]
    assert restore["uses"].startswith("actions/cache/restore@")
    assert_scans_on_every_event(restore)
    assert install["name"] == "Install gitleaks"
    assert "uses" not in install
    assert_scans_on_every_event(install)
    # The install reads nothing from the workspace: no checkout exists yet, and it writes
    # only below RUNNER_TEMP.
    assert "scripts/" not in install["run"]
    assert "GITHUB_WORKSPACE" not in install["run"]
    scan, review = QUICK_STEPS[checkout + 1 : checkout + 3]
    assert "uses" not in scan
    assert_scans_on_every_event(scan)
    lines = scan["run"].replace("\\\n", " ").splitlines()
    assert [shlex.split(line) for line in lines if line.strip()] == [TREE_SCAN]
    assert "run" not in review
    assert review["uses"].startswith("actions/dependency-review-action@")


@pytest.mark.parametrize(
    ("context", "reviews"),
    [(MERGE_GROUP, True), (PULL_REQUEST, False), (MANUAL, False)],
    ids=["merge_group", "pull_request", "dispatch"],
)
def test_the_dependency_review_runs_in_the_queue_and_fails_closed(context, reviews):
    # The review is a step of fast-checks, which every queue entry runs (the plan keeps it on),
    # so a failed review fails the job and the gate. Nothing lets it fail softly.
    review = QUICK_STEPS[_checkout_index(QUICK_STEPS) + 2]
    assert evaluate_expr(review["if"], flat(context)) is reviews
    for step in QUICK_STEPS[: _checkout_index(QUICK_STEPS) + 3]:
        assert "continue-on-error" not in step
    assert "continue-on-error" not in TEST_JOBS["fast-checks"]
    assert not condition(TEST_JOBS["fast-checks"]["if"], ctx(PUSH_MAIN))
    assert condition(TEST_JOBS["fast-checks"]["if"], ctx(MERGE_GROUP))


@pytest.mark.parametrize(("workflow", "job"), [("test.yml", "static-checks"), ("nightly.yml", "static-checks")])
def test_the_supply_chain_audit_reads_the_release_workflow(workflow, job):
    # release.yml pins actions that dependency-review must attribute; an exclude that
    # matches it would drop their advisories. ci-workflows matches a pattern against the
    # path and, as a directory, against everything below it (scripts/ciwf/languages.py).
    with_ = load(workflow)["jobs"][job].get("with", {})
    excluded = with_.get("exclude-paths", "") or with_.get("supply-chain-exclude-paths", "")
    patterns = [line.strip() for line in excluded.splitlines() if line.strip()]
    path = ".github/workflows/release.yml"
    assert not any(
        fnmatch.fnmatchcase(path, p) or fnmatch.fnmatchcase(path, p.rstrip("/") + "/*")
        for p in patterns
    )


# --- the nightly scans ----------------------------------------------------------


def test_codeql_and_the_full_security_scans_run_nightly_and_on_manual_dispatch_only():
    nightly = load("nightly.yml")
    assert set(nightly["on"]) == {"schedule", "workflow_dispatch"}
    assert "codeql" in nightly["jobs"]
    # CI runs CodeQL on a manual dispatch only, never on a pull request or the queue.
    # It is a slow job: it needs the fast jobs, and a failed fast job skips it.
    codeql = TEST_JOBS["codeql"]
    assert "fast-checks" in codeql["needs"]
    for context in (PULL_REQUEST, MERGE_GROUP, PUSH_MAIN, NIGHTLY):
        assert not evaluate_expr(codeql["if"], flat(context))
    assert evaluate_expr(codeql["if"], flat(MANUAL))
    assert not evaluate_expr(codeql["if"], flat(MANUAL), status="failure")


def test_the_mutation_workflow_is_report_only_and_never_runs_in_the_queue():
    workflow = load("mutation.yml")
    assert "merge_group" not in workflow["on"]
    assert workflow["on"]["pull_request"]["types"] == [
        "opened",
        "synchronize",
        "reopened",
        "ready_for_review",
        "converted_to_draft",
    ]
    diff = workflow["jobs"]["diff"]
    assert not runs(diff["if"], DRAFT_PR)
    assert not runs(diff["if"], CONVERTED)
    assert runs(diff["if"], PULL_REQUEST)
    # No job sets the shared workflow's gate, so a low score reports and never fails.
    assert all("gate" not in job.get("with", {}) for job in workflow["jobs"].values())


# The side workflows trimmed on a pull request (slopvac-8l4.23.177.26).
def test_ts_sdk_addon_builds_one_target_on_a_pull_request_and_four_otherwise():
    include = load("ts-sdk.yml")["jobs"]["addon"]["strategy"]["matrix"]["include"]
    pr = cast("list[dict]", expression_value(include, {"github.event_name": "pull_request"}))
    assert [row["target"] for row in pr] == ["x86_64-unknown-linux-gnu"]
    for event in ("push", "schedule", "workflow_dispatch"):
        rows = cast("list[dict]", expression_value(include, {"github.event_name": event}))
        assert len(rows) == 4


TS_SDK_PLATFORM_DIRS = {
    "aarch64-apple-darwin": "darwin-arm64",
    "aarch64-unknown-linux-gnu": "linux-arm64-gnu",
    "x86_64-unknown-linux-gnu": "linux-x64-gnu",
    "x86_64-unknown-linux-musl": "linux-x64-musl",
}


def test_ts_sdk_contents_asserts_the_packed_set_before_the_checker():
    workflow = load("ts-sdk.yml")["jobs"]
    steps = workflow["contents"]["steps"]
    ids = [step.get("id") for step in steps]
    names = [step.get("name", "") for step in steps]
    asserting = [i for i, step in enumerate(steps) if "assert-packs.mjs" in step.get("run", "")]
    checker = [i for i, step in enumerate(steps) if "ciwf.package_contents" in str(step.get("run"))]
    assert len(asserting) == 1 and len(checker) == 1, names
    assert ids.index("pack") < asserting[0] < checker[0]
    step = steps[asserting[0]]
    assert shlex.split(step["run"]) == [
        "node",
        "scripts/assert-packs.mjs",
        "--platforms",
        "$PLATFORMS",
        "--tarballs",
        "$TARBALLS",
    ]
    assert step["env"]["TARBALLS"] == "${{ steps.pack.outputs.tarballs }}"
    # The asserted platforms are those the addon job builds for the same event.
    include = workflow["addon"]["strategy"]["matrix"]["include"]
    for event in ("pull_request", "push", "schedule", "workflow_dispatch"):
        rows = cast("list[dict]", expression_value(include, {"github.event_name": event}))
        built = {TS_SDK_PLATFORM_DIRS[row["target"]] for row in rows}
        asserted = expression_value(step["env"]["PLATFORMS"], {"github.event_name": event})
        assert set(cast("str", asserted).split(",")) == built, event


def test_codspeed_checks_its_inputs_in_the_simulation_job_on_a_pull_request():
    jobs = load("codspeed.yml")["jobs"]
    for job in ("benches", "exec"):
        assert jobs[job]["with"]["static-matrix"] == "${{ github.event_name == 'pull_request' }}"


def _path_filter_matches(patterns: list[str], path: str) -> bool:
    """Match a path as GitHub does: `*` stays in a segment, `**` crosses them, `**/` may be empty."""
    for pattern in patterns:
        regex = (
            re.escape(pattern)
            .replace(r"\*\*/", "\0")
            .replace(r"\*\*", ".*")
            .replace(r"\*", "[^/]*")
            .replace("\0", "(?:.*/)?")
        )
        if re.fullmatch(regex, path):
            return True
    return False


# What a pull request that touches only this path does to the workflow: start it or not.
PATH_FILTER_CASES = [
    ("release.yml", "Cargo.toml", True),
    ("release.yml", "Cargo.lock", True),
    ("release.yml", "dist-workspace.toml", True),
    ("release.yml", "crates/slopvac/Cargo.toml", True),
    ("release.yml", "crates/slopvac-plugin/Cargo.toml", True),
    ("release.yml", ".github/workflows/release.yml", True),
    ("release.yml", "scripts/release_provenance.py", True),
    ("release.yml", "crates/slopvac/src/main.rs", False),
    ("release.yml", "crates/slopvac/src/Cargo.toml", False),
    ("release.yml", "docs/release/distribution.md", False),
    ("mutation.yml", "crates/slopvac/src/main.rs", True),
    ("mutation.yml", "crates/slopvac-plugin/Cargo.toml", True),
    ("mutation.yml", "Cargo.toml", True),
    ("mutation.yml", "rust-toolchain.toml", True),
    ("mutation.yml", ".cargo/mutants.toml", True),
    ("mutation.yml", "crates/slopvac/README.md", False),
    ("mutation.yml", "Cargo.lock", False),
    ("mutation.yml", "docs/release/distribution.md", False),
]


@pytest.mark.parametrize(("name", "path", "starts"), PATH_FILTER_CASES)
def test_the_release_dry_run_and_mutation_testing_start_only_on_the_paths_they_read(
    name, path, starts
):
    patterns = load(name)["on"]["pull_request"]["paths"]
    assert _path_filter_matches(patterns, path) is starts


def test_the_other_path_filtered_workflows_list_paths():
    for name in ("validation-plugins.yml", "wheels.yml"):
        assert load(name)["on"]["pull_request"]["paths"], name


# --- the TypeScript SDK workflow reports one required check ---------------------

CHANGED_FILES = (
    "sjors-agentic/ci-workflows/actions/changed-files@e88509901a94a20ed66b45d4e8c72f76304d3209"
)


def _ts_sdk() -> dict:
    return load("ts-sdk.yml")


def test_ts_sdk_runs_on_the_merge_queue():
    assert "merge_group" in _ts_sdk()["on"]


@pytest.mark.parametrize("event", ["pull_request", "merge_group"])
def test_ts_sdk_has_no_paths_filter_on_a_pull_request_or_the_queue(event):
    # A workflow skipped by `paths:` reports no check, and a required check that never
    # reports blocks the merge. Only the `changes` job may filter.
    trigger = _ts_sdk()["on"][event]
    assert "paths" not in trigger
    assert "paths-ignore" not in trigger


def test_ts_sdk_pull_request_types_exclude_edited():
    # An `edited` run is skipped by the draft condition and would become the latest run.
    assert "edited" not in _ts_sdk()["on"]["pull_request"]["types"]


def test_ts_sdk_classifies_the_diff_in_a_pinned_changes_job():
    steps = _ts_sdk()["jobs"]["changes"]["steps"]
    uses = [step.get("uses", "") for step in steps]
    assert [u for u in uses if u.startswith("sjors-agentic/ci-workflows/actions/changed-files@")] == [
        CHANGED_FILES
    ]
    # One change-detection mechanism: dorny/paths-filter stays inside the planner (test.yml).
    assert not [u for u in uses if u.startswith("dorny/paths-filter@")]


def test_ts_sdk_changes_job_feeds_the_listed_files_and_base_to_the_classifier():
    steps = _ts_sdk()["jobs"]["changes"]["steps"]
    (step,) = [s for s in steps if s.get("id") == "filter"]
    assert step["run"] == "python3 scripts/ci/ts_sdk_paths.py"
    assert step["env"]["CHANGED_FILES"] == "${{ steps.changed.outputs.files }}"
    assert "merge_group.base_sha" in step["env"]["BASE_SHA"]


@pytest.mark.parametrize("job", ["check", "addon"])
def test_ts_sdk_jobs_wait_for_the_changes_output(job):
    jobs = _ts_sdk()["jobs"]
    assert jobs[job]["needs"] == "changes"
    assert "needs.changes.outputs.run == 'true'" in jobs[job]["if"]
    off = {"github": READY_PR, "needs": {"changes": {"outputs": {"run": "false"}}}}
    on = {"github": READY_PR, "needs": {"changes": {"outputs": {"run": "true"}}}}
    assert evaluate(jobs[job]["if"], off) == "false"
    assert evaluate(jobs[job]["if"], on) == "true"


@pytest.mark.parametrize(
    ("event", "sdk", "runs"),
    [
        ("pull_request", "true", "true"),
        ("merge_group", "true", "true"),
        ("pull_request", "false", "false"),
        ("merge_group", "false", "false"),
        ("push", "", "true"),
        ("schedule", "", "true"),
        ("workflow_dispatch", "", "true"),
    ],
)
def test_ts_sdk_changes_job_runs_the_sdk_jobs_on_an_sdk_path_or_without_a_diff(event, sdk, runs):
    template = _ts_sdk()["jobs"]["changes"]["outputs"]["run"]
    context = {"github": {"event_name": event}, "steps": {"filter": {"outputs": {"sdk": sdk}}}}
    assert evaluate(template, context) == runs


def test_ts_sdk_verdict_always_runs_and_fails_only_on_a_failed_or_cancelled_job():
    jobs = _ts_sdk()["jobs"]
    verdict = jobs["verdict"]
    # `always()` keeps it running when every SDK job skipped because `changes` found nothing.
    assert verdict["if"].replace(" ", "") == "${{always()}}"
    assert set(verdict["needs"]) == {"changes", "check", "addon", "contents", "referee"}
    assert set(verdict["needs"]) == set(jobs) - {"verdict"}
    assert "permissions" not in verdict or verdict["permissions"] == {}
    (step,) = verdict["steps"]
    script = step["run"]

    def run(results: str) -> int:
        env = {**os.environ, "RESULTS": results}
        return subprocess.run(["bash", "-ec", script], env=env, capture_output=True, check=False).returncode

    assert step["env"]["RESULTS"] == "${{ join(needs.*.result, ' ') }}"
    assert run("success skipped skipped skipped") == 0
    assert run("success success success skipped") == 0
    assert run("skipped skipped skipped skipped") == 0
    assert run("success failure skipped skipped") == 1
    assert run("success cancelled skipped skipped") == 1
