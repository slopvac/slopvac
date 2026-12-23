"""Assemble the site's landing page from ``docs/landing.md`` and generated sections.

    uv run python scripts/docs/build_site.py --starlight site   # writes site/src/content/docs/index.mdx

``docs/landing.md`` holds the hand-written copy. Its ``# `` line is the headline, the
paragraph under it is the tagline, and the first list of links holds the hero actions.
Each ``## `` heading after that opens a section. A section whose heading is a key of
``CARD_ICONS`` and the section ``READ_NEXT`` must hold only a list of items, one line
each, in the form ``- [label](page): text``: the site shows the first kind as cards in
one grid and the second as link cards. The build stops when one of them is missing or
holds anything else, so the copy and the layout cannot drift apart.

Every number, finding and command on the page comes from a marker that this module
expands at build time:

- ``<!-- landing: example -->``: one sentence and its rewrite, from the quick-start
  scenario run against the checkout's binary. The sentence is the scenario's file, its
  findings come from the JSON report of the first failing lint step, and the rewrite is
  the first later step that writes the file and exits 0 with no finding.
- ``<!-- landing: catalog -->``: one list item with the rule count of the catalog.
- ``<!-- landing: install -->``: the install command for the workspace version. Only
  the PyPI wheel through uv is shown, because only the wheel has a release smoke test
  (``uvx --from <wheel> slopvac --help`` in ``wheels.yml``).

A link in the copy names a page of the neutral tree (``guides/ci.md``), and the build
fails when no such page exists. The build refuses images, raw HTML and absolute URLs,
so the copy cannot add an external resource. After ``astro build``, ``check_built``
(``python scripts/docs/landing.py SITE_DIST``) reads the built ``index.html`` and stops
on a link whose ``#fragment`` is no element id of the page it reaches, so the check
uses the ids Astro rendered, not a second implementation of its slugger.
"""

from __future__ import annotations

import argparse
import re
import sys
from collections.abc import Callable, Mapping
from dataclasses import dataclass
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import unquote, urlsplit

import mdlinks
import scenarios
from mdtext import code

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "docs" / "landing.md"
SCENARIO = "quick-start"

# The overview sections, shown as cards in this order, with their Starlight icons.
CARD_ICONS = {"Functionality": "magnifier", "Tooling": "laptop", "Architecture": "puzzle"}
READ_NEXT = "Read next"

_MARKER = re.compile(r"^<!-- landing: ([a-z-]+) -->$", re.MULTILINE)
_ACTION = re.compile(r"^- \[([^\]]+)\]\((\S+)\)$")
_ITEM = re.compile(r"^- \[([^\]]+)\]\(([^)\s]+)\): (.+)$")
_HEADING = re.compile(r"^## (.+)$", re.MULTILINE)
_VERSION = re.compile(r"(\d+\.\d+\.\d+)(?:-rc\.([1-9]\d*))?")
_FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,}).*?^ {0,3}\1[ \t]*$", re.MULTILINE | re.DOTALL)
_CODE_SPAN = re.compile(r"(`+)(?!`).*?(?<!`)\1(?!`)", re.DOTALL)
_ABSOLUTE_LINK = re.compile(r"\]\((?:[a-z][a-z0-9+.-]*:|/)", re.IGNORECASE)


class LandingError(Exception):
    """The landing page cannot be built from its source and data."""


@dataclass(frozen=True)
class Item:
    """One line of an overview or read-next list: a linked label and its text."""

    label: str
    link: str
    text: str


@dataclass(frozen=True)
class Mark:
    """One finding of the example run: its rule, its rule page and the text it matched.

    ``start`` and ``end`` are byte offsets into the sentence, or ``None`` for a finding
    without a span, such as one about the whole sentence.
    """

    rule_id: str
    link: str | None
    text: str
    start: int | None
    end: int | None


