"""The landing page: its structure, generated numbers, links and inertness, and its Astro form.

The fast tests feed ``landing`` small inputs with expected values written out by hand.
The tests marked ``landing_real`` build the page from the checkout's core plugin, the
generated facts and a real run of the ``landing`` scenario. They spawn cargo and the
binary, so the default pull request pytest suite leaves them out (``pyproject.toml``
addopts). The release gate runs them (item ``landing-real`` in
``scripts/release-gate.toml``) on every candidate and stable tag and on pull requests that
trigger the release-gate workflow. On any pull request the site build itself runs the same
page generation and stops when the binary and the fixture disagree.
"""

from __future__ import annotations

import json
import re
import sys
from html.parser import HTMLParser
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import build_site
import capabilities
import landing
import scenarios
import starlight

PAGES = {p: "# P\n" for p in ("guides/a.md", "guides/b.md", "guides/index.md",
                               "rules/index.md", "cli/index.md")}
SECTIONS = {
    "inputs": "Lede of {{count}} formats.",
    "agents": "\n\n".join([
        "Agents lede.", "1. `slopvac one`: Does one.\n2. `slopvac two`: Does two.",
        "### Prompt", "> Read the guide.", "[Guide](guides/a.md)",
    ]),
    "runs": "- Terminal: A binary.\n- Reports: Some formats.",
    "tune": "Tune lede.\n\n- Style: A style.\n\nTrimmed caption.",
    "plugins": "\n\n".join([
        "Plugins lede.", "### Data", "- Files: rules", "### Code", "- A subprocess: hooks",
        "### SDKs", "- [Guide](guides/b.md): writing", "### Trust", "Trust text.",
        "```toml\n[[plugins]]\nid = \"a\"\n```",
    ]),
    "next": "```sh\nslopvac lint README.md\n```\n\n- [Guide](guides/a.md)",
}


def _source(**override: str) -> str:
    sections = {**SECTIONS, **override}
    body = "".join(f"## Heading *{layout}*\n\n<!-- landing: {layout} -->\n\n{text}\n\n"
                   for layout, text in sections.items())
    return (
        "# Lint the *words*.\n\nThe lede.\n\n- [Start](guides/a.md)\n- [Agents](#agents)\n\n"
        "> Run slopvac on note.md and fix it\n\nThe caption.\n\n"
        f"{body}<!-- landing: footer -->\n\nThe footer.\n"
    )


def _finding(rule: str, start: int | None, end: int | None, severity: str = "error",
             message: str = "label: x -- advice") -> landing.Finding:
    return landing.Finding(severity, rule, message, start, end)


SENTENCE = "We delve into it."
RUNS = landing.Runs(
    before=landing.Run("slopvac lint note.md", "note.md", SENTENCE, 1, (
        _finding("core:a.we", 0, 3), _finding("core:a.delve", 3, 8), _finding("core:a.d", 4, 6),
    ), 40.0, False),
    after=landing.Run("slopvac lint note.md", "note.md", "It reads files.", 0, (), 100.0, True),
    house=landing.Run("slopvac lint note.md", "note.md", "Use {braces}.", 1,
                      (_finding("core:terms.casing", 4, 12, "warning", "wrong case"),), 80.0, False),
    house_files=(("slopvac.toml", 'a = "#x"  # note'),),
    plugin=landing.Transcript((("slopvac plugins new p", "wrote p/x"),)),
)
COLUMNS = (landing.Column("Docs", (("Markdown", "and MDX"),)),)


def _assemble(source: str | None = None, pages=PAGES, **values: str) -> landing.Landing:
    return landing.assemble(
        source if source is not None else _source(), {"count": "3", **values}, pages,
        install="uv tool install slopvac", columns=COLUMNS, runs=RUNS,
    )


# --- the copy ----------------------------------------------------------------------------


