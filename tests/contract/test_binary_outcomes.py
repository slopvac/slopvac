"""Host reporting of binary extraction outcomes (plugin-protocol.md section 5.5.4).

``schemas/v3/conformance/plugin-protocol/binary-outcomes.json`` maps each outcome to
the notices, the unchecked codes and the exit code the host reports. The host suite
(row H38) replays it. This test validates each recorded plugin reply against the wire schema.
"""

from __future__ import annotations

import json
from pathlib import Path

import pytest
from jsonschema import Draft202012Validator
from referencing import Registry, Resource

SCHEMAS = Path(__file__).resolve().parents[2] / "schemas" / "v3"
VECTORS = json.loads(
    (SCHEMAS / "conformance/plugin-protocol/binary-outcomes.json").read_text("utf-8")
)


def _result_validator() -> Draft202012Validator:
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
    ref = {"$ref": f"{schemas[0]['$id']}#/$defs/BinaryExtractResult"}
    return Draft202012Validator(ref, registry=registry)


@pytest.mark.parametrize("case", VECTORS["cases"], ids=lambda c: c["id"])
def test_each_result_entry_is_valid_on_the_wire(case: dict) -> None:
    reply = {"results": [case["result"]]}
    assert list(_result_validator().iter_errors(reply)) == []
