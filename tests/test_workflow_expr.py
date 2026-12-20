"""The expression evaluator that workflow routing tests rely on."""

from __future__ import annotations

import json

import pytest

from tests.workflow_expr import evaluate, render, run_jobs


@pytest.mark.parametrize(
    ("condition", "context", "expected"),
    [
        ("${{ a.b == 'x' }}", {"a.b": "x"}, True),
        ("a.b == 'x'", {"a.b": "X"}, True),
        ("a.b == 'x'", {"a.b": "y"}, False),
        ("a.b == 'x'", {}, False),
        ("a.b != 'x'", {}, True),
        ("!a", {"a": False}, True),
        ("!a", {"a": ""}, True),
        ("!a", {}, True),
        ("!a", {"a": "false"}, False),
        ("a == 'x' || b == 'y' && c == 'z'", {"a": "x"}, True),
        ("(a == 'x' || b == 'y') && c == 'z'", {"a": "x"}, False),
        ("(a == 'x' || b == 'y') && c == 'z'", {"b": "y", "c": "z"}, True),
        ("a == 'it''s'", {"a": "it's"}, True),
        ("true", {}, True),
        ("false", {}, False),
        ("null", {}, False),
        ("!null", {}, True),
        ("null == null", {}, True),
        ("a == 'x' || true", {"a": "y"}, True),
        ("a == 'x' && false", {"a": "x"}, False),
    ],
)
def test_expressions(condition, context, expected):
    assert evaluate(condition, context) is expected


@pytest.mark.parametrize(
    ("condition", "status", "expected"),
    [
        ("!cancelled()", "success", True),
        ("!cancelled()", "cancelled", False),
        ("success()", "failure", False),
        ("failure()", "failure", True),
        ("always()", "cancelled", True),
    ],
)
def test_status_functions(condition, status, expected):
    assert evaluate(condition, {}, status=status) is expected


@pytest.mark.parametrize(
    ("condition", "context", "expected"),
    [
        ("contains(needs.*.result, 'failure')", {}, False),
        (
            "contains(needs.*.result, 'failure')",
            {"needs.a.result": "success", "needs.b.result": "failure"},
            True,
        ),
        (
            "!contains(needs.*.result, 'failure')",
            {"needs.a.result": "success", "needs.b.result": "skipped"},
            True,
        ),
        (
            "contains(needs.*.result, 'success')",
            {"needs.a.outputs.result": "success", "needs.a.result": "skipped"},
            False,
        ),
        ("contains(a, 'AB')", {"a": "xaby"}, True),
        ("contains(a, 'q')", {"a": "xaby"}, False),
    ],
)
def test_contains_and_the_needs_result_filter(condition, context, expected):
    assert evaluate(condition, context) is expected


@pytest.mark.parametrize(
    ("condition", "expected"),
    [
        ("fromJSON(r)['a'] == 'x'", True),
        ("fromJSON(r)['A'] == 'x'", True),
        ("fromJSON(r)['missing'] == 'x'", False),
        ("fromJSON(fromJSON(r)['b'] || '\"ubuntu-latest\"') == 'pool'", True),
        ("fromJSON(fromJSON(r)['none'] || '\"ubuntu-latest\"') == 'ubuntu-latest'", True),
        ("fromJSON(fromJSON(e || '{}')['k'] || '\"ubuntu-latest\"') == 'ubuntu-latest'", True),
    ],
)
def test_an_object_index_reads_a_field_or_null(condition, expected):
    context = {"r": '{"a": "x", "b": "\\"pool\\""}', "e": ""}
    assert evaluate(condition, context) is expected


@pytest.mark.parametrize(
    "bad", ["a ==", "(a", "a b", "nope()", "a $ b", "fromJSON(r)['a'", "contains(a)"]
)
def test_malformed_expressions_are_errors(bad):
    with pytest.raises(ValueError):
        evaluate(bad, {})


JOBS = {
    "a": {},
    "b": {"needs": "a"},
    "c": {"needs": ["b"], "if": "${{ !cancelled() }}"},
    "d": {"needs": ["b"], "if": "needs.b.outputs.go == 'yes'"},
}


def test_a_skipped_need_skips_its_dependents_unless_a_status_function_decides():
    skipped_b = {**JOBS, "b": {"needs": "a", "if": "false_name"}}
    assert run_jobs(skipped_b, {}, {}) == {"a", "c"}


def test_a_failed_need_skips_dependents_without_a_status_function():
    assert run_jobs(JOBS, {}, {"b": {"go": "yes"}}, fail=frozenset({"b"})) == {
        "a",
        "b",
        "c",
    }


def test_a_job_reads_outputs_of_its_needs_only():
    assert run_jobs(JOBS, {}, {"b": {"go": "yes"}}) == {"a", "b", "c", "d"}
    assert run_jobs(JOBS, {}, {"a": {"go": "yes"}}) == {"a", "b", "c"}


@pytest.mark.parametrize(
    ("template", "context", "expected"),
    [
        ("plain", {}, "plain"),
        ("a-${{ x }}-b", {"x": "1"}, "a-1-b"),
        ("${{ x || 'y' }}", {}, "y"),
        ("${{ !x }}", {}, "true"),
        ("${{ format('{0}-{1}', a, b) }}", {"a": "p", "b": None}, "p-"),
        ("${{ format('t-{0}', a && 'yes' || b) }}", {"a": False, "b": "no"}, "t-no"),
    ],
)
def test_render_expands_each_expression_to_a_string(template, context, expected):
    assert render(template, context) == expected


