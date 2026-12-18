"""The expression evaluator that workflow routing tests rely on."""

from __future__ import annotations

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


@pytest.mark.parametrize("bad", ["a ==", "(a", "a b", "nope()", "a $ b"])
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


@pytest.mark.parametrize("opaque", [True, False])
def test_a_from_json_call_is_opaque_and_the_rest_of_the_condition_runs(opaque):
    condition = "fromJson(needs.plan.outputs.val).ci.x != null && always()"
    assert evaluate(condition, {}, opaque=opaque) is opaque
    assert evaluate("fromJson(x).y || !cancelled()", {}, opaque=False)
    assert not evaluate("fromJson(x).y || failure()", {}, opaque=False)
