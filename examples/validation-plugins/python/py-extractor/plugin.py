"""Validation plugin `py-extractor`: the extractor sentinel and its refusal on the Python SDK.

The hook `probe` returns the whole `.vp` document as one `vp-segment` segment. When the text
holds `vp-refuse`, the segment ends one byte past the text, which the SDK refuses before it
answers (`internal-error`).
"""

from slopvac_plugin import Context, Document, DocumentInvalid, Plugin, Segment, Span

plugin = Plugin("py-extractor", "1.0.0")


@plugin.extractor("probe", suffixes=[".vp"])
def probe(doc: Document, ctx: Context) -> list[Segment]:
    if "\x00" in doc.text:
        raise DocumentInvalid("the document holds a NUL byte")
    if not doc.text:
        return []
    end = len(doc.data) + (1 if "vp-refuse" in doc.text else 0)
    return [Segment(Span(0, end), "vp-segment")]


if __name__ == "__main__":
    plugin.run()