@dataclass(frozen=True)
class Example:
    """A sentence, the findings of one lint run on it, and its rewrite that lints clean."""

    command: str
    before: str
    after: str
    marks: tuple[Mark, ...]
    exit_before: int
    exit_after: int

    def rules(self) -> list[tuple[str, str | None, list[str]]]:
        """Each rule once, in report order, with its page and the words it matched."""
        found: dict[str, tuple[str | None, list[str]]] = {}
        for mark in self.marks:
            link, words = found.setdefault(mark.rule_id, (mark.link, []))
            word = mark.text.strip()
            if word and word not in words:
                words.append(word)
        return [(rule, link, words) for rule, (link, words) in found.items()]

    def markdown(self) -> str:
        """The example as plain Markdown: the sentences stay in code, so the prose lint
        does not read the patterns as the page's own."""
        rules = []
        for rule, link, words in self.rules():
            name = f"[{code(rule)}]({link})" if link else code(rule)
            rules.append(f"- {name}: {', '.join(code(w) for w in words)}" if words else f"- {name}")
        return "\n".join([
            f"Before: {code(self.command)} exits {self.exit_before} with "
            f"{len(self.marks)} findings.",
            "",
            *scenarios._fence(self.before, "text"),
            "",
            *rules,
            "",
            f"After: the same command exits {self.exit_after} with no findings.",
            "",
            *scenarios._fence(self.after, "text"),
        ])


@dataclass(frozen=True)
class Section:
    """One ``## `` section: its heading, its Markdown body, and its list items when the
    layout shows it as cards. ``example`` is set for the section of the example marker."""

    heading: str
    body: str
    items: tuple[Item, ...] = ()
    example: Example | None = None


@dataclass(frozen=True)
class Landing:
    """The assembled page: hero fields and sections in neutral Markdown."""

    title: str
    tagline: str
    actions: tuple[tuple[str, str], ...]
    sections: tuple[Section, ...]

    def section(self, heading: str) -> Section:
        return next(s for s in self.sections if s.heading == heading)

    def markdown(self) -> str:
        """The page as plain Markdown, the form the prose lint reads."""
        actions = "\n".join(f"- [{label}]({link})" for label, link in self.actions)
        body = "\n\n".join(f"## {s.heading}\n\n{s.body}" for s in self.sections)
        return f"# {self.title}\n\n{self.tagline}\n\n{actions}\n\n{body}\n"


def pypi_version(cargo_version: str) -> str:
    """The PEP 440 form of a workspace version: ``3.0.0-rc.10`` becomes ``3.0.0rc10``."""
    match = _VERSION.fullmatch(cargo_version)
    if match is None:
        raise LandingError(f"workspace version {cargo_version!r} is not X.Y.Z or X.Y.Z-rc.N")
    return match[1] + (f"rc{match[2]}" if match[2] else "")


def render_install(cargo_version: str) -> str:
    version = pypi_version(cargo_version)
    return "\n".join([
        "Install the binary wheel from PyPI with uv:",
        "",
        "```sh",
        f"uv tool install 'slopvac=={version}'",
        "```",
    ])


def render_catalog(rules: list[dict], categories: list[dict]) -> str:
    """The catalog line of the architecture list: counts over the core rules that have
    pages. A rule whose category is not in ``categories`` stops the build."""
    known = {c["id"] for c in categories}
    for rule in rules:
        if rule["category"] not in known:
            raise LandingError(f"category {rule['category']!r} is not in the rule catalog")
    used = {r["category"] for r in rules}
    judgement = sum(1 for r in rules if r["kind"] == "judgement")
    return (
        f"- [Rule catalog](rules/index.md): {len(rules)} rules in {len(used)} categories, "
        f"shipped as data plugins; {judgement} are judgment rules for a reviewer."
    )


def _failing_and_fixed(
    scenario: scenarios.Scenario, results: list[scenarios.StepResult]
) -> tuple[int, int]:
    """The first JSON lint step that exits 1 with findings, and the first later step that
    writes a file and exits 0 with no finding."""
    for i, step in enumerate(scenario.steps):
        report = results[i].parsed
        if step.argv[:1] != ("lint",) or step.parse != "json" or results[i].exit != 1:
            continue
        if not any(d["findings"] for d in report["documents"]):
            continue
        for j in range(i + 1, len(scenario.steps)):
            later = scenario.steps[j]
            if later.write and later.parse == "json" and results[j].exit == 0:
                if any(d["findings"] for d in results[j].parsed["documents"]):
                    raise LandingError(f"the rewrite in step {later.name!r} has findings")
                return i, j
    raise LandingError(f"scenario {scenario.id} has no failing lint step and later fix")


