"""Request parameters the cases send. A plugin can override them per hook kind."""

from __future__ import annotations

import base64
import io
import json
import struct
import zipfile
import zlib
from typing import Any
from xml.sax.saxutils import escape, quoteattr

SAMPLE_TEXT = "Héllo wörld — 日本語.\r\nSecond line\n"
DOCUMENT_KINDS = ("tagger", "extractor", "fixer", "scorer")


def sample_documents(*, findings: bool) -> list[dict[str, Any]]:
    data = SAMPLE_TEXT.encode("utf-8")
    first = data.index("Héllo".encode())
    second = data.index("wörld".encode())
    docs: list[dict[str, Any]] = [
        {"id": "doc-1", "text": SAMPLE_TEXT},
        {"id": "doc-2", "text": "Plain ASCII text.\n"},
    ]
    if findings:
        docs[0]["findings"] = [
            _finding(first, first + len("Héllo".encode())),
            _finding(second, second + len("wörld".encode())),
        ]
        docs[1]["findings"] = [_finding(0, 5)]
    return docs


def sample_report() -> dict[str, Any]:
    """A complete lint report (schema_version 3) with one document and one finding."""
    counts = {"findings": 1, "errors": 0, "warnings": 1}
    strong = {**counts, "per_100_words": 10.0}
    weak = {"findings": 0, "errors": 0, "warnings": 0, "per_100_words": 0.0}
    category = {
        "category": "prose-inflation",
        **counts,
        "suggestions": 0,
        "per_100_words": 10.0,
        "score": 90.0,
    }
    finding = {
        "rule_id": "conformance:sample",
        "plugin": "conformance",
        "category": "prose-inflation",
        "severity": "warning",
        "message": "sample finding",
        "span": {"start": 0, "end": 5},
        "line": 1,
        "column": 1,
        "end_line": 1,
        "end_column": 6,
        "contexts": ["prose"],
        "ai_signal": "strong",
        "matched_text": "Hello",
    }
    document = {
        "path": "sample.md",
        "profile": "normal",
        "genre": {"id": "internal", "source": "default", "reasons": []},
        "contexts_seen": ["prose"],
        "config_sources": [{"layer": "core"}],
        "words": 10,
        "sentences": 1,
        "paragraphs": 1,
        "findings": [finding],
        "categories": [
            {
                **category,
                "gating_per_100_words": 10.0,
                "budget": None,
                "over_budget": False,
            }
        ],
        "total_findings": 1,
        "errors": 0,
        "warnings": 1,
        "suggestions": 0,
        "per_100_words": 10.0,
        "score": 90.0,
        "gate": {"passed": True, "reasons": []},
        "unchecked": [],
        "ai_register": {"strong": strong, "weak": weak},
        "prose": {**counts, "per_100_words": 10.0},
    }
    return {
        "schema_version": 3,
        "slopvac_version": "3.0.0",
        "summary": {
            "documents": 1,
            "words": 10,
            "findings": 1,
            "errors": 0,
            "warnings": 1,
            "suggestions": 0,
            "per_100_words": 10.0,
            "score": 90.0,
            "passed": True,
            "categories": [category],
            "ai_register": {"strong": strong, "weak": weak},
            "prose": {**counts, "per_100_words": 10.0},
        },
        "documents": [document],
        "notices": [],
    }


def _finding(start: int, end: int) -> dict[str, Any]:
    return {
        "rule": "conformance:sample",
        "severity": "warning",
        "span": {"start": start, "end": end},
        "message": "sample finding",
    }


