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
- ``<!-- landing: install -->``: the install command. A production build pins the
  newest wheel published on PyPI, looked up when the site is built; when the lookup
  fails, the command leaves out the pin. A preview build pins the checkout's version and
  says so, because that version may not be published yet.
- ``<!-- landing: harnesses -->``: the agent harness item, from the registry in
  ``crates/slopvac-agents/src/harness.rs``. Steering, skills and reviewer agents are each
  listed only for the harnesses that have them.
- ``<!-- landing: plugins -->``: the plugin item, with the hook kinds of ``HookKind::ALL``
  by wire name, binary extractors included.

Both lists come from ``scripts/docs/landing-facts.json``, which ``scripts/generated.py``
writes from the Rust data, so the drift check fails when the code moves and the file does
not.

A link in the copy names a page of the neutral tree (``guides/ci.md``), and the build
fails when no such page exists. The build refuses images, raw HTML and absolute URLs,
so the copy cannot add an external resource. After ``astro build``, ``check_headings``
(``python scripts/docs/landing.py SITE_DIST``) reads the built ``index.html`` and stops
unless its ``h2`` headings are the sections of the copy, in order: Starlight renders a
card title as a paragraph, so the page needs real headings. Lychee checks the fragments
of the built links (``scripts/ci/check_site_links.sh``).
"""

from __future__ import annotations

import argparse
import json
import re
import sys
import urllib.request
from collections.abc import Callable, Mapping
from dataclasses import dataclass
from html.parser import HTMLParser
from pathlib import Path

import mdlinks
import scenarios
from mdtext import code

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "docs" / "landing.md"
FACTS = ROOT / "scripts" / "docs" / "landing-facts.json"
SCENARIO = "quick-start"
PYPI_JSON = "https://pypi.org/pypi/slopvac/json"

# The overview sections, shown as cards in this order, with their Starlight icons.
CARD_ICONS = {"Functionality": "magnifier", "Tooling": "laptop", "Architecture": "puzzle"}
READ_NEXT = "Read next"

_MARKER = re.compile(r"^<!-- landing: ([a-z-]+) -->$", re.MULTILINE)
_ACTION = re.compile(r"^- \[([^\]]+)\]\((\S+)\)$")
_ITEM = re.compile(r"^- \[([^\]]+)\]\(([^)\s]+)\): (.+)$")
_HEADING = re.compile(r"^## (.+)$", re.MULTILINE)
_VERSION = re.compile(r"(\d+\.\d+\.\d+)(?:-rc\.([1-9]\d*))?")
_PEP440 = re.compile(r"(\d+)\.(\d+)\.(\d+)(?:rc([1-9]\d*))?")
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


def _pep440_key(version: str) -> tuple[int, int, int, int, int] | None:
    """A sort key for ``X.Y.Z`` and ``X.Y.ZrcN``, a release after its candidates; ``None``
    for any other form, which the install line never pins."""
    match = _PEP440.fullmatch(version)
    if match is None:
        return None
    major, minor, patch, rc = match.groups()
    return int(major), int(minor), int(patch), 1 if rc is None else 0, int(rc or 0)


def newest_wheel(releases: Mapping[str, list[dict]]) -> str | None:
    """The newest version of PyPI's ``releases`` table that has a wheel that is not yanked."""
    best: tuple[tuple[int, int, int, int, int], str] | None = None
    for version, files in releases.items():
        key = _pep440_key(version)
        if key is None or (best is not None and key <= best[0]):
            continue
        if any(f.get("packagetype") == "bdist_wheel" and not f.get("yanked") for f in files):
            best = key, version
    return best[1] if best else None


def _fetch_pypi() -> object:
    with urllib.request.urlopen(PYPI_JSON, timeout=20) as response:
        return json.load(response)


def published_version(fetch: Callable[[], object] = _fetch_pypi) -> str | None:
    """The newest wheel version on PyPI, or ``None`` when the lookup fails in any way.

    The install line is then built without a pin. A lookup that fails closed cannot
    advertise a wheel that is not there."""
    try:
        data = fetch()
        releases = data["releases"] if isinstance(data, dict) else None
        return newest_wheel(releases) if isinstance(releases, dict) else None
    except (OSError, ValueError, KeyError, TypeError, AttributeError):
        return None


def render_install(version: str | None, preview: bool = False) -> str:
    """The install command. ``version`` is in PEP 440 form: the published version, or for a
    preview build the checkout's (``pypi_version`` converts it). ``None`` leaves out the pin."""
    if version is None:
        lines = ["uv tool install --prerelease allow slopvac"]
        intro = "Install the newest binary wheel from PyPI with uv:"
    else:
        lines = [f"uv tool install 'slopvac=={version}'"]
        intro = "Install the binary wheel from PyPI with uv:"
    note = (
        [
            "",
            "This is a preview build. It names the checkout's version, which may not be "
            "published yet.",
        ]
        if preview
        else []
    )
    return "\n".join([intro, "", "```sh", *lines, "```", *note])


