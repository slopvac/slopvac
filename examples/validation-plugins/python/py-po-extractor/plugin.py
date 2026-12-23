"""Lint the translations of a gettext `.po` catalog: each non-empty `msgstr` is a segment.

The segment covers the text inside the quotes of one `msgstr "..."` line, in the `prose`
context, so the prose rules read the translation and skip the `msgid`, the comments and the
headers. A continuation line or an escape sequence ends the segment at the quote of its line;
a real extractor joins the continuation lines.
"""

import re

from slopvac_plugin import Context, Document, DocumentInvalid, Plugin, Segment

plugin = Plugin("py-po-extractor", "1.0.0")

MSGSTR = re.compile(r'msgstr(?:\[\d+\])? "((?:[^"\\]|\\.)*)"')


@plugin.extractor("msgstr", suffixes=[".po"])
def msgstr(doc: Document, ctx: Context) -> list[Segment]:
    if "\x00" in doc.text:
        raise DocumentInvalid("the document holds a NUL byte")
    segments: list[Segment] = []
    offset = 0
    for line in doc.text.splitlines(keepends=True):
        found = MSGSTR.match(line)
        if found and found.group(1):
            start, end = offset + found.start(1), offset + found.end(1)
            segments.append(Segment(doc.span(start, end), "prose"))
        offset += len(line)
    return segments


if __name__ == "__main__":
    plugin.run()
