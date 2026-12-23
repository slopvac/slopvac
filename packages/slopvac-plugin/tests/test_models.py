"""The generated Pydantic models of the SDK (`slopvac_plugin.models`).

The committed `_models.py` must equal what the pinned generator writes for the current schema.
CI installs the generator, so there the drift check fails instead of skipping when it is missing.
"""

from __future__ import annotations

import inspect
import json
import os
import subprocess
import sys
import tomllib
from pathlib import Path

import pytest

ROOT = Path(__file__).parents[3]
sys.path.insert(0, str(ROOT / "scripts"))

import gen_sdk_models

SCHEMAS = ROOT / "schemas" / "v3"
VALID = SCHEMAS / "conformance" / "plugin-protocol" / "valid"
IN_CI = bool(os.environ.get("CI"))


def schema() -> dict:
    return json.loads(
        (SCHEMAS / "plugin-protocol.schema.json").read_text(encoding="utf-8")
    )


def models():
    """The models module. CI installs Pydantic, so there an import failure fails the test."""
    if IN_CI:
        import slopvac_plugin.models

        return slopvac_plugin.models
    return pytest.importorskip("slopvac_plugin.models")


def test_the_generator_pin_matches_the_dev_extra() -> None:
    root = tomllib.loads((ROOT / "pyproject.toml").read_text(encoding="utf-8"))
    pin = f"datamodel-code-generator=={gen_sdk_models.GENERATOR_VERSION}"
    assert pin in root["project"]["optional-dependencies"]["dev"]


def test_the_models_extra_requires_pydantic_2_5() -> None:
    sdk = tomllib.loads(
        (ROOT / "packages" / "slopvac-plugin" / "pyproject.toml").read_text(
            encoding="utf-8"
        )
    )
    assert sdk["project"]["optional-dependencies"]["models"] == ["pydantic>=2.5,<3"]
    assert sdk["project"]["dependencies"] == []


def test_every_definition_of_the_schema_has_a_model() -> None:
    loaded = models()
    missing = [name for name in schema()["$defs"] if not hasattr(loaded, name)]
    assert missing == []


def params_by_method() -> dict[str, str]:
    """The params definition that the schema's `Call` names for each method, if it names one."""
    params = {}
    for case in schema()["$defs"]["Call"]["allOf"]:
        ref = case["then"].get("properties", {}).get("params", {}).get("$ref")
        if ref:
            params[case["if"]["properties"]["method"]["const"]] = ref.rsplit("/", 1)[1]
    return params


# Valid fixtures that no model checks, each with the reason. Empty: every fixture has a model.
EXCLUDED: dict[str, str] = {}


def checks(file: str, data: object) -> list[tuple[str, object]]:
    """The definitions a valid corpus document must meet, each with the value to check.

    A file named `<Def>--<case>.json` is an instance of `<Def>`. Any other file is a whole
    message: it meets the root model, then `Call` with the params definition of its method
    when the schema names one, or `ErrorResponse`, or `SuccessResponse`.
    """
    if "--" in file:
        return [(file.split("--", 1)[0], data)]
    if not isinstance(data, dict):
        return []
    found: list[tuple[str, object]] = [("SlopvacPluginProtocolV1", data)]
    if "method" in data:
        found.append(("Call", data))
        name = params_by_method().get(data["method"])
        if name:
            found.append((name, data["params"]))
    elif "error" in data:
        found.append(("ErrorResponse", data))
    elif "result" in data:
        found.append(("SuccessResponse", data))
    else:
        return []
    return found


VALID_FILES = sorted(path.name for path in VALID.glob("*.json"))


def load(file: str) -> object:
    return json.loads((VALID / file).read_text(encoding="utf-8"))


def test_every_valid_fixture_is_checked_or_listed_as_excluded() -> None:
    assert len(VALID_FILES) == 61
    unmatched = [f for f in VALID_FILES if f not in EXCLUDED and not checks(f, load(f))]
    assert unmatched == []
    assert set(EXCLUDED) <= set(VALID_FILES)


def test_the_corpus_covers_results_params_and_envelopes() -> None:
    names = {name for f in VALID_FILES for name, _ in checks(f, load(f))}
    assert {
        "TagResult",
        "InitializeResult",
        "TagParams",
        "BinaryExtractParams",
        "Call",
        "ErrorResponse",
        "SuccessResponse",
    } <= names


