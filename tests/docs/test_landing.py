"""The landing page: its structure, generated numbers, links and inertness, and its Starlight form.

The fast tests feed ``landing`` small inputs with expected values written out by hand.
The tests marked ``landing_real`` build the page from the checkout's rule listing and a
real run of the quick-start scenario. They spawn cargo and the binary, so the default
pull request pytest suite leaves them out (``pyproject.toml`` addopts). The release gate
runs them (item ``landing-real`` in ``scripts/release-gate.toml``) on every candidate
and stable tag and on pull requests that trigger the release-gate workflow. On any pull
request the site build itself runs the same page generation and stops when the binary
and the fixture disagree.
"""

from __future__ import annotations

import os
import re
import shutil
import subprocess
import sys
import tempfile
from collections import Counter
from html.parser import HTMLParser
from pathlib import Path

import pytest
import yaml
from markdown_it import MarkdownIt

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import build_site
import landing
import scenarios
import starlight

CARDS = "\n".join(
    f"## {heading}\n\n- [{heading} page](guides/a.md): what {heading.lower()} covers.\n"
    for heading in landing.CARD_ICONS
)
SOURCE = f"""# Headline

Tagline text.

- [Go](#section)
- [Guide](guides/a.md)

## Section

<!-- landing: part -->

See [the guide](guides/a.md#top).

{CARDS}
## {landing.READ_NEXT}

- [Guide](guides/a.md): read the guide.
"""
PAGES = {"guides/a.md": "# A\n\nIntro.\n\n## Top\n\nText.\n"}


def _assemble(source: str = SOURCE, part: str = "Body.", pages=PAGES) -> landing.Landing:
    return landing.assemble(source, {"part": part}, pages)


# --- assembly, links and inertness ---------------------------------------------------

def test_assembly_splits_the_hero_and_the_sections() -> None:
    page = _assemble()
    assert (page.title, page.tagline) == ("Headline", "Tagline text.")
    assert page.actions == (("Go", "#section"), ("Guide", "guides/a.md"))
    assert [s.heading for s in page.sections] == [
        "Section", *landing.CARD_ICONS, landing.READ_NEXT,
    ]
    section = page.section("Section")
    assert section.items == () and "Body." in section.body and "<!--" not in section.body
    assert page.section("Tooling").items == (
        landing.Item("Tooling page", "guides/a.md", "what tooling covers."),
    )


def test_a_link_to_a_missing_page_fails_the_build() -> None:
    with pytest.raises(landing.LandingError, match="guides/a.md"):
        _assemble(pages={})


def test_a_card_section_must_hold_only_list_items() -> None:
    source = SOURCE.replace("- [Tooling page]", "Some prose.\n\n- [Tooling page]")
    with pytest.raises(landing.LandingError, match="Tooling"):
        _assemble(source)


def test_a_missing_card_section_fails_the_build() -> None:
    source = SOURCE.replace("## Architecture", "## Something else")
    with pytest.raises(landing.LandingError, match="Architecture"):
        _assemble(source)


def test_a_marker_without_a_section_fails_the_build() -> None:
    with pytest.raises(landing.LandingError, match="markers"):
        landing.assemble(SOURCE, {"part": "x", "other": "y"}, PAGES)


def _dist(tmp_path: Path, index: str, **pages: str) -> Path:
    """A built site: ``index.html`` and one ``<name>/index.html`` for each page."""
    (tmp_path / "index.html").write_text(index, encoding="utf-8")
    for name, html in pages.items():
        (tmp_path / name).mkdir()
        (tmp_path / name / "index.html").write_text(html, encoding="utf-8")
    return tmp_path


def test_a_built_link_to_a_heading_id_of_its_page_passes(tmp_path) -> None:
    dist = _dist(
        tmp_path,
        '<main id="_top"><h2 id="section">S</h2><a href="#section">Go</a>'
        '<a href="/v3/guide/#top">G</a><a href="https://example.org/#x">E</a></main>',
    )
    (dist / "v3" / "guide").mkdir(parents=True)
    (dist / "v3" / "guide" / "index.html").write_text('<h2 id="top">Top</h2>', encoding="utf-8")
    assert landing.check_built(dist) == []


def test_a_built_anchor_without_its_heading_is_reported(tmp_path) -> None:
    dist = _dist(tmp_path, '<a href="#nowhere">x</a>')
    assert [p.split(":")[0] for p in landing.check_built(dist)] == ["#nowhere"]


