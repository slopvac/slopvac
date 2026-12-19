"""Required checks must mean the same thing in a merge queue run as in a PR run.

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
import yaml

WORKFLOWS = Path(__file__).resolve().parents[1] / ".github" / "workflows"


def load(name: str) -> dict:
    # BaseLoader keeps `on` a string key instead of the boolean True.
    return yaml.load((WORKFLOWS / name).read_text(), Loader=yaml.BaseLoader)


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
    r"|(?P<op>\|\||&&|==|!=|!|\(|\))|(?P<name>[A-Za-z_][\w.-]*))"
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


def test_ci_runs_on_merge_group_checks_requested():
    assert load("test.yml")["on"]["merge_group"] == {"types": ["checks_requested"]}


PUSH_MAIN = {"event_name": "push", "ref": "refs/heads/main", "sha": "1" * 40}
NEXT_PUSH = {"event_name": "push", "ref": "refs/heads/main", "sha": "2" * 40}
NIGHTLY = {"event_name": "schedule", "ref": "refs/heads/main", "sha": "1" * 40}
MANUAL = {**NIGHTLY, "event_name": "workflow_dispatch"}


def test_concurrency_group_is_unique_per_run():
    template = load("test.yml")["concurrency"]["group"]
    contexts = (PULL_REQUEST, MERGE_GROUP, OTHER_ENTRY, PUSH_MAIN, NEXT_PUSH, NIGHTLY)
    groups = [evaluate(template, ctx(c)) for c in contexts]
    assert groups == [
        "ci-7",
        "ci-refs/heads/gh-readonly-queue/main/pr-7-aaaa",
        "ci-refs/heads/gh-readonly-queue/main/pr-8-dddd",
        "ci-" + "1" * 40,
        "ci-" + "2" * 40,
        "ci-refs/heads/main",
    ]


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
    for workflow in ("test.yml", "docs-site.yml", "action-test.yml"):
        for name, job in load(workflow)["jobs"].items():
            for step in job.get("steps", []):
                if step.get("uses", "").startswith("Swatinem/rust-cache@"):
                    found[(workflow, name)] = step
    return found


def test_every_rust_cache_step_is_checked():
    assert set(rust_cache_steps()) == {
        ("test.yml", "rust-static"),
        ("test.yml", "rust"),
        ("test.yml", "rust-msrv"),
        ("test.yml", "rust-macos-check"),
        ("test.yml", "test"),
        ("test.yml", "plugins"),
        ("docs-site.yml", "build"),
        ("action-test.yml", "action"),
    }


@pytest.mark.parametrize(
    ("context", "saves"),
    [(PUSH_MAIN, "true"), (NIGHTLY, "true"), (PULL_REQUEST, "false"), (MERGE_GROUP, "false")],
)
@pytest.mark.parametrize("where", sorted(rust_cache_steps()))
def test_rust_cache_is_saved_only_from_main(where, context, saves):
    step = rust_cache_steps()[where]
    assert evaluate(step["with"]["save-if"], ctx(context)) == saves


# --- per-event matrices -------------------------------------------------------
# (the partition-aware cache guard is test_rust_cache_saved_by_one_row_per_platform below)

TEST_JOBS = load("test.yml")["jobs"]


def matrix_axis(job: str, axis: str, context: dict) -> list:
    template = " ".join(TEST_JOBS[job]["strategy"]["matrix"][axis].split())
    found = re.fullmatch(r"\$\{\{ fromJSON\((.*)\) \}\}", template)
    assert found, f"{job}.{axis} is not a fromJSON matrix: {template!r}"
    inner = found.group(1)
    return json.loads(evaluate("${{ " + inner + " }}", ctx(context)))


# Leg name -> (runner, cross target). Copied from the static matrix this replaced.
EVERY_RUST_LEG = {
    "linux-x64": ("ubuntu-latest", None),
    "linux-arm64": ("ubuntu-24.04-arm", None),
    "linux-x64-musl": ("ubuntu-latest", "x86_64-unknown-linux-musl"),
    "linux-arm64-musl": ("ubuntu-24.04-arm", "aarch64-unknown-linux-musl"),
}
EVERY_PYTHON = ["3.11", "3.12", "3.13", "3.14"]


def test_pull_requests_test_rust_on_linux_x64_only():
    assert matrix_axis("rust", "include", PULL_REQUEST) == [
        {"name": "linux-x64", "os": "ubuntu-latest"}
    ]


def rust_row(name, part=None):
    """The exact matrix row a leg must have; `part` is the nextest partition, if split."""
    runner, target = EVERY_RUST_LEG[name]
    row = {"name": name, "os": runner}
    if target:
        row["target"] = target
        row["musl"] = True
    if part:
        row["part"], row["parts"] = part, "2"
    return row


def split(name):
    return [rust_row(name, "1"), rust_row(name, "2")]


QUEUE_ROWS = [
    rust_row("linux-x64"),
    rust_row("linux-arm64"),
    *split("linux-x64-musl"),
    rust_row("linux-arm64-musl"),
]
# The nightly run tests the same legs as the queue; macOS runs in platform-tests.yml.
NIGHTLY_ROWS = QUEUE_ROWS
# A push builds each platform once, so the legs that the queue splits stay whole and
# each platform's cache is saved by exactly one job.
PUSH_ROWS = [
    rust_row("linux-x64"),
    rust_row("linux-arm64"),
    rust_row("linux-x64-musl"),
    rust_row("linux-arm64-musl"),
]


@pytest.mark.parametrize(
    ("context", "expected"),
    [
        (PUSH_MAIN, PUSH_ROWS),
        (MERGE_GROUP, QUEUE_ROWS),
        (NIGHTLY, NIGHTLY_ROWS),
        (MANUAL, NIGHTLY_ROWS),
    ],
    ids=["main", "queue", "nightly", "manual"],
)
def test_rust_legs_per_event(context, expected):
    # Every row is compared whole, so a partition cannot lose its runner, target or timeout.
    assert matrix_axis("rust", "include", context) == expected


@pytest.mark.parametrize("context", [PULL_REQUEST, MERGE_GROUP, PUSH_MAIN, NIGHTLY, MANUAL])
def test_no_event_of_test_yml_runs_a_macos_leg(context):
    # Hosted macOS runs once per release candidate, in platform-tests.yml.
    runners = {leg["os"] for leg in matrix_axis("rust", "include", context)}
    assert not {os for os in runners if os.startswith("macos")}


PLATFORM = load("platform-tests.yml")
PLATFORM_RUST = PLATFORM["jobs"]["rust"]


def test_platform_tests_run_when_called_or_dispatched_only():
    assert set(PLATFORM["on"]) == {"workflow_call", "workflow_dispatch"}


def test_platform_tests_run_both_macos_legs_and_split_the_slow_one():
    assert PLATFORM_RUST["strategy"]["fail-fast"] == "false"
    assert PLATFORM_RUST["strategy"]["matrix"]["include"] == [
        {"name": "macos-arm64", "os": "macos-latest"},
        {"name": "macos-x64", "os": "macos-15-intel", "part": "1", "parts": "2"},
        {"name": "macos-x64", "os": "macos-15-intel", "part": "2", "parts": "2"},
    ]


def test_platform_tests_cover_the_whole_workspace():
    runs = {step["name"]: step["run"] for step in PLATFORM_RUST["steps"] if "run" in step}
    assert "cargo nextest run --workspace --locked --profile ci" in runs["Test"]
    assert runs["Doctests"] == "cargo test --workspace --doc --locked"


@pytest.mark.parametrize(
    ("context", "row", "saves"),
    [
        (MANUAL, {"name": "macos-arm64"}, "true"),
        (MANUAL, {"name": "macos-x64", "part": "1", "parts": "2"}, "true"),
        (MANUAL, {"name": "macos-x64", "part": "2", "parts": "2"}, "false"),
        # A release candidate runs on its tag and only restores main's cache.
        ({"event_name": "push", "ref": "refs/tags/rc/v3.0.0-rc.9"}, {"name": "macos-arm64"}, "false"),
        ({**MANUAL, "ref": "refs/heads/topic"}, {"name": "macos-arm64"}, "false"),
    ],
    ids=["main-arm64", "main-x64-part1", "main-x64-part2", "candidate", "branch"],
)
def test_platform_tests_save_the_cache_from_main_once_per_platform(context, row, saves):
    (step,) = [
        s for s in PLATFORM_RUST["steps"] if s.get("uses", "").startswith("Swatinem/rust-cache@")
    ]
    assert step["with"]["key"] == "${{ matrix.name }}"
    assert evaluate(step["with"]["save-if"], {**ctx(context), "matrix": row}) == saves


def rust_cache_save_if() -> str:
    step = rust_cache_steps()[("test.yml", "rust")]
    return step["with"]["save-if"]


@pytest.mark.parametrize(
    ("context", "rows"),
    [(PUSH_MAIN, PUSH_ROWS), (NIGHTLY, NIGHTLY_ROWS), (MANUAL, NIGHTLY_ROWS)],
    ids=["main", "nightly", "manual"],
)
def test_rust_cache_saved_by_one_row_per_platform(context, rows):
    # Both partitions of a split leg restore the cache; only partition 1 saves it.
    saved = [
        row
        for row in rows
        if evaluate(rust_cache_save_if(), {**ctx(context), "matrix": row}) == "true"
    ]
    assert sorted(r["name"] for r in saved) == sorted({r["name"] for r in rows})
    assert all(r.get("part", "1") == "1" for r in saved)


@pytest.mark.parametrize("context", [PULL_REQUEST, MERGE_GROUP], ids=["pr", "queue"])
def test_rust_cache_is_never_saved_off_main(context):
    for row in NIGHTLY_ROWS:
        got = evaluate(rust_cache_save_if(), {**ctx(context), "matrix": row})
        assert got == "false"


@pytest.mark.parametrize(
    ("context", "versions"),
    [
        (PULL_REQUEST, ["3.11", "3.14"]),
        (MERGE_GROUP, ["3.14"]),
        (NIGHTLY, EVERY_PYTHON),
    ],
    ids=["pull_request", "queue", "nightly"],
)
def test_python_versions_per_event(context, versions):
    assert matrix_axis("lint-package", "python", context) == versions


@pytest.mark.parametrize(
    "context",
    [PULL_REQUEST, MERGE_GROUP, NIGHTLY],
    ids=["pull_request", "queue", "nightly"],
)
def test_rules_reference_check_runs_on_exactly_one_python_leg(context):
    step = next(
        s
        for s in TEST_JOBS["lint-package"]["steps"]
        if s["name"] == "The rules reference is current"
    )
    runs = [
        v
        for v in matrix_axis("lint-package", "python", context)
        if condition(step["if"], {"matrix": {"python": v}})
    ]
    assert len(runs) == 1


@pytest.mark.parametrize(
    "workflow", ["test.yml", "lint.yml", "security.yml", "cli-e2e.yml"]
)
def test_no_job_condition_excludes_merge_group_by_ref_or_pull_request_only(workflow):
    for name, job in load(workflow)["jobs"].items():
        condition = str(job.get("if", ""))
        assert "refs/heads/main" not in condition, name
        if "'pull_request'" in condition:
            assert "'merge_group'" in condition, name


def test_agnix_diff_base_uses_the_merge_group_base():
    lint = load("lint.yml")["jobs"]["workflow-lint"]
    env = next(s for s in lint["steps"] if s.get("name") == "Check PR agnix inputs")[
        "env"
    ]
    base = env["BASE_SHA"]
    assert evaluate(base, ctx(MERGE_GROUP)) == "b" * 40
    pr = {**PULL_REQUEST, "event": {"pull_request": {"base": {"sha": "a" * 40}}}}
    assert evaluate(base, ctx(pr)) == "a" * 40


def test_secret_scan_of_a_queue_entry_is_bounded_by_the_computed_range():
    steps = load("security.yml")["jobs"]["trufflehog"]["steps"]
    queue = next(s for s in steps if s["name"] == "Scan merge queue entry")
    assert condition(queue["if"], ctx(MERGE_GROUP))
    assert not condition(queue["if"], ctx(PULL_REQUEST))
    assert queue["with"]["base"] == "${{ steps.range.outputs.base }}"
    assert queue["with"]["head"] == "${{ steps.range.outputs.head }}"
    pushed = next(s for s in steps if s["name"] == "Scan pushed commits")
    assert not condition(pushed["if"], ctx(MERGE_GROUP))


# --- dependency review -------------------------------------------------------

REVIEW_JOB = load("security.yml")["jobs"]["dependency-review"]
REVIEW_STEP = next(
    s for s in REVIEW_JOB["steps"] if "dependency-review-action" in s.get("uses", "")
)


def test_dependency_review_receives_the_group_range_on_merge_group():
    inputs = REVIEW_STEP["with"]
    assert evaluate(inputs["base-ref"], ctx(MERGE_GROUP)) == "b" * 40
    assert evaluate(inputs["head-ref"], ctx(MERGE_GROUP)) == "c" * 40


def test_dependency_review_refs_stay_unset_on_pull_request():
    inputs = REVIEW_STEP["with"]
    assert evaluate(inputs["base-ref"], ctx(PULL_REQUEST)) == ""
    assert evaluate(inputs["head-ref"], ctx(PULL_REQUEST)) == ""


@pytest.mark.parametrize(
    ("context", "dependencies", "runs"),
    [
        (PULL_REQUEST, True, True),
        (MERGE_GROUP, True, True),
        (MERGE_GROUP, False, False),
        ({"event_name": "push"}, True, False),
    ],
)
def test_dependency_review_job_condition(context, dependencies, runs):
    # A boolean workflow_call input arrives as a boolean, not a string.
    full = {**ctx(context), "inputs": {"dependencies": dependencies}}
    assert condition(REVIEW_JOB["if"], full) is runs


# --- security-gate script ----------------------------------------------------

_GATE = load("security.yml")["jobs"]["security-gate"]["steps"][0]["run"]
_GATE_FOUND = re.search(r"python3 - <<'PY'\n(.*?)\n\s*PY\n", _GATE, re.DOTALL)
assert _GATE_FOUND, "security-gate has no python3 heredoc"
GATE_SCRIPT = _GATE_FOUND.group(1)
GATE_SCRIPT = "\n".join(
    line.removeprefix(" " * 10) for line in GATE_SCRIPT.splitlines()
)


def run_security_gate(
    event: str,
    dependencies: bool,
    review: str,
    secrets: bool = False,
    secret_scan: str = "skipped",
    trufflehog: str = "skipped",
) -> int:
    expected_osv = "success" if dependencies else "skipped"
    needs = {
        "dependency-review": {"result": review},
        "trufflehog": {"result": trufflehog},
        "codeql": {"result": "skipped"},
        "osv": {"result": expected_osv},
        "trivy": {"result": "skipped"},
        "trivy-secret": {"result": secret_scan},
    }
    env = {
        "RESULTS": json.dumps(needs),
        "EVENT_NAME": event,
        "CODE": "false",
        "DEPENDENCIES": "true" if dependencies else "false",
        "FILESYSTEM": "false",
        "SECRETS": "true" if secrets else "false",
    }
    return subprocess.run(
        [sys.executable, "-c", GATE_SCRIPT],
        env={**os.environ, **env},
        capture_output=True,
        text=True,
        check=False,
    ).returncode


@pytest.mark.parametrize("event", ["pull_request", "merge_group"])
@pytest.mark.parametrize("dependencies", [True, False])
@pytest.mark.parametrize("review", ["success", "skipped", "failure"])
def test_security_gate_requires_dependency_review_exactly_when_classified(
    event, dependencies, review
):
    accepted = review == ("success" if dependencies else "skipped")
    assert (run_security_gate(event, dependencies, review) == 0) is accepted


@pytest.mark.parametrize("event", ["pull_request", "merge_group"])
@pytest.mark.parametrize("secret_scan", ["success", "skipped", "failure"])
def test_security_gate_requires_the_trivy_secret_scan_when_secrets_are_classified(
    event, secret_scan
):
    # trufflehog is skipped here (nightly only), so only the Trivy scan varies.
    assert "trivy-secret" in load("security.yml")["jobs"]["security-gate"]["needs"]
    accepted = secret_scan == "success"
    gate = run_security_gate(event, False, "skipped", True, secret_scan)
    assert (gate == 0) is accepted


def test_security_gate_rejects_a_trivy_secret_scan_that_was_not_classified():
    assert run_security_gate("pull_request", False, "skipped", False, "success") == 1


def test_security_gate_expects_dependency_review_skipped_on_push():
    assert run_security_gate("push", True, "skipped") == 0
    assert run_security_gate("push", True, "success") == 1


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


def pull_request_workflows() -> dict[str, dict]:
    found = {}
    for path in sorted(WORKFLOWS.glob("*.yml")):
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
        "release.yml",
        "test.yml",
        "wheels.yml",
    }
    for name, workflow in workflows.items():
        assert workflow["on"]["pull_request"]["types"] == [
            "opened",
            "synchronize",
            "reopened",
            "ready_for_review",
            "converted_to_draft",
        ], name


ROOT_JOBS = [
    ("release-gate.yml", "release-gate"),
    ("release-gate.yml", "a11y"),
    ("release.yml", "route"),
    ("test.yml", "changes"),
    ("test.yml", "select-runner"),
    ("test.yml", "select-rust"),
    ("test.yml", "select-rust-test"),
    ("test.yml", "select-test"),
    ("test.yml", "select-python"),
    ("test.yml", "select-docs"),
    ("test.yml", "select-codeql"),
    ("wheels.yml", "build"),
]


def test_every_job_that_needs_nothing_is_listed_as_a_root():
    roots = [
        (name, job)
        for name, workflow in pull_request_workflows().items()
        for job, spec in workflow["jobs"].items()
        if "needs" not in spec
    ]
    assert roots == ROOT_JOBS


@pytest.mark.parametrize("context", [DRAFT_PR, CONVERTED], ids=["draft", "converted"])
@pytest.mark.parametrize(("workflow", "job"), ROOT_JOBS)
def test_root_jobs_skip_a_draft(workflow, job, context):
    assert not runs(load(workflow)["jobs"][job]["if"], context)


# select-runner and select-docs skip on a push to main: the jobs they route skip there
# because the queue run already linted that commit. select-codeql routes CodeQL, which
# runs nightly and on demand only, so it skips every event listed here.
SKIPS_ON_PUSH = {
    ("test.yml", "select-runner"),
    ("test.yml", "select-python"),
    ("test.yml", "select-docs"),
}
NIGHTLY_ONLY = {("test.yml", "select-codeql")}


@pytest.mark.parametrize("context", NOT_DRAFT, ids=NOT_DRAFT_IDS)
@pytest.mark.parametrize(("workflow", "job"), ROOT_JOBS)
def test_root_jobs_run_for_everything_but_a_draft(workflow, job, context):
    if (workflow, job) in NIGHTLY_ONLY:
        expected = False
    elif (workflow, job) in SKIPS_ON_PUSH:
        expected = context["event_name"] != "push"
    else:
        expected = True
    assert runs(load(workflow)["jobs"][job]["if"], context) is expected


ROUTERS = {
    name: job
    for name, job in TEST_JOBS.items()
    if any(
        s.get("uses", "").startswith("meabed/select-runner@") for s in job.get("steps", [])
    )
}


@pytest.mark.parametrize("router", sorted(ROUTERS))
@pytest.mark.parametrize("context", [NIGHTLY, MANUAL], ids=["nightly", "manual"])
def test_every_router_runs_on_the_nightly_and_manual_runs(router, context):
    assert runs(ROUTERS[router]["if"], context)


# The merge queue routes to the pool like a pull request: the routers of every class
# that runs in the queue run there, and none forces the hosted fallback.
@pytest.mark.parametrize("router", sorted(set(ROUTERS) - {"select-codeql"}))
def test_the_merge_queue_runs_the_router_of_every_queue_class_with_no_force(router):
    assert runs(ROUTERS[router]["if"], MERGE_GROUP)
    assert "force" not in ROUTERS[router]["steps"][0]["with"]


def test_codeql_runs_on_its_router_only_on_the_nightly_and_manual_runs():
    codeql = load("security.yml")["jobs"]["codeql"]
    for context in (NIGHTLY, MANUAL):
        assert runs(codeql["if"], context)
    for context in (PULL_REQUEST, MERGE_GROUP, PUSH_MAIN):
        assert not runs(codeql["if"], context)
        assert not runs(ROUTERS["select-codeql"]["if"], context)


GATE_DRAFT = load("test.yml")["jobs"]["gate"]["steps"][0]["env"]["DRAFT"]


def test_the_gate_sees_a_draft():
    assert evaluate(GATE_DRAFT, ctx(DRAFT_PR)) == "true"


@pytest.mark.parametrize("context", NOT_DRAFT, ids=NOT_DRAFT_IDS)
def test_the_gate_sees_no_draft_otherwise(context):
    assert evaluate(GATE_DRAFT, ctx(context)) == "false"


def literal_or_evaluated(value: str, context: dict) -> str:
    return evaluate(value, context) if "${{" in value else value


_CI_GATE_RUN = load("test.yml")["jobs"]["gate"]["steps"][0]["run"]
_CI_GATE_FOUND = re.search(r"python3 - <<'PY'\n(.*?)\nPY\n", _CI_GATE_RUN, re.DOTALL)
assert _CI_GATE_FOUND, "the CI gate has no python3 heredoc"
CI_GATE_SCRIPT = _CI_GATE_FOUND[1]


def test_converting_to_draft_replaces_the_ready_run_with_a_failing_one():
    concurrency = load("test.yml")["concurrency"]
    assert evaluate(concurrency["group"], ctx(CONVERTED)) == evaluate(
        concurrency["group"], ctx(READY_PR)
    )
    assert literal_or_evaluated(concurrency["cancel-in-progress"], ctx(CONVERTED)) == (
        "true"
    )
    draft = evaluate(GATE_DRAFT, ctx(CONVERTED))
    gate = subprocess.run(
        [sys.executable, "-c", CI_GATE_SCRIPT],
        env={**os.environ, "DRAFT": draft, "RESULTS": "{}"},
        capture_output=True,
        text=True,
        check=False,
    )
    assert gate.returncode == 1
    assert "draft pull request" in gate.stdout


# --- reviewdog posts only for open, ready pull requests -----------------------

REVIEWDOG = load("reviewdog.yml")["jobs"]
ELIGIBLE_STEP = REVIEWDOG["eligible"]["steps"][0]
SHA = "a" * 40
FAKE_GH = """#!/usr/bin/env bash
# Stands in for `gh api`: records the call and applies its --jq filter to $FAKE_PULLS.
printf '%s\\n' "$@" >> "$FAKE_ARGS"
if [[ -n "${FAKE_FAIL:-}" ]]; then echo "gh: HTTP 502" >&2; exit 4; fi
while (( $# )); do
  if [[ "$1" == --jq ]]; then jq -r "$2" <<< "$FAKE_PULLS"; exit; fi
  shift
done
exit 1
"""


def pull(
    draft: bool,
    sha: str = SHA,
    repo: str = "srobroek/slopvac",
    number: int = 7,
    state: str = "open",
) -> dict:
    return {
        "number": number,
        "state": state,
        "draft": draft,
        "head": {"sha": sha, "repo": {"full_name": repo}},
    }


def run_eligibility(
    tmp_path: Path, pulls: list[dict], head_sha: str = SHA, fail: bool = False
):
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    (bin_dir / "gh").write_text(FAKE_GH)
    (bin_dir / "gh").chmod(0o755)
    output = tmp_path / "output"
    output.touch()
    env = {
        **os.environ,
        "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}",
        "FAKE_PULLS": json.dumps(pulls),
        "FAKE_ARGS": str(tmp_path / "args"),
        "FAKE_FAIL": "1" if fail else "",
        "GITHUB_OUTPUT": str(output),
        "REPO": "srobroek/slopvac",
        "HEAD_SHA": head_sha,
        "HEAD_OWNER": "srobroek",
        "HEAD_REPO": "srobroek/slopvac",
        "HEAD_BRANCH": "feature",
    }
    proc = subprocess.run(
        ["bash", "-c", ELIGIBLE_STEP["run"]],
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    return proc, output.read_text()


NO_PR = "eligible=false\npr_number=\n"


@pytest.mark.parametrize(
    ("pulls", "output"),
    [
        ([pull(draft=False, number=42)], "eligible=true\npr_number=42\n"),
        ([pull(draft=True)], NO_PR),
        ([], NO_PR),
        ([pull(draft=False, sha="b" * 40)], NO_PR),
        ([pull(draft=False, repo="fork/slopvac")], NO_PR),
        ([pull(draft=False, number=1), pull(draft=False, number=2)], NO_PR),
        ([pull(draft=False, number=1), pull(draft=True, number=2)], NO_PR),
    ],
    ids=[
        "ready",
        "draft",
        "none",
        "other-head",
        "other-repo",
        "two-ready",
        "one-draft",
    ],
)
def test_reviewdog_eligibility_resolves_one_open_ready_pull_request(
    tmp_path, pulls, output
):
    proc, written = run_eligibility(tmp_path, pulls)
    assert proc.returncode == 0, proc.stderr
    assert written == output


def test_reviewdog_eligibility_notices_an_ambiguous_match(tmp_path):
    proc, _ = run_eligibility(
        tmp_path, [pull(draft=False, number=1), pull(draft=False, number=2)]
    )
    assert "::notice::" in proc.stdout


def test_reviewdog_eligibility_propagates_an_api_failure(tmp_path):
    proc, written = run_eligibility(tmp_path, [pull(draft=False)], fail=True)
    assert proc.returncode != 0
    assert written == ""


def test_reviewdog_eligibility_asks_for_open_pull_requests_from_the_head_branch(
    tmp_path,
):
    run_eligibility(tmp_path, [pull(draft=False)])
    args = (tmp_path / "args").read_text().splitlines()
    assert args[:3] == ["api", "-X", "GET"]
    assert "state=open" in args
    assert "head=srobroek:feature" in args


def test_reviewdog_eligibility_rejects_a_malformed_head_sha(tmp_path):
    proc, output = run_eligibility(tmp_path, [pull(draft=False)], head_sha="main")
    assert proc.returncode == 1
    assert output == ""


@pytest.mark.parametrize("job", ["comment", "comment-v3"])
def test_reviewdog_comment_jobs_wait_for_eligibility(job):
    assert REVIEWDOG[job]["needs"] == "eligible"


@pytest.mark.parametrize("conclusion", ["success", "failure"])
@pytest.mark.parametrize(
    ("eligible", "runs"), [("true", True), ("false", False), ("", False)]
)
@pytest.mark.parametrize("job", ["comment", "comment-v3"])
def test_reviewdog_comment_jobs_run_only_when_eligible(job, eligible, runs, conclusion):
    context = {
        "github": {
            "event": {
                "workflow_run": {"event": "pull_request", "conclusion": conclusion}
            }
        },
        "needs": {"eligible": {"outputs": {"eligible": eligible}}},
    }
    assert condition(REVIEWDOG[job]["if"], context) is runs


@pytest.mark.parametrize(
    ("event", "runs"), [("pull_request", True), ("push", False), ("merge_group", False)]
)
def test_reviewdog_eligibility_runs_for_pull_request_ci_only(event, runs):
    context = {"github": {"event": {"workflow_run": {"event": event}}}}
    assert condition(REVIEWDOG["eligible"]["if"], context) is runs


@pytest.mark.parametrize("operator", ["!=", "=="])
def test_a_guard_comparing_draft_to_a_string_is_caught(operator):
    # draft is a boolean: `draft != 'true'` is true for a draft (true is coerced to 1,
    # 'true' to NaN), so such a guard would run the job. The root-job tests catch it.
    guard = f"github.event.pull_request.draft {operator} 'true'"
    assert condition(guard, ctx(DRAFT_PR)) is (operator == "!=")


# --- the recheck right before posting ------------------------------------------

FAKE_REVIEWDOG = """#!/usr/bin/env bash
echo posted >> "$POST_LOG"
"""


def run_post(tmp_path: Path, job: str, current: dict, fail: bool = False):
    """Run the job's real posting step against a fake gh and a fake reviewdog."""
    step = next(
        s for s in REVIEWDOG[job]["steps"] if s["name"] == "Post review comments"
    )
    bin_dir = tmp_path / "bin"
    runner = tmp_path / "runner"
    (runner / "bin").mkdir(parents=True)
    bin_dir.mkdir()
    (bin_dir / "gh").write_text(FAKE_GH)
    (bin_dir / "gh").chmod(0o755)
    (runner / "bin" / "reviewdog").write_text(FAKE_REVIEWDOG)
    (runner / "bin" / "reviewdog").chmod(0o755)
    (tmp_path / "findings" / "reviewdog-prose").mkdir(parents=True)
    (tmp_path / "findings" / "reviewdog-prose" / "findings.sarif").write_text("{}")
    (runner / "findings-v3").mkdir()
    (runner / "findings-v3" / "findings.rdjsonl").write_text("{}\n")
    (tmp_path / "posts").touch()
    env = {
        **os.environ,
        "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}",
        "FAKE_PULLS": json.dumps(current),
        "FAKE_ARGS": str(tmp_path / "args"),
        "FAKE_FAIL": "1" if fail else "",
        "POST_LOG": str(tmp_path / "posts"),
        "RUNNER_TEMP": str(runner),
        "REPO": "srobroek/slopvac",
        "CI_COMMIT": SHA,
        "CI_PULL_REQUEST": "7",
        "HEAD_REPO": "srobroek/slopvac",
    }
    proc = subprocess.run(
        ["bash", "-c", step["run"]],
        cwd=tmp_path,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    return proc, (tmp_path / "posts").read_text().count("posted")


@pytest.mark.parametrize(
    ("current", "posts"),
    [
        (pull(draft=False), 1),
        (pull(draft=True), 0),
        (pull(draft=False, sha="b" * 40), 0),
        (pull(draft=False, state="closed"), 0),
        (pull(draft=False, repo="fork/slopvac"), 0),
    ],
    ids=["unchanged", "now-draft", "sha-changed", "closed", "other-repo"],
)
@pytest.mark.parametrize("job", ["comment", "comment-v3"])
def test_reviewdog_rechecks_the_pull_request_before_posting(
    tmp_path, job, current, posts
):
    proc, count = run_post(tmp_path, job, current)
    assert proc.returncode == 0, proc.stderr
    assert count == posts


@pytest.mark.parametrize("job", ["comment", "comment-v3"])
def test_reviewdog_does_not_post_when_the_recheck_api_fails(tmp_path, job):
    proc, count = run_post(tmp_path, job, pull(draft=False), fail=True)
    assert proc.returncode != 0
    assert count == 0


# --- the artifact's PR number must be the resolved one ---------------------------


def run_validation(tmp_path: Path, claims: list[str], resolved: str, current: dict):
    """Run the `comment` job's real validation step on crafted pr-number files."""
    step = next(
        s
        for s in REVIEWDOG["comment"]["steps"]
        if s["name"] == "Validate the pull request"
    )
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    (bin_dir / "gh").write_text(FAKE_GH)
    (bin_dir / "gh").chmod(0o755)
    for i, claim in enumerate(claims):
        (tmp_path / "findings" / f"artifact{i}").mkdir(parents=True)
        (tmp_path / "findings" / f"artifact{i}" / "pr-number").write_text(claim)
    output = tmp_path / "output"
    output.touch()
    env = {
        **os.environ,
        "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}",
        "FAKE_PULLS": json.dumps(current),
        "FAKE_ARGS": str(tmp_path / "args"),
        "GITHUB_OUTPUT": str(output),
        "REPO": "srobroek/slopvac",
        "HEAD_SHA": SHA,
        "RESOLVED_PR": resolved,
    }
    proc = subprocess.run(
        ["bash", "-c", step["run"]],
        cwd=tmp_path,
        env=env,
        capture_output=True,
        text=True,
        check=False,
        timeout=60,
    )
    return proc, output.read_text()


def test_reviewdog_accepts_an_artifact_naming_the_resolved_pull_request(tmp_path):
    proc, written = run_validation(tmp_path, ["7\n"], "7", pull(draft=False))
    assert proc.returncode == 0, proc.stderr
    assert written == f"number=7\nsha={SHA}\n"


@pytest.mark.parametrize("claim", ["8", "70", "17"])
def test_reviewdog_rejects_an_artifact_naming_another_pull_request(tmp_path, claim):
    proc, written = run_validation(tmp_path, [claim], "7", pull(draft=False))
    assert proc.returncode != 0
    assert written == ""


# --- schema additive-only check ------------------------------------------------

SCHEMA_STEP = next(
    s
    for s in load("test.yml")["jobs"]["test"]["steps"]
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
    """Run the step's script with stub ``git`` and ``python3``; return both call logs."""
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    calls = tmp_path / "calls"
    git = bin_dir / "git"
    git.write_text(
        f'#!/bin/sh\necho "git $*" >> "{calls}"\n'
        'if [ "$1" = merge-base ]; then echo MERGEBASE; fi\n'
    )
    git.chmod(0o755)
    python = bin_dir / "python3"
    python.write_text(f'#!/bin/sh\necho "python3 $*" >> "{calls}"\n')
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
        x for x in lines if x.startswith("python3")
    ]


def test_schema_check_compares_a_queue_entry_with_the_group_base(tmp_path):
    _, python = run_schema_step(tmp_path, MERGE_GROUP)
    assert python == [f"python3 scripts/contract/schema_compat.py --base {'b' * 40}"]


def test_schema_check_compares_a_pull_request_with_its_merge_base(tmp_path):
    pull = {**PULL_REQUEST, "base_ref": "main"}
    git, python = run_schema_step(tmp_path, pull)
    assert "git merge-base origin/main HEAD" in git
    assert python == ["python3 scripts/contract/schema_compat.py --base MERGEBASE"]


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


# --- merge-group trim: fewer scans and one Python on the queue ----------------

SECURITY_JOBS = load("security.yml")["jobs"]


def security_condition(job: str, context: dict, **inputs) -> bool:
    flags = {"secrets": False, "dependencies": False, **inputs}
    return condition(SECURITY_JOBS[job]["if"], {**ctx(context), "inputs": flags})


@pytest.mark.parametrize("context", [PULL_REQUEST, MERGE_GROUP, PUSH_MAIN])
def test_trufflehog_does_not_run_on_pull_requests_merge_groups_or_pushes(context):
    assert security_condition("trufflehog", context, secrets=True) is False


@pytest.mark.parametrize("context", [NIGHTLY, MANUAL], ids=["nightly", "manual"])
def test_trufflehog_runs_nightly_and_on_manual_dispatch(context):
    assert security_condition("trufflehog", context) is True


@pytest.mark.parametrize("context", [PULL_REQUEST, MERGE_GROUP, PUSH_MAIN])
def test_codeql_does_not_run_on_pull_requests_merge_groups_or_pushes(context):
    # A code change does not bring it back: the caller no longer passes a code input.
    assert security_condition("codeql", context, code=True) is False


@pytest.mark.parametrize("context", [NIGHTLY, MANUAL], ids=["nightly", "manual"])
def test_codeql_runs_nightly_and_on_manual_dispatch(context):
    assert security_condition("codeql", context) is True


def test_security_takes_no_code_input():
    inputs = load("security.yml")["on"]["workflow_call"]["inputs"]
    assert "code" not in inputs


def run_trim_gate(event: str, results: dict[str, str], **flags: str) -> int:
    needs = {
        name: {"result": "skipped"}
        for name in (
            "dependency-review",
            "trufflehog",
            "codeql",
            "osv",
            "trivy",
            "trivy-secret",
        )
    }
    for name, result in results.items():
        needs[name] = {"result": result}
    env = {
        "RESULTS": json.dumps(needs),
        "EVENT_NAME": event,
        # The gate must not read a code flag; a stray CODE in the environment changes nothing.
        "CODE": "true",
        "DEPENDENCIES": "false",
        "FILESYSTEM": "false",
        "SECRETS": flags.get("secrets", "false"),
    }
    return subprocess.run(
        [sys.executable, "-c", GATE_SCRIPT],
        env={**os.environ, **env},
        capture_output=True,
        text=True,
        check=False,
    ).returncode


@pytest.mark.parametrize("event", ["pull_request", "merge_group"])
def test_security_gate_accepts_codeql_skipped_and_rejects_it_when_it_runs(event):
    assert run_trim_gate(event, {"trivy-secret": "success"}, secrets="true") == 0
    # Fail closed: CodeQL is skipped here, so any result means the routing drifted.
    for result in ("success", "failure", "cancelled"):
        bad = {"trivy-secret": "success", "codeql": result}
        assert run_trim_gate(event, bad, secrets="true") == 1, result


@pytest.mark.parametrize("event", ["pull_request", "merge_group"])
def test_security_gate_accepts_trufflehog_skipped_and_rejects_it_when_it_runs(event):
    assert run_trim_gate(event, {"trivy-secret": "success"}, secrets="true") == 0
    # The job is skipped here, so any result at all, a pass included, is unclassified.
    for result in ("failure", "success", "cancelled"):
        bad = {"trivy-secret": "success", "trufflehog": result}
        assert run_trim_gate(event, bad, secrets="true") == 1, result


@pytest.mark.parametrize("event", ["schedule", "workflow_dispatch"])
def test_security_gate_requires_trufflehog_and_codeql_on_full_runs(event):
    ok = {
        "trufflehog": "success",
        "codeql": "success",
        "osv": "success",
        "trivy": "success",
    }
    assert run_trim_gate(event, ok) == 0
    assert run_trim_gate(event, {**ok, "trufflehog": "failure"}) == 1
    assert run_trim_gate(event, {**ok, "trufflehog": "skipped"}) == 1
    for result in ("failure", "skipped", "cancelled"):
        assert run_trim_gate(event, {**ok, "codeql": result}) == 1, result