@pytest.mark.parametrize(
    "template",
    [
        "${{ format() }}",
        "${{ format('{1}', a) }}",
        "${{ always(a) }}",
        "${{ format(true) }}",
    ],
)
def test_render_refuses_a_call_it_cannot_evaluate(template):
    with pytest.raises((ValueError, TypeError)):
        render(template, {"a": "x", "b": "y"})


PLAN = json.dumps(
    {
        "announcement_is_prerelease": False,
        "publish_prereleases": False,
        "ci": {"github": {"pr_run_mode": "upload", "artifacts_matrix": {"include": []}}},
    }
)


def test_from_json_reads_the_real_fields_and_the_rest_of_the_condition_runs():
    context = {"needs.plan.outputs.val": PLAN}
    assert evaluate(
        "fromJson(needs.plan.outputs.val).ci.github.pr_run_mode == 'upload'", context
    )
    assert not evaluate(
        "fromJson(needs.plan.outputs.val).ci.github.pr_run_mode == 'plan'", context
    )
    assert evaluate(
        "!fromJson(needs.plan.outputs.val).announcement_is_prerelease", context
    )
    assert evaluate(
        "fromJson(needs.plan.outputs.val).ci.github.artifacts_matrix.include != null"
        " && always()",
        context,
    )
    assert evaluate(
        "fromJson(needs.plan.outputs.val).publish_prereleases || !cancelled()", context
    )
    assert not evaluate(
        "fromJson(needs.plan.outputs.val).publish_prereleases || failure()", context
    )


@pytest.mark.parametrize(
    ("condition", "context"),
    [
        ("fromJson(needs.plan.outputs.val).missing", {"needs.plan.outputs.val": PLAN}),
        (
            "fromJson(needs.plan.outputs.val).ci.github.nope",
            {"needs.plan.outputs.val": PLAN},
        ),
        (
            "fromJson(needs.plan.outputs.val).announcement_is_prerelease.x",
            {"needs.plan.outputs.val": PLAN},
        ),
        ("fromJson(needs.plan.outputs.val).x", {}),
        ("fromJson(needs.plan.outputs.val).x", {"needs.plan.outputs.val": ""}),
    ],
)
def test_from_json_raises_on_a_field_or_an_input_the_fixture_lacks(condition, context):
    with pytest.raises(ValueError):
        evaluate(condition, context)


_SKIPPED_PLAN_GUARD = (
    "always() && (needs.plan.result == 'skipped'"
    " || fromJson(needs.plan.outputs.val).publish)"
)


def test_a_guard_short_circuits_past_the_output_a_skipped_job_lacks():
    jobs = {
        "plan": {"if": "false"},
        "publish": {"needs": "plan", "if": _SKIPPED_PLAN_GUARD},
    }
    assert run_jobs(jobs, {}, {"plan": {"val": json.dumps({"publish": True})}}) == {
        "publish"
    }


@pytest.mark.parametrize(
    "condition",
    [
        "needs.plan.result == 'success' && fromJson(needs.plan.outputs.val).missing",
        "needs.plan.result != 'success' || fromJson(needs.plan.outputs.val).missing",
        "needs.plan.result == 'skipped' || fromJson(needs.plan.outputs.val).missing",
    ],
)
def test_a_missing_field_still_raises_on_a_branch_that_runs(condition):
    context = {
        "needs.plan.result": "success",
        "needs.plan.outputs.val": json.dumps({"publish": True}),
    }
    with pytest.raises(ValueError):
        evaluate(condition, context)


@pytest.mark.parametrize(
    "condition",
    [
        "false && fromJson(val).missing",
        "true || fromJson(val).missing",
        "true || format(fromJson(val).template, arg)",
        "false && format(fromJson(val).template, arg)",
        "false && format(format(fromJson(val).template, arg), fromJson(val).x)",
    ],
)
def test_a_skipped_operand_runs_nothing_even_when_nested(condition):
    evaluate(condition, {"val": json.dumps({"publish": True}), "arg": "x"})


def test_a_skipped_operand_still_has_its_syntax_checked():
    with pytest.raises(ValueError):
        evaluate("true || format(fromJson(val).x", {})


def test_a_job_reading_a_skipped_producer_sees_no_outputs():
    jobs = {
        "plan": {"if": "false"},
        "use": {"needs": "plan", "if": "always() && needs.plan.outputs.val == ''"},
    }
    assert run_jobs(jobs, {}, {"plan": {"val": "leak"}}) == {"use"}


@pytest.mark.parametrize("empty", ["[]", "{}"])
def test_empty_arrays_and_objects_are_truthy(empty):
    context = {"val": json.dumps({"items": json.loads(empty)})}
    assert evaluate("always() && fromJson(val).items", context)
    assert not evaluate("!fromJson(val).items", context)
    assert evaluate("fromJson(val).items || false", context)


def test_failure_reads_the_results_of_the_dependency_closure():
    jobs = {
        "a": {},
        "b": {"needs": "a", "if": "always()"},
        "c": {"needs": "b", "if": "failure()"},
        "d": {"needs": "b", "if": "failure() && fromJson(needs.b.outputs.v).go"},
        "e": {"needs": "b", "if": "success()"},
    }
    outputs = {"b": {"v": json.dumps({"go": True})}}
    assert run_jobs(jobs, {}, outputs, fail=frozenset({"a"})) == {"a", "b", "c", "d"}
    assert run_jobs(jobs, {}, outputs) == {"a", "b", "e"}