def test_a_built_link_to_a_missing_heading_of_an_existing_page_is_reported(tmp_path) -> None:
    dist = _dist(tmp_path, '<a href="/s/g/#gone">x</a>', g='<h2 id="top">T</h2>')
    problems = landing.check_built(dist, base="/s/")
    assert len(problems) == 1 and problems[0].startswith("/s/g/#gone")


def test_a_site_without_a_built_landing_page_is_reported(tmp_path) -> None:
    assert landing.check_built(tmp_path)


SITE = ROOT / "site"
ENTITY_HEADING = "## Offline &amp; plugins\n"


@pytest.mark.skipif(
    not (SITE / "node_modules" / ".bin" / "astro").exists() and not os.environ.get("SLOPVAC_REQUIRE_ASTRO"),
    reason="the site's npm packages are not installed (the docs-site job sets SLOPVAC_REQUIRE_ASTRO)",
)
def test_the_fragment_check_follows_the_ids_astro_renders(tmp_path) -> None:
    """A heading ``Offline &amp; plugins`` has the id Astro renders, ``offline--plugins``:
    Markdown decodes the entity before the slug is made. The check reads the built HTML,
    so it accepts that id and rejects ``offline-amp-plugins``."""
    build = Path(tempfile.mkdtemp(prefix=".landing-test-", dir=SITE))
    try:
        docs = build / "src" / "content" / "docs"
        docs.mkdir(parents=True)
        (build / "src" / "content.config.ts").write_text(
            (SITE / "src" / "content.config.ts").read_text(encoding="utf-8"), encoding="utf-8"
        )
        shutil.copytree(SITE / "src" / "styles", build / "src" / "styles")
        for name in ("astro.config.mjs", "package.json", "tsconfig.json"):
            shutil.copy(SITE / name, build / name)
        (build / "generated").mkdir()
        (build / "public").mkdir()
        (build / "generated" / "site.json").write_text('{"site": "https://x.test", "base": "/"}')
        (docs / "guide.md").write_text(f"---\ntitle: Guide\n---\n\n{ENTITY_HEADING}\ntext\n")
        (docs / "index.md").write_text(
            "---\ntitle: Home\ntemplate: splash\n---\n\n"
            "[ok](guide/#offline--plugins) [bad](guide/#offline-amp-plugins)\n"
        )
        run = subprocess.run(
            [str(SITE / "node_modules" / ".bin" / "astro"), "build"],
            cwd=build, capture_output=True, text=True, check=False,
            env={**os.environ, "ASTRO_TELEMETRY_DISABLED": "1"},
        )
        assert run.returncode == 0, run.stdout + run.stderr
        problems = landing.check_built(build / "dist")
    finally:
        shutil.rmtree(build)
    assert [p.split(":")[0] for p in problems] == ["guide/#offline-amp-plugins"]


def _token_types(markdown: str) -> set[str]:
    def walk(tokens):
        for token in tokens:
            yield token
            yield from walk(token.children or [])

    found = set()
    for token in walk(MarkdownIt("commonmark").parse(markdown)):
        href = str(token.attrGet("href") or "")
        found.add("absolute-link" if token.type == "link_open" and "://" in href else token.type)
    return found


@pytest.mark.parametrize(
    ("fetching", "token"),
    [
        ("![logo](guides/a.md)", "image"),
        ('<img src="https://cdn.example.org/x.png">', "html_block"),
        ('Text <script src="https://cdn.example.org/x.js"></script>', "html_inline"),
        ('<link rel="stylesheet" href="https://fonts.example.org/x.css">', "html_block"),
        ("[off-site](https://example.org/)", "absolute-link"),
    ],
    ids=["image", "img-tag", "script-tag", "link-tag", "absolute-link"],
)
def test_anything_that_could_fetch_fails_the_build(fetching: str, token: str) -> None:
    # The parser, not the module's own regex, confirms each case is what it claims.
    assert token in _token_types(fetching)
    with pytest.raises(landing.LandingError):
        _assemble(part=fetching)


def test_code_may_show_html_and_urls() -> None:
    _assemble(part='```html\n<img src="https://x.org/a.png">\n```\n\nRun `curl https://x.org/`.')


def test_the_install_command_pins_the_pep_440_form_of_the_workspace_version() -> None:
    assert "uv tool install 'slopvac==3.0.0rc10'\n" in landing.render_install("3.0.0-rc.10")
    assert "uv tool install 'slopvac==3.0.0'\n" in landing.render_install("3.0.0")
    with pytest.raises(landing.LandingError):
        landing.render_install("3.0")


