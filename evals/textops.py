"""Deterministic text operations shared by the generators.

Standard library only. Nothing here calls a model.
"""

from __future__ import annotations

import re
from dataclasses import dataclass, field

FENCE_RE = re.compile(r"^\s*(```|~~~)")
HEADING_RE = re.compile(r"^(#{1,6})\s+(.*?)\s*#*\s*$")
CODE_SPAN_RE = re.compile(r"`([^`\n]{2,40})`")
NUMBER_RE = re.compile(r"(?<![\w.`/-])(\d{1,4})(?![\w.`/%-])")
# An outline names a code span only when it is short code, not wording.
OUTLINE_SPAN_MAX_WORDS = 3
SENTENCE_BREAK_RE = re.compile(r"(?<=[.!?])\s+(?=[A-Z`\"(])")
NON_PROSE_START = ("#", "-", "*", "+", ">", "|", "<", "{", "[", "!", ":", "=", "@", "$")


def prose_paragraphs(text: str, min_words: int = 12) -> list[tuple[int, int]]:
    """Return (first, last) 0-based line indexes of plain prose paragraphs.

    A paragraph is a run of non-blank lines outside code fences that does not
    start like a heading, list, quote, table, HTML or front matter, and that
    ends a sentence. Markdown and reStructuredText prose both qualify.
    """
    lines = text.split("\n")
    found: list[tuple[int, int]] = []
    in_fence = False
    in_front = bool(lines) and lines[0].strip() == "---"
    start: int | None = None

    def close(end: int) -> None:
        nonlocal start
        if start is not None:
            chunk = lines[start : end + 1]
            body = " ".join(chunk)
            first = chunk[0]
            if (
                len(body.split()) >= min_words
                and not first.startswith((" ", "\t") + NON_PROSE_START)
                and not re.match(r"\d+[.)]\s", first)
                and body.rstrip().endswith((".", "!", "?"))
                and "{{" not in body
                and "{%" not in body
            ):
                found.append((start, end))
        start = None

    for i, line in enumerate(lines):
        if in_front:
            if i > 0 and line.strip() in ("---", "..."):
                in_front = False
            continue
        if FENCE_RE.match(line):
            close(i - 1)
            in_fence = not in_fence
            continue
        if in_fence:
            continue
        if not line.strip():
            close(i - 1)
        elif start is None:
            start = i
    close(len(lines) - 1)
    return found


def outline_spans(text: str) -> list[str]:
    """The code spans an outline may name: at most `OUTLINE_SPAN_MAX_WORDS` words.

    A span with whitespace at an edge is the prose between two spans that
    `CODE_SPAN_RE` paired across (reStructuredText's double backticks do
    this), and a longer span is a snippet that can carry the parent's
    wording, so neither is named.
    """
    return [
        span
        for span in CODE_SPAN_RE.findall(text)
        if span == span.strip() and len(span.split()) <= OUTLINE_SPAN_MAX_WORDS
    ]


def split_sentences(paragraph: str) -> list[str]:
    return SENTENCE_BREAK_RE.split(paragraph.strip())


def outline_for(text: str, genre: str, fmt: str) -> str:
    """Describe a document by structure and topic anchors, never by wording.

    Source files (`code-comments`) and string tables (`ui-strings`) get their own
    kind of outline. Every other genre is read as Markdown: commit messages, pull
    requests and reStructuredText with no Markdown heading are one section.
    """
    return _outline(text, genre, fmt)[0]


def outline_anchors(text: str, genre: str, fmt: str) -> list[str]:
    """The topic anchors an outline lists: identifiers, short code spans, numbers.

    An outline with none gives a twin no shared topic, so the twin draw skips
    such a parent.
    """
    return _outline(text, genre, fmt)[1]


def _outline(text: str, genre: str, fmt: str) -> tuple[str, list[str]]:
    if genre == "code-comments":
        return _code_outline(text, genre, fmt)
    if genre == "ui-strings":
        return _strings_outline(text, genre, fmt)
    return _markdown_outline(text, genre, fmt)


