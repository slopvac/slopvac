"""Tag the GitHub alerts of a Markdown document, such as `> [!NOTE]`, as `admonition`.

An alert starts at a blockquote line whose text is `[!NOTE]`, `[!TIP]`, `[!IMPORTANT]`,
`[!WARNING]` or `[!CAUTION]`, and runs to the last line of that blockquote. The rules of the
pack's `admonition` category apply only inside one.
"""

import re

from slopvac_plugin import Context, Document, DocumentInvalid, Plugin, Tag

plugin = Plugin("py-admonitions", "1.0.0")

START = re.compile(r" {0,3}> ?\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\]\s*$")
QUOTE = re.compile(r" {0,3}>")


@plugin.tagger("alerts", tags=["admonition"])
def alerts(doc: Document, ctx: Context) -> list[Tag]:
    if "\x00" in doc.text:
        raise DocumentInvalid("the document holds a NUL byte")
    tags: list[Tag] = []
    start: int | None = None
    kind = ""
    offset = 0
    for line in doc.text.splitlines(keepends=True):
        ctx.raise_if_cancelled()
        if start is not None and not QUOTE.match(line):
            tags.append(Tag("admonition", doc.span(start, offset), 1.0, kind))
            start = None
        if start is None and (found := START.match(line)):
            start, kind = offset, found.group(1)
        offset += len(line)
    if start is not None:
        tags.append(Tag("admonition", doc.span(start, offset), 1.0, kind))
    return tags


if __name__ == "__main__":
    plugin.run()
