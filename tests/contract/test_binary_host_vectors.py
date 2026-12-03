"""Host vectors for binary routing and reporting (plugin-protocol.md sections 5.5.1 and 5.5.4).

Three vector files sit next to the plugin-protocol conformance corpus. The host suite
(rows H39, H43 and H46) will replay them once the engine's ``lint_binary`` is on main; until
then these tests pin their internal consistency against the contract text, and the schema
caps on ``role`` and ``media_type`` against the schema.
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


ROUTING = _load("binary-format-routing.json")
RENDER = _load("binary-render-surfaces.json")
HOST_CASES = {c["id"]: c for c in _load("binary-outcomes.json")["host_cases"]}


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


@pytest.mark.parametrize("case", ROUTING["cases"], ids=lambda c: c["id"])
def test_a_format_claimed_twice_needs_a_mapping(case: dict) -> None:
    assert len(case["hooks"]) >= 2
    if case["mapping"] is None:
        assert case["sent_to"] == []
        assert case["named_hooks"] == case["hooks"]
        assert case["config_key"] == ROUTING["config_key_prefix"] + case["format"]
        assert case["unchecked"] == ["binary-format-ambiguous"]
        assert case["exit"] == 2
    else:
        assert case["mapping"] in case["hooks"]
        assert case["sent_to"] == [case["mapping"]]
        assert case["unchecked"] == []
        assert case["exit"] == 0


def test_the_routing_cases_cover_two_plugins_and_a_plugin_with_a_built_in() -> None:
    claimants = {tuple(sorted(c["hooks"])) for c in ROUTING["cases"]}
    plugins_only = [
        h for h in claimants if all(not x.startswith("built-in:") for x in h)
    ]
    with_built_in = [h for h in claimants if any(x.startswith("built-in:") for x in h)]
    assert plugins_only
    assert with_built_in
    for mapped in (True, False):
        for kind in (plugins_only, with_built_in):
            assert any(
                (c["mapping"] is not None) is mapped
                and tuple(sorted(c["hooks"])) in kind
                for c in ROUTING["cases"]
            )


# H39: a signature that disagrees with the name, and a format that no extractor lists.


def test_a_signature_that_disagrees_with_the_name_is_a_format_mismatch() -> None:
    case = HOST_CASES["signature-name-mismatch"]
    assert case["path"].endswith(".docx")
    assert case["signature"] == "png"
    assert case["sent_to_extractor"] is False
    assert case["unchecked"] == ["binary-format-mismatch"]
    assert case["exit"] == 2


def test_a_listed_format_that_no_extractor_lists_is_input_unsupported() -> None:
    case = HOST_CASES["unclaimed-format"]
    assert case["enabled_extractors"] == []
    assert case["stored_mimetype"] == "application/vnd.oasis.opendocument.text"
    assert case["sent_to_extractor"] is False
    assert case["unchecked"] == ["input-unsupported"]
    assert case["format"] == case["path"].rsplit(".", 1)[1]
    assert case["exit"] == 2


# H46: every output format and the language server carry the notice.


def test_every_output_format_is_listed_once() -> None:
    assert sorted(RENDER["output_formats"]) == sorted(
        [
            "json",
            "sarif",
            "rdjsonl",
            "codeclimate",
            "junit",
            "checkstyle",
            "markdown",
            "html",
        ]
    )


def test_the_notice_is_an_info_notice_for_a_skipped_part_and_never_changes_the_exit() -> (
    None
):
    notice = RENDER["notice"]
    result = RENDER["document"]["result"]
    assert notice["code"] == "extract-unsupported"
    assert notice["level"] == "info"
    assert notice["path"] == RENDER["document"]["path"]
    assert len(result["unsupported"]) == 1
    assert (
        list(_validator("BinaryExtractResult").iter_errors({"results": [result]})) == []
    )
    assert RENDER["exit"] == 0
    assert RENDER["unchecked"] == []


def test_the_language_server_publishes_one_information_diagnostic() -> None:
    server = RENDER["language_server"]
    assert server["diagnostics"] == 1
    assert server["severity"] == "Information"
    assert server["document"] == RENDER["document"]["path"]
    assert server["code"] == RENDER["notice"]["code"]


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

BUDGET_RS = Path(__file__).resolve().parents[2] / "crates/slopvac-extract/src/budget.rs"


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
