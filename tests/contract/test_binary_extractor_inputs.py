"""Binary inputs for the plugin failure vectors (plugin-protocol.md section 5.5.4, row P21).

``schemas/v3/conformance/plugin-protocol/binary-extractor-inputs.json`` holds one tiny
document for each failure that a plugin reports on a file: a corrupt ZIP directory, an
encrypted entry, a Strict Open XML variant and a PNG with no diagram source. Each case
names the case of ``binary-outcomes.json`` whose reply the plugin must give. The bytes
are built by ``build_documents`` below with fixed timestamps, so they are the same on every
machine. Run ``python tests/contract/test_binary_extractor_inputs.py`` to rewrite the file
after a change to a builder.
"""

from __future__ import annotations

import base64
import io
import json
import struct
import zipfile
import zlib
from pathlib import Path

import pytest
from jsonschema import Draft202012Validator
from referencing import Registry, Resource

SCHEMAS = Path(__file__).resolve().parents[2] / "schemas" / "v3"
CONFORMANCE = SCHEMAS / "conformance/plugin-protocol"
INPUTS_PATH = CONFORMANCE / "binary-extractor-inputs.json"
OUTCOMES = json.loads((CONFORMANCE / "binary-outcomes.json").read_text("utf-8"))
OUTCOME_CASES = {c["id"]: c for c in OUTCOMES["cases"]}
STRICT_NS = "http://purl.oclc.org/ooxml/wordprocessingml/main"
DOCX_MAIN = (
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"
)
ZIP_DATE = (1980, 1, 1, 0, 0, 0)


def _zip(entries: dict[str, bytes]) -> bytes:
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w", zipfile.ZIP_STORED) as archive:
        for name, data in entries.items():
            archive.writestr(zipfile.ZipInfo(name, ZIP_DATE), data)
    return buffer.getvalue()


def _content_types() -> bytes:
    return (
        '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        f'<Override PartName="/word/document.xml" ContentType="{DOCX_MAIN}"/>'
        "</Types>"
    ).encode()


def _corrupt_zip() -> bytes:
    """A package whose central directory is cut off: the ZIP directory is broken."""
    whole = _zip({"[Content_Types].xml": _content_types()})
    return whole[: whole.index(b"PK\x01\x02")]


def _encrypted_zip() -> bytes:
    """A package whose only entry carries the ZIP encryption flag (bit 0)."""
    whole = bytearray(_zip({"[Content_Types].xml": _content_types()}))
    for signature, offset in ((b"PK\x03\x04", 6), (b"PK\x01\x02", 8)):
        at = whole.index(signature) + offset
        whole[at] |= 0x01
    return bytes(whole)


def _strict_docx() -> bytes:
    """A Strict Open XML document: the strict namespace marks the variant."""
    body = f'<w:document xmlns:w="{STRICT_NS}"><w:body/></w:document>'.encode()
    return _zip({"[Content_Types].xml": _content_types(), "word/document.xml": body})


def _chunk(kind: bytes, data: bytes) -> bytes:
    crc = zlib.crc32(kind + data)
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", crc)


def _plain_png() -> bytes:
    """A one-pixel PNG with no text chunk, so it holds no diagram source."""
    header = struct.pack(">IIBBBBB", 1, 1, 8, 0, 0, 0, 0)
    pixel = zlib.compress(b"\x00\x00")
    return (
        b"\x89PNG\r\n\x1a\n"
        + _chunk(b"IHDR", header)
        + _chunk(b"IDAT", pixel)
        + _chunk(b"IEND", b"")
    )


BUILDERS = {
    "corrupt-docx": ("office", "docx", "docs/broken.docx", "malformed", _corrupt_zip),
    "encrypted-docx": (
        "office",
        "docx",
        "docs/secret.docx",
        "encrypted",
        _encrypted_zip,
    ),
    "strict-docx": (
        "office",
        "docx",
        "docs/strict.docx",
        "declined-variant-unsupported",
        _strict_docx,
    ),
    "plain-drawio-png": (
        "drawio",
        "drawio-png",
        "img/flow.drawio.png",
        "no-source-drawio-png",
        _plain_png,
    ),
}


