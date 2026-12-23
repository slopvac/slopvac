"""Validation plugin `py-tagger`: the tagger sentinel and its refusal on the Python SDK.

The hook `probe` tags the whole document `vp-tag`. When the text holds `vp-refuse`, the tag
ends one byte past the text, which the SDK refuses before it answers (`internal-error`).
"""

from slopvac_plugin import Context, Document, DocumentInvalid, Plugin, Span, Tag

plugin = Plugin("py-tagger", "1.0.0")


@plugin.tagger("probe", tags=["vp-tag"])
def probe(doc: Document, ctx: Context) -> list[Tag]:
    if "\x00" in doc.text:
        raise DocumentInvalid("the document holds a NUL byte")
    if not doc.text:
        return []
    end = len(doc.data) + (1 if "vp-refuse" in doc.text else 0)
    return [Tag("vp-tag", Span(0, end), 1.0, "VP")]


if __name__ == "__main__":
    plugin.run()