# A token that cannot be an English word by its shape: snake_case, camelCase or
# CamelCase with an inner capital, letters mixed with digits (`riscv64`), a
# dotted name or path (`net.http`, `cmd/compile`), a `::` path, a CLI flag or
# a call. Text with whitespace, URLs, email addresses and `e.g.`-style
# abbreviations are not anchors.
IDENTIFIER_SHAPES = (
    re.compile(r"_"),
    re.compile(r"[a-z][A-Z]"),
    re.compile(r"[A-Za-z]\d|\d[A-Za-z]"),
    re.compile(r"\w(?:\.|/|::)\w"),
    re.compile(r"^--?[A-Za-z]"),
    re.compile(r"\w\(\)$"),
)
NOT_IDENTIFIER_RE = re.compile(r"\s|://|^www\.|\w@\w|^(?:[A-Za-z]\.)+[A-Za-z]?$")
TOKEN_RE = re.compile(r"[^\s`*\"'<>()\[\]{},;|]+")
HTML_TAG_RE = re.compile(r"<[^>\n]+>")
# A git trailer line (`Reviewed-by: Name <mail>`) names people, not the topic.
TRAILER_RE = re.compile(r"^[A-Z][\w-]*-[\w-]+:\s|^Change-Id:\s")
# The component prefix of a commit or pull request subject (`cmd/compile:`).
COMPONENT_RE = re.compile(r"^([A-Za-z0-9][\w./-]*)(?:\([^)]*\))?!?:\s")
ANCHORS_PER_SECTION = 10
# Words that name a kind of change or a catch-all, not a topic. Never an anchor.
GENERIC_ANCHORS = frozenset(
    {
        "feat", "fix", "docs", "style", "refactor", "perf", "test", "tests",
        "build", "ci", "chore", "revert",
        "misc", "all", "general", "deps", "release", "wip",
    }
)  # fmt: skip


def is_identifier(token: str) -> bool:
    """Whether a token is shaped like an identifier rather than an English word."""
    return (
        2 <= len(token) <= 60
        and not NOT_IDENTIFIER_RE.search(token)
        and any(shape.search(token) for shape in IDENTIFIER_SHAPES)
    )


def identifiers_in(text: str) -> list[str]:
    """The identifier-shaped tokens of prose, in order, without HTML or trailers."""
    kept = "\n".join(line for line in text.split("\n") if not TRAILER_RE.match(line))
    found: list[str] = []
    for raw in TOKEN_RE.findall(HTML_TAG_RE.sub(" ", CODE_SPAN_RE.sub(" ", kept))):
        token = raw.rstrip(".:!?=").lstrip("=")
        if is_identifier(token) and token not in found:
            found.append(token)
    return found