# Main part and content type of each Office Open XML format (plugin-protocol.md 5.5.1).
_OOXML_FAMILIES = {
    "docx": "word",
    "docm": "word",
    "dotx": "word",
    "dotm": "word",
    "pptx": "ppt",
    "pptm": "ppt",
    "ppsx": "ppt",
    "ppsm": "ppt",
    "potx": "ppt",
    "potm": "ppt",
    "xlsx": "xl",
    "xlsm": "xl",
    "xltx": "xl",
    "xltm": "xl",
}
_MAIN_PART = {
    "word": "word/document.xml",
    "ppt": "ppt/presentation.xml",
    "xl": "xl/workbook.xml",
}
_CONTENT_TYPES = {
    "docx": "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml",
    "docm": "application/vnd.ms-word.document.macroEnabled.main+xml",
    "dotx": "application/vnd.openxmlformats-officedocument.wordprocessingml.template.main+xml",
    "dotm": "application/vnd.ms-word.template.macroEnabledTemplate.main+xml",
    "pptx": "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml",
    "pptm": "application/vnd.ms-powerpoint.presentation.macroEnabled.main+xml",
    "ppsx": "application/vnd.openxmlformats-officedocument.presentationml.slideshow.main+xml",
    "ppsm": "application/vnd.ms-powerpoint.slideshow.macroEnabled.main+xml",
    "potx": "application/vnd.openxmlformats-officedocument.presentationml.template.main+xml",
    "potm": "application/vnd.ms-powerpoint.template.macroEnabled.main+xml",
    "xlsx": "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml",
    "xlsm": "application/vnd.ms-excel.sheet.macroEnabled.main+xml",
    "xltx": "application/vnd.openxmlformats-officedocument.spreadsheetml.template.main+xml",
    "xltm": "application/vnd.ms-excel.template.macroEnabled.main+xml",
}
_ODF_MIMETYPES = {
    "odt": "application/vnd.oasis.opendocument.text",
    "odp": "application/vnd.oasis.opendocument.presentation",
    "ods": "application/vnd.oasis.opendocument.spreadsheet",
}
_PNG_KEYWORDS = {
    "drawio-png": "mxfile",
    "excalidraw-png": "application/vnd.excalidraw+json",
    "plantuml-png": "plantuml",
}
SAMPLE_PROSE = "The quick brown fox jumps over the lazy dog."


def _zip(entries: list[tuple[str, str]]) -> bytes:
    """A ZIP of stored entries with a fixed date, so the same entries give the same bytes."""
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w", zipfile.ZIP_STORED) as archive:
        for name, text in entries:
            info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            archive.writestr(info, text.encode("utf-8"))
    return out.getvalue()


def _png_chunk(kind: bytes, data: bytes) -> bytes:
    crc = zlib.crc32(kind + data) & 0xFFFFFFFF
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", crc)


def embedded_part(fmt: str) -> str:
    """The container member of the embedded object in ``binary_sample(fmt, embedded=True)``."""
    if fmt in _OOXML_FAMILIES:
        return f"{_OOXML_FAMILIES[fmt]}/embeddings/oleObject1.bin"
    if fmt in _ODF_MIMETYPES:
        return "Object 1/content.bin"
    raise ValueError(f"no embedded sample for binary format {fmt}")