def test_assembly_splits_the_hero_the_sections_and_the_footer() -> None:
    page = _assemble()
    assert page.hero.title == "Lint the *words*."
    assert page.hero.actions == (("Start", "guides/a.md"), ("Agents", "#agents"))
    assert [s.layout for s in page.sections] == list(landing.LAYOUTS)
    assert page.section("inputs").blocks[0].text == "Lede of 3 formats."
    assert page.footer == "The footer."


def test_sections_out_of_layout_order_fail_the_build() -> None:
    source = _source().replace("inputs -->", "x -->").replace("runs -->", "inputs -->")
    with pytest.raises(landing.LandingError):
        _assemble(source.replace("x -->", "runs -->"))


@pytest.mark.parametrize("layout, text", [
    ("runs", "- Terminal: A binary.\n\nA stray paragraph."),
    ("tune", "Tune lede.\n\n- Style: A style."),
    ("agents", SECTIONS["agents"].replace("`slopvac one`: ", "")),
    ("next", "- [Guide](guides/a.md)"),
], ids=["extra-block", "missing-block", "step-without-command", "missing-fence"])
def test_a_section_off_its_layout_fails_the_build(layout: str, text: str) -> None:
    with pytest.raises(landing.LandingError):
        _assemble(_source(**{layout: text}))


def test_unknown_and_unused_placeholders_fail_the_build() -> None:
    with pytest.raises(landing.LandingError, match="unknown"):
        _assemble(_source(inputs="Lede of {{nothing}}."))
    with pytest.raises(landing.LandingError, match="does not use"):
        _assemble(extra="x")


def test_a_link_to_a_missing_page_fails_the_build() -> None:
    with pytest.raises(landing.LandingError, match="no page"):
        _assemble(pages={k: v for k, v in PAGES.items() if k != "guides/b.md"})


@pytest.mark.parametrize(
    "fetching",
    [
        "![logo](guides/a.md)",
        '<img src="https://cdn.example.org/x.png">',
        'Text <script src="https://cdn.example.org/x.js"></script>',
        "[off-site](https://example.org/)",
    ],
    ids=["image", "img-tag", "script-tag", "absolute-link"],
)
def test_anything_that_could_fetch_fails_the_build(fetching: str) -> None:
    with pytest.raises(landing.LandingError):
        _assemble(_source(inputs=f"Lede of {{{{count}}}}. {fetching}"))


def test_code_api_routes_and_listed_addresses_may_appear() -> None:
    external = sorted(landing.EXTERNAL)[0]
    _assemble(_source(inputs=(
        "Lede of {{count}}: `<img src=\"https://x.org/a.png\">`, [Rust](api/python/) "
        f"and [source]({external})."
    )))


# --- the facts ---------------------------------------------------------------------------

FACTS = {
    "prose_suffixes": [s for *_, ids in landing.DOCUMENTS for s in ids],
    "binary_formats": [f for _, ids in landing.OFFICE for f in ids],
    "source_file_names": list(landing.FILE_NAMES),
    "comment_languages": list(landing.KNOWN_LANGUAGES),
    "hook_kinds": ["extractor"],
}


def test_the_format_columns_count_the_languages_of_the_registry() -> None:
    columns = landing.input_columns(FACTS)
    assert [c.heading for c in columns] == ["Documents", "Source comments", "Office and diagrams"]
    count = len(landing.KNOWN_LANGUAGES)
    assert columns[1].items[0][0] == f"{count} languages"


@pytest.mark.parametrize("key, ids", [
    ("binary_formats", [*FACTS["binary_formats"], "epub"]),
    ("binary_formats", FACTS["binary_formats"][1:]),
    ("prose_suffixes", [*FACTS["prose_suffixes"], ".adoc"]),
    ("source_file_names", ["gemfile"]),
    ("comment_languages", ["python"]),
    ("comment_languages", [*FACTS["comment_languages"], "cobol"]),
    ("comment_languages", FACTS["comment_languages"][1:]),
], ids=["new-format", "dropped-format", "new-suffix", "dropped-name", "named-language-gone",
        "unknown-language", "dropped-language"])