def _markdown_outline(text: str, genre: str, fmt: str) -> tuple[str, list[str]]:
    """Describe a Markdown document by structure and topic anchors.

    Every heading becomes a placeholder with its level and position, such as
    `[level 2 heading 3]`; no heading word is copied. Each section lists its
    word budget and its anchors: code spans of up to `OUTLINE_SPAN_MAX_WORDS`
    words, identifier-shaped tokens (`is_identifier`) and numbers, from its
    heading and body. A commit or pull request subject's component prefix
    (`cmd/compile:`) is an anchor too. In a `mermaid-markdown` document the
    outline also names each Mermaid diagram's type and size, never its labels.
    """
    lines = text.split("\n")
    sections: list[tuple[str, list[str], list[str]]] = [("", [], [])]
    levels: list[int] = [0]
    in_fence = False
    for line in lines:
        if FENCE_RE.match(line):
            in_fence = not in_fence
        match = None if in_fence else HEADING_RE.match(line)
        if match:
            sections.append((match.group(2), [], []))
            levels.append(len(match.group(1)))
        else:
            sections[-1][1].append(line)
            if not in_fence and not FENCE_RE.match(line):
                sections[-1][2].append(line)
    if not "".join(sections[0][1]).strip() and len(sections) > 1:
        sections, levels = sections[1:], levels[1:]
    component = (
        COMPONENT_RE.match(lines[0])
        if genre in ("commits", "prs") and not TRAILER_RE.match(lines[0])
        else None
    )
    total = len(text.split())
    out = [
        f"Document type: {genre}",
        f"Format: {fmt}",
        f"Target length: about {max(50, round(total, -1))} words",
        "",
        "Sections, in order:",
    ]
    anchors: list[str] = []
    headings = 0
    for number, ((heading, body_lines, prose_lines), level) in enumerate(
        zip(sections, levels), 1
    ):
        body = "\n".join(body_lines)
        prose = heading + "\n" + "\n".join(prose_lines)
        words = len(body.split())
        facts: list[str] = []
        if component and number == 1:
            facts.append(component.group(1))
        facts = [f for f in facts if f.lower() not in GENERIC_ANCHORS]
        for token in (
            outline_spans(heading + "\n" + body)
            + identifiers_in(prose)
            + NUMBER_RE.findall(heading + "\n" + body)
        ):
            if token not in facts and token.lower() not in GENERIC_ANCHORS:
                facts.append(token)
        facts = facts[:ANCHORS_PER_SECTION]
        anchors.extend(f for f in facts if f not in anchors)
        if level:
            headings += 1
            label = f"[level {level} heading {headings}]"
        else:
            label = "[opening text]"
        out.append(f"{number}. {label} (about {max(10, round(words, -1))} words)")
        if facts:
            out.append("   Mention: " + ", ".join(f"`{f}`" for f in facts))
        if fmt == "mermaid-markdown":
            for kind, size in _mermaid_blocks(body_lines):
                out.append(f"   Diagram: Mermaid `{kind}`, about {size} lines")
    return "\n".join(out) + "\n", anchors


# Mermaid diagram keywords; any other first word is reported as `unknown`.
MERMAID_KINDS = frozenset(
    {
        "architecture-beta", "block-beta", "C4Component", "C4Container",
        "C4Context", "C4Deployment", "C4Dynamic", "classDiagram", "erDiagram",
        "flowchart", "gantt", "gitGraph", "graph", "journey", "kanban", "mindmap",
        "packet-beta", "pie", "quadrantChart", "requirementDiagram", "sankey-beta",
        "sequenceDiagram", "stateDiagram", "stateDiagram-v2", "timeline",
        "xychart-beta", "zenuml",
    }
)  # fmt: skip


def _mermaid_blocks(lines: list[str]) -> list[tuple[str, int]]:
    """(diagram type, line count) of each fenced Mermaid block, in order."""
    found: list[tuple[str, int]] = []
    block: list[str] | None = None
    for line in lines:
        if block is None:
            if FENCE_RE.match(line) and line.strip().lstrip("`~").strip() == "mermaid":
                block = []
        elif FENCE_RE.match(line):
            body = [b for b in block if b.strip() and not b.strip().startswith("%%")]
            first = next(
                (b.split()[0] for b in body if b.split()[0] in MERMAID_KINDS), ""
            )
            kind = first or ("unknown" if body else "empty")
            found.append((kind, len(body)))
            block = None
        else:
            block.append(line)
    return found


# --- source files: the code-comments outline -----------------------------------

HASH_COMMENT_FORMATS = ("python", "ruby", "shell", "toml", "yaml")
DECLARATION_KEYWORDS = {
    "c": ("struct", "enum", "union"),
    "go": ("func", "type"),
    "javascript": ("function", "class"),
    "python": ("def", "class"),
    "rust": ("fn", "struct", "enum", "union", "trait", "type", "mod"),
    "typescript": ("function", "class", "interface", "type", "enum"),
}
# Keywords for a format the table lacks: every keyword above.
ANY_DECLARATION = tuple(sorted({k for ks in DECLARATION_KEYWORDS.values() for k in ks}))


def _declaration_re(keywords: tuple[str, ...]) -> re.Pattern[str]:
    return re.compile(rf"\b(?:{'|'.join(keywords)})\s+(?:\([^)]*\)\s*)?([A-Za-z_]\w*)")


