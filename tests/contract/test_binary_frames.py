"""Frame admissibility for binary-extractor/extract (plugin-protocol.md section 5.5.6).

``schemas/v3/conformance/plugin-protocol/binary-frames.json`` is the language-neutral
golden that the Rust wire adapter replays. This test checks that its request template is a
valid protocol message.
"""

from __future__ import annotations

import base64
import copy
import json
from pathlib import Path

from jsonschema import Draft202012Validator
from referencing import Registry, Resource

SCHEMAS = Path(__file__).resolve().parents[2] / "schemas" / "v3"
VECTORS = json.loads(
    (SCHEMAS / "conformance/plugin-protocol/binary-frames.json").read_text("utf-8")
)


def _request(document_id: str, byte_length: int, encoded: str) -> dict:
    request = copy.deepcopy(VECTORS["request"])
    document = request["params"]["documents"][0]
    document.update(id=document_id, byte_length=byte_length, bytes=encoded)
    return request


def test_request_template_is_a_valid_protocol_message() -> None:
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
    request = _request("d1", 8, base64.b64encode(bytes(8)).decode("ascii"))
    errors = list(
        Draft202012Validator(schemas[0], registry=registry).iter_errors(request)
    )
    assert errors == []