def test_a_registry_and_its_words_must_match(key: str, ids: list[str]) -> None:
    with pytest.raises(landing.LandingError):
        landing.input_columns({**FACTS, key: ids})


def test_the_extractor_line_needs_the_extractor_hook() -> None:
    without = landing.input_columns({**FACTS, "hook_kinds": ["fixer"]})
    assert landing.EXTRACTED[0] not in [label for label, _ in without[0].items]


def _harness(name: str, agents: bool = False, skills: bool = True) -> dict:
    return {"name": name, "steering": True, "skills": skills, "agents": agents}


HARNESSES = [_harness(landing.GENERIC_HARNESS),
             *(_harness(n, agents=n in ("claude", "opencode")) for n in landing.HARNESS_NAMES)]


def test_reviewers_are_the_harnesses_with_agent_files() -> None:
    named, reviewers = landing.harness_words(HARNESSES)
    assert named.split(", ") == list(landing.HARNESS_NAMES.values())
    assert reviewers == "Claude Code or OpenCode"


@pytest.mark.parametrize("harnesses", [
    [*HARNESSES, _harness("newcomer")],
    HARNESSES[:-1],
    [{**h, "skills": False} for h in HARNESSES],
    [{**h, "agents": False} for h in HARNESSES],
], ids=["unnamed", "missing", "no-skill", "no-reviewer"])
def test_a_harness_claim_the_registry_does_not_back_fails_the_build(harnesses) -> None:
    with pytest.raises(landing.LandingError):
        landing.harness_words(harnesses)


def test_hook_kinds_named_elsewhere_are_left_out_and_unknown_ones_fail() -> None:
    assert landing.hook_words(["tagger", "binary-extractor", "recipe", "fixer"]) == (
        "fixers and taggers"
    )
    with pytest.raises(landing.LandingError):
        landing.hook_words(["tagger", "teleporter"])


def test_the_generated_facts_match_the_protocol_hook_kinds() -> None:
    facts = landing.load_facts()
    # protocol.rs declares the variants; their wire names are kebab-case.
    declared = [re.sub(r"(?<=[a-z])(?=[A-Z])", "-", k).lower() for k in capabilities.hook_kinds()]
    assert facts["hook_kinds"] == declared


def test_missing_or_empty_facts_fail_the_build(tmp_path) -> None:
    with pytest.raises(landing.LandingError, match="landing-facts"):
        landing.load_facts(tmp_path / "landing-facts.json")
    empty = tmp_path / "landing-facts.json"
    empty.write_text(json.dumps({**FACTS, "harnesses": HARNESSES, "report_formats": []}))
    with pytest.raises(landing.LandingError, match="landing-facts"):
        landing.load_facts(empty)


def test_the_catalog_counts_the_core_category_files(tmp_path) -> None:
    for name, count in (("a", 2), ("b", 0), ("c", 1)):
        (tmp_path / f"{name}.json").write_text(json.dumps({"rules": [{}] * count}))
    assert landing.catalog_counts(tmp_path) == (3, 3)
    with pytest.raises(landing.LandingError):
        landing.catalog_counts(tmp_path / "missing")


# --- the install line --------------------------------------------------------------------


def test_the_install_line_is_the_plain_command() -> None:
    """The docs describe 3.0 as shipped, so the line never allows pre-releases."""
    assert landing.INSTALL_COMMAND == "uv tool install slopvac"
    assert "--prerelease" not in landing.INSTALL_COMMAND


def test_the_build_takes_no_install_switch() -> None:
    # The line follows the version, so a switch that did nothing would only mislead.
    with pytest.raises(SystemExit):
        build_site.main(["--install", "published"])


# --- the runs ----------------------------------------------------------------------------


def _report(findings: list[dict], score: float, passed: bool) -> dict:
    return {"summary": {"score": score, "passed": passed},
            "documents": [{"path": "note.md", "findings": findings}]}


def _json_finding(rule: str, start: int, end: int) -> dict:
    return {"severity": "error", "rule_id": rule, "message": "m",
            "span": {"start": start, "end": end}}