def render_example(
    scenario: scenarios.Scenario,
    results: list[scenarios.StepResult],
    rule_link: Callable[[dict], str | None],
) -> Example:
    failing, fixed = _failing_and_fixed(scenario, results)
    report, write = results[failing].parsed, scenario.steps[fixed].write
    if len(scenario.files) != 1 or list(write) != list(scenario.files):
        raise LandingError("the example needs one file that the fix step rewrites")
    (name, before), after = next(iter(scenario.files.items())), next(iter(write.values()))
    if re.search(r"\d", after):
        raise LandingError(
            f"the hand-written rewrite of {name} holds a number; every number on the page "
            "must come from the catalog or the run"
        )
    marks = []
    for doc in report["documents"]:
        for f in doc["findings"]:
            span = f.get("span")
            marks.append(Mark(
                f["rule_id"], rule_link(f), f.get("matched_text") or "",
                span["start"] if span else None, span["end"] if span else None,
            ))
    return Example(
        command=scenarios._argv(scenario.steps[failing]).removesuffix(" --format json"),
        before=before.strip(),
        after=after.strip(),
        marks=tuple(marks),
        exit_before=results[failing].exit,
        exit_after=results[fixed].exit,
    )


def _prose(text: str) -> str:
    """``text`` without fenced blocks and code spans: the part a reader sees as prose."""
    return _CODE_SPAN.sub("", _FENCE.sub("", text))


def _check_inert(text: str) -> None:
    prose = _prose(text)
    if "![" in prose:
        raise LandingError("the landing page holds an image; it must fetch nothing")
    if re.search(r"<[A-Za-z!/?]", prose):
        raise LandingError("the landing page holds raw HTML; it must fetch nothing")
    if _ABSOLUTE_LINK.search(prose):
        raise LandingError("the landing page links by absolute URL; link a neutral page")


def _check_links(text: str, pages: Mapping[str, str]) -> None:
    """Every link names a page of the neutral tree. Fragments are checked against the
    built HTML by ``check_built``, because only Astro knows the heading ids it renders."""
    for link in mdlinks.find_links(text, any_target=True):
        if link.target not in pages:
            raise LandingError(f"the landing page links {link.target}, which is no page")


def _items(heading: str, body: str) -> tuple[Item, ...]:
    items = []
    for line in body.splitlines():
        item = _ITEM.fullmatch(line)
        if not item:
            raise LandingError(f"section {heading!r} holds a line that is no list item: {line!r}")
        items.append(Item(*item.groups()))
    if not items:
        raise LandingError(f"section {heading!r} has no items")
    return tuple(items)


