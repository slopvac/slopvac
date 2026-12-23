"""Lint the labels of a draw.io diagram that is saved as a PNG with its source embedded.

draw.io keeps the diagram XML in a `tEXt` chunk named `mxfile`. The hook `labels` reads the
`value="..."` attribute of each cell as one `prose` segment, with the locator
`drawio/label[N]`. A PNG without that chunk has no source (`NoSource`). It reads uncompressed
diagram XML only, which draw.io writes when the export option "Compressed" is off, and lists
each compressed diagram in `unsupported` with the locator `diagram[N]`. It grew from the
`drawio` hook of the SDK's binary-extractor example.
"""

from __future__ import annotations

import struct

from slopvac_plugin import (
    BinaryDocument,
    BinarySegment,
    BinaryUnsupported,
    Context,
    Empty,
    Extracted,
    Malformed,
    NoSource,
    Plugin,
    Span,
)

PNG = b"\x89PNG\r\n\x1a\n"

plugin = Plugin("py-drawio-labels", "1.0.0")


def _field(data: bytes, fmt: str, at: int) -> int:
    try:
        return struct.unpack_from(fmt, data, at)[0]
    except struct.error:
        raise Malformed from None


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


@plugin.binary_extractor("labels", formats=["drawio-png"])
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
    unsupported = compressed(xml)
    return Extracted(segments, unsupported) if segments else Empty(unsupported)


def compressed(xml: bytes) -> list[BinaryUnsupported]:
    """The diagrams whose content is compressed, which this extractor does not read.

    draw.io writes the content of a ``<diagram>`` element as base64 of deflated XML unless
    the export option "Compressed" is off; uncompressed content starts with ``<``.
    """
    found: list[BinaryUnsupported] = []
    rest = 0
    number = 0
    while (open_at := xml.find(b"<diagram", rest)) >= 0:
        gt = xml.find(b">", open_at)
        if gt < 0:
            raise Malformed
        number += 1
        rest = gt + 1
        if xml[gt - 1 : gt] == b"/":
            continue  # an empty <diagram/>
        close = xml.find(b"</diagram>", rest)
        if close < 0:
            raise Malformed
        content = xml[rest:close].strip()
        if content and not content.startswith(b"<"):
            found.append(BinaryUnsupported("tEXt:mxfile", f"diagram[{number}]"))
        rest = close
    return found


if __name__ == "__main__":
    plugin.run()