DECLARATION_RES = {fmt: _declaration_re(ks) for fmt, ks in DECLARATION_KEYWORDS.items()}
ANY_DECLARATION_RE = _declaration_re(ANY_DECLARATION)
# A JavaScript method assigned as `obj.name = function`, and a C `#define`.
ASSIGNED_FUNCTION_RE = re.compile(r"\b([A-Za-z_][\w.]*)\s*=\s*(?:async\s+)?function\b")
DEFINE_RE = re.compile(r"^#\s*define\s+([A-Za-z_]\w*)")
# A C function definition: a type and a name at column 0, no semicolon.
C_FUNCTION_RE = re.compile(r"^[A-Za-z_][\w \t*]*?\b([A-Za-z_]\w*)\s*\([^;]*$")
C_NOT_NAMES = frozenset({"if", "for", "while", "switch", "return", "sizeof"})
# A string literal on one line; `_mask` blanks its inside, so a comment marker
# in a string is not read as a comment.
STRING_RE = re.compile(r'"(?:\\.|[^"\\\n])*"|\'(?:\\.|[^\'\\\n]){1,2}\'|`[^`\n]*`')
DOCSTRING_RE = re.compile(r"^[rbuRBU]?(\"\"\"|''')")
WORD_RE = re.compile(r"[A-Za-z][A-Za-z'-]*")


def _mask(line: str) -> str:
    return STRING_RE.sub(
        lambda m: m.group(0)[0] + "x" * (len(m.group(0)) - 2) + m.group(0)[-1], line
    )


@dataclass
class Comment:
    kind: str
    first: int
    last: int
    text: list[str] = field(default_factory=list)

    @property
    def words(self) -> int:
        return len(WORD_RE.findall(" ".join(self.text)))


def _open_comment(
    line: str, code: str, i: int, fmt: str
) -> tuple[Comment, str | None] | None:
    """The comment that starts on line `i`, and the closer it still waits for.

    `code` is the line with string literals masked. None when no comment starts.
    """
    if fmt in HASH_COMMENT_FORMATS:
        doc = DOCSTRING_RE.match(code.strip())
        if doc:
            quote, rest = doc.group(1), line.strip()[doc.end() :]
            if quote in rest:
                return Comment("docstring", i, i, [rest[: rest.find(quote)]]), None
            return Comment("docstring", i, i, [rest]), quote
        markers = [(code.find("#"), "#")] if "#" in code else []
    else:
        markers = sorted((code.find(m), m) for m in ("//", "/*") if m in code)
    if not markers:
        return None
    at, marker = markers[0]
    body = line[at + len(marker) :]
    if marker == "/*":
        doc = body.startswith(("*", "!")) and not body.startswith("*/")
        kind = "doc comment" if doc else "block comment"
        cut = body.find("*/")
        if cut == -1:
            return Comment(kind, i, i, [body]), "*/"
        return Comment(kind, i, i, [body[:cut]]), None
    doc = marker == "//" and body.startswith(("/", "!")) and not body.startswith("//")
    if code[:at].strip():
        kind = "trailing comment"
    else:
        kind = "doc comment" if doc else "line comment"
    return Comment(kind, i, i, [body]), None


def _comments(text: str, fmt: str) -> list[Comment]:
    """The comments of a source file in order.

    A heuristic scanner, not a parser: `#` comments and docstrings for the
    `HASH_COMMENT_FORMATS`, `//` and `/* */` for the others. Adjacent
    whole-line `#` or `//` comments of one kind merge into one.
    """
    lines = text.split("\n")
    found: list[Comment] = []
    open_comment: tuple[Comment, str] | None = None
    opener, end = text.find("/*"), text.find("*/")
    if fmt not in HASH_COMMENT_FORMATS and end != -1 and (opener == -1 or end < opener):
        open_comment = (
            Comment("block comment", 0, 0),
            "*/",
        )  # the excerpt starts inside one
    for i, line in enumerate(lines):
        if open_comment is not None:
            comment, closer = open_comment
            cut = line.find(closer)
            comment.text.append(line if cut == -1 else line[:cut])
            comment.last = i
            if cut != -1:
                found.append(comment)
                open_comment = None
            continue
        started = _open_comment(line, _mask(line), i, fmt)
        if started is None:
            continue
        comment, closer = started
        if closer is not None:
            open_comment = (comment, closer)
            continue
        last = found[-1] if found else None
        if (
            last is not None
            and comment.kind in ("line comment", "doc comment")
            and (last.kind, last.last) == (comment.kind, i - 1)
        ):
            last.text += comment.text
            last.last = i
        else:
            found.append(comment)
    if open_comment is not None:
        found.append(open_comment[0])
    return found