# --- the catalog line and the example from small inputs ------------------------------

CATEGORIES = [{"id": "ai-residue"}, {"id": "ai-tells-x"}, {"id": "spelling"}]


def _rule(category: str, kind: str) -> dict:
    return {"category": category, "kind": kind}


def test_the_catalog_line_counts_rules_categories_and_judgment_rules() -> None:
    rules = [_rule("ai-residue", "pattern"), _rule("ai-residue", "judgement"),
             _rule("spelling", "vocabulary")]
    line = landing.render_catalog(rules, CATEGORIES)
    numbers = [int(n) for n in re.findall(r"\d+", landing._prose(line))]
    assert numbers == [3, 2, 1]  # rules, categories in use, judgment rules


def test_a_rule_whose_category_is_not_in_the_catalog_fails_the_build() -> None:
    with pytest.raises(landing.LandingError, match="new-thing"):
        landing.render_catalog([_rule("new-thing", "pattern")], CATEGORIES)


def _finding(rule_id: str, start: int | None, end: int | None, text: str) -> dict:
    span = {"start": start, "end": end} if start is not None else None
    return {"rule_id": rule_id, "category": "x", "matched_text": text,
            **({"span": span} if span else {})}


def _example_run(
    edit: str, fixed_findings: tuple[dict, ...] = ()
) -> tuple[scenarios.Scenario, list[scenarios.StepResult]]:
    lint = ("lint", "note.md", "--format", "json")
    steps = (
        scenarios.Step("Lint", lint, 1, parse="json"),
        scenarios.Step("Fix", lint, 0, write={"note.md": edit}, parse="json"),
    )
    findings = [
        _finding("core:a.we", 0, 3, "We "),
        _finding("core:b.lexicon", 3, 8, "delve"),
        _finding("core:c.evaluative", 3, 8, "delve"),
        _finding("core:d.sentence", None, None, ""),
    ]
    failed = {"documents": [{"path": "note.md", "findings": findings}]}
    passed = {"documents": [{"path": "note.md", "findings": list(fixed_findings)}]}
    scenario = scenarios.Scenario("s", "t", "", False, (), {"note.md": "We delve.\n"}, steps)
    return scenario, [scenarios.StepResult(1, "", failed, ()), scenarios.StepResult(0, "", passed, ())]


def _link(finding: dict) -> str | None:
    return None if finding["rule_id"] == "core:d.sentence" else "rules/x.md"


def test_the_example_holds_the_run_s_findings_exits_and_rewrite() -> None:
    example = landing.render_example(*_example_run("The parser reads every file.\n"), _link)
    assert (example.before, example.after) == ("We delve.", "The parser reads every file.")
    assert (example.command, example.exit_before, example.exit_after) == ("slopvac lint note.md", 1, 0)
    assert [(m.rule_id, m.start, m.end) for m in example.marks] == [
        ("core:a.we", 0, 3), ("core:b.lexicon", 3, 8), ("core:c.evaluative", 3, 8),
        ("core:d.sentence", None, None),
    ]
    assert example.rules() == [
        ("core:a.we", "rules/x.md", ["We"]), ("core:b.lexicon", "rules/x.md", ["delve"]),
        ("core:c.evaluative", "rules/x.md", ["delve"]), ("core:d.sentence", None, []),
    ]


def test_the_hand_written_rewrite_shows_no_number() -> None:
    # The page's numbers come from the catalog and the run; a rewrite typed into the
    # fixture is shown on the page, and the number checks cannot vouch for it.
    with pytest.raises(landing.LandingError, match="number"):
        landing.render_example(*_example_run("The parser reads 40 files per second.\n"), _link)


def test_a_rewrite_with_findings_fails_the_build() -> None:
    run = _example_run("The parser reads.\n", (_finding("core:a.we", 0, 3, "The"),))
    with pytest.raises(landing.LandingError, match="findings"):
        landing.render_example(*run, _link)


# --- the Starlight form --------------------------------------------------------------

class _Html(HTMLParser):
    """The ``<mark>`` texts, the link targets and the JSX component tags of an MDX page."""

    def __init__(self) -> None:
        super().__init__(convert_charrefs=True)
        self.marks: list[str] = []
        self.hrefs: list[str] = []
        self.components: list[tuple[str, dict[str, str | None]]] = []
        self._in_mark = False

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        self._in_mark = tag == "mark"
        if tag == "a":
            self.hrefs.append(dict(attrs)["href"] or "")
        if tag in ("card", "linkcard"):
            self.components.append((tag, dict(attrs)))

    handle_startendtag = handle_starttag

    def handle_data(self, data: str) -> None:
        if self._in_mark:
            self.marks.append(data)
            self._in_mark = False


