"""The landing page: its generated numbers, links and inertness, and its Starlight form.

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

SOURCE = """# Headline

Tagline text.

- [Go](#section)
- [Guide](guides/a.md)

## Section

<!-- landing: part -->

See [the guide](guides/a.md#top).
"""
PAGES = {"guides/a.md": "# A\n\nIntro.\n\n## Top\n\nText.\n"}


def _assemble(source: str = SOURCE, part: str = "Body.", pages=PAGES) -> landing.Landing:
    return landing.assemble(source, {"part": part}, pages)


# --- assembly, links and inertness ---------------------------------------------------


def test_assembly_splits_the_hero_and_expands_the_markers() -> None:
    page = _assemble()
    assert (page.title, page.tagline) == ("Headline", "Tagline text.")
    assert page.actions == (("Go", "#section"), ("Guide", "guides/a.md"))
    assert "Body." in page.body and "<!--" not in page.body


def test_a_link_to_a_missing_page_fails_the_build() -> None:
    with pytest.raises(landing.LandingError, match="guides/a.md"):
        _assemble(pages={})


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


def test_a_marker_without_a_section_fails_the_build() -> None:
    with pytest.raises(landing.LandingError, match="markers"):
        landing.assemble(SOURCE, {"part": "x", "other": "y"}, PAGES)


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


def test_the_install_commands_pin_the_pep_440_form_of_the_workspace_version() -> None:
    text = landing.render_install("3.0.0-rc.10")
    assert "uv tool install 'slopvac==3.0.0rc10'\n" in text
    assert "uvx --from 'slopvac==3.0.0rc10' slopvac lint note.md\n" in text
    assert "uv tool install 'slopvac==3.0.0'\n" in landing.render_install("3.0.0")
    with pytest.raises(landing.LandingError):
        landing.render_install("3.0")


# --- families and exits from small inputs --------------------------------------------

CATEGORIES = [
    {"id": "ai-residue", "title": "AI residue"},
    {"id": "ai-tells-x", "title": "AI tells -- x"},
    {"id": "spelling", "title": "Spelling"},
]


def _rule(category: str, kind: str, severity: str) -> dict:
    return {"category": category, "kind": kind, "effective_severity": severity}


def test_families_come_from_the_category_ids_and_titles() -> None:
    rules = [
        _rule("ai-residue", "pattern", "error"),
        _rule("ai-residue", "judgement", "suggestion"),
        _rule("ai-tells-x", "pattern", "off"),
        _rule("spelling", "vocabulary", "warning"),
    ]
    lines = landing.render_families(rules, CATEGORIES).splitlines()
    assert lines[:2] == [
        "- **AI** (`ai-*`): 2 categories, 2 lint rules (1 on by default) and 1 judgment rule.",
        "- **Spelling** (`spelling`): 1 category, 1 lint rule (1 on by default) and 0 judgment rules.",
    ]
    tail = " ".join(lines[2:])
    assert "The catalog holds 4 rules." in tail
    # A judgment rule is a reviewer's question on the checklist, not a check that runs.
    assert "review checklist" in tail and "`slopvac rules --format md`" in tail
    assert "runs in `slopvac review`" not in tail


def test_a_rule_whose_category_is_not_in_the_catalog_fails_the_build() -> None:
    with pytest.raises(landing.LandingError, match="new-thing"):
        landing.family_counts([_rule("new-thing", "pattern", "off")], CATEGORIES)


HELP = "Lint prose.\n\nExit codes: 0 pass, 1 a gate failed, 2 the run was incomplete.\n"


def _finding_run(edit: str) -> tuple[scenarios.Scenario, list[scenarios.StepResult]]:
    lint = ("lint", "note.md", "--format", "json")
    steps = (
        scenarios.Step("Lint", lint, 1, parse="json"),
        scenarios.Step("Fix", lint, 0, write={"note.md": edit}, parse="json"),
    )
    finding = {
        "line": 1, "column": 1, "severity": "error", "rule_id": "core:x.y",
        "message": "padded", "category": "x",
    }
    failed = {"documents": [{"path": "note.md", "findings": [finding]}]}
    passed = {"documents": [], "summary": {"passed": True}}
    scenario = scenarios.Scenario("s", "t", "", False, (), {"note.md": "We delve.\n"}, steps)
    return scenario, [scenarios.StepResult(1, "", failed, ()), scenarios.StepResult(0, "", passed, ())]


def test_the_hand_written_edit_shows_no_number() -> None:
    # The page's numbers come from the catalog and the run; an edit typed into the
    # fixture is shown in a code block that the number checks cannot vouch for.
    landing.render_finding(*_finding_run("The parser reads every file.\n"), lambda f: None)
    with pytest.raises(landing.LandingError, match="number"):
        landing.render_finding(*_finding_run("The parser reads 40 files per second.\n"), lambda f: None)


def test_exit_meanings_come_from_the_binary_help() -> None:
    assert landing.exit_meanings(HELP) == {0: "pass", 1: "a gate failed", 2: "the run was incomplete"}
    with pytest.raises(landing.LandingError):
        landing.exit_meanings("Lint prose.\n")


def test_the_exit_list_reports_each_observed_exit_and_drops_the_fixture_notes() -> None:
    lint = ("lint", "x.md", "--format", "json")
    steps = (
        scenarios.Step("Lint it", lint, 1, parse="json"),
        scenarios.Step("Lint a gap", lint, 2, parse="json", note="Exit 2 means more."),
    )
    scenario = scenarios.Scenario("s", "t", "", False, (), {}, steps)
    gate = {"documents": [{"gate": {"reasons": ["blocking-finding"]}}], "summary": {"passed": False}}
    gap = {"notices": [{"code": "input-unreadable"}], "documents": [], "summary": {"passed": False}}
    results = [scenarios.StepResult(1, "", gate, ()), scenarios.StepResult(2, "", gap, ())]
    assert landing.render_exits(scenario, results, landing.exit_meanings(HELP)).splitlines() == [
        "- Lint it: exit code 1, a gate failed. Report: `blocking-finding`.",
        "- Lint a gap: exit code 2, the run was incomplete. Report: `input-unreadable`.",
    ]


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


_ROW = re.compile(
    r"^- \*\*.+?\*\* \(`([a-z-]+?)(?:-\*)?`\): (\d+) (?:category|categories), (\d+) lint rules? "
    r"\((\d+) on by default\) and (\d+) judgment rules?\.$",
    re.MULTILINE,
)


@pytest.mark.landing_real
def test_every_number_on_the_page_comes_from_the_catalog_or_the_run(real) -> None:
    listing, page = real
    rules = build_site.page_rules(listing)
    # The expected counts group the listing by category prefix here, apart from landing.py.
    expected: dict[str, tuple[int, int, int, int]] = {}
    for prefix in sorted({r["category"].split("-")[0] for r in rules}):
        members = [r for r in rules if r["category"].split("-")[0] == prefix]
        judgement = sum(r["kind"] == "judgement" for r in members)
        on = sum(r["kind"] != "judgement" and r["effective_severity"] != "off" for r in members)
        cats = len({r["category"] for r in members})
        expected[prefix] = (cats, len(members) - judgement, on, judgement)
    rows = {label.split("-")[0]: tuple(map(int, cells)) for label, *cells in _ROW.findall(page.body)}
    assert rows == expected

    # Every number a reader sees outside code is a catalog count or an exit code of the
    # quick-start run. The build checked the run's exits against the fixture, so the
    # fixture's exits stand for them: one per lint step in the exit list, and the
    # failing and fixed lint steps once more in the finding section.
    scenario = scenarios.load_all()["quick-start"]
    lint_exits = [s.exit for s in scenario.steps if s.argv[:1] == ("lint",)]
    allowed = Counter(n for row in expected.values() for n in row)
    allowed.update([len(rules), *lint_exits, *lint_exits[:2]])
    prose = landing._prose(page.markdown())
    seen = Counter(int(n) for n in re.findall(r"(?<![\w.-])\d+(?!\w|\.\d)", prose))
    assert seen == allowed