def binary_sample(fmt: str, text: str = SAMPLE_PROSE, *, embedded: bool = False) -> bytes:
    """A small valid file of ``fmt`` whose prose is ``text``.

    Containers use stored entries only, so a minimal extractor can read them. With
    ``embedded``, an Office Open XML or OpenDocument file also holds an embedded object
    that no text extractor reads (P24).
    """
    if fmt in _OOXML_FAMILIES:
        family = _OOXML_FAMILIES[fmt]
        main = _MAIN_PART[family]
        types = (
            '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
            '<Default Extension="rels" ContentType='
            '"application/vnd.openxmlformats-package.relationships+xml"/>'
            f'<Override PartName="/{main}" ContentType="{_CONTENT_TYPES[fmt]}"/></Types>'
        )
        rels = (
            '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/'
            'relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/'
            f'officeDocument/2006/relationships/officeDocument" Target="{main}"/>'
            "</Relationships>"
        )
        body = (
            '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/'
            f'main"><w:body><w:p><w:r><w:t>{escape(text)}</w:t></w:r></w:p></w:body>'
            "</w:document>"
        )
        entries = [("[Content_Types].xml", types), ("_rels/.rels", rels), (main, body)]
        if embedded:
            entries.append((embedded_part(fmt), "embedded object"))
        return _zip(entries)
    if fmt in _ODF_MIMETYPES:
        content = (
            '<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:'
            'xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">'
            f"<office:body><office:text><text:p>{escape(text)}</text:p></office:text>"
            "</office:body></office:document-content>"
        )
        entries = [("mimetype", _ODF_MIMETYPES[fmt]), ("content.xml", content)]
        if embedded:
            entries.append((embedded_part(fmt), "embedded object"))
        return _zip(entries)
    if fmt in _PNG_KEYWORDS:
        if fmt == "drawio-png":
            payload = (
                "<mxfile><diagram><mxGraphModel><root>"
                f'<mxCell id="2" value={quoteattr(text)}/>'
                "</root></mxGraphModel></diagram></mxfile>"
            )
        elif fmt == "excalidraw-png":
            payload = json.dumps(
                {"type": "excalidraw", "elements": [{"type": "text", "text": text}]}
            )
        else:
            payload = f"@startuml\nAlice -> Bob: {text}\n@enduml"
        ihdr = struct.pack(">IIBBBBB", 1, 1, 8, 0, 0, 0, 0)
        idat = zlib.compress(b"\x00\x00")
        keyword = _PNG_KEYWORDS[fmt].encode("latin-1")
        return (
            b"\x89PNG\r\n\x1a\n"
            + _png_chunk(b"IHDR", ihdr)
            + _png_chunk(b"tEXt", keyword + b"\x00" + payload.encode("utf-8"))
            + _png_chunk(b"IDAT", idat)
            + _png_chunk(b"IEND", b"")
        )
    raise ValueError(f"no sample for binary format {fmt}")


def binary_document(doc_id: str, fmt: str, data: bytes) -> dict[str, Any]:
    """A BinaryDocument for ``data``: base64 with padding, and its decoded length."""
    return {
        "id": doc_id,
        "format": fmt,
        "byte_length": len(data),
        "bytes": base64.b64encode(data).decode("ascii"),
    }


def params_for(
    kind: str,
    hook_id: str,
    inputs: dict[str, Any],
    formats: tuple[str, ...] = (),
) -> dict[str, Any]:
    """Default params for one hook, with the plugin's own values laid over them.

    A binary extractor gets one sample document for each format it declared. Documents
    from ``inputs`` replace the samples of their formats only, so each declared format
    keeps a probe.
    """
    params: dict[str, Any]
    if kind == "binary-extractor":
        override = {
            k: v
            for k, v in inputs.get(kind, {}).items()
            if k
            not in (
                "invalid_document",
                "oversized_document",
                "unsupported_document",
                "unsupported_part",
            )
        }
        given = override.pop("documents", [])
        covered = {d.get("format") for d in given}
        taken = {d.get("id") for d in given}
        samples = [
            binary_document(f"bin-{i}", fmt, binary_sample(fmt))
            for i, fmt in enumerate(formats, 1)
            if fmt not in covered
        ]
        params = {
            "extractor": hook_id,
            "documents": [*given, *(d for d in samples if d["id"] not in taken)],
        }
        return {**params, **override, "extractor": hook_id}
    if kind in DOCUMENT_KINDS:
        params = {
            kind: hook_id,
            "documents": sample_documents(findings=kind in ("fixer", "scorer")),
        }
    elif kind == "reporter":
        params = {"reporter": hook_id, "report": sample_report(), "options": {}}
    elif kind == "provider":
        params = {
            "provider": hook_id,
            "task": "rewrite",
            "model": "conformance-model",
            "items": [{"id": "item-1", "text": "Some text."}],
        }
    elif kind == "recipe":
        params = {"recipe": hook_id, "harness": "conformance", "options": {}}
    else:
        raise ValueError(f"unknown hook kind: {kind}")
    override = {
        k: v for k, v in inputs.get(kind, {}).items() if k != "invalid_document"
    }
    return {**params, **override, kind: hook_id}