def _home(part: str | landing.Example = "Body.") -> tuple[dict, _Html]:
    source, pages = SOURCE, PAGES
    if isinstance(part, landing.Example):
        # An example is the whole body of its section, and its rule links need pages.
        source = SOURCE.replace("\n\nSee [the guide](guides/a.md#top).", "")
        pages = {**PAGES, "rules/x.md": "# X\n"}
    page = landing.assemble(source, {"part": part}, pages)
    text = starlight.home_page(page, "v3")
    _, front, body = text.split("---\n", 2)
    parsed = _Html()
    parsed.feed(body)
    return yaml.safe_load(front), parsed


def test_the_home_page_is_a_splash_page_with_route_links() -> None:
    meta, _ = _home()
    assert meta["template"] == "splash"
    assert meta["title"] == meta["hero"]["title"] == "Headline"
    assert [(a["text"], a["link"], a["variant"]) for a in meta["hero"]["actions"]] == [
        ("Go", "#section", "primary"), ("Guide", "v3/guides/a/", "minimal"),
    ]


def test_the_overview_sections_become_cards_and_read_next_link_cards() -> None:
    _, html = _home()
    assert html.components == [
        *(("card", {"title": h, "icon": i}) for h, i in landing.CARD_ICONS.items()),
        ("linkcard", {"title": "Guide", "href": "v3/guides/a/", "description": "Read the guide."}),
    ]


def test_the_example_panel_marks_each_matched_span_once() -> None:
    example = landing.render_example(*_example_run("The parser reads every file.\n"), _link)
    _, html = _home(example)
    # The two "delve" spans merge, and the space at the end of "We " stays outside its mark.
    assert html.marks == ["We", "delve"]
    assert html.hrefs.count("v3/rules/x/") == 3


# --- the real page (release gate) ----------------------------------------------------

class _EveryPage(dict):
    """A page set that holds every path. The site build checks the real links; these
    tests check numbers and determinism."""

    def __contains__(self, path: object) -> bool:
        return True

    def __missing__(self, path: str) -> str:
        return "# Page\n"


@pytest.fixture(scope="module")
def real() -> tuple[dict, landing.Landing]:
    listing = build_site.rules_listing()
    return listing, build_site.landing_page(_EveryPage(), listing)


@pytest.mark.landing_real
def test_two_builds_give_the_same_page(real) -> None:
    """Two real runs of the quick start give the same page, finding order included."""
    listing, first = real
    second = build_site.landing_page(_EveryPage(), listing)
    assert starlight.home_page(second, "v3") == starlight.home_page(first, "v3")


@pytest.mark.landing_real
def test_the_example_is_the_fixture_s_sentence_and_its_clean_rewrite(real) -> None:
    _, page = real
    example = next(s.example for s in page.sections if s.example is not None)
    scenario = scenarios.load_all()["quick-start"]
    failing = next(s for s in scenario.steps if s.argv[:1] == ("lint",) and s.exit == 1)
    fixed = next(s for s in scenario.steps if s.write)
    assert example.before == scenario.files["note.md"].strip()
    assert example.after == fixed.write["note.md"].strip()
    assert {m.rule_id for m in example.marks} == set(failing.rule_ids or ())
    assert (example.exit_before, example.exit_after, fixed.rule_ids) == (1, 0, ())


@pytest.mark.landing_real
def test_every_number_on_the_page_comes_from_the_catalog_or_the_run(real) -> None:
    listing, page = real
    rules = build_site.page_rules(listing)
    example = next(s.example for s in page.sections if s.example is not None)
    # Every number a reader sees outside code is a catalog count or a fact of the
    # quick-start run: the two exit codes and the finding count of the failing step.
    allowed = Counter([
        len(rules),
        len({r["category"] for r in rules}),
        sum(r["kind"] == "judgement" for r in rules),
        example.exit_before, example.exit_after, len(example.marks),
    ])
    prose = landing._prose(page.markdown())
    seen = Counter(int(n) for n in re.findall(r"(?<![\w.-])\d+(?!\w|\.\d)", prose))
    assert seen == allowed
