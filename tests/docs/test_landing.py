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

import json
import re
import sys
from html.parser import HTMLParser
from pathlib import Path

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import build_site
import capabilities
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


def _dist(tmp_path: Path, *headings: tuple[str, str]) -> Path:
    """A built site whose ``index.html`` holds the given (tag, text) headings."""
    body = "".join(f"<{tag} id='x'>{text}</{tag}>" for tag, text in headings)
    (tmp_path / "index.html").write_text(f"<main>{body}</main>", encoding="utf-8")
    return tmp_path


SECTIONS = [heading for heading in landing._HEADING.findall(SOURCE)]


def test_the_built_headings_are_the_sections_in_order(tmp_path) -> None:
    dist = _dist(tmp_path, ("h1", "Headline"), *(("h2", h) for h in SECTIONS))
    assert landing.check_headings(dist, SOURCE) == []


def test_a_card_title_built_as_a_paragraph_is_reported(tmp_path) -> None:
    # Starlight's Card renders its title as a paragraph: heading navigation skips it.
    kept = [h for h in SECTIONS if h not in landing.CARD_ICONS]
    dist = _dist(tmp_path, ("h1", "Headline"), *(("h2", h) for h in kept))
    [problem] = landing.check_headings(dist, SOURCE)
    assert "Functionality" in problem


def test_headings_built_out_of_order_are_reported(tmp_path) -> None:
    dist = _dist(tmp_path, ("h1", "Headline"), *(("h2", h) for h in reversed(SECTIONS)))
    assert landing.check_headings(dist, SOURCE)


def test_a_built_page_needs_one_h1(tmp_path) -> None:
    dist = _dist(tmp_path, *(("h2", h) for h in SECTIONS))
    assert landing.check_headings(dist, SOURCE)


def test_a_site_without_a_built_landing_page_is_reported(tmp_path) -> None:
    assert landing.check_headings(tmp_path, SOURCE)


