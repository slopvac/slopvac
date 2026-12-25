"""Copy the generated site pages for the site prose gate, with the rule example specimens blanked.

    python3 scripts/docs/site_gate.py SRC DST SPECIMENS

A rule page shows each example's text as written, in a fenced block (``build_site._example``).
That text is what the rule flags, not prose the page authors wrote. A raw-scope rule still
fires inside a fence, and ``max_unicode_dashes`` counts every dash in the source
(``docs/contract/config.md``, section 1.2). So the gate lints a copy.

``SPECIMENS`` is the JSON file that ``build_site.py --specimens`` writes as it renders the
rule pages. It maps each generated rule page to the line numbers (1-based) of the opening and
the closing fence of each example. Only those fences are blanked: their body lines become
empty lines, and every other line, the line count included, stays as generated. A finding
therefore keeps the line it has on the published page. No text on a page selects a
specimen, so a fence that a guide or any other page writes is linted as it stands.

``DST`` must not exist. A listed page that is missing or outside ``SRC``, or a range that
is not a whole fence, exits 2 and writes nothing, so the gate never reads a half-blanked
page.
"""

from __future__ import annotations

import json
import re
import shutil
import sys
import tempfile
from collections.abc import Mapping, Sequence
from pathlib import Path, PurePosixPath

_OPEN = re.compile(r"(`{3,})text")

Specimens = Mapping[str, Sequence[Sequence[int]]]


class SpecimenError(ValueError):
    """A recorded specimen range that is not a whole fence of its page."""


def blank_specimens(page: str, ranges: Sequence[Sequence[int]]) -> str:
    """``page`` with the body of each fence in ``ranges`` emptied.

    Each range is the 1-based line of an opening fence and of the fence that closes it.
    """
    lines = page.split("\n")
    end = 0
    for entry in sorted(list(e) for e in ranges):
        if len(entry) != 2:
            raise SpecimenError(f"{list(entry)!r} is not an [open, close] pair")
        first, last = entry
        if not 1 <= first < last <= len(lines):
            raise SpecimenError(f"lines {first}-{last} are not a range of the page")
        if first <= end:
            raise SpecimenError(f"lines {first}-{last} overlap an earlier specimen")
        end = last
        opened = _OPEN.fullmatch(lines[first - 1])
        if opened is None or lines[last - 1] != opened.group(1):
            raise SpecimenError(f"lines {first}-{last} are not a whole specimen fence")
        if opened.group(1) in lines[first : last - 1]:
            raise SpecimenError(f"the fence at line {first} closes before line {last}")
        lines[first : last - 1] = [""] * (last - 1 - first)
    return "\n".join(lines)


def _page(root: Path, name: str) -> Path:
    """The page ``name`` under ``root``; a name that leaves ``root`` is an error."""
    relative = PurePosixPath(name)
    if relative.is_absolute() or ".." in relative.parts or relative.suffix != ".md":
        raise SpecimenError(f"{name}: not a Markdown page under the site root")
    path = root.joinpath(*relative.parts)
    if path.is_symlink() or not path.is_file() or not path.resolve().is_relative_to(root.resolve()):
        raise SpecimenError(f"{name}: no such page")
    return path


def prepare(src: Path, dst: Path, specimens: Specimens) -> None:
    """Copy ``src`` to ``dst`` with the recorded specimens of each listed page blanked."""
    if dst.exists():
        raise FileExistsError(f"{dst} exists")
    with tempfile.TemporaryDirectory(dir=dst.parent) as tmp:
        staged = Path(tmp) / "pages"
        shutil.copytree(src, staged, symlinks=True)
        for name, ranges in sorted(specimens.items()):
            page = _page(staged, name)
            try:
                text = blank_specimens(page.read_text(encoding="utf-8"), ranges)
            except SpecimenError as error:
                raise SpecimenError(f"{name}: {error}") from None
            page.write_text(text, encoding="utf-8")
        staged.rename(dst)


def load_specimens(path: Path) -> dict[str, list[list[int]]]:
    """The specimen ranges ``build_site.py --specimens`` wrote to ``path``."""
    data = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(data, dict) or not all(
        isinstance(ranges, list)
        and all(
            isinstance(entry, list) and all(type(n) is int for n in entry) for entry in ranges
        )
        for ranges in data.values()
    ):
        raise SpecimenError(f"{path}: not a map of pages to [open, close] line pairs")
    return data


def main(argv: list[str]) -> int:
    if len(argv) != 3:
        print("usage: site_gate.py SRC DST SPECIMENS", file=sys.stderr)
        return 2
    try:
        prepare(Path(argv[0]), Path(argv[1]), load_specimens(Path(argv[2])))
    except (OSError, ValueError) as error:
        print(f"site gate: {error}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