def _declarations(line: str, fmt: str) -> list[str]:
    names = DECLARATION_RES.get(fmt, ANY_DECLARATION_RE).findall(line)
    if fmt in ("javascript", "typescript"):
        names += ASSIGNED_FUNCTION_RE.findall(line)
    if fmt == "c":
        names += DEFINE_RE.findall(line)
        c_function = C_FUNCTION_RE.match(line)
        if c_function and c_function.group(1) not in C_NOT_NAMES:
            names.append(c_function.group(1))
    return names


def _code_outline(text: str, genre: str, fmt: str) -> tuple[str, list[str]]:
    """Describe a source file by its declarations and comment layout.

    The outline names the language, the declared identifiers in order, and for
    each comment its kind, size, the code spans it mentions and the declaration
    it precedes. No comment text reaches the outline, and a declared name that
    is a plain word (`is_identifier`) is left out too.
    """
    lines = text.split("\n")
    comments = _comments(text, fmt)
    in_comment = {
        n
        for c in comments
        if c.kind != "trailing comment"
        for n in range(c.first, c.last + 1)
    }
    declared: dict[int, list[str]] = {}
    for i, line in enumerate(lines):
        if i not in in_comment:
            names = [n for n in _declarations(_mask(line), fmt) if is_identifier(n)]
            if names:
                declared[i] = names
    identifiers: list[str] = []
    for names in declared.values():
        identifiers.extend(n for n in names if n not in identifiers)
    out = [
        f"Document type: {genre}",
        f"Format: {fmt}",
        f"Language: {fmt}",
        f"Target length: about {max(50, round(len(text.split()), -1))} words",
        f"Shape: a {fmt} source excerpt of about {max(10, round(len(lines), -1))} lines, "
        f"with {len(comments)} comments holding about "
        f"{round(sum(c.words for c in comments), -1)} words",
    ]
    anchors = identifiers[:40]
    if anchors:
        out.append("Identifiers, in order: " + ", ".join(f"`{n}`" for n in anchors))
    out += ["", "Comments, in order:"]
    for number, comment in enumerate(comments, 1):
        size = comment.last - comment.first + 1
        item = (
            f"{number}. {comment.kind}, {size} line{'s' if size > 1 else ''}, "
            f"about {max(1, comment.words)} words"
        )
        following = next(
            (
                declared[n][0]
                for n in range(comment.last + 1, min(comment.last + 4, len(lines)))
                if n in declared
            ),
            None,
        )
        if following and comment.kind != "trailing comment":
            item += f", before `{following}`"
        out.append(item)
        spans: list[str] = []
        for span in outline_spans(" ".join(comment.text)):
            if span not in spans:
                spans.append(span)
        if spans:
            out.append("   Mention: " + ", ".join(f"`{s}`" for s in spans[:4]))
        anchors.extend(s for s in spans[:4] if s not in anchors)
    return "\n".join(out) + "\n", anchors


# --- string tables: the ui-strings outline -------------------------------------

# `"key": "value"` (JSON) or `key = value` / `key: value` (INI, properties, YAML).
PAIR_RE = re.compile(
    r'^\s*"((?:\\.|[^"\\])*)"\s*:\s*"((?:\\.|[^"\\])*)"'
    r"|^\s*([^\s=:;#\[\]{}\"][^=:]*?)\s*[=:]\s*(\S.*?)\s*$"
)
GROUP_OPEN_RE = re.compile(r'^\s*"((?:\\.|[^"\\])*)"\s*:\s*\{\s*$|^\s*\[([^\]]+)\]\s*$')
PLACEHOLDER_RE = re.compile(
    r"%\([^)\s]+\)[sd]|%\d*\$?[sd]|\{\{?[^{}\s]+\}?\}|\[%key:[^%\s]+%\]|\$\{?\w+\}?"
)
LENGTH_BANDS = ((1, 2), (3, 5), (6, 10), (11, 20), (21, None))