def assemble(
    source: str, sections: Mapping[str, str | Example], pages: Mapping[str, str]
) -> Landing:
    """Split ``source`` into hero fields and sections and expand its markers.

    Every marker must have a section and every section must be used once; a marker
    whose value is an ``Example`` must be the whole body of its section. ``pages`` maps
    each neutral page path to its text, for the link check.
    """
    match = re.match(r"\A# (.+)\n\n(.+?)\n\n((?:- .+\n)+)\n", source)
    if not match:
        raise LandingError("docs/landing.md must open with a headline, a tagline and a link list")
    title, tagline = match[1].strip(), " ".join(match[2].split())
    actions = []
    for line in match[3].splitlines():
        action = _ACTION.fullmatch(line)
        if not action:
            raise LandingError(f"hero action is not a link: {line!r}")
        actions.append((action[1], action[2]))
    rest = source[match.end():]
    used = _MARKER.findall(rest)
    if sorted(used) != sorted(sections):
        raise LandingError(f"markers {sorted(used)} differ from sections {sorted(sections)}")
    if rest.strip() and not rest.startswith("## "):
        raise LandingError("the copy after the hero actions must start with a ## heading")
    parts = _HEADING.split(rest)[1:]
    built = []
    for heading, raw in zip(parts[::2], parts[1::2]):
        raw = raw.strip()
        example = None
        marker = _MARKER.fullmatch(raw)
        value = sections[marker[1]] if marker else None
        if isinstance(value, Example):
            example = value
            body = value.markdown()
        else:
            def expand(m: re.Match[str]) -> str:
                value = sections[m[1]]
                if isinstance(value, Example):
                    raise LandingError(f"marker {m[1]!r} must be the whole body of its section")
                return value
            body = _MARKER.sub(expand, raw)
        cards = heading in CARD_ICONS or heading == READ_NEXT
        built.append(Section(heading, body, _items(heading, body) if cards else (), example))
    headings = [s.heading for s in built]
    missing = [h for h in (*CARD_ICONS, READ_NEXT) if h not in headings]
    if missing:
        raise LandingError(f"docs/landing.md has no section {missing}")
    if len(set(headings)) != len(headings):
        raise LandingError(f"docs/landing.md repeats a heading: {headings}")
    page = Landing(title, tagline, tuple(actions), tuple(built))
    whole = page.markdown()
    _check_inert(whole)
    _check_links(whole, pages)
    return page


def build(
    pages: Mapping[str, str],
    listing_rules: list[dict],
    listing_categories: list[dict],
    cargo_version: str,
    binary: Path,
    rule_link: Callable[[dict], str | None],
    source: str | None = None,
) -> Landing:
    """The landing page from the neutral pages, the core catalog and a real run."""
    scenario = scenarios.load_all()[SCENARIO]
    results = scenarios.run_scenario(scenario, binary)
    problems = scenarios.check_scenario(scenario, results)
    if problems:
        raise LandingError("the quick-start run differs from its fixture: " + "; ".join(problems))
    sections: dict[str, str | Example] = {
        "example": render_example(scenario, results, rule_link),
        "catalog": render_catalog(listing_rules, listing_categories),
        "install": render_install(cargo_version),
    }
    text = source if source is not None else SOURCE.read_text(encoding="utf-8")
    return assemble(text, sections, pages)


class _Page(HTMLParser):
    """The element ids and the link targets of one built page."""

    def __init__(self) -> None:
        super().__init__()
        self.ids: set[str] = set()
        self.hrefs: list[str] = []

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        for name, value in attrs:
            if value is None:
                continue
            if name == "id":
                self.ids.add(value)
            elif name == "href" and tag == "a":
                self.hrefs.append(value)


def _parse_built(path: Path) -> _Page:
    page = _Page()
    page.feed(path.read_text(encoding="utf-8"))
    return page


def check_built(dist: Path, base: str = "/") -> list[str]:
    """The links of the built landing page whose fragment names no id on the page they
    reach. ``base`` is the site's base path, which the built links carry."""
    index = dist / "index.html"
    if not index.is_file():
        return [f"{index} is not built"]
    landing_page = _parse_built(index)
    prefix = "/" + base.strip("/") + "/" if base.strip("/") else "/"
    problems = []
    for href in landing_page.hrefs:
        url = urlsplit(href)
        if url.scheme or url.netloc or not url.fragment:
            continue
        path = url.path
        if path.startswith(prefix):
            path = path[len(prefix):]
        if not path:
            target, ids = index, landing_page.ids
        else:
            target = dist / path.strip("/") / "index.html" if path.endswith("/") else dist / path
            if not target.is_file():
                problems.append(f"{href}: {target} is not built")
                continue
            ids = _parse_built(target).ids
        if unquote(url.fragment) not in ids:
            problems.append(f"{href}: no element of {target.relative_to(dist)} has that id")
    return problems


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Check the fragments of the built landing page.")
    parser.add_argument("dist", type=Path, help="the built site, for example site/dist")
    parser.add_argument("--base", default="/", help="the base path the site is built for")
    args = parser.parse_args(argv)
    problems = check_built(args.dist, args.base)
    for problem in problems:
        print(f"landing page: {problem}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