HOUSE = [_json_finding(r, 0, 3) for r in (*landing.HOUSE_RULES, "core:prose-craft.wordiness")]


def _scenario_run(house: list[dict] = HOUSE, after: list[dict] | None = None):
    def step(name: str, argv: tuple[str, ...], write: dict | None = None) -> scenarios.Step:
        return scenarios.Step(name=name, argv=argv, exit=0, write=write or {})

    lint = ("lint", "note.md", "--format", "json")
    steps = (
        step(landing.STEP_BEFORE, lint),
        step(landing.STEP_AFTER, lint, {"note.md": "Fixed.\n"}),
        step(landing.STEP_HOUSE, lint, {"note.md": "Our team.\n",
                                        **{f: f"# {f}\n" for f in landing.HOUSE_FILES}}),
        *(step(name, ("plugins", name)) for name in landing.STEPS_PLUGIN),
    )
    scenario = scenarios.Scenario(id="landing", title="", summary="", example=False, hooks=(),
                                  files={"note.md": "We delve.\n"}, steps=steps)
    after = after or []
    results = [
        scenarios.StepResult(1, "", _report([_json_finding("core:a.b", 0, 2)], 20.0, False), ()),
        scenarios.StepResult(1 if after else 0, "", _report(after, 100.0, not after), ()),
        scenarios.StepResult(1, "", _report(house, 70.0, False), ()),
        *(scenarios.StepResult(0, f"{name} done\n", None, ()) for name in landing.STEPS_PLUGIN),
    ]
    return scenario, results


def test_the_runs_follow_the_scenario_and_trim_the_house_findings() -> None:
    runs = landing.read_runs(*_scenario_run())
    assert (runs.before.text, runs.before.exit, runs.before.score) == ("We delve.", 1, 20.0)
    assert (runs.after.text, runs.after.passed) == ("Fixed.", True)
    assert [f.rule_id for f in runs.house.findings] == list(landing.HOUSE_RULES)
    assert [name for name, _ in runs.house_files] == list(landing.HOUSE_FILES)
    assert [out for _, out in runs.plugin.steps] == [f"{n} done" for n in landing.STEPS_PLUGIN]


def test_a_rewrite_with_findings_or_a_missing_house_finding_fails_the_build() -> None:
    with pytest.raises(landing.LandingError, match="rewrite"):
        landing.read_runs(*_scenario_run(after=[_json_finding("core:a.b", 0, 2)]))
    with pytest.raises(landing.LandingError, match="house-style"):
        landing.read_runs(*_scenario_run(house=HOUSE[1:]))


# --- the built Astro page ----------------------------------------------------------------


class _Html(HTMLParser):
    """The headings, the link targets, the hit buttons and the notes of a page."""

    def __init__(self) -> None:
        super().__init__(convert_charrefs=True)
        self.headings: list[tuple[str, str, str | None]] = []
        self.hrefs: list[str] = []
        self.hits: list[str] = []
        self.notes: list[tuple[str | None, bool]] = []
        self._open: str | None = None

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        a = dict(attrs)
        if tag in ("h1", "h2"):
            self._open = tag
            self.headings.append((tag, "", a.get("id")))
        elif tag == "a":
            self.hrefs.append(a["href"] or "")
        elif tag == "button" and "data-hit" in a:
            self._open = "hit"
            self.hits.append("")
        elif tag == "div" and "data-note" in a:
            self.notes.append((a["data-note"], "hidden" in a))

    def handle_endtag(self, tag: str) -> None:
        if tag in ("h1", "h2", "button"):
            self._open = None

    def handle_data(self, data: str) -> None:
        if self._open == "hit":
            self.hits[-1] += data
        elif self._open:
            tag, text, ident = self.headings[-1]
            self.headings[-1] = (tag, text + data, ident)


def _home() -> tuple[str, _Html]:
    text = starlight.home_page(_assemble(), "v3")
    _, _, body = text.split("---\n", 2)
    parsed = _Html()
    parsed.feed(body)
    return body, parsed