@pytest.mark.parametrize("file", VALID_FILES)
def test_each_valid_corpus_document_meets_its_models(file: str) -> None:
    if file in EXCLUDED:
        pytest.skip(EXCLUDED[file])
    loaded = models()
    for name, value in checks(file, load(file)):
        getattr(loaded, name).model_validate(value)


@pytest.mark.parametrize("value", ["1", 1.0, True, 0])
def test_a_request_id_is_not_coerced(value: object) -> None:
    from pydantic import ValidationError

    loaded = models()
    with pytest.raises(ValidationError):
        loaded.RequestId.model_validate(value)


def test_a_string_field_does_not_take_a_number() -> None:
    from pydantic import ValidationError

    loaded = models()
    error = {"code": -32700, "message": "x", "data": {"slopvac_code": "parse-error"}}
    loaded.ErrorObject.model_validate(error)
    with pytest.raises(ValidationError) as caught:
        loaded.ErrorObject.model_validate({**error, "message": 1})
    assert [e["loc"] for e in caught.value.errors()] == [("message",)]


OMITTED = object()


def binary_result_with_kind(kind: object) -> dict:
    """The `segment-kind-element` result with its segment's kind replaced, or removed."""
    result = load("BinaryExtractResult--segment-kind-element.json")
    assert isinstance(result, dict)
    segment = result["results"][0]["segments"][0]
    del segment["kind"]
    if kind is not OMITTED:
        segment["kind"] = kind
    return result


def test_a_segment_without_a_kind_is_accepted_and_not_written() -> None:
    loaded = models()
    result = loaded.BinaryExtractResult.model_validate(binary_result_with_kind(OMITTED))
    written = result.model_dump(mode="json", exclude_unset=True)
    assert "kind" not in written["results"][0]["segments"][0]


def segment_without_kind(loaded):
    """A `BinarySegment` built in code with no `kind`."""
    return loaded.BinarySegment(
        context="prose",
        locator="w:p[1]",
        part="word/document.xml",
        role="body",
        span={"start": 0, "end": 8},
        text="We must.",
    )


MARKS = ["\u200e", "\u200f", "\u061c"]


@pytest.mark.parametrize("mark", MARKS, ids=["lrm", "rlm", "alm"])
@pytest.mark.parametrize("field", ["part", "locator"])
@pytest.mark.parametrize("model", ["BinarySegment", "BinaryUnsupported"])
def test_a_bidirectional_mark_in_a_part_or_locator_is_rejected(
    model: str, field: str, mark: str
) -> None:
    loaded = models()
    fields = {
        "BinarySegment": {
            "context": "prose",
            "locator": "l",
            "part": "p",
            "role": "body",
            "span": {"start": 0, "end": 1},
            "text": "t",
        },
        "BinaryUnsupported": {"part": "p", "locator": "l"},
    }[model]
    getattr(loaded, model).model_validate(fields)
    with pytest.raises(Exception, match=field):
        getattr(loaded, model).model_validate({**fields, field: f"a{mark}b"})


def test_a_segment_built_without_a_kind_dumps_without_one() -> None:
    segment = segment_without_kind(models())
    assert "kind" not in segment.model_dump(mode="json")


def test_the_serialization_schema_keeps_the_segment_fields() -> None:
    schema = models().BinaryExtractResult.model_json_schema(mode="serialization")
    segment = schema["$defs"]["BinarySegment"]
    assert {"kind", "locator", "text", "span"} <= set(segment["properties"])
    assert {"locator", "text", "span"} <= set(segment["required"])


def test_a_segment_built_without_a_kind_dumps_json_without_one() -> None:
    segment = segment_without_kind(models())
    assert "kind" not in json.loads(segment.model_dump_json())


def test_a_default_segment_dump_meets_the_published_schema() -> None:
    from slopvac_plugin.conformance.schemas import Schemas

    dumped = segment_without_kind(models()).model_dump(mode="json")
    assert Schemas().errors("BinarySegment", dumped) == []


@pytest.mark.parametrize(
    ("model", "fields"),
    [
        ("Tag", {"confidence": 0.5, "evidence": "e", "kind": "prose"}),
        ("FixEdit", {"finding": 0, "text": "t"}),
        ("PluginFinding", {"message": "m", "rule": "p:r", "severity": "warning"}),
        ("Segment", {"context": "prose"}),
    ],
)
def test_a_span_model_is_accepted_where_the_wire_takes_an_open_span(
    model: str, fields: dict
) -> None:
    # SDK 0.1 typed these fields `Span`; the open `WireSpan` must still take a `Span`.
    loaded = models()
    span = loaded.Span(start=0, end=1)
    built = getattr(loaded, model)(span=span, **fields)
    assert built.span is span
    assert built.model_dump(mode="json")["span"] == {"start": 0, "end": 1}
    opened = getattr(loaded, model).model_validate(
        {**fields, "span": {"start": 0, "end": 1, "x-extra": True}}
    )
    assert isinstance(opened.span, loaded.WireSpan)


