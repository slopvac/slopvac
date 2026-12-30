"""Host vectors for binary routing and reporting (plugin-protocol.md sections 5.5.1 and 5.5.4).

These tests pin the schema caps on ``role`` and ``media_type``.
"""

from __future__ import annotations

import json
import re
from pathlib import Path

import pytest
from jsonschema import Draft202012Validator
from referencing import Registry, Resource

SCHEMAS = Path(__file__).resolve().parents[2] / "schemas" / "v3"
CONFORMANCE = SCHEMAS / "conformance/plugin-protocol"


def _load(name: str) -> dict:
    return json.loads((CONFORMANCE / name).read_text("utf-8"))




def _validator(definition: str | None = None) -> Draft202012Validator:
    schemas = [
        json.loads(p.read_text("utf-8"))
        for p in (
            SCHEMAS / "plugin-protocol.schema.json",
            SCHEMAS / "common.schema.json",
        )
    ]
    registry = Registry().with_resources(
        (s["$id"], Resource.from_contents(s)) for s in schemas
    )
    root = (
        {"$ref": f"{schemas[0]['$id']}#/$defs/{definition}"}
        if definition
        else schemas[0]
    )
    return Draft202012Validator(root, registry=registry)


# H43: two enabled hooks list one format.


# H39: a signature that disagrees with the name, and a format that no extractor lists.


# H46: every output format and the language server carry the notice.


# Caps on role and media_type.


def _segment_result(role: str) -> dict:
    return {
        "results": [
            {
                "document": "d1",
                "outcome": "extracted",
                "segments": [
                    {
                        "part": "word/document.xml",
                        "locator": "w:p[1]",
                        "span": {"start": 0, "end": 1},
                        "text": "x",
                        "context": "prose",
                        "role": role,
                    }
                ],
            }
        ]
    }


def _unsupported_result(media_type: str) -> dict:
    return {
        "results": [
            {
                "document": "d1",
                "outcome": "empty",
                "unsupported": [{"part": "a.bin", "media_type": media_type}],
            }
        ]
    }


def _request(media_type: str) -> dict:
    return _load("valid/request-binary-extract.json") | {
        "params": {
            "extractor": "office",
            "documents": [
                {
                    "id": "d1",
                    "format": "docx",
                    "byte_length": 8,
                    "bytes": "UEsDBBQABgA=",
                    "media_type": media_type,
                }
            ],
        }
    }


MEDIA_AT_CAP = "a" * 1024
MEDIA_WITH_PARAMETERS = "application/vnd.example+xml; charset=utf-8; version=2"


@pytest.mark.parametrize(
    ("instance", "definition", "valid"),
    [
        (_segment_result("a" * 64), "BinaryExtractResult", True),
        (_segment_result("a" * 65), "BinaryExtractResult", False),
        (_unsupported_result(MEDIA_AT_CAP), "BinaryExtractResult", True),
        (_unsupported_result(MEDIA_AT_CAP + "a"), "BinaryExtractResult", False),
        (_unsupported_result(MEDIA_WITH_PARAMETERS), "BinaryExtractResult", True),
        (_request(MEDIA_AT_CAP), None, True),
        (_request(MEDIA_AT_CAP + "a"), None, False),
    ],
    ids=[
        "role-64",
        "role-65",
        "unsupported-media-type-1024",
        "unsupported-media-type-1025",
        "unsupported-media-type-parameters",
        "document-media-type-1024",
        "document-media-type-1025",
    ],
)
def test_role_and_media_type_are_capped(
    instance: dict, definition: str | None, valid: bool
) -> None:
    errors = list(_validator(definition).iter_errors(instance))
    assert (errors == []) is valid
    assert all(e.validator == "maxLength" for e in errors)


# The schema caps and the shared validator's constants hold one number each.

BUDGET_RS = Path(__file__).resolve().parents[2] / "crates/slopvac-plugin/src/binary/budget.rs"


def _constant(name: str) -> int:
    match = re.search(rf"pub const {name}: u64 = (\d+);", BUDGET_RS.read_text("utf-8"))
    assert match, name
    return int(match.group(1))


def _defs() -> dict:
    schema = json.loads((SCHEMAS / "plugin-protocol.schema.json").read_text("utf-8"))
    return schema["$defs"]


def test_the_schema_caps_match_the_validator_constants() -> None:
    defs = _defs()
    role = defs["BinarySegment"]["properties"]["role"]
    assert role["maxLength"] == _constant("MAX_ROLE_CHARS")
    for name in ("BinaryDocument", "BinaryUnsupported"):
        media_type = defs[name]["properties"]["media_type"]
        assert media_type["maxLength"] == _constant("MAX_MEDIA_TYPE_CHARS")


def test_the_media_type_cap_is_the_part_cap() -> None:
    assert _constant("MAX_MEDIA_TYPE_CHARS") == _constant("MAX_PART_CHARS")
