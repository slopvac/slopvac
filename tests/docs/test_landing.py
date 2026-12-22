"""The landing page: its generated numbers, links and inertness, and its Starlight form.

The real-binary tests build the page from the checkout's rule listing and a real run of
the quick-start scenario, and compare the page's numbers with counts taken from the
listing and the run. The other tests feed ``landing.assemble`` small inputs.
"""

from __future__ import annotations

import re
import sys
from collections import Counter
from pathlib import Path

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import build_site
import landing
import scenarios
import starlight

SOURCE = """# Headline

Tagline text.

- [Go](#section)
- [Guide](guides/a.md)

## Section

<!-- landing: part -->

See [the guide](guides/a.md#top).
"""


def _assemble(source: str = SOURCE, part: str = "Body.", pages=("guides/a.md",)) -> landing.Landing:
    return landing.assemble(source, {"part": part}, set(pages))


# --- assembly, links and inertness ---------------------------------------------------


def test_assembly_splits_the_hero_and_expands_the_markers() -> None:
    page = _assemble()
    assert (page.title, page.tagline) == ("Headline", "Tagline text.")
    assert page.actions == (("Go", "#section"), ("Guide", "guides/a.md"))
    assert "Body." in page.body and "<!--" not in page.body


def test_a_link_to_a_missing_page_fails_the_build() -> None:
    with pytest.raises(landing.LandingError, match="guides/a.md"):
        _assemble(pages=())


def test_an_anchor_without_its_heading_fails_the_build() -> None:
    with pytest.raises(landing.LandingError, match="#nowhere"):
        _assemble(SOURCE.replace("(#section)", "(#nowhere)"))


def test_a_marker_without_a_section_fails_the_build() -> None:
    with pytest.raises(landing.LandingError, match="markers"):
        landing.assemble(SOURCE, {"part": "x", "other": "y"}, {"guides/a.md"})


@pytest.mark.parametrize(
    "fetching",
    [
        "![logo](guides/a.md)",
        '<img src="https://cdn.example.org/x.png">',
        '<script src="https://cdn.example.org/x.js"></script>',
        '<link rel="stylesheet" href="https://fonts.example.org/x.css">',
        "[off-site](https://example.org/)",
    ],
    ids=["image", "img-tag", "script-tag", "link-tag", "absolute-link"],
)
def test_anything_that_could_fetch_fails_the_build(fetching: str) -> None:
    with pytest.raises(landing.LandingError):
        _assemble(part=fetching)


def test_code_may_show_html_and_urls() -> None:
    _assemble(part='```html\n<img src="https://x.org/a.png">\n```\n\nRun `curl https://x.org/`.')


def test_the_install_command_uses_the_pep_440_form_of_the_workspace_version() -> None:
    assert landing.pypi_version("3.0.0-rc.10") == "3.0.0rc10"
    assert landing.pypi_version("3.0.0") == "3.0.0"
    with pytest.raises(landing.LandingError):
        landing.pypi_version("3.0")


def test_a_category_in_no_family_fails_the_build() -> None:
    with pytest.raises(landing.LandingError, match="new-thing"):
        landing.family_counts([{"category": "new-thing", "kind": "pattern", "effective_severity": "off"}])


def test_the_home_page_is_a_splash_page_with_route_links() -> None:
    text = starlight.home_page(_assemble(), "v3")
    _, front, body = text.split("---\n", 2)
    meta = yaml.safe_load(front)
    assert meta["template"] == "splash"
    assert meta["title"] == meta["hero"]["title"] == "Headline"
    assert [(a["text"], a["link"]) for a in meta["hero"]["actions"]] == [
        ("Go", "#section"), ("Guide", "v3/guides/a/"),
    ]
    assert "](v3/guides/a/#top)" in body


# --- the real page -------------------------------------------------------------------


class _EveryPage:
    """A page set that holds every path. The link tests above and the site build check
    the real links; these tests check numbers and determinism."""

    def __contains__(self, path: object) -> bool:
        return True


@pytest.fixture(scope="module")
def real() -> tuple[dict, _EveryPage, landing.Landing]:
    listing = build_site.rules_listing()
    return listing, _EveryPage(), build_site.landing_page(_EveryPage(), listing)


def test_two_builds_give_the_same_page(real) -> None:
    """Two real runs of the quick start give the same page, finding order included."""
    listing, pages, first = real
    second = build_site.landing_page(pages, listing)
    assert starlight.home_page(second, "v3") == starlight.home_page(first, "v3")


def _families_list(body: str) -> dict[str, tuple[int, ...]]:
    rows = re.findall(
        r"^- \*\*(.+?)\*\*: (\d+) categories, (\d+) lint rules \((\d+) on by default\) and (\d+) judgment rules\.$",
        body, re.MULTILINE,
    )
    return {name: tuple(map(int, cells)) for name, *cells in rows}


def test_every_number_on_the_page_comes_from_the_catalog_or_the_run(real) -> None:
    listing, _, page = real
    rules = [
        r for r in listing["rules"]
        if r["plugin"] == "core" and r["id"].split(":", 1)[1] not in build_site.removed_rules()
    ]
    expected: dict[str, tuple[int, ...]] = {}
    for name, _ in landing.FAMILIES:
        members = [r for r in rules if landing.family_of(r["category"]) == name]
        lint = [r for r in members if r["kind"] != "judgement"]
        expected[name] = (
            len({r["category"] for r in members}),
            len(lint),
            sum(r["effective_severity"] != "off" for r in lint),
            len(members) - len(lint),
        )
    assert _families_list(page.body) == expected
    assert sum(c[1] + c[3] for c in expected.values()) == len(rules)

    # Every number a reader sees outside code is a catalog count or an exit code of the
    # quick-start fixture, which the build checked against the real run.
    scenario = scenarios.load_all()["quick-start"]
    lint_exits = [s.exit for s in scenario.steps if s.argv[:1] == ("lint",)]
    in_notes = [int(n) for s in scenario.steps if s.argv[:1] == ("lint",) for n in re.findall(r"\d+", s.note)]
    allowed = Counter(n for row in expected.values() for n in row)
    allowed.update([len(rules), *lint_exits, *lint_exits[:2], *in_notes])
    seen = Counter(int(n) for n in re.findall(r"(?<![\w.-])\d+(?!\w|\.\d)", landing._prose(page.markdown())))
    assert seen == allowed
