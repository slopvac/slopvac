"""The specimen blanking of the docs site gate (``scripts/docs/site_gate.py``)."""

from __future__ import annotations

import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import site_gate

PAGE = "\n".join(
    [
        "# Rule",
        "",
        "<!-- specimen -->",
        "````text",
        "The loader retries \u2014 twice.",
        "```",
        "````",
        "",
        "Note:",
        "",
        "```text",
        "a quoted note \u2014 kept",
        "```",
        "",
    ]
)


def test_only_the_body_of_a_marked_fence_is_blanked_and_the_lines_stay() -> None:
    blanked = site_gate.blank_specimens(PAGE).split("\n")
    lines = PAGE.split("\n")
    assert len(blanked) == len(lines)
    assert [i for i, (a, b) in enumerate(zip(lines, blanked, strict=True)) if a != b] == [4, 5]
    assert blanked[4:6] == ["", ""]
    assert blanked[11] == "a quoted note \u2014 kept"


@pytest.mark.parametrize(
    ("page", "message"),
    [
        ("# Rule\n\n<!-- specimen -->\n\nText.\n", "is not followed by a fence"),
        ("# Rule\n\n<!-- specimen -->\n```text\nText.\n", "does not close"),
    ],
)
def test_a_marker_without_a_whole_fence_is_an_error(page: str, message: str) -> None:
    with pytest.raises(site_gate.SpecimenError, match=message):
        site_gate.blank_specimens(page)


def test_prepare_copies_the_tree_and_refuses_an_existing_target(tmp_path: Path) -> None:
    src = tmp_path / "src"
    (src / "rules").mkdir(parents=True)
    (src / "rules" / "a.md").write_text(PAGE, encoding="utf-8")
    (src / "logo.svg").write_text("<svg/>", encoding="utf-8")
    dst = tmp_path / "dst"
    site_gate.prepare(src, dst)
    assert (dst / "rules" / "a.md").read_text(encoding="utf-8") == site_gate.blank_specimens(PAGE)
    assert (dst / "logo.svg").read_text(encoding="utf-8") == "<svg/>"
    assert (src / "rules" / "a.md").read_text(encoding="utf-8") == PAGE
    with pytest.raises(FileExistsError):
        site_gate.prepare(src, dst)


def test_a_broken_page_leaves_no_target(tmp_path: Path) -> None:
    src = tmp_path / "src"
    src.mkdir()
    (src / "a.md").write_text("<!-- specimen -->\n", encoding="utf-8")
    with pytest.raises(site_gate.SpecimenError, match="a.md"):
        site_gate.prepare(src, tmp_path / "dst")
    assert sorted(p.name for p in tmp_path.iterdir()) == ["src"]
