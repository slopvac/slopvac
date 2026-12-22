#!/usr/bin/env python3
"""Example binary extractor with two hooks, ported from the Rust SDK example.

``office`` reads the text runs of a ``.docx`` file whose entries are stored, and
``drawio`` reads the labels of a draw.io diagram embedded in a PNG ``tEXt`` chunk. It is
small on purpose and reads no compressed entry: a deflated entry goes in the result's
``unsupported`` list, and a deflated main part declines the document as a variant this
extractor does not handle. A real extractor uses a hardened ZIP and XML reader.
"""

from __future__ import annotations

import struct
from dataclasses import dataclass

from slopvac_plugin import (
    BinaryDocument,
    BinarySegment,
    BinaryUnsupported,
    Context,
    Declined,
    Empty,
    Encrypted,
    Extracted,
    Malformed,
    NoSource,
    Plugin,
    Span,
)

CFB = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1"
PNG = b"\x89PNG\r\n\x1a\n"
LOCAL = b"PK\x03\x04"
CENTRAL = b"PK\x01\x02"
END = b"PK\x05\x06"
MAIN = "word/document.xml"

plugin = Plugin("example-binary-extractor", "1.0.0")


@dataclass(frozen=True)
class Entry:
    """One ZIP entry: its name, compression method and data range in the file."""

    name: str
    method: int
    start: int
    end: int


def _field(data: bytes, fmt: str, at: int) -> int:
    try:
        return struct.unpack_from(fmt, data, at)[0]
    except struct.error:
        raise Malformed from None


def entries(data: bytes) -> list[Entry]:
    """Walk the local file headers up to the central directory."""
    if END not in data:
        raise Malformed
    out: list[Entry] = []
    at = 0
    while data[at : at + 4] == LOCAL:
        method = _field(data, "<H", at + 8)
        size = _field(data, "<I", at + 18)
        name_len = _field(data, "<H", at + 26)
        extra_len = _field(data, "<H", at + 28)
        name_at = at + 30
        start = name_at + name_len + extra_len
        end = start + size
        if end > len(data):
            raise Malformed
        try:
            name = data[name_at : name_at + name_len].decode("utf-8")
        except UnicodeDecodeError:
            raise Malformed from None
        out.append(Entry(name, method, start, end))
        at = end
    if data[at : at + 4] != CENTRAL:
        raise Malformed
    return out


def unescape(text: str) -> str:
    """Replace the five predefined XML entities."""
    for entity, char in (
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", '"'),
        ("&apos;", "'"),
        ("&amp;", "&"),
    ):
        text = text.replace(entity, char)
    return text


@plugin.binary_extractor("office", formats=["docx"])
def office(doc: BinaryDocument, ctx: Context):
    data = doc.data
    if data.startswith(CFB):
        raise Encrypted
    if not data.startswith(LOCAL):
        raise Malformed
    found = entries(data)
    rels = next((e for e in found if e.name == "_rels/.rels"), None)
    # A Strict Open XML document names its parts in the purl.oclc.org namespaces.
    if rels is not None and b"purl.oclc.org/o" in data[rels.start : rels.end]:
        raise Declined
    unsupported = [
        BinaryUnsupported(e.name)
        for e in found
        if e.name.startswith(("word/embeddings/", "word/media/"))
        or (e.method != 0 and e.name != MAIN)
    ]
    main = next((e for e in found if e.name == MAIN), None)
    if main is None:
        raise Malformed
    if main.method != 0:
        raise Declined
    xml = data[main.start : main.end]
    try:
        xml.decode("utf-8")
    except UnicodeDecodeError:
        raise Malformed from None
    segments: list[BinarySegment] = []
    rest = 0
    while (open_at := xml.find(b"<w:t", rest)) >= 0:
        after = xml[open_at + 4 : open_at + 5]
        gt = xml.find(b">", open_at)
        if gt < 0:
            raise Malformed
        gt += 1
        rest = gt
        if after not in (b">", b" "):
            continue  # another element, such as <w:tbl>
        close = xml.find(b"</w:t>", gt)
        if close < 0:
            raise Malformed
        rest = close
        text = unescape(xml[gt:close].decode("utf-8"))
        if not text:
            continue
        span = Span(main.start + gt, main.start + close)
        locator = f"{MAIN}#w:t[{len(segments) + 1}]"
        segments.append(BinarySegment(MAIN, locator, span, text, "prose", "body"))
    return Extracted(segments, unsupported) if segments else Empty(unsupported)


@plugin.binary_extractor("drawio", formats=["drawio-png"])
def drawio(doc: BinaryDocument, ctx: Context):
    data = doc.data
    if not data.startswith(PNG):
        raise Malformed
    at = len(PNG)
    while at < len(data):
        length = _field(data, ">I", at)
        kind = data[at + 4 : at + 8]
        start = at + 8
        if len(kind) < 4 or start + length > len(data):
            raise Malformed
        chunk = data[start : start + length]
        if kind == b"tEXt" and chunk.startswith(b"mxfile\x00"):
            return labels(start + 7, chunk[7:])
        if kind == b"IEND":
            break
        at = start + length + 4
    return NoSource()


def labels(base: int, xml: bytes):
    """The ``value="..."`` labels of the diagram XML that starts at byte ``base``."""
    try:
        xml.decode("utf-8")
    except UnicodeDecodeError:
        raise Malformed from None
    segments: list[BinarySegment] = []
    rest = 0
    while (found := xml.find(b' value="', rest)) >= 0:
        start = found + 8
        end = xml.find(b'"', start)
        if end < 0:
            raise Malformed
        rest = end
        text = unescape(xml[start:end].decode("utf-8"))
        if not text:
            continue
        locator = f"drawio/label[{len(segments) + 1}]"
        span = Span(base + start, base + end)
        segments.append(
            BinarySegment("tEXt:mxfile", locator, span, text, "prose", "label")
        )
    return Extracted(segments) if segments else Empty()


if __name__ == "__main__":
    plugin.run()
