"""Find the relative links of a generated page the way a renderer reads them.

A link is ``[text](target.md#fragment "title")`` outside fenced code blocks and outside
inline code spans of any backtick length. An escaped bracket or backtick starts
nothing. The destination never holds whitespace. Only an optional quoted title follows it. A code span may run over lines inside one paragraph, but never over a
table row, because a table row ends every span in it.

Page generators put untrusted text into code spans. Both consumers of links
(the link check and the Starlight rewrite) read links through this module, so
they agree with each other and with the renderer about what is code.
"""

from __future__ import annotations

import re
from dataclasses import dataclass

_FENCE_OPEN = re.compile(r"^ {0,3}(`{3,}|~{3,})(.*)$")
_BACKTICKS = re.compile(r"`+")
# A destination is relative when it has no scheme and does not start with a slash.
# A root-relative ``/v3/cli/`` names a route on the built site, so it is no link here.
# An optional title follows the destination: ``](a.md#f "Title")``.
_TAIL = r"""(#[^)\s]*)?(\s+(?:"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|\((?:\\.|[^)\\])*\)))?\s*\)"""
_DESTINATION = re.compile(r"\]\((?!/)([^)#:\s]+\.(?:md|json))" + _TAIL)
# Any relative destination, including directories and other file types.
_ANY_DESTINATION = re.compile(r"\]\((?!/)([^)#:\s]+)" + _TAIL)
# A link to a heading of its own page: ``](#f)``. The target group is empty.
_FRAGMENT_DESTINATION = re.compile(r"\]\(()(?=#)" + _TAIL)
# An angle-bracket destination may hold spaces: ``](<my notes.md>)``. The brackets are
# not part of the target. Only ``any_target`` reads it.
_ANGLE_DESTINATION = re.compile(r"\]\(<(?!/)([^<>#:\n]+)>" + _TAIL)


@dataclass(frozen=True)
class Link:
    """A link destination. ``start:end`` spans ``](target#fragment "title")``."""

    start: int
    end: int
    target: str
    fragment: str
    title: str = ""


def _scan(unit: str, base: int, destinations: tuple[re.Pattern[str], ...]) -> list[Link]:
    links = []
    open_brackets = 0
    i = 0
    while i < len(unit):
        char = unit[i]
        if char == "\\":
            i += 2
        elif char == "`":
            run = _BACKTICKS.match(unit, i)
            assert run is not None
            closing = re.compile(rf"(?<!`)`{{{len(run[0])}}}(?!`)").search(
                unit, run.end()
            )
            i = closing.end() if closing else run.end()
        elif char == "]" and open_brackets:
            open_brackets -= 1
            match = next((m for d in destinations if (m := d.match(unit, i))), None)
            if match:
                links.append(
                    Link(
                        base + match.start(),
                        base + match.end(),
                        match[1],
                        match[2] or "",
                        match[3] or "",
                    )
                )
                i = match.end()
            else:
                i += 1
        else:
            open_brackets += char == "["
            i += 1
    return links


def _opens(line: str) -> tuple[str, int] | None:
    """The fence that ``line`` opens, as its character and length, or None."""
    opening = _FENCE_OPEN.match(line)
    if not opening or (opening[1][0] == "`" and "`" in opening[2]):
        return None
    return opening[1][0], len(opening[1])


def _closes(fence: tuple[str, int], line: str) -> bool:
    char, length = fence
    return bool(re.fullmatch(rf" {{0,3}}{re.escape(char)}{{{length},}}[ \t]*", line))


def find_fragments(text: str) -> list[Link]:
    """Every link to a heading of its own page, in order. Code is skipped as by ``find_links``."""
    return _find(text, (_FRAGMENT_DESTINATION,))


def find_links(text: str, *, any_target: bool = False) -> list[Link]:
    """Every relative ``.md`` or ``.json`` link in ``text``, in order.

    With ``any_target`` a relative link to any path counts, such as a directory.
    """
    destination = (_ANGLE_DESTINATION, _ANY_DESTINATION) if any_target else (_DESTINATION,)
    return _find(text, destination)


def _find(text: str, destination: tuple[re.Pattern[str], ...]) -> list[Link]:
    links: list[Link] = []
    fence: tuple[str, int] | None = None
    unit_start = 0
    unit = ""

    def flush() -> None:
        nonlocal unit, unit_start
        if unit:
            links.extend(_scan(unit, unit_start, destination))
        unit = ""

    offset = 0
    for line in text.splitlines(keepends=True):
        bare = line.rstrip("\r\n")
        if fence:
            fence = None if _closes(fence, bare) else fence
        elif opening := _opens(bare):
            flush()
            fence = opening
        elif not bare.strip():
            flush()
        elif bare.lstrip().startswith("|"):
            flush()
            links.extend(_scan(line, offset, destination))
        else:
            if not unit:
                unit_start = offset
            unit += line
        offset += len(line)
    flush()
    return links
