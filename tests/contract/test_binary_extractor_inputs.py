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
from xml.etree import ElementTree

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
RELS_TYPE = "application/vnd.openxmlformats-package.relationships+xml"
PACKAGE_RELS_NS = "http://schemas.openxmlformats.org/package/2006/relationships"
TRANSITIONAL_NS = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
STRICT_DOCUMENT = f"{{{STRICT_NS}}}document"
STRICT_OFFICE_DOCUMENT = (
    "http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument"
)


def _root_tag(xml: bytes) -> str:
    """The expanded ``{namespace}local`` tag of the root element."""
    return ElementTree.fromstring(xml).tag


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


def _read_cfb_streams(data: bytes) -> dict[str, bytes]:
    """Read the streams of a v3 Compound File Binary that has one FAT sector."""
    assert data[:8] == CFB_SIGNATURE

    def sector(n: int) -> bytes:
        return data[512 * (n + 1) : 512 * (n + 2)]

    fat = struct.unpack("<128I", sector(0))
    entries = []
    n = struct.unpack_from("<I", data, 48)[0]
    while n != ENDOFCHAIN:
        for at in range(0, 512, 128):
            entries.append(sector(n)[at : at + 128])
        n = fat[n]
    first_mini = struct.unpack_from("<I", data, 60)[0]
    mini_fat = struct.unpack("<128I", sector(first_mini))
    root_start, root_size = struct.unpack_from("<IQ", entries[0], 116)
    mini_stream = sector(root_start)[:root_size]
    streams = {}
    for entry in entries[1:]:
        length = struct.unpack_from("<H", entry, 64)[0]
        if not length:
            continue
        name = entry[: length - 2].decode("utf-16-le")
        start, size = struct.unpack_from("<IQ", entry, 116)
        body = b""
        while start != ENDOFCHAIN:
            body += mini_stream[64 * start : 64 * (start + 1)]
            start = mini_fat[start]
        streams[name] = body[:size]
    return streams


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


def _transitional_docx_declaring_strict() -> bytes:
    body = (
        f'<w:document xmlns:w="{TRANSITIONAL_NS}" xmlns:s="{STRICT_NS}"><w:body/></w:document>'
    ).encode()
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


@pytest.mark.parametrize("case", CASES, ids=lambda c: c["id"])
def test_each_document_is_tiny_and_decodes_to_its_length(case: dict) -> None:
    data = base64.b64decode(case["document"]["bytes"], validate=True)
    assert len(data) == case["document"]["byte_length"]
    assert len(data) < 4096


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
    encrypted = _encrypted_package()
    assert encrypted.startswith(CFB_SIGNATURE)
    assert not zipfile.is_zipfile(io.BytesIO(encrypted))
    streams = _read_cfb_streams(encrypted)
    assert set(streams) == {"EncryptionInfo", "EncryptedPackage"}
    assert streams["EncryptionInfo"][:4] == struct.pack("<HH", 4, 4)
    assert struct.unpack_from("<Q", streams["EncryptedPackage"])[0] == 16
    strict = zipfile.ZipFile(io.BytesIO(_strict_docx()))
    assert STRICT_NS.encode() in strict.read("word/document.xml")
    png = _plain_png()
    assert png.startswith(b"\x89PNG\r\n\x1a\n")
    assert b"tEXt" not in png
    assert b"iTXt" not in png


def _main_part_root_tag(data: bytes) -> str:
    """Open the package, follow the officeDocument relationship, return the part's root tag."""
    package = zipfile.ZipFile(io.BytesIO(data))
    types = ElementTree.fromstring(package.read("[Content_Types].xml"))
    ns = "{http://schemas.openxmlformats.org/package/2006/content-types}"
    defaults = {
        d.get("Extension"): d.get("ContentType") for d in types.iter(f"{ns}Default")
    }
    assert defaults["rels"] == RELS_TYPE
    rels = ElementTree.fromstring(package.read("_rels/.rels"))
    rel_ns = f"{{{PACKAGE_RELS_NS}}}"
    main = [
        r
        for r in rels.iter(f"{rel_ns}Relationship")
        if r.get("Type") == STRICT_OFFICE_DOCUMENT
    ]
    assert len(main) == 1
    target = main[0].get("Target")
    assert target == "word/document.xml"
    return _root_tag(package.read(target))


def _is_strict_package(data: bytes) -> bool:
    return _main_part_root_tag(data) == STRICT_DOCUMENT


@pytest.mark.parametrize(
    ("builder", "strict"),
    [
        pytest.param(_strict_docx, True, id="strict-root-accepted"),
        pytest.param(
            _transitional_docx_declaring_strict,
            False,
            id="transitional-root-declaring-strict-rejected",
        ),
    ],
)
def test_the_package_root_check_tells_strict_from_transitional(
    builder, strict: bool
) -> None:
    data = builder()
    assert STRICT_NS.encode() in zipfile.ZipFile(io.BytesIO(data)).read(
        "word/document.xml"
    )  # a substring check accepts both
    assert _is_strict_package(data) is strict


def test_the_committed_strict_case_passes_the_package_root_check() -> None:
    case = next(c for c in CASES if c["id"] == "strict-docx")
    assert _is_strict_package(
        base64.b64decode(case["document"]["bytes"], validate=True)
    )


if __name__ == "__main__":
    INPUTS_PATH.write_text(json.dumps(build_documents(), indent=2) + "\n", "utf-8")
