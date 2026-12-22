"""Read reStructuredText on stdin and write its prose nodes as JSON on stdout.

slopvac runs this file as `python -E -B -X utf8 -c <this text>` and maps the output back
to source positions. The document is untrusted: file insertion and raw output are off,
no configuration file is read, and system messages stay out of the result.

The parser runs without transforms, so the tree is the source as written: no generated
table of contents, no substitutions, no admonition titles. Every node that holds prose
carries the source lines docutils recorded for it, and each inline child keeps its raw
source text (`rawsource`) so that the Rust side can place the words.

Exit codes: 3 docutils is missing, 4 it is older than 0.21, 5 the document nests too deep.
"""

import io
import json
import re
import sys

OLDEST = (0, 21)


def main():
    try:
        import docutils
        from docutils import nodes
        from docutils.frontend import get_default_settings
        from docutils.parsers.rst import Parser, directives
        from docutils.parsers.rst.directives.body import CodeBlock
        from docutils.utils import new_document
    except ImportError:
        return 3
    if tuple(docutils.__version_info__[:2]) < OLDEST:
        return 4

    source = sys.stdin.buffer.read().decode("utf-8")
    # docutils splits lines with str.splitlines, which also breaks at these characters.
    # slopvac counts LF, CRLF and CR only, so make the line numbers agree.
    source = re.sub("[\x1c-\x1e\x85\u2028\u2029]", " ", source)

    # The lines of the content of each code directive, by the id of its literal block. The
    # node's own line is that of the last blank line before the next construct, and none in a
    # list, a quote, a note or with options.
    content_lines = {}

    class RecordedCodeBlock(CodeBlock):
        def run(self):
            found = super().run()
            if len(self.content):
                first = self.content.offset(0) + 1
                last = self.content.offset(len(self.content) - 1) + 1
                for node in found:
                    if isinstance(node, nodes.literal_block):
                        content_lines[id(node)] = (first, last)
            return found

    for name in ("code", "code-block", "sourcecode"):
        directives.register_directive(name, RecordedCodeBlock)

    settings = get_default_settings(Parser)
    settings.file_insertion_enabled = False
    settings.raw_enabled = False
    settings._disable_config = True
    settings.report_level = 5
    settings.halt_level = 5
    settings.warning_stream = io.StringIO()
    settings.syntax_highlight = "none"

    def doctest_line_is_last():
        """Whether this docutils records the last line of a doctest block, not the first."""
        probe = new_document("<probe>", settings)
        Parser().parse("\n>>> a\n>>> b\n", probe)
        for found in probe.findall(nodes.doctest_block):
            return found.line == 3
        return False

    line_is_last = doctest_line_is_last()
    document = new_document("<stdin>", settings)
    try:
        Parser().parse(source, document)
    except RecursionError:
        return 5

    skip_subtree = {"system_message", "comment", "raw"}
    skip_own = {
        "field_name",
        "label",
        "option_string",
        "option_argument",
        "problematic",
    }
    code_tags = {"literal_block", "doctest_block", "math_block"}
    opaque = {
        "footnote_reference",
        "citation_reference",
        "substitution_reference",
        "problematic",
        "image",
    }

    def lines_of(node):
        start = node.line
        if start is None:
            return None, None
        if node.tagname == "title":
            return start - 1, start - 1
        raw = (node.rawsource or "").rstrip("\n")
        return start, start + raw.count("\n")

    source_lines = source.splitlines()

    def code_lines(node):
        """The first and last source line of a code node, and whether they are confirmed.

        Docutils records a line for these nodes that is the first content line, the last one
        or neither, by construct. A literal block starts at its line, a doctest block has
        either convention by version, and a code directive gave its content lines. The
        lines count only when every source line in the slice reads as the node's text, so
        a literal inside a table cell, a tab-expanded line or a new docutils numbering
        fails safe.
        """
        raw = node.rawsource or ""
        raw_lines = raw.rstrip("\n").split("\n")
        extra = len(raw_lines) - 1
        if id(node) in content_lines:
            candidates = [content_lines[id(node)]]
        elif node.line is None:
            return None, None, False
        elif node.tagname == "doctest_block":
            # docutils 0.21 records the last line of a doctest block, 0.23 the first. The
            # probe says which, because a slice match alone cannot tell repeated lines apart.
            if line_is_last:
                candidates = [(node.line - extra, node.line)]
            else:
                candidates = [(node.line, node.line + extra)]
        else:
            candidates = [(node.line, node.line + extra)]

        def reads(start):
            if start <= 0 or start + extra > len(source_lines):
                return False
            return all(
                source_lines[start - 1 + i].strip() == text.strip()
                for i, text in enumerate(raw_lines)
            )

        for start, end in candidates:
            if reads(start):
                return start, end, True
        start, end = candidates[0]
        return start, end, False

    def containers(node):
        found = []
        depth = 0
        chain = []
        parent = node.parent
        while parent is not None:
            chain.append(parent)
            parent = parent.parent
        for ancestor in reversed(chain):
            if isinstance(ancestor, (nodes.bullet_list, nodes.enumerated_list)):
                depth += 1
            elif isinstance(ancestor, nodes.list_item):
                ordered = isinstance(ancestor.parent, nodes.enumerated_list)
                found.append({"t": "li", "ordered": ordered, "depth": depth})
            elif isinstance(ancestor, nodes.block_quote):
                found.append({"t": "bq"})
        return found

    cell_cache = {}

    def table_cells(table):
        """Row and logical column of every entry, after column and row spans."""
        cells = {}
        occupied = {}
        row_number = 0
        for group in table.children:
            if not isinstance(group, (nodes.thead, nodes.tbody)):
                continue
            for row in group.children:
                taken = occupied.setdefault(row_number, set())
                column = 0
                for entry in row.children:
                    while column in taken:
                        column += 1
                    width = entry.get("morecols", 0) + 1
                    cells[id(entry)] = (row_number, column, width)
                    for below in range(
                        row_number, row_number + entry.get("morerows", 0) + 1
                    ):
                        occupied.setdefault(below, set()).update(
                            range(column, column + width)
                        )
                    column += width
                row_number += 1
        return cells

    def cell_of(node):
        # Prose inside a list or a quote in a cell belongs to the enclosing entry.
        entry = node.parent
        while entry is not None and not isinstance(entry, nodes.entry):
            if isinstance(entry, (nodes.table, nodes.section, nodes.document)):
                return None
            entry = entry.parent
        if entry is None:
            return None
        table = entry.parent.parent.parent  # The tgroup holds the rows.
        if id(table) not in cell_cache:
            cell_cache[id(table)] = table_cells(table)
        found = cell_cache[id(table)].get(id(entry))
        return list(found) if found else None

    def section_level(node):
        parent = node.parent
        if not isinstance(parent, nodes.section):
            return None
        level = 0
        while parent is not None:
            if isinstance(parent, nodes.section):
                level += 1
            parent = parent.parent
        return min(level, 6)

    used_names = {
        nodes.fully_normalize_name(r["refname"])
        for r in document.findall(nodes.reference)
        if r.get("refname")
    }

    def locked(child):
        """Whether a fix inside the words of an inline node could change its meaning.

        Only emphasis and strong written with `*` are plain prose. Interpreted text (a role,
        or the default role, which docutils may map to any node) is locked, whatever node it
        became. A reference is locked when its words name its target.
        """
        raw = child.rawsource or ""
        tag = child.tagname
        if tag in ("emphasis", "strong"):
            return not raw.startswith("*")
        if tag != "reference":
            return True
        embedded = raw.endswith("_") and raw.rstrip("_").endswith("`")
        if child.get("refname") or not embedded:
            return True  # Named, a bare address or a role: the text is the target.
        name = child.get("name")
        # `text <url>`_ also defines a target named by its text.
        return bool(name) and nodes.fully_normalize_name(name) in used_names

    def pieces_of(node):
        pieces = []
        for child in node.children:
            if isinstance(child, nodes.Text):
                pieces.append({"k": "t", "t": child.astext()})
                continue
            if not isinstance(child, nodes.Inline):
                continue
            raw = child.rawsource or ""
            tag = child.tagname
            if tag == "target":
                continue  # Its source lies inside the previous reference.
            if tag in ("literal", "math"):
                pieces.append({"k": "c", "t": child.astext(), "raw": raw})
            elif tag in opaque:
                if raw:
                    pieces.append({"k": "o", "raw": raw})
            else:
                piece = {"k": "i", "t": child.astext(), "raw": raw}
                if locked(child):
                    piece["lock"] = True
                pieces.append(piece)
        return pieces

    def has_prose(node):
        for child in node.children:
            if isinstance(child, nodes.Text) and child.astext().strip():
                return True
            if isinstance(child, nodes.Inline) and child.tagname not in ("target",):
                return True
        return False

    out = []
    # Post-order bookkeeping for the admonition extents.
    admonitions = []
    tables = []
    stack = [document]
    while stack:
        node = stack.pop()
        tag = node.tagname
        if tag in skip_subtree:
            continue
        if tag == "topic" and "contents" in node.get("classes", []):
            continue  # Its title and entries are generated, not written.
        if tag == "field" and node.line is not None and len(node.children):
            # The name sits on the field's first line; docutils records no line for it.
            out.append(
                {
                    "tag": "field_name",
                    "mark": True,
                    "start": node.line,
                    "end": node.line,
                    "text": node.children[0].astext(),
                }
            )
        if isinstance(node, nodes.Admonition):
            start = node.line
            entry = {
                "tag": "admonition",
                "adm": tag,
                "start": start,
                "end": start,
                "title": next(
                    (c.astext() for c in node.children if isinstance(c, nodes.title)),
                    None,
                ),
                "containers": containers(node),
            }
            out.append(entry)
            admonitions.append((entry, node))
        elif tag == "table":
            entry = {
                "tag": "table",
                "table": True,
                "start": None,
                "end": None,
                "containers": containers(node),
            }
            out.append(entry)
            tables.append((entry, node))
        elif tag in code_tags:
            text = node.astext()
            base_end = None if node.line is None else node.line + text.rstrip("\n").count("\n")
            if tag == "math_block":
                # Math keeps the extents of the base driver; code extents for math are a
                # follow-up. The Rust side leaves it unindexed.
                start, end, exact = node.line, base_end, False
            else:
                start, end, exact = code_lines(node)
                # Extents count only when confirmed. A node the base driver dropped (no
                # line) stays dropped unless confirmed, so unconfirmed code emits no new
                # block. A node the base emitted keeps its base extents, unindexed.
                if not exact:
                    start, end = node.line, base_end
            if start is not None:
                classes = node.get("classes", [])
                lang = classes[1] if len(classes) > 1 and classes[0] == "code" else None
                out.append(
                    {
                        "tag": tag,
                        "code": True,
                        "start": start,
                        "end": end,
                        "exact": exact,
                        "text": text,
                        "lang": lang,
                        "containers": containers(node),
                    }
                )
            continue
        elif (
            tag not in skip_own
            and isinstance(node, nodes.TextElement)
            and has_prose(node)
        ):
            parent = node.parent
            if tag == "title" and isinstance(parent, nodes.Admonition):
                pass  # Masked with the admonition, like the other parsers do.
            else:
                start, end = lines_of(node)
                entry = {
                    "tag": tag,
                    "start": start,
                    "end": end,
                    "pieces": pieces_of(node),
                    "containers": containers(node),
                }
                if tag == "title":
                    entry["level"] = section_level(node)
                cell = cell_of(node) if tag != "title" else None
                if cell is not None:
                    entry["cell"] = cell
                out.append(entry)
        for child in reversed(node.children):
            if isinstance(child, nodes.Element) and not isinstance(child, nodes.Inline):
                stack.append(child)

    def extent(node, first):
        """The first and last source line of anything inside `node`."""
        last = None
        inner = [node]
        while inner:
            current = inner.pop()
            if current is not node and current.line is not None:
                start, end = lines_of(current)
                if start is not None:
                    first = start if first is None else min(first, start)
                    last = end if last is None else max(last, end)
            inner.extend(
                c
                for c in current.children
                if isinstance(c, nodes.Element) and not isinstance(c, nodes.Inline)
            )
        return first, last

    # An admonition runs to the last line of anything inside it.
    for entry, node in admonitions:
        _, last = extent(node, entry["start"])
        entry["end"] = max(entry["start"], last or entry["start"])

    # A table has no lines of its own on docutils 0.21: it spans its cells.
    for entry, node in tables:
        entry["start"], entry["end"] = extent(node, None)
    out = [e for e in out if not (e.get("table") and e["start"] is None)]

    # Admonitions and tables come before their children in source order.
    out.sort(key=lambda e: e["start"] if e["start"] is not None else 10**9)

    result = {"docutils": docutils.__version__, "nodes": out}
    sys.stdout.buffer.write(json.dumps(result, ensure_ascii=False).encode("utf-8"))
    return 0


sys.exit(main())
