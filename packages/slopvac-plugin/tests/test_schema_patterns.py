"""The conformance suite's name and path patterns come from the schemas, not from a copy."""

import json

import pytest
from slopvac_plugin._schema import (
    COMMON,
    PROTOCOL,
    SchemaError,
    load_pattern,
)

DOT = r"[^\n\r\u2028\u2029]"


def causes(exc):
    """``exc`` and every exception it was raised from, outermost first."""
    while exc is not None:
        yield exc
        exc = exc.__cause__


def caused_by(exc, kind):
    return any(isinstance(link, kind) for link in causes(exc.__cause__))


def scratch_schemas(tmp_path, pattern):
    (tmp_path / COMMON).write_text(
        json.dumps({"$defs": {"Name": {"type": "string", "pattern": pattern}}})
    )
    return tmp_path


def test_a_pattern_without_the_end_lookahead_is_refused_when_loaded(tmp_path):
    directory = scratch_schemas(tmp_path, "^[a-z]+$")
    with pytest.raises(SchemaError, match="does not end with") as caught:
        load_pattern(COMMON, "/$defs/Name/pattern", directory=directory)
    assert COMMON in str(caught.value)
    assert "/$defs/Name/pattern" in str(caught.value)


def test_a_missing_pointer_names_the_file_and_pointer_and_keeps_the_cause(tmp_path):
    directory = scratch_schemas(tmp_path, "^a(?![\\s\\S])")
    with pytest.raises(SchemaError) as caught:
        load_pattern(COMMON, "/$defs/Gone/pattern", directory=directory)
    assert COMMON in str(caught.value)
    assert "/$defs/Gone/pattern" in str(caught.value)
    assert caused_by(caught.value, KeyError)


def test_a_schema_that_is_not_json_names_the_file_and_pointer_and_keeps_the_cause(
    tmp_path,
):
    (tmp_path / PROTOCOL).write_text("{not json")
    with pytest.raises(SchemaError) as caught:
        load_pattern(PROTOCOL, "/$defs/X/pattern", directory=tmp_path)
    assert PROTOCOL in str(caught.value)
    assert "/$defs/X/pattern" in str(caught.value)
    assert caused_by(caught.value, json.JSONDecodeError)


def test_a_missing_schema_file_names_the_file_and_pointer_and_keeps_the_cause(
    tmp_path,
):
    with pytest.raises(SchemaError) as caught:
        load_pattern(PROTOCOL, "/$defs/X/pattern", directory=tmp_path)
    assert PROTOCOL in str(caught.value)
    assert "/$defs/X/pattern" in str(caught.value)
    assert caused_by(caught.value, OSError)


@pytest.mark.parametrize("char", ["\n", "\r", "\u2028", "\u2029"])
def test_relative_path_refuses_the_line_terminators_that_ecma_dot_refuses(char):
    relative_path = load_pattern(PROTOCOL, "/$defs/RecipeFile/properties/path/pattern")
    assert relative_path.match("a" + char + "b") is None
    assert relative_path.match("ab") is not None


def test_a_dot_in_a_class_or_escaped_is_left_alone(tmp_path):
    directory = scratch_schemas(tmp_path, r"^[.]\.a.(?![\s\S])")
    compiled = load_pattern(COMMON, "/$defs/Name/pattern", directory=directory)
    assert compiled.pattern == r"^[.]\.a" + DOT + r"\Z"
