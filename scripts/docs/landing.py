"""Assemble the site's landing page from ``docs/landing.md`` and generated sections.

    uv run python scripts/docs/build_site.py --starlight site   # writes site/src/content/docs/index.md

``docs/landing.md`` holds the hand-written copy. Its ``# `` line is the headline, the
paragraph under it is the tagline, and the first list of links holds the hero actions.
Every number, rule family, finding and command on the page comes from a marker that
this module expands at build time:

- ``<!-- landing: finding -->``: the quick-start scenario, run against the checkout's
  binary, rendered from the JSON report of its failing lint step and the author's edit.
- ``<!-- landing: install -->``: the install commands for the workspace version. Only
  the PyPI wheel through uv is shown, because only the wheel has a release smoke test
  (``uvx --from <wheel> slopvac --help`` in ``wheels.yml``).
- ``<!-- landing: families -->``: rule counts per family from ``slopvac rules``. The
  catalog has no family field, so a family is the categories that share the first
  segment of their id (``ai-residue`` and ``ai-tells-register`` form ``ai``), named by
  the words their titles share.
- ``<!-- landing: exits -->``: the exit code of each lint step of the same run, with
  the meaning that ``slopvac --help`` gives that code.

A link in the copy names a page of the neutral tree (``guides/ci.md``), and the build
fails when no such page exists. The build refuses images, raw HTML and absolute URLs,
so the copy cannot add an external resource. After ``astro build``, ``check_built``
(``python scripts/docs/landing.py SITE_DIST``) reads the built ``index.html`` and stops
on a link whose ``#fragment`` is no element id of the page it reaches, so the check
uses the ids Astro rendered, not a second implementation of its slugger.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from collections.abc import Callable, Mapping
from dataclasses import dataclass
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import unquote, urlsplit

import fragments
import mdlinks
import scenarios
from mdtext import code
from mdtext import text as _text

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "docs" / "landing.md"
SCENARIO = "quick-start"

_MARKER = re.compile(r"^<!-- landing: ([a-z-]+) -->$", re.MULTILINE)
_ACTION = re.compile(r"^- \[([^\]]+)\]\((\S+)\)$")
_VERSION = re.compile(r"(\d+\.\d+\.\d+)(?:-rc\.([1-9]\d*))?")
_FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,}).*?^ {0,3}\1[ \t]*$", re.MULTILINE | re.DOTALL)
_CODE_SPAN = re.compile(r"(`+)(?!`).*?(?<!`)\1(?!`)", re.DOTALL)
_ABSOLUTE_LINK = re.compile(r"\]\((?:[a-z][a-z0-9+.-]*:|/)", re.IGNORECASE)
_EXIT_CODES = re.compile(r"^Exit codes: (.+?)\.?$", re.MULTILINE)
_EXIT_CODE = re.compile(r"(\d+) (.+)")


class LandingError(Exception):
    """The landing page cannot be built from its source and data."""


@dataclass(frozen=True)
class Landing:
    """The assembled page: hero fields and a body in neutral Markdown."""

    title: str
    tagline: str
    actions: tuple[tuple[str, str], ...]
    body: str

    def markdown(self) -> str:
        """The page as plain Markdown, the form the prose lint reads."""
        actions = "\n".join(f"- [{label}]({link})" for label, link in self.actions)
        return f"# {self.title}\n\n{self.tagline}\n\n{actions}\n\n{self.body}"


def pypi_version(cargo_version: str) -> str:
    """The PEP 440 form of a workspace version: ``3.0.0-rc.10`` becomes ``3.0.0rc10``."""
    match = _VERSION.fullmatch(cargo_version)
    if match is None:
        raise LandingError(f"workspace version {cargo_version!r} is not X.Y.Z or X.Y.Z-rc.N")
    return match[1] + (f"rc{match[2]}" if match[2] else "")


def _plural(n: int, one: str, many: str) -> str:
    return f"{n} {one if n == 1 else many}"


def _family_name(titles: list[str]) -> str:
    """The leading words that every title shares, without trailing punctuation words."""
    words = [t.split() for t in titles]
    shared = []
    for column in zip(*words):
        if len(set(column)) > 1:
            break
        shared.append(column[0])
    while shared and not any(ch.isalnum() for ch in shared[-1]):
        shared.pop()
    return " ".join(shared)


@dataclass(frozen=True)
class FamilyCounts:
    name: str
    label: str  # the category id, or the shared id prefix with ``-*``
    categories: int
    lint: int
    on_by_default: int
    judgement: int


def family_counts(rules: list[dict], categories: list[dict]) -> list[FamilyCounts]:
    """Counts per family over ``rules``: the core rules that have pages.

    A family is the categories whose ids share their first ``-`` segment. ``categories``
    is the catalog's category list; a rule whose category it lacks stops the build, so
    no rule drops out of the counts.
    """
    titles = {c["id"]: c["title"] for c in categories}
    families: dict[str, list[dict]] = {}
    for rule in rules:
        if rule["category"] not in titles:
            raise LandingError(f"category {rule['category']!r} is not in the rule catalog")
        families.setdefault(rule["category"].split("-", 1)[0], []).append(rule)
    rows = []
    for key in sorted(families):
        members = families[key]
        ids = sorted({r["category"] for r in members})
        name = _family_name([titles[i] for i in ids])
        if not name:
            raise LandingError(f"the titles of categories {ids} share no leading word")
        lint = [r for r in members if r["kind"] != "judgement"]
        rows.append(FamilyCounts(
            name=name,
            label=ids[0] if len(ids) == 1 else f"{key}-*",
            categories=len(ids),
            lint=len(lint),
            on_by_default=sum(1 for r in lint if r["effective_severity"] != "off"),
            judgement=len(members) - len(lint),
        ))
    return rows


def render_families(rules: list[dict], categories: list[dict]) -> str:
    rows = family_counts(rules, categories)
    # A list, not a table: five columns do not fit a phone screen.
    lines = [
        f"- **{r.name}** ({code(r.label)}): {_plural(r.categories, 'category', 'categories')}, "
        f"{_plural(r.lint, 'lint rule', 'lint rules')} ({r.on_by_default} on by default) "
        f"and {_plural(r.judgement, 'judgment rule', 'judgment rules')}."
        for r in rows
    ]
    total = len(rules)
    lines += [
        "",
        f"The catalog holds {total} rules. A rule that is off by default runs only when your "
        "configuration turns it on. A judgment rule produces no finding: it is a question "
        "for a reviewer, listed in the review checklist that "
        f"{code('slopvac rules --format md')} prints. "
        f"Browse them all in the [rule reference](rules/index.md).",
    ]
    return "\n".join(lines)


def render_install(cargo_version: str) -> str:
    version = pypi_version(cargo_version)
    return "\n".join([
        "Install the binary wheel from PyPI with uv:",
        "",
        "```sh",
        f"uv tool install 'slopvac=={version}'",
        "```",
        "",
        "Or run it once without installing it:",
        "",
        "```sh",
        f"uvx --from 'slopvac=={version}' slopvac lint note.md",
        "```",
    ])


def _fence(text: str, lang: str) -> list[str]:
    return scenarios._fence(text, lang)


def _lint_steps(scenario: scenarios.Scenario) -> list[int]:
    return [
        i for i, s in enumerate(scenario.steps)
        if s.argv[:1] == ("lint",) and s.parse == "json"
    ]


def _failing_and_fixed(
    scenario: scenarios.Scenario, results: list[scenarios.StepResult]
) -> tuple[int, int]:
    """The first lint step with findings that exits 1, and the first later step that
    writes a file and exits 0."""
    for i in _lint_steps(scenario):
        report = results[i].parsed
        if results[i].exit == 1 and any(d["findings"] for d in report["documents"]):
            for j in range(i + 1, len(scenario.steps)):
                if scenario.steps[j].write and results[j].exit == 0:
                    return i, j
    raise LandingError(f"scenario {scenario.id} has no failing lint step and later fix")


def render_finding(
    scenario: scenarios.Scenario,
    results: list[scenarios.StepResult],
    rule_link: Callable[[dict], str | None],
) -> str:
    failing, fixed = _failing_and_fixed(scenario, results)
    step, report = scenario.steps[failing], results[failing].parsed
    lines = []
    for name, body in scenario.files.items():
        lines += [f"A file {code(name)}:", "", *_fence(body, "markdown"), ""]
    lines += [
        "The command and the findings from its JSON report, one per line:",
        "",
        *_fence(
            scenarios._argv(step) + "\n" + "\n".join(
                f"{d['path']}:{f['line']}:{f['column']} {f['severity']} {f['rule_id']}\n"
                f"    {' '.join(f['message'].split())}"
                for d in report["documents"] for f in d["findings"]
            ),
            "text",
        ),
        "",
        f"Exit code {results[failing].exit}.",
    ]
    seen: dict[str, str] = {}
    for doc in report["documents"]:
        for finding in doc["findings"]:
            link = rule_link(finding)
            if link and finding["rule_id"] not in seen:
                seen[finding["rule_id"]] = f"[{code(finding['rule_id'])}]({link})"
    if seen:
        lines += ["", "Each finding links to its rule page: " + ", ".join(seen.values()) + "."]
    fix = scenario.steps[fixed]
    for name, body in fix.write.items():
        if re.search(r"\d", body):
            raise LandingError(
                f"the hand-written edit to {name} holds a number; every number on the page "
                "must come from the catalog or the run"
            )
        lines += ["", f"Your edit to {code(name)}, written by hand:", "", *_fence(body, "markdown")]
    passed = results[fixed].parsed["summary"]["passed"] if fix.parse == "json" else None
    tail = f"The same command then exits {results[fixed].exit}"
    if passed is not None:
        tail += f", and {code('summary.passed')} is {code(json.dumps(passed))}"
    lines += ["", tail + "."]
    return "\n".join(lines)


def _outcome(result: scenarios.StepResult) -> str:
    report = result.parsed
    if report.get("notices"):
        return ", ".join(code(n["code"]) for n in report["notices"])
    reasons = [r for d in report["documents"] for r in d["gate"]["reasons"]]
    if reasons:
        return ", ".join(code(r) for r in reasons)
    return f"{code('summary.passed')} is {code(json.dumps(report['summary']['passed']))}"


def exit_meanings(help_text: str) -> dict[int, str]:
    """The meaning of each exit code, from the ``Exit codes:`` line of ``slopvac --help``."""
    match = _EXIT_CODES.search(help_text)
    if match is None:
        raise LandingError("`slopvac --help` has no `Exit codes:` line")
    meanings = {}
    for item in match[1].split(", "):
        pair = _EXIT_CODE.fullmatch(item)
        if pair is None:
            raise LandingError(f"cannot read exit code {item!r} of `slopvac --help`")
        meanings[int(pair[1])] = pair[2]
    return meanings


def render_exits(
    scenario: scenarios.Scenario,
    results: list[scenarios.StepResult],
    meanings: Mapping[int, str],
) -> str:
    """One line per lint step: its observed exit, what that exit means and the report."""
    # A list, not a table: the report text is too wide for a table on a phone screen.
    lines = []
    for i in _lint_steps(scenario):
        step, result = scenario.steps[i], results[i]
        if result.exit not in meanings:
            raise LandingError(f"`slopvac --help` gives no meaning for exit code {result.exit}")
        lines.append(
            f"- {_text(step.name)}: exit code {result.exit}, {meanings[result.exit]}. "
            f"Report: {_outcome(result)}."
        )
    return "\n".join(lines)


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


def assemble(source: str, sections: dict[str, str], pages: Mapping[str, str]) -> Landing:
    """Split ``source`` into hero fields and body and expand its markers.

    Every marker must have a section and every section must be used once. ``pages``
    maps each neutral page path to its text, for the link and fragment checks.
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
    body = source[match.end():]
    used = _MARKER.findall(body)
    if sorted(used) != sorted(sections):
        raise LandingError(f"markers {sorted(used)} differ from sections {sorted(sections)}")
    body = _MARKER.sub(lambda m: sections[m[1]], body)
    page = Landing(title, tagline, tuple(actions), body)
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
    sections = {
        "finding": render_finding(scenario, results, rule_link),
        "install": render_install(cargo_version),
        "families": render_families(listing_rules, listing_categories),
        "exits": render_exits(scenario, results, exit_meanings(fragments.cli(binary, "--help"))),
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
