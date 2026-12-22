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
fails when no such page exists. An anchor must name a heading id that Starlight renders
for the page it links (``heading_ids``). The
build refuses images, raw HTML and absolute URLs, so the copy cannot add an external
resource.
"""

from __future__ import annotations

import json
import re
from collections.abc import Callable, Mapping
from dataclasses import dataclass
from pathlib import Path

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
_ATX = re.compile(r"^ {0,3}(#{1,6})[ \t]+(.*?)(?:[ \t]+#+)?[ \t]*$", re.MULTILINE)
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


def _rendered_text(inline: str) -> str:
    """The text content of an inline Markdown run: code spans keep their text, links
    and images their label, emphasis and HTML tags drop out, escapes resolve."""
    out = []
    pos = 0
    for span in _CODE_SPAN.finditer(inline):
        out.append(_inline_markup(inline[pos:span.start()]))
        content = span[0][len(span[1]):-len(span[1])]
        if content.startswith(" ") and content.endswith(" ") and content.strip(" "):
            content = content[1:-1]  # CommonMark strips one space from each side
        out.append(content)
        pos = span.end()
    out.append(_inline_markup(inline[pos:]))
    return "".join(out)


def _inline_markup(text: str) -> str:
    text = re.sub(r"!?\[([^\]]*)\]\([^)]*\)", r"\1", text)
    text = re.sub(r"<[^>]+>", "", text)
    text = re.sub(r"\*+|(?<!\w)_+|_+(?!\w)", "", text)
    return re.sub(r"\\([!-/:-@\[-`{-~])", r"\1", text)


def _slug(text: str, seen: dict[str, int]) -> str:
    """github-slugger, which Astro's heading-ids plugin uses: lowercase, drop every
    character that is not a letter, digit, ``_``, ``-`` or space, turn each space into
    ``-``, and suffix a repeat with ``-1``, ``-2`` and so on."""
    base = re.sub(r"[^\w\- ]", "", text.lower()).replace(" ", "-")
    slug = base
    while slug in seen:
        seen[base] += 1
        slug = f"{base}-{seen[base]}"
    seen[slug] = 0
    return slug


def heading_ids(markdown: str, *, titled: bool = False) -> set[str]:
    """The ids Starlight gives the headings of ``markdown``, in a page's body.

    With ``titled``, ``markdown`` is a neutral page whose leading ``# Title`` line moves
    into front matter: Starlight renders that title with the id ``_top`` and slugs the
    headings after it.
    """
    body = _FENCE.sub("", markdown)
    ids: set[str] = set()
    if titled:
        title = re.match(r"\A# .+\n+", body)
        body = body[title.end():] if title else body
        ids.add("_top")
    seen: dict[str, int] = {}
    for match in _ATX.finditer(body):
        ids.add(_slug(_rendered_text(match[2]), seen))
    return ids


def _check_inert(text: str) -> None:
    prose = _prose(text)
    if "![" in prose:
        raise LandingError("the landing page holds an image; it must fetch nothing")
    if re.search(r"<[A-Za-z!/?]", prose):
        raise LandingError("the landing page holds raw HTML; it must fetch nothing")
    if _ABSOLUTE_LINK.search(prose):
        raise LandingError("the landing page links by absolute URL; link a neutral page")


def _check_links(text: str, anchors: set[str], pages: Mapping[str, str]) -> None:
    for link in mdlinks.find_links(text, any_target=True):
        if link.target not in pages:
            raise LandingError(f"the landing page links {link.target}, which is no page")
        fragment = link.fragment.removeprefix("#")
        if fragment and fragment not in heading_ids(pages[link.target], titled=True):
            raise LandingError(
                f"the landing page links {link.target}#{fragment}, which is no heading id "
                "of that page"
            )
    for anchor in re.findall(r"\]\(#([^)\s]+)\)", _prose(text)):
        if anchor not in anchors:
            raise LandingError(f"the landing page links #{anchor}, which is no heading")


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
    _check_links(whole, heading_ids(body), pages)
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
