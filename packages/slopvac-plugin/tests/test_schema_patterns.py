"""The SDK's name and path patterns come from the schemas, not from a copy."""

import json
from pathlib import Path

import pytest
from slopvac_plugin import _schema, plugin, validate
from slopvac_plugin._schema import (
    COMMON,
    PROTOCOL,
    SchemaError,
    load_pattern,
)

SCHEMAS = Path(__file__).parents[3] / "schemas" / "v3"
END = r"(?![\s\S])"


def schema_pattern(document, *pointer):
    node = json.loads((SCHEMAS / document).read_text("utf-8"))
    for part in pointer:
        node = node[part]
    return node["pattern"]


@pytest.mark.parametrize(
    ("compiled", "document", "pointer"),
    [
        (validate.KEBAB, "common.schema.json", ("$defs", "ContextTag")),
        (plugin.HOOK_ID, "plugin-protocol.schema.json", ("$defs", "HookId")),
        (
            validate.RELATIVE_PATH,
            "plugin-protocol.schema.json",
            ("$defs", "RecipeFile", "properties", "path"),
        ),
        (
            plugin.FEATURE_NAME,
            "plugin-protocol.schema.json",
            ("$defs", "FeatureName"),
        ),
    ],
    ids=["context-tag", "hook-id", "relative-path", "feature-name"],
)
def test_pattern_equals_the_schema_pattern(compiled, document, pointer):
    expected = schema_pattern(document, *pointer).replace(END, r"\Z")
    assert compiled.pattern == _schema._ecma_dot(expected)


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
    assert validate.RELATIVE_PATH.match("a" + char + "b") is None
    assert validate.RELATIVE_PATH.match("ab") is not None


def test_a_dot_in_a_class_or_escaped_is_left_alone():
    assert _schema._ecma_dot(r"[.]\.a.") == r"[.]\.a" + "[^\\n\\r\\u2028\\u2029]"