def test_the_page_has_one_h1_and_a_labelled_h2_per_section() -> None:
    _, html = _home()
    assert [(t, x) for t, x, _ in html.headings] == [
        ("h1", "Lint the words."), *(("h2", f"Heading {lay}") for lay in landing.LAYOUTS)]
    assert [i for t, _, i in html.headings if t == "h2"] == [f"{x}-h" for x in landing.LAYOUTS]


def test_overlapping_spans_merge_into_one_hit_with_every_note() -> None:
    _, html = _home()
    # "delve" holds a second finding inside it; the space after "We" stays outside.
    assert html.hits == ["We", "delve"]
    assert html.notes == [("0", False), ("1", True)]


def test_links_are_routes_from_the_site_root() -> None:
    _, html = _home()
    assert {"v3/guides/a/", "v3/guides/b/", "#agents", "v3/rules/"} <= set(html.hrefs)
    assert not [h for h in html.hrefs if h.startswith("/")]


def test_no_copy_becomes_an_astro_expression() -> None:
    body, _ = _home()
    # The only brace pair in the template is the policy the front matter imports.
    assert re.findall(r"\{[^}]*\}", body) == ["{CSP}"]


def _buttons(body: str) -> list[tuple[dict[str, str], str]]:
    """Each ``button[data-copy]`` as (attributes, visible text)."""
    found = []
    for m in re.finditer(r"<button([^>]*data-copy[^>]*)>(.*?)</button>", body, re.S):
        attrs = dict(re.findall(r'([\w-]+)="([^"]*)"', m.group(1)))
        found.append((attrs, re.sub(r"<[^>]+>", "", m.group(2)).strip()))
    return found


def test_a_copy_button_keeps_its_visible_phrase_in_its_accessible_name() -> None:
    body, _ = _home()
    buttons = _buttons(body)
    assert [text for _, text in buttons] == ["Copy", "Copy prompt", "Copy"]
    for attrs, text in buttons:
        name = attrs.get("aria-label", text)
        assert name.startswith(text), (name, text)


def test_copy_results_are_announced_through_a_polite_status_region() -> None:
    body, _ = _home()
    regions = re.findall(r'<[^>]*id="copy-status"[^>]*>', body)
    assert len(regions) == 1
    assert 'role="status"' in regions[0] and 'aria-live="polite"' in regions[0]
    script = (ROOT / "site" / "src" / "scripts" / "landing.js").read_text(encoding="utf-8")
    assert "copy-status" in script


def test_the_page_is_written_as_the_root_route(tmp_path) -> None:
    docs = tmp_path / "src" / "content" / "docs"
    docs.mkdir(parents=True)
    (docs / "index.mdx").write_text("old")
    starlight.write_home(_assemble(), tmp_path, "v3")
    assert (tmp_path / "src" / "pages" / "index.astro").is_file()
    assert not (docs / "index.mdx").exists()


# --- the headings check on a built site --------------------------------------------------


def _dist(tmp_path: Path, *headings: tuple[str, str]) -> Path:
    """A built site whose ``index.html`` holds the given (tag, html) headings."""
    body = "".join(f"<{tag} id='x'>{text}</{tag}>" for tag, text in headings)
    (tmp_path / "index.html").write_text(f"<main>{body}</main>", encoding="utf-8")
    return tmp_path


BUILT = [("h2", f"Heading <em>{layout}</em>") for layout in landing.LAYOUTS]


def test_the_built_headings_are_the_sections_in_order(tmp_path) -> None:
    dist = _dist(tmp_path, ("h1", "Lint the <em>words</em>."), *BUILT)
    assert landing.check_headings(dist, _source()) == []


def test_headings_missing_or_out_of_order_are_reported(tmp_path) -> None:
    assert landing.check_headings(_dist(tmp_path, ("h1", "H"), *BUILT[1:]), _source())
    assert landing.check_headings(_dist(tmp_path, ("h1", "H"), *reversed(BUILT)), _source())


