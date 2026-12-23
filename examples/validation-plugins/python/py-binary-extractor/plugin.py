"""Validation plugin `py-binary-extractor`: the binary-extractor cases on the Python SDK.

The hook `probe` reads the text runs of a `.docx` file whose entries are stored, with the
plugin-only locators `VP-part-1`, `VP-part-2` and so on. It is the `office` hook of the SDK's
binary-extractor example. A first argument names a file that each start of the plugin appends a
line to, so a test can prove that an unmapped or untrusted hook never starts.
"""

from __future__ import annotations

import struct
import sys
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
    Plugin,
    Span,
)

CFB = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1"
LOCAL = b"PK\x03\x04"
CENTRAL = b"PK\x01\x02"
END = b"PK\x05\x06"
MAIN = "word/document.xml"

plugin = Plugin("py-binary-extractor", "1.0.0")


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


@plugin.binary_extractor("probe", formats=["docx"])
def probe(doc: BinaryDocument, ctx: Context):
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
        locator = f"VP-part-{len(segments) + 1}"
        segments.append(BinarySegment(MAIN, locator, span, text, "prose", "body"))
    return Extracted(segments, unsupported) if segments else Empty(unsupported)


if __name__ == "__main__":
    if len(sys.argv) > 1:
        with open(sys.argv[1], "a", encoding="utf-8") as log:
            log.write("started\n")
    plugin.run()
