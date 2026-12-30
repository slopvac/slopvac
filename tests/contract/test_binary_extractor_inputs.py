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
STRICT_NS = "http://purl.oclc.org/ooxml/wordprocessingml/main"
DOCX_MAIN = (
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"
)
ZIP_DATE = (1980, 1, 1, 0, 0, 0)
RELS_TYPE = "application/vnd.openxmlformats-package.relationships+xml"
PACKAGE_RELS_NS = "http://schemas.openxmlformats.org/package/2006/relationships"
STRICT_OFFICE_DOCUMENT = (
    "http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument"
)


def _zip(entries: dict[str, bytes]) -> bytes:
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w", zipfile.ZIP_STORED) as archive:
        for name, data in entries.items():
            archive.writestr(zipfile.ZipInfo(name, ZIP_DATE), data)
    return buffer.getvalue()


def _content_types(*, rels: bool = False) -> bytes:
    default = f'<Default Extension="rels" ContentType="{RELS_TYPE}"/>' if rels else ""
    return (
        '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        f"{default}"
        f'<Override PartName="/word/document.xml" ContentType="{DOCX_MAIN}"/>'
        "</Types>"
    ).encode()


def _corrupt_zip() -> bytes:
    """A package whose central directory is cut off: the ZIP directory is broken."""
    whole = _zip({"[Content_Types].xml": _content_types()})
    return whole[: whole.index(b"PK\x01\x02")]


CFB_SIGNATURE = bytes.fromhex("D0CF11E0A1B11AE1")
ENDOFCHAIN, FREESECT, FATSECT, NOSTREAM = 0xFFFFFFFE, 0xFFFFFFFF, 0xFFFFFFFD, 0xFFFFFFFF


def _directory_entry(
    name: str,
    kind: int,
    color: int,
    left: int,
    right: int,
    child: int,
    start: int,
    size: int,
) -> bytes:
    raw = (name + "\0").encode("utf-16-le") if name else b""
    return (
        raw.ljust(64, b"\0")
        + struct.pack("<HBB", len(raw), kind, color)
        + struct.pack("<III", left, right, child)
        + bytes(16)
        + struct.pack("<I", 0)
        + bytes(16)
        + struct.pack("<IQ", start, size)
    )


def _encrypted_package() -> bytes:
    """A minimal Compound File Binary with the two streams of a protected OOXML package.

    Version 3 layout of five 512-byte sectors: header, FAT, directory, mini FAT and the
    mini stream. ``EncryptionInfo`` and ``EncryptedPackage`` sit in the mini stream, as for a
    real package. The payload is a placeholder, so nothing here can be decrypted.
    """
    info = struct.pack("<HHI", 4, 4, 0x40) + b"<encryption/>"
    package = struct.pack("<Q", 16) + bytes(16)
    assert len(info) <= 64
    assert len(package) <= 64
    info = info.ljust(64, b"\0")
    package = package.ljust(64, b"\0")
    header = (
        CFB_SIGNATURE
        + bytes(16)
        + struct.pack("<HHHHH", 0x3E, 3, 0xFFFE, 9, 6)
        + bytes(6)
        + struct.pack(
            "<III", 0, 1, 1
        )  # directory sectors, FAT sectors, first directory
        + struct.pack("<III", 0, 4096, 2)  # transaction, mini cutoff, first mini FAT
        + struct.pack("<III", 1, ENDOFCHAIN, 0)  # mini FAT sectors, DIFAT start, count
        + struct.pack("<I", 0)  # the FAT is sector 0
        + struct.pack("<108I", *([FREESECT] * 108))
    )
    fat = struct.pack("<4I", FATSECT, ENDOFCHAIN, ENDOFCHAIN, ENDOFCHAIN)
    fat += struct.pack("<124I", *([FREESECT] * 124))
    mini_fat = struct.pack("<2I", ENDOFCHAIN, ENDOFCHAIN)
    mini_fat += struct.pack("<126I", *([FREESECT] * 126))
    directory = b"".join(
        (
            _directory_entry("Root Entry", 5, 1, NOSTREAM, NOSTREAM, 1, 3, 128),
            _directory_entry(
                "EncryptionInfo", 2, 1, NOSTREAM, 2, NOSTREAM, 0, len(info)
            ),
            _directory_entry(
                "EncryptedPackage", 2, 0, NOSTREAM, NOSTREAM, NOSTREAM, 1, len(package)
            ),
            _directory_entry("", 0, 0, NOSTREAM, NOSTREAM, NOSTREAM, 0, 0),
        )
    )
    mini_stream = (info + package).ljust(512, b"\0")
    return header + fat + directory + mini_fat + mini_stream


def _docx_with_main_part(body: bytes) -> bytes:
    relationships = (
        f'<Relationships xmlns="{PACKAGE_RELS_NS}">'
        f'<Relationship Id="rId1" Type="{STRICT_OFFICE_DOCUMENT}" '
        'Target="word/document.xml"/>'
        "</Relationships>"
    ).encode()
    return _zip(
        {
            "[Content_Types].xml": _content_types(rels=True),
            "_rels/.rels": relationships,
            "word/document.xml": body,
        }
    )


def _strict_docx() -> bytes:
    """A Strict Open XML document: the strict namespace marks the variant.

    The package relationship points at the main part, as in every real package, so an
    extractor that follows relationships finds the Strict part before it checks the namespace.
    """
    body = f'<w:document xmlns:w="{STRICT_NS}"><w:body/></w:document>'.encode()
    return _docx_with_main_part(body)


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
        _encrypted_package,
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
    "cut off, binary-encrypted for a protected Office Open XML package (a Compound File "
    "Binary with EncryptionInfo and EncryptedPackage streams), "
    "binary-input-declined with reason variant-unsupported for a Strict Open XML document, "
    "and no-source for a PNG with no text chunk. None is empty and none is "
    "extract-unsupported. The scripted fake-host plugin suite will send these inputs; no "
    "runner executes them today. The bytes are generated by tests/contract/"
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


if __name__ == "__main__":
    INPUTS_PATH.write_text(json.dumps(build_documents(), indent=2) + "\n", "utf-8")
