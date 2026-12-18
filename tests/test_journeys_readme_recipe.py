"""The `cli-rc-wheel` launch recipe in docs/journeys/README.md keeps its isolation promises.

The recipe is documentation that a validator runs verbatim, so these tests read its shell block
and check the order of its commands.
"""

from __future__ import annotations

import re
from pathlib import Path

README = Path(__file__).resolve().parents[1] / "docs" / "journeys" / "README.md"
MOVED_DIRS = ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME")


def recipe_lines() -> list[str]:
    text = README.read_text(encoding="utf-8")
    section = text.split("### `cli-rc-wheel`", 1)[1]
    block = re.search(r"```sh\n(.*?)\n```", section, re.DOTALL)
    assert block, "cli-rc-wheel has no sh block"
    return block.group(1).splitlines()


def first_index(lines: list[str], prefix: str) -> int:
    for number, line in enumerate(lines):
        if line.startswith(prefix):
            return number
    raise AssertionError(f"recipe has no line starting with {prefix!r}")


def test_home_and_xdg_move_into_scratch_before_the_first_uv_call():
    lines = recipe_lines()
    first_uv = first_index(lines, "uv ")
    for name in MOVED_DIRS:
        assert first_index(lines, f"export {name}=") < first_uv, name
    assert first_index(lines, "export TMPDIR=") < first_uv
    mkdir = first_index(lines, "mkdir -p")
    assert mkdir < first_uv
    assert all(f'"${name}"' in lines[mkdir] for name in MOVED_DIRS + ("TMPDIR",))