def test_a_segment_with_a_kind_dumps_it() -> None:
    loaded = models()
    segment = loaded.BinarySegment.model_validate(
        {**segment_without_kind(loaded).model_dump(mode="json"), "kind": "element"}
    )
    assert segment.model_dump(mode="json")["kind"] == "element"


def test_a_segment_kind_of_null_is_refused() -> None:
    from pydantic import ValidationError

    loaded = models()
    with pytest.raises(ValidationError) as caught:
        loaded.BinaryExtractResult.model_validate(binary_result_with_kind(None))
    # Each result shape that takes segments refuses the null kind.
    at_kind = [
        e for e in caught.value.errors() if e["loc"][-3:] == ("segments", 0, "kind")
    ]
    assert at_kind
    assert all(e["type"] == "value_error" for e in at_kind)


SPAN = {"start": 0, "end": 1}
PATH = "a/b.txt"

# (model, optional non-null member, a valid payload that omits it). Hard-coded on purpose: the
# list is not read from the generator, so a member dropped there loses its case here.
NOT_NULL_CASES = [
    (
        "BinaryDocument",
        "media_type",
        {"id": "d", "format": "docx", "byte_length": 0, "bytes": ""},
    ),
    (
        "BinaryDocument",
        "path",
        {"id": "d", "format": "docx", "byte_length": 0, "bytes": ""},
    ),
    (
        "BinarySegment",
        "kind",
        {
            "context": "prose",
            "locator": "l",
            "part": "p",
            "role": "body",
            "span": SPAN,
            "text": "t",
        },
    ),
    ("BinaryUnsupported", "locator", {"part": "p"}),
    ("BinaryUnsupported", "media_type", {"part": "p"}),
    ("DocumentResult", "error", {"document": "d"}),
    (
        "InitializeParams",
        "minProtocolVersion",
        {
            "protocolVersion": 1,
            "hostInfo": {"name": "slopvac", "version": "3.0.0"},
            "capabilities": {"hooks": ["tagger"], "features": []},
            "offline": False,
            "limits": {"maxMessageBytes": 16777216, "maxBatchDocuments": 64},
        },
    ),
    ("PluginDocument", "media_type", {"id": "d", "text": "t"}),
    ("PluginDocument", "path", {"id": "d", "text": "t"}),
    ("RecipeFile", "content", {"path": PATH, "action": "remove"}),
    ("RecipeParams", "options", {"harness": "h", "recipe": "r"}),
    (
        "RenderParams",
        "options",
        {"reporter": "markdown", "report": {"schema_version": 3, "documents": []}},
    ),
    ("Segment", "text", {"span": SPAN, "context": "prose"}),
]


def test_the_not_null_cases_cover_the_generator_set() -> None:
    assert {(m, p) for m, p, _ in NOT_NULL_CASES} == gen_sdk_models.NOT_NULL
    assert len(NOT_NULL_CASES) == 13


@pytest.mark.parametrize(("definition", "prop", "payload"), NOT_NULL_CASES)
def test_an_optional_non_null_member_refuses_null_and_dumps_without_it(
    definition: str, prop: str, payload: dict
) -> None:
    from pydantic import ValidationError

    cls = getattr(models(), definition)
    assert prop not in payload

    # The payload is valid, and omitting the member neither fails nor writes it back.
    built = cls.model_validate(payload)
    assert prop not in built.model_dump()
    assert prop not in built.model_dump(mode="json")
    assert prop not in json.loads(built.model_dump_json())

    with pytest.raises(ValidationError) as caught:
        cls.model_validate({**payload, prop: None})
    at_member = [e for e in caught.value.errors() if e["loc"] == (prop,)]
    assert at_member
    assert all(e["type"] == "value_error" for e in at_member)


def has_null(node: object) -> bool:
    """Whether a schema fragment names the null type."""
    if isinstance(node, dict):
        kind = node.get("type")
        named = kind == "null" or (isinstance(kind, list) and "null" in kind)
        return named or any(has_null(v) for v in node.values())
    if isinstance(node, list):
        return any(has_null(v) for v in node)
    return False


