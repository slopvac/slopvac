"""The navigation tree: front matter, placement, the sidebar and the install page."""

from __future__ import annotations

import re
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import build_site
import install_page
import nav
import starlight


def test_front_matter_gives_the_meta_and_the_text_after_it() -> None:
    meta, text = nav.split_front_matter("g.md", "---\nsection: concepts\norder: 5\nlabel: L\n---\n\n# T\n")
    assert (meta, text) == (nav.Meta("concepts", 5, "L"), "# T\n")
    assert nav.split_front_matter("g.md", "# T\n") == (None, "# T\n")


@pytest.mark.parametrize(
    "block",
    [
        "section: guides\norder: 1\ncolour: red",
        "section: guides\norder: one",
        "order: 1",
        "section: nowhere\norder: 1",
        "section: guides\nsection: concepts\norder: 1",
    ],
)
def test_bad_front_matter_stops_the_build_naming_the_file(block: str) -> None:
    with pytest.raises(SystemExit, match=r"g\.md"):
        nav.split_front_matter("g.md", f"---\n{block}\n---\n# T\n")


def test_reference_entries_reach_every_page_under_their_directory() -> None:
    pages = {
        "rules/index.md": "# Rules\n",
        "rules/a/index.md": "# Cat A\n",
        "rules/a/x.md": "# X\n",
        "guides/g.md": "# G\n",
    }
    sections = nav.tree(pages, {})
    assert [key for key, _, _ in sections] == ["guides", "reference"]
    rules = sections[1][2][0]
    assert rules.as_json() == {
        "label": "Rules",
        "target": "rules/index.md",
        "children": [
            {"label": "Cat A", "target": "rules/a/index.md",
             "children": [{"label": "X", "target": "rules/a/x.md"}]},
        ],
    }
    assert nav.unplaced(pages, sections) == []


def test_a_page_without_an_entry_is_reported() -> None:
    pages = {"orphan/page.md": "# O\n", "guides/g.md": "# G\n"}
    assert nav.unplaced(pages, nav.tree(pages, {})) == ["orphan/page.md"]


def test_the_build_refuses_a_page_the_tree_misses(tmp_path: Path) -> None:
    with pytest.raises(SystemExit, match="orphan/page.md"):
        build_site.navigation({"orphan/page.md": "# O\n"}, tmp_path)


def test_the_guide_index_is_a_tree_entry_and_only_the_site_index_is_exempt() -> None:
    pages = {"index.md": "", "guides/index.md": "# Guides\n"}
    sections = nav.tree(pages, {})
    assert [i.target for _, _, items in sections for i in items] == ["guides/index.md"]
    assert nav.unplaced(pages, sections) == []
    assert nav.unplaced(pages, []) == ["guides/index.md"]


def test_an_anchor_link_joins_only_when_its_page_exists() -> None:
    link = nav.Link(nav.Meta("get-started", 1), "Anchor", "guides/q.md#x")
    assert nav.tree({}, {}, [link]) == []
    assert nav.tree({"guides/q.md": "# Q\n"}, {}, [link])[0][2][0].target == "guides/q.md#x"


def test_the_sidebar_maps_pages_anchors_urls_and_groups() -> None:
    tree = {"sections": [{"id": "reference", "label": "Reference", "items": [
        {"label": "Q", "target": "guides/q.md#x"},
        {"label": "Out", "target": "https://example.org/"},
        {"label": "Rules", "target": "rules/index.md",
         "children": [{"label": "X", "target": "rules/x.md"}]},
    ]}]}
    assert starlight.sidebar(tree, "v3") == [{"label": "Reference", "items": [
        {"label": "Q", "link": "/v3/guides/q/#x"},
        {"label": "Out", "link": "https://example.org/"},
        {"label": "Rules", "collapsed": True, "items": [
            {"label": "Overview", "slug": "v3/rules"},
            {"label": "X", "slug": "v3/rules/x"},
        ]},
    ]}]


def test_the_install_page_is_the_readme_section(tmp_path: Path) -> None:
    readme = tmp_path / "README.md"
    readme.write_text("# P\n\n## Install\n\nRun `x`.\n\n## Next\n\nNo.\n")
    assert install_page.generate_install(readme) == {"guides/install.md": "# Install\n\nRun `x`.\n"}


@pytest.mark.parametrize("body", ["See [it](docs/x.md).", "See [it](<docs/notes.md>).", "See [it](<docs/my notes.md>).", "```sh\nuv tool install x\n```"])
def test_the_install_section_refuses_relative_links_and_command_blocks(tmp_path: Path, body: str) -> None:
    readme = tmp_path / "README.md"
    readme.write_text(f"## Install\n\n{body}\n")
    with pytest.raises(SystemExit, match="install section"):
        install_page.generate_install(readme)


def test_the_generated_install_page_never_names_the_readme() -> None:
    # The page is published on the site, where "this README" names the wrong document.
    pages = install_page.generate_install(ROOT / "README.md")
    assert list(pages) == ["guides/install.md"]
    assert re.findall(r"\bREADME\b", pages["guides/install.md"], re.IGNORECASE) == []
