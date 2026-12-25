"""The specimen blanking of the docs site gate (``scripts/docs/site_gate.py``)."""

from __future__ import annotations

import json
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
# The first fence, as the renderer records it: its opening and its closing line.
RANGES = [[3, 6]]


def test_only_the_body_of_a_recorded_fence_is_blanked_and_the_lines_stay() -> None:
    blanked = site_gate.blank_specimens(PAGE, RANGES).split("\n")
    lines = PAGE.split("\n")
    assert len(blanked) == len(lines)
    assert [i for i, (a, b) in enumerate(zip(lines, blanked, strict=True)) if a != b] == [3, 4]
    assert blanked[3:5] == ["", ""]
    assert blanked[10] == "a quoted note \u2014 kept"


def test_an_empty_fence_is_a_specimen_with_no_body() -> None:
    assert site_gate.blank_specimens("```text\n```\n", [[1, 2]]) == "```text\n```\n"


@pytest.mark.parametrize(
    ("ranges", "message"),
    [
        ([[1, 3]], "lines 1-3 are not a whole specimen fence"),
        ([[3, 5]], "lines 3-5 are not a whole specimen fence"),
        ([[3, 40]], "lines 3-40 are not a range of the page"),
        ([[6, 3]], "lines 6-3 are not a range of the page"),
        ([[3]], r"\[3\] is not an \[open, close\] pair"),
        ([[10, 12], [10, 12]], "lines 10-12 overlap an earlier specimen"),
    ],
)
def test_a_range_that_is_not_a_whole_fence_is_an_error(ranges, message: str) -> None:
    with pytest.raises(site_gate.SpecimenError, match=message):
        site_gate.blank_specimens(PAGE, ranges)


def test_a_range_over_two_fences_is_an_error() -> None:
    page = "```text\na\n```\n\n```text\nb\n```\n"
    with pytest.raises(site_gate.SpecimenError, match="closes before line 7"):
        site_gate.blank_specimens(page, [[1, 7]])


def test_prepare_blanks_only_the_recorded_pages_and_refuses_an_existing_target(
    tmp_path: Path,
) -> None:
    # A guide may write the same fence, and the old marker line with it: no text on a page
    # selects a specimen, so the guide reaches the gate as it stands.
    guide = "<!-- specimen -->\n" + PAGE
    src = tmp_path / "src"
    (src / "rules").mkdir(parents=True)
    (src / "guides").mkdir()
    (src / "rules" / "a.md").write_text(PAGE, encoding="utf-8")
    (src / "guides" / "a.md").write_text(guide, encoding="utf-8")
    (src / "logo.svg").write_text("<svg/>", encoding="utf-8")
    dst = tmp_path / "dst"
    site_gate.prepare(src, dst, {"rules/a.md": RANGES})
    assert (dst / "rules" / "a.md").read_text(encoding="utf-8") == site_gate.blank_specimens(
        PAGE, RANGES
    )
    assert (dst / "guides" / "a.md").read_text(encoding="utf-8") == guide
    assert (dst / "logo.svg").read_text(encoding="utf-8") == "<svg/>"
    assert (src / "rules" / "a.md").read_text(encoding="utf-8") == PAGE
    with pytest.raises(FileExistsError):
        site_gate.prepare(src, dst, {})


@pytest.mark.parametrize(
    ("name", "message"),
    [
        ("rules/b.md", "rules/b.md: no such page"),
        ("../outside.md", r"\.\./outside\.md: not a Markdown page under the site root"),
        ("/etc/passwd.md", "not a Markdown page under the site root"),
        ("logo.svg", "logo.svg: not a Markdown page under the site root"),
        ("rules/link.md", "rules/link.md: no such page"),
        ("linked/a.md", "linked/a.md: no such page"),
    ],
)
def test_a_listed_page_outside_the_copy_is_an_error_and_leaves_no_target(
    tmp_path: Path, name: str, message: str
) -> None:
    src = tmp_path / "src"
    (src / "rules").mkdir(parents=True)
    (src / "rules" / "a.md").write_text(PAGE, encoding="utf-8")
    (src / "logo.svg").write_text("<svg/>", encoding="utf-8")
    (tmp_path / "outside.md").write_text(PAGE, encoding="utf-8")
    (src / "rules" / "link.md").symlink_to(tmp_path / "outside.md")
    (tmp_path / "outer").mkdir()
    (tmp_path / "outer" / "a.md").write_text(PAGE, encoding="utf-8")
    (src / "linked").symlink_to(tmp_path / "outer", target_is_directory=True)
    with pytest.raises(site_gate.SpecimenError, match=message):
        site_gate.prepare(src, tmp_path / "dst", {name: RANGES})
    assert sorted(p.name for p in tmp_path.iterdir()) == ["outer", "outside.md", "src"]
    assert (tmp_path / "outside.md").read_text(encoding="utf-8") == PAGE
    assert (tmp_path / "outer" / "a.md").read_text(encoding="utf-8") == PAGE


def test_a_broken_page_leaves_no_target(tmp_path: Path) -> None:
    src = tmp_path / "src"
    (src / "rules").mkdir(parents=True)
    (src / "rules" / "a.md").write_text("# Rule\n\nText.\n", encoding="utf-8")
    with pytest.raises(site_gate.SpecimenError, match="rules/a.md"):
        site_gate.prepare(src, tmp_path / "dst", {"rules/a.md": [[1, 3]]})
    assert sorted(p.name for p in tmp_path.iterdir()) == ["src"]


@pytest.mark.parametrize(
    "data", [[], {"rules/a.md": [[1, "2"]]}, {"rules/a.md": [1, 2]}, {"rules/a.md": [[True, 2]]}]
)
def test_a_specimen_file_that_is_not_a_map_of_line_pairs_is_an_error(
    tmp_path: Path, data: object
) -> None:
    path = tmp_path / "specimens.json"
    path.write_text(json.dumps(data), encoding="utf-8")
    with pytest.raises(site_gate.SpecimenError, match="not a map of pages"):
        site_gate.load_specimens(path)