@pytest.mark.parametrize(
    "fetching",
    [
        "![logo](guides/a.md)",
        '<img src="https://cdn.example.org/x.png">',
        'Text <script src="https://cdn.example.org/x.js"></script>',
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


def test_a_preview_pins_the_checkout_version_in_pep_440_form_and_says_so() -> None:
    for cargo, pep in (("3.0.0-rc.10", "3.0.0rc10"), ("3.0.0", "3.0.0")):
        text = landing.render_install(landing.pypi_version(cargo), preview=True)
        assert f"uv tool install 'slopvac=={pep}'\n" in text
        assert "preview build" in text and "may not be published" in text
    with pytest.raises(landing.LandingError):
        landing.pypi_version("3.0")


def test_a_published_install_pins_without_a_preview_label() -> None:
    text = landing.render_install("3.0.0rc9")
    assert "uv tool install 'slopvac==3.0.0rc9'\n" in text and "preview" not in text


def test_an_install_without_a_version_leaves_out_the_pin() -> None:
    text = landing.render_install(None)
    assert "uv tool install --prerelease allow slopvac\n" in text and "==" not in text


def _wheel(*, yanked: bool = False) -> list[dict]:
    return [{"packagetype": "sdist"}, {"packagetype": "bdist_wheel", "yanked": yanked}]


def test_the_newest_published_wheel_is_the_install_version() -> None:
    # The checkout is at rc10; PyPI holds rc9 as its newest wheel, so the page pins rc9.
    releases = {
        "3.0.0rc2": _wheel(),
        "3.0.0rc9": _wheel(),
        "3.0.0rc10": [{"packagetype": "sdist"}],  # uploaded without a wheel
        "3.0.0rc11": _wheel(yanked=True),
        "2.9.9": _wheel(),
        "3.0.0.dev1": _wheel(),
        "3.0.0rc": _wheel(),
    }
    assert landing.newest_wheel(releases) == "3.0.0rc9"
    assert landing.newest_wheel({**releases, "3.0.0": _wheel()}) == "3.0.0"
    assert landing.newest_wheel({"3.0.0rc10": _wheel(), "3.0.0rc9": _wheel()}) == "3.0.0rc10"
    assert landing.newest_wheel({}) is None


def test_a_release_ranks_above_its_candidates() -> None:
    assert landing.newest_wheel({"3.0.0rc10": _wheel(), "3.0.0": _wheel()}) == "3.0.0"


def test_the_lookup_reads_the_published_version_from_the_pypi_document() -> None:
    assert landing.published_version(lambda: {"releases": {"3.0.0rc9": _wheel()}}) == "3.0.0rc9"


def _raises(error: Exception):
    def fetch():
        raise error

    return fetch


@pytest.mark.parametrize(
    "fetch",
    [
        _raises(OSError("no network")),
        _raises(json.JSONDecodeError("bad", "", 0)),
        lambda: ["not", "a", "document"],
        lambda: {"releases": ["not", "a", "table"]},
        lambda: {"releases": {"3.0.0rc9": "not files"}},
        lambda: {"info": {}},
        lambda: {"releases": {"3.0.0rc10": [{"packagetype": "sdist"}]}},
    ],
    ids=["network", "json", "list", "list-releases", "bad-files", "no-releases", "no-wheel"],
)
def test_a_failed_lookup_leaves_out_the_pin(fetch) -> None:
    assert landing.published_version(fetch) is None


# --- the generated facts: harnesses and hook kinds -------------------------------------

HARNESSES = [
    {"name": "agents", "steering": True, "skills": True, "agents": False},
    {"name": "codex", "steering": True, "skills": True, "agents": False},
    {"name": "claude", "steering": True, "skills": True, "agents": True},
]


def test_reviewer_agents_are_listed_only_for_harnesses_that_have_them() -> None:
    assert landing.render_harnesses(HARNESSES) == (
        "- [Agent harnesses](guides/agent-setup.md): steering and skills for `agents`, "
        "`codex` and `claude`; reviewer agents for `claude`."
    )


def test_a_support_a_harness_lacks_is_not_claimed_for_it() -> None:
    harnesses = [{**HARNESSES[0], "skills": False}, HARNESSES[2]]
    text = landing.render_harnesses(harnesses)
    assert "steering for `agents` and `claude`; skills and reviewer agents for `claude`." in text


def test_every_hook_kind_is_named_by_its_wire_name() -> None:
    line = landing.render_plugins(["tagger", "binary-extractor"])
    assert "`tagger` and `binary-extractor`" in line


def test_the_generated_facts_hold_every_host_hook_kind_and_the_harness_flags() -> None:
    facts = landing.load_facts()
    # protocol.rs declares the variants; their wire names are kebab-case.
    declared = [re.sub(r"(?<=[a-z])(?=[A-Z])", "-", k).lower() for k in capabilities.hook_kinds()]
    assert facts["hook_kinds"] == declared and "binary-extractor" in declared
    assert {h["name"] for h in facts["harnesses"] if h["agents"]} == {"claude", "opencode"}
    assert all(h["steering"] and h["skills"] for h in facts["harnesses"])


def test_missing_or_empty_facts_fail_the_build(tmp_path) -> None:
    with pytest.raises(landing.LandingError, match="landing-facts"):
        landing.load_facts(tmp_path / "landing-facts.json")
    empty = tmp_path / "landing-facts.json"
    empty.write_text(json.dumps({"hook_kinds": [], "harnesses": []}))
    with pytest.raises(landing.LandingError, match="landing-facts"):
        landing.load_facts(empty)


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


def test_a_rewrite_with_findings_fails_the_build() -> None:
    run = _example_run("The parser reads.\n", (_finding("core:a.we", 0, 3, "The"),))
    with pytest.raises(landing.LandingError, match="findings"):
        landing.render_example(*run, _link)


# --- the Starlight form --------------------------------------------------------------

class _Html(HTMLParser):
    """The ``<mark>`` texts, the link targets, the headings, the card icons and the JSX
    ``LinkCard`` tags of an MDX page."""

    def __init__(self) -> None:
        super().__init__(convert_charrefs=True)
        self.marks: list[str] = []
        self.hrefs: list[str] = []
        self.headings: list[tuple[str, str]] = []
        self.icons: list[str | None] = []
        self.link_cards: list[dict[str, str | None]] = []
        self.tags: set[str] = set()
        self._open: str | None = None

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        self.tags.add(tag)
        if tag in ("mark", "h1", "h2", "h3"):
            self._open = tag
        if tag in ("h1", "h2", "h3"):
            self.headings.append((tag, ""))
        if tag == "a":
            self.hrefs.append(dict(attrs)["href"] or "")
        if tag == "icon":
            self.icons.append(dict(attrs)["name"])
        if tag == "linkcard":
            self.link_cards.append(dict(attrs))

    handle_startendtag = handle_starttag

    def handle_endtag(self, tag: str) -> None:
        if tag == self._open:
            self._open = None

    def handle_data(self, data: str) -> None:
        if self._open == "mark":
            self.marks.append(data)
            self._open = None
        elif self._open:
            tag, text = self.headings[-1]
            self.headings[-1] = (tag, text + data)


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


def test_the_overview_titles_are_headings_in_order_and_read_next_links_are_cards() -> None:
    _, html = _home()
    # Starlight's Card would render each title as a paragraph, and heading navigation
    # would skip it, so a card is plain markup with an h2 title.
    assert "card" not in html.tags
    assert html.headings == [("h2", heading) for heading in landing.CARD_ICONS]
    assert html.icons == list(landing.CARD_ICONS.values())
    assert html.link_cards == [
        {"title": "Guide", "href": "v3/guides/a/", "description": "Read the guide."}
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
def test_the_example_is_the_fixture_s_sentence_and_its_rewrite(real) -> None:
    _, page = real
    example = next(s.example for s in page.sections if s.example is not None)
    scenario = scenarios.load_all()["quick-start"]
    fixed = next(s for s in scenario.steps if s.write)
    assert example.before == scenario.files["note.md"].strip()
    assert example.after == fixed.write["note.md"].strip()


@pytest.mark.landing_real
def test_the_counts_on_the_page_come_from_the_catalog_and_the_run(real) -> None:
    listing, page = real
    rules = build_site.page_rules(listing)
    example = next(s.example for s in page.sections if s.example is not None)
    categories = len({r["category"] for r in rules})
    judgement = sum(r["kind"] == "judgement" for r in rules)
    architecture = page.section("Architecture").body
    assert f"{len(rules)} rules in {categories} categories" in architecture
    assert f"{judgement} are judgment rules" in architecture
    assert f"exits {example.exit_before} with {len(example.marks)} findings" in example.markdown()


@pytest.mark.landing_real
def test_the_page_names_every_hook_kind_and_reviewer_agents_only_where_they_exist(real) -> None:
    _, page = real
    facts = landing.load_facts()
    tooling = {i.label: i.text for i in page.section("Tooling").items}["Agent harnesses"]
    assert "reviewer agents for `claude` and `opencode`." in tooling
    assert "`codex`" in tooling.split("reviewer agents")[0]
    plugins = {i.label: i.text for i in page.section("Architecture").items}["Plugins"]
    assert all(f"`{kind}`" in plugins for kind in facts["hook_kinds"])
    assert "`binary-extractor`" in plugins


@pytest.mark.landing_real
def test_a_production_page_pins_the_published_wheel_not_the_checkout_version() -> None:
    checkout = landing.pypi_version(build_site.CORE_VERSION)
    page = build_site.landing_page(_EveryPage(), install="published", published=lambda: "2.0.0rc1")
    install = page.section("Install").body
    assert "slopvac==2.0.0rc1" in install and checkout not in install
    assert "preview" not in install
    # A lookup that fails leaves out the pin, and so the checkout version too.
    page = build_site.landing_page(_EveryPage(), install="published", published=lambda: None)
    install = page.section("Install").body
    assert "==" not in install and checkout not in install


@pytest.mark.landing_real
def test_a_preview_page_pins_the_checkout_version_and_says_so() -> None:
    page = build_site.landing_page(_EveryPage())
    install = page.section("Install").body
    assert f"slopvac=={landing.pypi_version(build_site.CORE_VERSION)}" in install
    assert "preview build" in install