@pytest.mark.parametrize(("definition", "prop", "payload"), NOT_NULL_CASES)
@pytest.mark.parametrize("mode", ["validation", "serialization"])
@pytest.mark.parametrize("union_format", ["any_of", "primitive_type_array"])
def test_the_published_schema_of_an_optional_non_null_member_has_no_null(
    definition: str, prop: str, payload: dict, mode: str, union_format: str
) -> None:
    model = getattr(models(), definition)
    if "union_format" in inspect.signature(model.model_json_schema).parameters:
        node = model.model_json_schema(mode=mode, union_format=union_format)
    elif union_format == "any_of":
        node = model.model_json_schema(mode=mode)
    else:
        pytest.skip("this Pydantic has no union_format")
    member = node["properties"][prop]
    assert not has_null(member)
    assert "default" not in member
    assert prop not in node.get("required", [])


def test_without_pydantic_the_import_names_the_extra(tmp_path: Path) -> None:
    # A `pydantic` package that fails to import stands in for one that is not installed.
    last = import_models_with(tmp_path, "raise ImportError('no pydantic')\n")
    assert last == (
        "ImportError: slopvac_plugin.models needs Pydantic 2.5 or later; install the "
        '`models` extra: pip install "slopvac-plugin[models]"'
    )


@pytest.mark.parametrize("version", ["1.10.13", "2.4.2", "3.0.0"])
def test_a_pydantic_outside_2_5_to_3_refuses_the_import(
    tmp_path: Path, version: str
) -> None:
    last = import_models_with(tmp_path, f"VERSION = {version!r}\n")
    assert last == (
        f"ImportError: slopvac_plugin.models needs Pydantic 2.5 or later in 2.x, found "
        f'{version}; install the `models` extra: pip install "slopvac-plugin[models]"'
    )


def import_models_with(tmp_path: Path, stand_in: str) -> str:
    """The last stderr line of importing the models over a stand-in `pydantic` package."""
    blocker = tmp_path / "pydantic"
    blocker.mkdir()
    (blocker / "__init__.py").write_text(stand_in, encoding="utf-8")
    src = ROOT / "packages" / "slopvac-plugin" / "src"
    env = {**os.environ, "PYTHONPATH": os.pathsep.join([str(tmp_path), str(src)])}
    done = subprocess.run(
        [sys.executable, "-c", "import slopvac_plugin.models"],
        capture_output=True,
        text=True,
        env=env,
        check=False,
    )
    assert done.returncode == 1
    return done.stderr.strip().splitlines()[-1]


def test_the_core_sdk_imports_without_pydantic(tmp_path: Path) -> None:
    blocker = tmp_path / "pydantic"
    blocker.mkdir()
    (blocker / "__init__.py").write_text(
        "raise ImportError('no pydantic')\n", encoding="utf-8"
    )
    src = ROOT / "packages" / "slopvac-plugin" / "src"
    env = {**os.environ, "PYTHONPATH": os.pathsep.join([str(tmp_path), str(src)])}
    done = subprocess.run(
        [sys.executable, "-c", "import slopvac_plugin, slopvac_plugin.plugin"],
        capture_output=True,
        text=True,
        env=env,
        check=False,
    )
    assert done.returncode == 0, done.stderr


def test_a_subclass_keeps_its_own_non_null_default_in_the_schema() -> None:
    class Placeholder(models().Segment):  # pyright: ignore[reportGeneralTypeIssues]  the module loads at run time
        text: str | None = "placeholder"

    member = Placeholder.model_json_schema()["properties"]["text"]
    assert member.get("default") == "placeholder"


def _shared_characters(key: str) -> list[str]:
    path = SCHEMAS / "conformance" / "patterns" / "forbidden-characters.json"
    ranges = json.loads(path.read_text(encoding="utf-8"))[key]
    return [chr(c) for lo, hi in ranges for c in range(lo, hi + 1)]


def test_the_part_and_locator_patterns_match_the_shared_character_list() -> None:
    """The Rust checks test the same list (forbidden-characters.json)."""
    loaded = models()
    fields = {
        "context": "prose",
        "locator": "l",
        "part": "p",
        "role": "body",
        "span": {"start": 0, "end": 1},
        "text": "t",
    }
    for char in _shared_characters("forbidden"):
        for field in ("part", "locator"):
            with pytest.raises(Exception, match=field):
                loaded.BinarySegment.model_validate({**fields, field: f"a{char}b"})
    for char in _shared_characters("allowed"):
        loaded.BinarySegment.model_validate(
            {**fields, "part": f"a{char}b", "locator": f"a{char}b"}
        )
