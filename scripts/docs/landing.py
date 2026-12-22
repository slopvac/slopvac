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
- ``<!-- landing: families -->``: rule counts per family from ``slopvac rules``.
- ``<!-- landing: exits -->``: the exit code of each lint step of the same run.

A link in the copy names a page of the neutral tree (``guides/ci.md``), and the build
fails when no such page exists. An anchor link must name a heading of the page. The
build refuses images, raw HTML and absolute URLs, so the copy cannot add an external
resource.
"""

from __future__ import annotations

import json
import re
from collections.abc import Callable, Collection, Container
from dataclasses import dataclass
from pathlib import Path

import mdlinks
import scenarios
from mdtext import code
from mdtext import text as _text

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "docs" / "landing.md"
SCENARIO = "quick-start"

_MARKER = re.compile(r"^<!-- landing: ([a-z-]+) -->$", re.MULTILINE)
_ACTION = re.compile(r"^- \[([^\]]+)\]\((\S+)\)$")
_HEADING = re.compile(r"^#{2,6} (.+)$", re.MULTILINE)
_VERSION = re.compile(r"(\d+\.\d+\.\d+)(?:-rc\.([1-9]\d*))?")
_FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,}).*?^ {0,3}\1[ \t]*$", re.MULTILINE | re.DOTALL)
_CODE_SPAN = re.compile(r"(`+)(?!`).*?(?<!`)\1(?!`)", re.DOTALL)
_ABSOLUTE_LINK = re.compile(r"\]\((?:[a-z][a-z0-9+.-]*:|/)", re.IGNORECASE)

# Rule families by category id. Order is the table order. A category that no family
# claims stops the build, so a new category cannot drop out of the counts.
FAMILIES: tuple[tuple[str, tuple[str, ...]], ...] = (
    ("AI writing patterns", ("ai-",)),
    ("Prose quality", ("prose-", "orwell", "spelling")),
    ("Documentation", ("docs-", "diagram", "terms")),
    ("Simplified Technical English", ("ste-",)),
)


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


def family_of(category: str) -> str:
    for name, prefixes in FAMILIES:
        if any(category == p or (p.endswith("-") and category.startswith(p)) for p in prefixes):
            return name
    raise LandingError(f"category {category!r} belongs to no landing-page rule family")


@dataclass(frozen=True)
class FamilyCounts:
    name: str
    categories: int
    lint: int
    on_by_default: int
    judgement: int


def family_counts(rules: list[dict]) -> list[FamilyCounts]:
    """Counts per family over ``rules``: the core rules that have pages."""
    rows = []
    for name, _ in FAMILIES:
        members = [r for r in rules if family_of(r["category"]) == name]
        lint = [r for r in members if r["kind"] != "judgement"]
        rows.append(FamilyCounts(
            name=name,
            categories=len({r["category"] for r in members}),
            lint=len(lint),
            on_by_default=sum(1 for r in lint if r["effective_severity"] != "off"),
            judgement=len(members) - len(lint),
        ))
    return rows


def render_families(rules: list[dict]) -> str:
    rows = family_counts(rules)
    # A list, not a table: five columns do not fit a phone screen.
    lines = [
        f"- **{r.name}**: {r.categories} categories, {r.lint} lint rules "
        f"({r.on_by_default} on by default) and {r.judgement} judgment rules."
        for r in rows
    ]
    total = len(rules)
    lines += [
        "",
        f"The catalog holds {total} rules. A rule that is off by default runs only when your "
        "configuration turns it on. A judgment rule runs in `slopvac review`. "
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


def render_exits(scenario: scenarios.Scenario, results: list[scenarios.StepResult]) -> str:
    # A list, not a table: the report text is too wide for a table on a phone screen.
    lines = []
    for i in _lint_steps(scenario):
        step, result = scenario.steps[i], results[i]
        lines.append(f"- {_text(step.name)}: exit code {result.exit}. Report: {_outcome(result)}.")
    notes = [_text(scenario.steps[i].note) for i in _lint_steps(scenario) if scenario.steps[i].note]
    return "\n".join(lines + (["", " ".join(notes)] if notes else []))


def _prose(text: str) -> str:
    """``text`` without fenced blocks and code spans: the part a reader sees as prose."""
    return _CODE_SPAN.sub("", _FENCE.sub("", text))


def _slug(heading: str) -> str:
    return re.sub(r"[^a-z0-9 -]", "", _prose(heading).lower()).strip().replace(" ", "-")


def _check_inert(text: str) -> None:
    prose = _prose(text)
    if "![" in prose:
        raise LandingError("the landing page holds an image; it must fetch nothing")
    if re.search(r"<[A-Za-z!/?]", prose):
        raise LandingError("the landing page holds raw HTML; it must fetch nothing")
    if _ABSOLUTE_LINK.search(prose):
        raise LandingError("the landing page links by absolute URL; link a neutral page")


def _check_links(text: str, anchors: Collection[str], pages: Container[str]) -> None:
    for link in mdlinks.find_links(text, any_target=True):
        if link.target not in pages:
            raise LandingError(f"the landing page links {link.target}, which is no page")
    for anchor in re.findall(r"\]\(#([^)\s]+)\)", _prose(text)):
        if anchor not in anchors:
            raise LandingError(f"the landing page links #{anchor}, which is no heading")


def assemble(source: str, sections: dict[str, str], pages: Container[str]) -> Landing:
    """Split ``source`` into hero fields and body and expand its markers.

    Every marker must have a section and every section must be used once.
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
    _check_links(whole, {_slug(h) for h in _HEADING.findall(_FENCE.sub("", body))}, pages)
    return page


def build(
    pages: Container[str],
    listing_rules: list[dict],
    cargo_version: str,
    binary: Path,
    rule_link: Callable[[dict], str | None],
    source: str | None = None,
) -> Landing:
    """The landing page from the neutral page set, the core rules and a real run."""
    scenario = scenarios.load_all()[SCENARIO]
    results = scenarios.run_scenario(scenario, binary)
    problems = scenarios.check_scenario(scenario, results)
    if problems:
        raise LandingError("the quick-start run differs from its fixture: " + "; ".join(problems))
    sections = {
        "finding": render_finding(scenario, results, rule_link),
        "install": render_install(cargo_version),
        "families": render_families(listing_rules),
        "exits": render_exits(scenario, results),
    }
    text = source if source is not None else SOURCE.read_text(encoding="utf-8")
    return assemble(text, sections, pages)