def build_documents() -> dict:
    cases = []
    for case_id, (extractor, fmt, path, expected, build) in BUILDERS.items():
        data = build()
        cases.append(
            {
                "id": case_id,
                "extractor": extractor,
                "document": {
                    "id": "d1",
                    "format": fmt,
                    "byte_length": len(data),
                    "bytes": base64.b64encode(data).decode("ascii"),
                    "path": path,
                },
                "expected_case": expected,
            }
        )
    return {"description": DESCRIPTION, "cases": cases}


DESCRIPTION = (
    "Tiny binary inputs for row P21 (plugin-protocol.md section 5.5.4). Each case is one "
    "document in a declared format. expected_case names the case of binary-outcomes.json "
    "whose reply the plugin gives: extract-malformed for a ZIP whose central directory is "
    "cut off, binary-encrypted for an entry with the ZIP encryption flag, "
    "binary-input-declined with reason variant-unsupported for a Strict Open XML document, "
    "and no-source for a PNG with no text chunk. None is empty and none is "
    "extract-unsupported. The bytes are generated by tests/contract/"
    "test_binary_extractor_inputs.py, which also checks that this file matches its output."
)


def _vector() -> dict:
    return json.loads(INPUTS_PATH.read_text("utf-8"))


CASES = _vector()["cases"] if INPUTS_PATH.exists() else []


def _validator() -> Draft202012Validator:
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
    return Draft202012Validator(schemas[0], registry=registry)


def _request(case: dict) -> dict:
    return {
        "jsonrpc": "2.0",
        "id": 1,
        "method": "binary-extractor/extract",
        "params": {"extractor": case["extractor"], "documents": [case["document"]]},
    }


def test_the_committed_inputs_match_the_builders() -> None:
    assert _vector() == build_documents()


@pytest.mark.parametrize("case", CASES, ids=lambda c: c["id"])
def test_each_request_is_valid_on_the_wire(case: dict) -> None:
    assert list(_validator().iter_errors(_request(case))) == []


@pytest.mark.parametrize("case", CASES, ids=lambda c: c["id"])
def test_each_document_is_tiny_and_decodes_to_its_length(case: dict) -> None:
    data = base64.b64decode(case["document"]["bytes"], validate=True)
    assert len(data) == case["document"]["byte_length"]
    assert len(data) < 1024


@pytest.mark.parametrize("case", CASES, ids=lambda c: c["id"])
def test_each_case_expects_a_failure_reply_that_is_not_empty_or_unsupported(
    case: dict,
) -> None:
    expected = OUTCOME_CASES[case["expected_case"]]
    assert expected["path"] == case["document"]["path"]
    result = expected["result"]
    assert result.get("outcome") != "empty"
    assert "extract-unsupported" not in json.dumps(result)


def test_the_cases_cover_the_four_failures() -> None:
    expected = {c["expected_case"] for c in _vector()["cases"]}
    assert expected == {
        "malformed",
        "encrypted",
        "declined-variant-unsupported",
        "no-source-drawio-png",
    }


def test_the_builders_make_the_failures_they_claim() -> None:
    corrupt = _corrupt_zip()
    with pytest.raises(zipfile.BadZipFile):
        zipfile.ZipFile(io.BytesIO(corrupt))
    encrypted = zipfile.ZipFile(io.BytesIO(_encrypted_zip()))
    assert encrypted.infolist()[0].flag_bits & 0x1
    strict = zipfile.ZipFile(io.BytesIO(_strict_docx()))
    assert STRICT_NS.encode() in strict.read("word/document.xml")
    png = _plain_png()
    assert png.startswith(b"\x89PNG\r\n\x1a\n")
    assert b"tEXt" not in png
    assert b"iTXt" not in png


if __name__ == "__main__":
    INPUTS_PATH.write_text(json.dumps(build_documents(), indent=2) + "\n", "utf-8")