def _strings_outline(text: str, genre: str, fmt: str) -> tuple[str, list[str]]:
    """Describe a string table by its groups, keys and string lengths.

    Keys are listed only when they are identifiers (`is_identifier`). Any other
    key, a plain word or English text as in gettext-style tables, is counted,
    never shown, and no string value reaches the outline. A group name part
    (JSON object key or INI section) that is not an identifier gets an ordinal
    label instead, such as `<group 2>`. Placeholders such as `%s` are listed.
    """
    groups: list[tuple[str, list[tuple[str, str]]]] = [("top level", [])]
    stack: list[str] = []
    prose_names: dict[str, str] = {}

    def name_part(part: str) -> str:
        if is_identifier(part):
            return part
        return prose_names.setdefault(part, f"<group {len(prose_names) + 1}>")

    for line in text.split("\n"):
        group = GROUP_OPEN_RE.match(line)
        if group:
            json_key = group.group(1) is not None
            name = name_part(group.group(1) if json_key else group.group(2))
            stack = [*stack, name] if json_key else [name]
            groups.append((".".join(stack), []))
            continue
        if line.strip().startswith("}") and stack and fmt == "json":
            stack = stack[:-1]
            groups.append((".".join(stack) or "top level", []))
            continue
        pair = PAIR_RE.match(line)
        if pair:
            key = pair.group(1) if pair.group(1) is not None else pair.group(3)
            value = pair.group(2) if pair.group(2) is not None else pair.group(4)
            groups[-1][1].append((key, value))
    merged: list[tuple[str, list[tuple[str, str]]]] = []
    for name, pairs in groups:
        if not pairs:
            continue
        if merged and merged[-1][0] == name:
            merged[-1][1].extend(pairs)
        else:
            merged.append((name, list(pairs)))
    values = [v for _, pairs in merged for _, v in pairs]
    lengths = [len(WORD_RE.findall(PLACEHOLDER_RE.sub(" ", v))) for v in values]
    bands = []
    for low, high in LENGTH_BANDS:
        count = sum(1 for n in lengths if n >= low and (high is None or n <= high))
        if count:
            label = f"{low} to {high}" if high else f"over {low - 1}"
            bands.append(f"{label}: {count}")
    placeholders: list[str] = []
    for value in values:
        for found in PLACEHOLDER_RE.findall(value):
            if found not in placeholders:
                placeholders.append(found)
    out = [
        f"Document type: {genre}",
        f"Format: {fmt}",
        f"Target length: about {max(50, round(len(text.split()), -1))} words",
        f"Strings: {len(values)}, about {round(sum(lengths), -1)} words in total",
    ]
    if bands:
        out.append("Words per string: " + "; ".join(bands))
    if placeholders:
        out.append("Placeholders: " + ", ".join(f"`{p}`" for p in placeholders[:12]))
    anchors = placeholders[:12]
    out += ["", "Groups, in order:"]
    for number, (name, pairs) in enumerate(merged[:40], 1):
        if "<group" not in name and name != "top level":
            anchors.extend(p for p in name.split(".") if p not in anchors)
        words = [len(WORD_RE.findall(PLACEHOLDER_RE.sub(" ", v))) for _, v in pairs]
        average = max(1, round(sum(words) / len(words)))
        out.append(
            f"{number}. `{name}` ({len(pairs)} strings, about {average} words each)"
        )
        keys = [k for k, _ in pairs if is_identifier(k)]
        plain_keys = len(pairs) - len(keys)
        if keys:
            shown = ", ".join(f"`{k}`" for k in keys[:12])
            more = len(keys) - 12
            out.append(f"   Keys: {shown}" + (f" and {more} more" if more > 0 else ""))
            anchors.extend(k for k in keys[:12] if k not in anchors)
        if plain_keys:
            out.append(f"   Keys not shown, as plain words or text: {plain_keys}")
    return "\n".join(out) + "\n", anchors