def load_facts(path: Path = FACTS) -> dict:
    """The generated facts file: hook kinds by wire name and the agent harnesses."""
    try:
        facts = json.loads(path.read_text(encoding="utf-8"))
        if not (facts["hook_kinds"] and facts["harnesses"]):
            raise KeyError("empty")
    except (OSError, ValueError, KeyError) as err:
        raise LandingError(f"{path.name} is missing or malformed ({err}); run scripts/generated.py") from err
    return facts


def _join(words: list[str]) -> str:
    return words[0] if len(words) == 1 else ", ".join(words[:-1]) + " and " + words[-1]


def render_harnesses(harnesses: list[dict]) -> str:
    """The agent harness item: each support the registry has, with the harnesses that have
    it. Supports held by the same harnesses share one clause."""
    clauses: list[tuple[list[str], list[str]]] = []
    for label, key in (("steering", "steering"), ("skills", "skills"), ("reviewer agents", "agents")):
        names = [code(h["name"]) for h in harnesses if h[key]]
        if not names:
            continue
        if clauses and clauses[-1][1] == names:
            clauses[-1][0].append(label)
        else:
            clauses.append(([label], names))
    text = "; ".join(f"{_join(labels)} for {_join(names)}" for labels, names in clauses)
    return f"- [Agent harnesses](guides/agent-setup.md): {text}."


def render_plugins(hook_kinds: list[str]) -> str:
    """The plugin item, with every hook kind by its wire name."""
    kinds = _join([code(k) for k in hook_kinds])
    return (
        "- [Plugins](plugins/protocol.md): data plugins add rules, and code plugins add "
        f"hooks of these kinds: {kinds}."
    )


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
    before, after = next(iter(scenario.files.values())), next(iter(write.values()))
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
    built HTML by lychee, because only Astro knows the heading ids it renders."""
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
    install_version: str | None,
    preview: bool,
    facts: Mapping[str, list],
    binary: Path,
    rule_link: Callable[[dict], str | None],
    source: str | None = None,
) -> Landing:
    """The landing page from the neutral pages, the core catalog, the generated facts and
    a real run. ``install_version`` and ``preview`` set the install line."""
    scenario = scenarios.load_all()[SCENARIO]
    results = scenarios.run_scenario(scenario, binary)
    problems = scenarios.check_scenario(scenario, results)
    if problems:
        raise LandingError("the quick-start run differs from its fixture: " + "; ".join(problems))
    sections: dict[str, str | Example] = {
        "example": render_example(scenario, results, rule_link),
        "catalog": render_catalog(listing_rules, listing_categories),
        "install": render_install(install_version, preview),
        "harnesses": render_harnesses(facts["harnesses"]),
        "plugins": render_plugins(facts["hook_kinds"]),
    }
    text = source if source is not None else SOURCE.read_text(encoding="utf-8")
    return assemble(text, sections, pages)


class _Headings(HTMLParser):
    """The text of each ``h1`` and ``h2`` of a built page, in document order."""

    def __init__(self) -> None:
        super().__init__()
        self.found: list[tuple[str, str]] = []
        self._open: str | None = None

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        if tag in ("h1", "h2"):
            self._open = tag
            self.found.append((tag, ""))

    def handle_endtag(self, tag: str) -> None:
        if tag == self._open:
            self._open = None

    def handle_data(self, data: str) -> None:
        if self._open and data.strip():
            tag, text = self.found[-1]
            self.found[-1] = (tag, (text + " " + data.strip()).strip())


def check_headings(dist: Path, source: str | None = None) -> list[str]:
    """Problems with the headings of the built landing page: its ``h2`` headings must be
    the ``## `` sections of the copy, in order, and it must hold one ``h1``."""
    index = dist / "index.html"
    if not index.is_file():
        return [f"{index} is not built"]
    text = source if source is not None else SOURCE.read_text(encoding="utf-8")
    expected = [h.strip() for h in _HEADING.findall(text)]
    parser = _Headings()
    parser.feed(index.read_text(encoding="utf-8"))
    found = parser.found
    problems = []
    if sum(tag == "h1" for tag, _ in found) != 1:
        problems.append("the built page must hold exactly one h1")
    built = [t for tag, t in found if tag == "h2"]
    if built != expected:
        problems.append(f"the built h2 headings {built} differ from the sections {expected}")
    return problems


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Check the headings of the built landing page.")
    parser.add_argument("dist", type=Path, help="the built site, for example site/dist")
    args = parser.parse_args(argv)
    problems = check_headings(args.dist)
    for problem in problems:
        print(f"landing page: {problem}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