def test_a_built_page_needs_one_h1(tmp_path) -> None:
    assert landing.check_headings(_dist(tmp_path, *BUILT), _source())


def test_a_site_without_a_built_landing_page_is_reported(tmp_path) -> None:
    assert landing.check_headings(tmp_path, _source())


# --- the bundled fonts --------------------------------------------------------------------

FONTS = ROOT / "site" / "src" / "fonts"


def _font_dist(tmp_path: Path, *, licence: bool) -> Path:
    media = tmp_path / "_astro"
    media.mkdir()
    (media / "fraunces-latin.1a2b3c.woff2").write_bytes(b"wOF2")
    if licence:
        (media / "OFL.txt").write_text("SIL OPEN FONT LICENSE", encoding="utf-8")
    return tmp_path


def test_the_built_site_ships_the_font_licence_beside_the_fonts(tmp_path) -> None:
    assert landing.check_fonts(_font_dist(tmp_path, licence=True)) == []


def test_a_built_site_without_the_font_licence_is_reported(tmp_path) -> None:
    assert landing.check_fonts(_font_dist(tmp_path, licence=False))


def test_a_built_site_without_fonts_is_reported(tmp_path) -> None:
    assert landing.check_fonts(tmp_path)


def test_the_licence_file_names_the_copyright_of_each_bundled_subset() -> None:
    text = (FONTS / "OFL.txt").read_text(encoding="utf-8")
    # These are the notices the WOFF2 files carry in their name tables.
    assert "Copyright 2020 The Fraunces Project Authors (github.com/undercasetype/Fraunces)" in text
    assert "2014 - 2021 Adobe Systems Incorporated" in text
    assert "Reserved Font Name" in text and "Source" in text
    assert "Copyright 2015 The Courier Prime Project Authors" in text
    assert "Copyright 2018 The Fraunces" not in text and "Copyright 2014 The Source Serif" not in text


def test_the_astro_build_publishes_the_font_licence() -> None:
    config = (ROOT / "site" / "astro.config.mjs").read_text(encoding="utf-8")
    assert "OFL.txt" in config and "astro:build:done" in config


def test_the_fonts_stylesheet_points_at_the_published_licence() -> None:
    css = (ROOT / "site" / "src" / "styles" / "fonts.css").read_text(encoding="utf-8")
    assert "_astro/OFL.txt" in css.split("@font-face", 1)[0]


# --- the real page (release gate) --------------------------------------------------------


class _EveryPage(dict):
    """A page set that holds every path. The site build checks the real links; these
    tests check numbers and determinism."""

    def __contains__(self, path: object) -> bool:
        return True

    def __missing__(self, path: str) -> str:
        return "# Page\n"


SITE = build_site.load_site()


@pytest.fixture(scope="module")
def real() -> landing.Landing:
    return build_site.landing_page(_EveryPage(), SITE)


@pytest.mark.landing_real
def test_the_sentence_and_its_rewrite_are_the_scenario_s(real) -> None:
    scenario = scenarios.load_all()[landing.SCENARIO]
    fixed = next(s for s in scenario.steps if s.name == landing.STEP_AFTER)
    assert real.runs.before.text == scenario.files["note.md"].rstrip("\n")
    assert real.runs.after.text == fixed.write["note.md"].rstrip("\n")
    assert real.runs.before.exit == 1 and real.runs.after.exit == 0


@pytest.mark.landing_real
def test_the_counts_come_from_the_core_plugin_and_the_facts(real) -> None:
    rules, categories = landing.catalog_counts()
    lede = real.section("tune").blocks[0].text
    assert lede.startswith(f"{rules} rules in {categories} categories")
    facts = landing.load_facts()
    assert f" {len(facts['comment_languages'])} languages" in real.hero.lede


@pytest.mark.landing_real
def test_the_built_page_carries_the_plain_install_line(real) -> None:
    assert real.install == "uv tool install slopvac"
    assert "--prerelease" not in real.markdown()
