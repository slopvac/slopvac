"""Copy the generated site pages for the site prose gate, with the rule example specimens blanked.

    python3 scripts/docs/site_gate.py SRC DST

A rule page shows each example's text as written, in a fenced block on the line after
``SPECIMEN`` (``build_site._example``). That text is what the rule flags, not prose the page
authors wrote. A raw-scope rule still fires inside a fence, and ``max_unicode_dashes`` counts
every dash in the source (``docs/contract/config.md``, section 1.2). So the gate lints a copy:
the body lines of each marked fence become empty lines, and every other line, the line count
included, stays as generated. A finding therefore keeps the line it has on the published page.

``DST`` must not exist. A marker that is not followed by a fence, or a fence that does not
close, exits 2 and writes nothing, so the gate never reads a half-blanked page.
"""

from __future__ import annotations

import re
import shutil
import sys
import tempfile
from pathlib import Path

SPECIMEN = "<!-- specimen -->"
_OPEN = re.compile(r"(`{3,})text")


class SpecimenError(ValueError):
    """A marker without the fenced block it announces."""


def blank_specimens(page: str) -> str:
    """``page`` with the body of each fenced block after a ``SPECIMEN`` line emptied."""
    lines = page.split("\n")
    index = 0
    while index < len(lines):
        if lines[index] != SPECIMEN:
            index += 1
            continue
        opened = _OPEN.fullmatch(lines[index + 1]) if index + 1 < len(lines) else None
        if opened is None:
            raise SpecimenError(f"line {index + 1}: {SPECIMEN} is not followed by a fence")
        fence = opened.group(1)
        body = index + 2
        while body < len(lines) and lines[body] != fence:
            lines[body] = ""
            body += 1
        if body == len(lines):
            raise SpecimenError(f"line {index + 2}: the specimen fence does not close")
        index = body + 1
    return "\n".join(lines)


def prepare(src: Path, dst: Path) -> None:
    """Copy ``src`` to ``dst`` with the specimens of every Markdown page blanked."""
    if dst.exists():
        raise FileExistsError(f"{dst} exists")
    with tempfile.TemporaryDirectory(dir=dst.parent) as tmp:
        staged = Path(tmp) / "pages"
        shutil.copytree(src, staged)
        for page in sorted(staged.rglob("*.md")):
            text = page.read_text(encoding="utf-8")
            try:
                page.write_text(blank_specimens(text), encoding="utf-8")
            except SpecimenError as error:
                raise SpecimenError(f"{page.relative_to(staged)}: {error}") from None
        staged.rename(dst)


def main(argv: list[str]) -> int:
    if len(argv) != 2:
        print("usage: site_gate.py SRC DST", file=sys.stderr)
        return 2
    try:
        prepare(Path(argv[0]), Path(argv[1]))
    except (OSError, SpecimenError) as error:
        print(f"site gate: {error}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
