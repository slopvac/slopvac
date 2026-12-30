"""Assemble the site's landing page from ``docs/landing.md``, the catalog, the code and a run.

    uv run python scripts/docs/build_site.py --starlight site   # writes site/src/pages/index.astro

``docs/landing.md`` holds the hand-written copy. Its ``# `` line is the headline. Under it
come the lede, a list of two hero links, the agent's prompt as a block quote and the caption
of the rewrite. Each ``## `` heading after that opens a section whose first line names its
layout, ``<!-- landing: <layout> -->``, and the sections must come in the order of
``LAYOUTS``. A ``<!-- landing: footer -->`` line opens the footer. Each layout reads a fixed
shape of blocks (paragraphs, one-line list items, ``### `` headings, block quotes and fences)
and the build stops when a block is missing or left over, so the copy and the layout cannot
drift apart. ``starlight.home_page`` renders the result.

No number, finding or format list on the page is typed by hand:

- ``{{name}}`` placeholders in the copy expand to counts and lists: the comment languages,
  the harnesses, the reviewer harnesses, the rules and categories that ``slopvac rules --format json`` lists,
  the report formats, the code-plugin hook kinds, the agent-setup URL and the licence. An unknown or
  unused placeholder stops the build.
- The sentence, its findings, score and exit codes, the house-style files and findings and
  the plugin transcript come from the ``landing`` scenario, run against the checkout's
  binary when the site is built.
- The format columns, the harness names and the hook kinds come from
  ``scripts/docs/landing-facts.json``, which ``scripts/generated.py`` writes from the Rust
  registries. The tables below give each registry id its words on the page; an id without
  words, or words for an id the registry lacks, stops the build.
- The install line is ``INSTALL_COMMAND``, ``uv tool install slopvac``. It names no version
  and never allows pre-releases: the site goes live with 3.0.0, so the docs describe 3.0 as
  shipped.

A link in the copy names a page of the neutral tree (``guides/ci.md``), an API reference
the site build adds (``API_ROUTES``) or one of the ``EXTERNAL`` addresses; the build fails
on any other link, an image or raw HTML. After ``astro build``, ``check_headings``
(``python scripts/docs/landing.py SITE_DIST``) reads the built ``index.html`` and stops
unless it holds one ``h1`` and its ``h2`` headings are the sections of the copy, in order.
Lychee checks the built links (``scripts/ci/check_site_links.sh``).
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
import tempfile
import tomllib
from collections.abc import Mapping
from dataclasses import dataclass
from html.parser import HTMLParser
from pathlib import Path

import mdlinks
import scenarios
from mdtext import code

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "docs" / "landing.md"
FACTS = ROOT / "scripts" / "docs" / "landing-facts.json"
CARGO = ROOT / "Cargo.toml"
SCENARIO = "landing"

# The sections in page order, by the layout their first line names.
LAYOUTS = ("inputs", "agents", "runs", "tune", "plugins", "next")

# The steps of the `landing` scenario that the page shows.
STEP_BEFORE = "Lint the note"
STEP_AFTER = "Fix the note and lint again"
STEP_HOUSE = "Lint with the house style"
STEPS_PLUGIN = ("Scaffold a data plugin", "Validate the plugin", "Test the plugin")
# The house-style files in the order the page shows them.
HOUSE_FILES = ("slopvac.toml", ".slopvac/terms.toml", ".slopvac/banned.toml")
# The house-style findings the page shows: the blocklist and the terms file. The copy says
# the list is trimmed to them.
HOUSE_RULES = ("core:ste-words.word-outside-controlled-vocabulary", "core:terms.casing")

# Link targets the copy may use that are not pages of the neutral tree.
API_ROUTES = frozenset({"api/slopvac_plugin/", "api/python/"})
EXTERNAL = frozenset({
    "https://github.com/slopvac/slopvac",
    "https://github.com/slopvac/slopvac/tree/main/packages/slopvac-plugin-ts",
})

# The header links of the landing page: label and neutral link target.
NAV = (
    ("Docs", "index.md"),
    ("Rules", "rules/index.md"),
    ("Commands", "cli/index.md"),
    ("Source", "https://github.com/slopvac/slopvac"),
)

# The words for each registry id. Each table must cover its registry exactly.
DOCUMENTS = (
    ("Markdown and MDX", "", (".md", ".markdown", ".mdx")),
    ("HTML", "", (".html",)),
    ("reStructuredText", "", (".rst",)),
    ("Plain text and standard input", "", (".txt",)),
)
# Formats a plugin adds: shown when the registry has the hook kind.
EXTRACTED = ("AsciiDoc and more", "through an extractor plugin", "extractor")
OFFICE = (
    ("Word", ("docx", "docm", "dotx", "dotm")),
    ("PowerPoint and Excel", (
        "pptx", "pptm", "ppsx", "ppsm", "potx", "potm", "xlsx", "xlsm", "xltx", "xltm",
    )),
    ("OpenDocument text, slides and sheets", ("odt", "odp", "ods")),
    ("draw.io, Excalidraw and PlantUML diagrams", ("drawio-png", "excalidraw-png", "plantuml-png")),
)
# The languages the page names, by discovery name; the rest are counted, not named.
NAMED_LANGUAGES = {
    "python": "Python", "typescript": "TypeScript", "rust": "Rust", "go": "Go", "java": "Java",
    "c": "C", "cpp": "C++", "csharp": "C#", "ruby": "Ruby", "php": "PHP", "swift": "Swift",
    "kotlin": "Kotlin", "shell": "shell",
}
TOML_LANGUAGE = "toml"
# Every comment language of the registry, by discovery name. The page counts them, so a new
# language must be added here, and a removed one dropped, on purpose.
KNOWN_LANGUAGES = (
    "c", "clojure", "cpp", "csharp", "css", "dart", "elixir", "fsharp", "go", "haskell", "java",
    "javascript", "julia", "kotlin", "less", "lua", "perl", "php", "powershell", "proto",
    "python", "r", "ruby", "rust", "scala", "scss", "shell", "swift", "toml", "typescript",
)
FILE_NAMES = {"gemfile": "Gemfile", "rakefile": "Rakefile", "brewfile": "Brewfile",
              "sconstruct": "SConstruct"}
# The harnesses by registry name. `agents` is the generic one: any agent that reads AGENTS.md.
HARNESS_NAMES = {"claude": "Claude Code", "codex": "Codex", "opencode": "OpenCode",
                 "kiro": "Kiro", "omp": "omp", "pi": "pi"}
GENERIC_HARNESS = "agents"
# The code-plugin hook kinds by wire name; `None` marks a kind the page names elsewhere
# (binary extractors are extractors, recipes have their own line).
HOOK_WORDS = {
    "extractor": "extractors for new formats", "reporter": "reporters", "fixer": "fixers",
    "scorer": "scorers", "tagger": "taggers", "provider": "the review model provider",
    "binary-extractor": None, "recipe": None,
}

_MARKER = re.compile(r"^<!-- landing: ([a-z-]+) -->$")
_PLACEHOLDER = re.compile(r"\{\{([a-z_]+)\}\}")
_HEADING = re.compile(r"^## (.+)$", re.MULTILINE)
_FOOTER = "<!-- landing: footer -->"
# `docs/landing.md` is linted as Markdown (the `markdownlint` step of the Fast checks job). Two
# rules reject copy that is approved as written: MD026 flags the full stop that ends the
# headline and a section heading, and MD051 flags `(#agents)`, an anchor that Astro adds to
# the built page and that the source does not hold. Each line carries a trailing
# `markdownlint-disable-line` comment for its one rule; the build removes it before it parses.
_LINT_WAIVER = re.compile(r"[ \t]*<!-- markdownlint-disable-line MD\d{3} -->")
_FENCE_OPEN = re.compile(r"^(`{3,})([a-z]*)$")
_ORDERED = re.compile(r"^\d+\. (.+)$")
_LINK_ITEM = re.compile(r"^\[([^\]]+)\]\(([^)\s]+)\)$")
_LABELLED = re.compile(r"^(.+?): (.+)$")
_FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,}).*?^ {0,3}\1[ \t]*$", re.MULTILINE | re.DOTALL)
_CODE_SPAN = re.compile(r"(`+)(?!`).*?(?<!`)\1(?!`)", re.DOTALL)
_ABSOLUTE_LINK = re.compile(r"\]\(((?:[a-z][a-z0-9+.-]*:|/)[^)\s]*)\)", re.IGNORECASE)


class LandingError(Exception):
    """The landing page cannot be built from its source and data."""


# --- copy ------------------------------------------------------------------------------


@dataclass(frozen=True)
class Block:
    """One block of copy: ``p``, ``ul``, ``ol``, ``quote``, ``code`` or ``h3``. ``text`` is
    the inline Markdown of a paragraph, quote or heading, or the body of a fence."""

    kind: str
    text: str = ""
    items: tuple[str, ...] = ()
    lang: str = ""


def parse_blocks(body: str) -> list[Block]:
    """The blocks of ``body``. A list item and a quote line each hold one line."""
    lines, blocks, i = body.split("\n"), [], 0
    while i < len(lines):
        line = lines[i]
        if not line.strip():
            i += 1
            continue
        if fence := _FENCE_OPEN.match(line):
            end = next((j for j in range(i + 1, len(lines)) if lines[j] == fence[1]), None)
            if end is None:
                raise LandingError(f"a fence opened by {line!r} is not closed")
            blocks.append(Block("code", "\n".join(lines[i + 1:end]), lang=fence[2]))
            i = end + 1
            continue
        if line.startswith("### "):
            blocks.append(Block("h3", line[4:].strip()))
            i += 1
            continue
        group = []
        while i < len(lines) and lines[i].strip() and not _FENCE_OPEN.match(lines[i]):
            group.append(lines[i])
            i += 1
        ordered = [m for g in group if (m := _ORDERED.match(g))]
        if all(g.startswith("- ") for g in group):
            blocks.append(Block("ul", items=tuple(g[2:] for g in group)))
        elif len(ordered) == len(group):
            blocks.append(Block("ol", items=tuple(m[1] for m in ordered)))
        elif all(g.startswith("> ") for g in group):
            blocks.append(Block("quote", " ".join(g[2:] for g in group)))
        elif ordered or any(g.startswith(("- ", "> ", "### ")) for g in group):
            raise LandingError(f"a block mixes lists, quotes and text: {group!r}")
        else:
            blocks.append(Block("p", " ".join(g.strip() for g in group)))
    return blocks


class Shape:
    """Takes the blocks of one section in order; a missing or extra block stops the build."""

    def __init__(self, where: str, blocks: list[Block]) -> None:
        self.where, self.blocks = where, list(blocks)

    def take(self, kind: str, text: str | None = None) -> Block:
        if not self.blocks or self.blocks[0].kind != kind:
            got = self.blocks[0].kind if self.blocks else "nothing"
            raise LandingError(f"{self.where}: expected a {kind} block, found {got}")
        if text is not None and self.blocks[0].text != text:
            raise LandingError(f"{self.where}: expected the heading {text!r}")
        return self.blocks.pop(0)

    def done(self) -> None:
        if self.blocks:
            raise LandingError(f"{self.where}: unexpected {self.blocks[0].kind} block")


def labelled(where: str, items: tuple[str, ...]) -> tuple[tuple[str, str], ...]:
    """``label: text`` list items as pairs."""
    out = []
    for item in items:
        match = _LABELLED.fullmatch(item)
        if not match:
            raise LandingError(f"{where}: {item!r} is not a 'label: text' item")
        out.append((match[1], match[2]))
    return tuple(out)


def link_items(where: str, items: tuple[str, ...]) -> tuple[tuple[str, str], ...]:
    """``[label](target)`` list items as pairs."""
    out = []
    for item in items:
        match = _LINK_ITEM.fullmatch(item)
        if not match:
            raise LandingError(f"{where}: {item!r} is not a link item")
        out.append((match[1], match[2]))
    return tuple(out)


# --- runs ------------------------------------------------------------------------------


@dataclass(frozen=True)
class Finding:
    """One finding of a run: its severity, rule, message and the byte span it matched.

    ``start`` and ``end`` are byte offsets into the text, or ``None`` for a finding
    without a span."""

    severity: str
    rule_id: str
    message: str
    start: int | None
    end: int | None

    def hint(self) -> str:
        """The message as ``label: advice`` when the rule gives advice after ``--``."""
        head, sep, advice = self.message.partition(" -- ")
        return f"{head.partition(': ')[0]}: {advice}" if sep else self.message


@dataclass(frozen=True)
class Run:
    """One JSON lint run of one file: the command, the text, its exit and its findings."""

    command: str
    file: str
    text: str
    exit: int
    findings: tuple[Finding, ...]
    score: float
    passed: bool

    def status(self) -> str:
        count = len(self.findings)
        return (f"exit {self.exit} · {count} finding{'' if count == 1 else 's'} · "
                f"score {self.score:.1f}")


@dataclass(frozen=True)
class Transcript:
    """Commands and their standard output, in order."""

    steps: tuple[tuple[str, str], ...]


def _run(step: scenarios.Step, result: scenarios.StepResult, file: str, text: str) -> Run:
    report = result.parsed
    docs = [d for d in report["documents"] if d["path"] == file]
    if len(docs) != 1:
        raise LandingError(f"step {step.name!r} reports no document {file}")
    findings = tuple(
        Finding(f["severity"], f["rule_id"], f["message"],
                f["span"]["start"] if f.get("span") else None,
                f["span"]["end"] if f.get("span") else None)
        for f in docs[0]["findings"]
    )
    return Run(
        command=scenarios._argv(step).removesuffix(" --format json"), file=file,
        text=text.rstrip("\n"), exit=result.exit, findings=findings,
        score=float(report["summary"]["score"]), passed=bool(report["summary"]["passed"]),
    )


@dataclass(frozen=True)
class Runs:
    """What the page shows of the ``landing`` scenario."""

    before: Run
    after: Run
    house: Run
    house_files: tuple[tuple[str, str], ...]
    plugin: Transcript


def _file_at(scenario: scenarios.Scenario, upto: int, name: str) -> str:
    """The text of ``name`` as the steps before ``upto`` and ``upto`` itself leave it."""
    text = scenario.files.get(name)
    for step in scenario.steps[:upto + 1]:
        text = step.write.get(name, text)
    if text is None:
        raise LandingError(f"the scenario never writes {name}")
    return text


def read_runs(scenario: scenarios.Scenario, results: list[scenarios.StepResult]) -> Runs:
    """The page's runs from the scenario's results, found by step name."""
    index = {s.name: n for n, s in enumerate(scenario.steps)}
    missing = [n for n in (STEP_BEFORE, STEP_AFTER, STEP_HOUSE, *STEPS_PLUGIN) if n not in index]
    if missing:
        raise LandingError(f"scenario {scenario.id} has no step {missing}")
    if len(scenario.files) != 1:
        raise LandingError(f"scenario {scenario.id} must start from one file")
    file = next(iter(scenario.files))

    def run(name: str) -> Run:
        n = index[name]
        return _run(scenario.steps[n], results[n], file, _file_at(scenario, n, file))

    before, after, house = run(STEP_BEFORE), run(STEP_AFTER), run(STEP_HOUSE)
    if before.exit != 1 or not before.findings or before.passed:
        raise LandingError("the sentence before the rewrite must fail with findings")
    if any(f.start is None for f in before.findings):
        raise LandingError("every finding on the sentence needs a span to mark")
    if after.exit != 0 or after.findings or not after.passed:
        raise LandingError("the rewrite must pass with no finding")
    shown = tuple(f for f in house.findings if f.rule_id in HOUSE_RULES)
    if sorted({f.rule_id for f in shown}) != sorted(HOUSE_RULES):
        raise LandingError(f"the house-style run lacks a finding of {HOUSE_RULES}")
    house = Run(house.command, house.file, house.text, house.exit, shown, house.score,
                house.passed)
    n = index[STEP_HOUSE]
    files = tuple((name, _file_at(scenario, n, name).strip()) for name in HOUSE_FILES)
    plugin = Transcript(tuple(
        (scenarios._argv(scenario.steps[index[name]]),
         results[index[name]].stdout.rstrip("\n"))
        for name in STEPS_PLUGIN
    ))
    return Runs(before, after, house, files, plugin)


# --- facts -----------------------------------------------------------------------------


def load_facts(path: Path = FACTS) -> dict:
    """The generated facts file: the registries the page lists."""
    keys = ("hook_kinds", "harnesses", "comment_languages", "source_file_names",
            "prose_suffixes", "binary_formats", "report_formats")
    try:
        facts = json.loads(path.read_text(encoding="utf-8"))
        if not all(facts[k] for k in keys):
            raise KeyError("empty")
    except (OSError, ValueError, KeyError) as err:
        raise LandingError(f"{path.name} is missing or malformed ({err}); run scripts/generated.py") from err
    return facts


def _join(words: list[str], last: str = "and") -> str:
    return words[0] if len(words) == 1 else ", ".join(words[:-1]) + f" {last} " + words[-1]


def _covers(what: str, table: list[str], registry: list[str]) -> None:
    """Every registry id has words on the page once, and no words name a missing id."""
    if sorted(table) != sorted(set(table)):
        raise LandingError(f"the {what} table names an id twice")
    extra, missing = set(table) - set(registry), set(registry) - set(table)
    if extra or missing:
        raise LandingError(
            f"the {what} on the landing page differ from the registry: "
            f"not in the code {sorted(extra)}, not on the page {sorted(missing)}"
        )


@dataclass(frozen=True)
class Column:
    """One column of the formats section: a heading and ``(label, detail)`` items."""

    heading: str
    items: tuple[tuple[str, str], ...]


def input_columns(facts: Mapping[str, list]) -> tuple[Column, ...]:
    """The three columns of the formats section, each item checked against a registry."""
    _covers("prose suffixes", [s for *_, ids in DOCUMENTS for s in ids], facts["prose_suffixes"])
    _covers("binary formats", [f for _, ids in OFFICE for f in ids], facts["binary_formats"])
    _covers("extensionless names", list(FILE_NAMES), facts["source_file_names"])
    languages = facts["comment_languages"]
    _covers("comment languages", list(KNOWN_LANGUAGES), languages)
    named = [n for n in NAMED_LANGUAGES if n not in KNOWN_LANGUAGES]
    if named or TOML_LANGUAGE not in KNOWN_LANGUAGES:
        raise LandingError(f"the landing page names languages the code lacks: {named}")
    documents = [(label, detail) for label, detail, _ in DOCUMENTS]
    if EXTRACTED[2] in facts["hook_kinds"]:
        documents.append(EXTRACTED[:2])
    source = (
        (f"{len(languages)} languages", ", ".join(NAMED_LANGUAGES.values()) + " and more"),
        ("TOML comments", ""),
        ("Extensionless files", ", ".join(FILE_NAMES.values())),
    )
    return (
        Column("Documents", tuple(documents)),
        Column("Source comments", source),
        Column("Office and diagrams", tuple((label, "") for label, _ in OFFICE)),
    )


def harness_words(harnesses: list[dict]) -> tuple[str, str]:
    """The named harnesses and the ones with a reviewer agent, in the words of the page.

    The copy says every harness gets steering and the skill, so a harness without either
    stops the build, as does a harness without a name on the page."""
    names = [h["name"] for h in harnesses]
    _covers("harnesses", [*HARNESS_NAMES, GENERIC_HARNESS], names)
    if not all(h["steering"] and h["skills"] for h in harnesses):
        raise LandingError("a harness lacks steering or the skill the landing page claims")
    reviewers = [HARNESS_NAMES[h["name"]] for h in harnesses if h["agents"]]
    if not reviewers:
        raise LandingError("no harness has a reviewer agent; the landing page claims one")
    ordered = [HARNESS_NAMES[n] for n in HARNESS_NAMES]
    reviewers = [n for n in ordered if n in reviewers]
    return ", ".join(ordered), _join(reviewers, "or")


def hook_words(hook_kinds: list[str]) -> str:
    """The code-plugin hook kinds, in the words of the page."""
    unknown = [k for k in hook_kinds if k not in HOOK_WORDS]
    if unknown:
        raise LandingError(f"hook kinds {unknown} have no words on the landing page")
    return _join([w for k, w in HOOK_WORDS.items() if w and k in hook_kinds])


def catalog_counts(binary: Path) -> tuple[int, int]:
    """The rule and category counts that ``slopvac rules --format json`` lists.

    The listing holds the engine's own diagram and terms rules and categories as well as
    the ``core`` data plugin's category files, so the page matches what the CLI shows."""
    with tempfile.TemporaryDirectory(prefix="landing-rules-") as base:
        home, work = Path(base, "home"), Path(base, "work")
        home.mkdir()
        # A `.git` entry ends the upward config walk, so no ancestor config reaches the run.
        (work / ".git").mkdir(parents=True)
        try:
            done = subprocess.run(
                [str(binary), "--offline", "rules", "--format", "json"],
                cwd=work, env=scenarios.scenario_env(home, binary),
                capture_output=True, text=True, timeout=60, check=False,
            )
        except (OSError, subprocess.SubprocessError) as err:
            raise LandingError(f"slopvac rules could not run ({err})") from err
    if done.returncode != 0:
        raise LandingError(f"slopvac rules exited {done.returncode}: {done.stderr.strip()}")
    try:
        listing = json.loads(done.stdout)
        return len(listing["rules"]), len(listing["categories"])
    except (ValueError, KeyError, TypeError) as err:
        raise LandingError(f"the rules listing is malformed ({err})") from err


def licence(cargo: Path = CARGO) -> str:
    """The workspace licence, from ``Cargo.toml``."""
    return tomllib.loads(cargo.read_text(encoding="utf-8"))["workspace"]["package"]["license"]


# --- install ---------------------------------------------------------------------------

INSTALL_COMMAND = "uv tool install slopvac"


# --- assembly --------------------------------------------------------------------------


@dataclass(frozen=True)
class Section:
    """One ``## `` section: its heading in inline Markdown, its layout and its blocks."""

    heading: str
    layout: str
    blocks: tuple[Block, ...]

    @property
    def plain_heading(self) -> str:
        """The heading as the built page shows it, without emphasis marks."""
        return self.heading.replace("*", "")


@dataclass(frozen=True)
class Hero:
    title: str
    lede: str
    actions: tuple[tuple[str, str], ...]
    ask: str
    after_note: str


@dataclass(frozen=True)
class Landing:
    """The assembled page: the hero, the sections and the generated parts."""

    hero: Hero
    install: str
    sections: tuple[Section, ...]
    footer: str
    columns: tuple[Column, ...]
    runs: Runs
    copy: str

    def section(self, layout: str) -> Section:
        return next(s for s in self.sections if s.layout == layout)

    def markdown(self) -> str:
        """The page as plain Markdown, the form the prose lint reads: the copy with the
        generated parts in place. Linted sentences stay in code, so the prose lint does not
        read their patterns as the page's own."""
        runs = self.runs
        generated = {
            "hero": "\n".join([
                *scenarios._fence(self.install, "sh"), "",
                f"Before: {code(runs.before.command)}: {runs.before.status()}.", "",
                *scenarios._fence(runs.before.text, "text"), "",
                *(f"- {f.severity} {code(f.rule_id)}" for f in runs.before.findings), "",
                f"After: {runs.after.status()}.", "",
                *scenarios._fence(runs.after.text, "text"),
            ]),
            "inputs": "\n\n".join(
                f"### {c.heading}\n\n" + "\n".join(
                    f"- {label}" + (f": {detail}" if detail else "") for label, detail in c.items
                ) for c in self.columns
            ),
            "tune": "\n\n".join([
                *("\n".join([code(name), "", *scenarios._fence(text, "toml")])
                  for name, text in runs.house_files),
                code(runs.house.command), *scenarios._fence(runs.house.text, "text"),
                "\n".join(f"- {f.severity} {code(f.message)}" for f in runs.house.findings),
            ]),
            "plugins": "\n".join(scenarios._fence(
                "\n".join(f"$ {cmd}\n{out}" for cmd, out in runs.plugin.steps), "text")),
        }

        def fill(m: re.Match[str]) -> str:
            return generated.get(m[1], "")

        text = self.copy.replace(_FOOTER + "\n", "")
        text = re.sub(r"^<!-- landing: ([a-z-]+) -->$", fill, text, flags=re.MULTILINE)
        head, _, rest = text.partition("\n## ")
        return f"{head.rstrip()}\n\n{generated['hero']}\n\n## {rest}"


def expand(source: str, values: Mapping[str, str]) -> str:
    """``source`` with each ``{{name}}`` replaced. An unknown or unused name stops the build."""
    used = set(_PLACEHOLDER.findall(source))
    if unknown := sorted(used - set(values)):
        raise LandingError(f"docs/landing.md names unknown placeholders {unknown}")
    if unused := sorted(set(values) - used):
        raise LandingError(f"docs/landing.md does not use the placeholders {unused}")
    return _PLACEHOLDER.sub(lambda m: values[m[1]], source)


def _prose(text: str) -> str:
    """``text`` without fenced blocks and code spans: the part a reader sees as prose."""
    return _CODE_SPAN.sub("", _FENCE.sub("", text))


def _check_inert(text: str) -> None:
    prose = _prose(text)
    if "![" in prose:
        raise LandingError("the landing page holds an image; it must fetch nothing")
    if re.search(r"<[A-Za-z!/?]", prose):
        raise LandingError("the landing page holds raw HTML; it must fetch nothing")
    for link in _ABSOLUTE_LINK.findall(prose):
        if link not in EXTERNAL:
            raise LandingError(f"the landing page links {link}; link a neutral page")


def _check_links(text: str, pages: Mapping[str, str]) -> None:
    """Every link names a page of the neutral tree, an API route or an external address.
    Fragments are checked against the built HTML by lychee."""
    for link in mdlinks.find_links(text, any_target=True):
        target = link.target
        if target and target not in pages and target not in API_ROUTES | EXTERNAL:
            raise LandingError(f"the landing page links {target}, which is no page")


def _hero(block_text: str) -> Hero:
    match = re.match(r"\A# (.+)\n", block_text)
    if not match:
        raise LandingError("docs/landing.md must open with a # headline")
    shape = Shape("the hero", parse_blocks(block_text[match.end():]))
    lede = shape.take("p").text
    actions = link_items("the hero", shape.take("ul").items)
    ask = shape.take("quote").text
    after_note = shape.take("p").text
    shape.done()
    return Hero(match[1].strip(), lede, actions, ask, after_note)


def _check_section(section: Section) -> None:
    """The layout's shape: the blocks it reads, in order, and nothing else."""
    where = f"section {section.plain_heading!r}"
    shape = Shape(where, list(section.blocks))
    match section.layout:
        case "inputs":
            shape.take("p")
        case "agents":
            shape.take("p")
            for item in shape.take("ol").items:
                if not re.fullmatch(r"`[^`]+`: .+", item):
                    raise LandingError(f"{where}: step {item!r} is not '`command`: text'")
            shape.take("h3")
            shape.take("quote")
            link_items(where, (shape.take("p").text,))
        case "runs":
            labelled(where, shape.take("ul").items)
        case "tune":
            shape.take("p")
            labelled(where, shape.take("ul").items)
            shape.take("p")
        case "plugins":
            shape.take("p")
            for _ in range(3):
                shape.take("h3")
                labelled(where, shape.take("ul").items)
            shape.take("h3")
            shape.take("p")
            shape.take("code")
        case "next":
            shape.take("code")
            link_items(where, shape.take("ul").items)
    shape.done()


def assemble(
    source: str,
    values: Mapping[str, str],
    pages: Mapping[str, str],
    *,
    install: str,
    columns: tuple[Column, ...],
    runs: Runs,
) -> Landing:
    """Split ``source`` into the hero, the sections and the footer, expand its
    placeholders and check every section against its layout."""
    copy = expand(_LINT_WAIVER.sub("", source), values)
    body, sep, footer = copy.partition("\n" + _FOOTER + "\n")
    if not sep:
        raise LandingError(f"docs/landing.md has no {_FOOTER} line")
    footer_blocks = parse_blocks(footer)
    if [b.kind for b in footer_blocks] != ["p"]:
        raise LandingError("the footer must be one paragraph")
    parts = _HEADING.split(body)
    hero = _hero(parts[0])
    sections = []
    for heading, raw in zip(parts[1::2], parts[2::2]):
        blocks = raw.strip().split("\n", 1)
        marker = _MARKER.fullmatch(blocks[0])
        if not marker:
            raise LandingError(f"section {heading!r} must open with <!-- landing: <layout> -->")
        section = Section(heading.strip(), marker[1],
                          tuple(parse_blocks(blocks[1] if len(blocks) > 1 else "")))
        _check_section(section)
        sections.append(section)
    layouts = tuple(s.layout for s in sections)
    if layouts != LAYOUTS:
        raise LandingError(f"the sections' layouts are {layouts}, expected {LAYOUTS}")
    if runs.before.file not in hero.ask:
        raise LandingError(f"the agent's prompt must name {runs.before.file}")
    page = Landing(hero, install, tuple(sections), footer_blocks[0].text, columns, runs, copy)
    whole = page.markdown()
    _check_inert(whole)
    _check_links(whole + "\n" + "\n".join(f"[{label}]({t})" for label, t in NAV), pages)
    return page


def build(
    pages: Mapping[str, str],
    facts: Mapping[str, list],
    binary: Path,
    agent_setup_url: str,
    source: str | None = None,
) -> Landing:
    """The landing page from the neutral pages, the rule listing, the generated facts and
    a real run of the ``landing`` scenario."""
    scenario = scenarios.load_all()[SCENARIO]
    results = scenarios.run_scenario(scenario, binary)
    problems = scenarios.check_scenario(scenario, results)
    if problems:
        raise LandingError("the landing run differs from its fixture: " + "; ".join(problems))
    rules, categories = catalog_counts(binary)
    harnesses, reviewers = harness_words(facts["harnesses"])
    values = {
        "languages": str(len(facts["comment_languages"])),
        "harnesses": harnesses,
        "reviewers": reviewers,
        "rules": str(rules),
        "categories": str(categories),
        "report_formats": str(len(facts["report_formats"])),
        "hook_kinds": hook_words(facts["hook_kinds"]),
        "agent_setup_url": agent_setup_url,
        "license": licence(),
    }
    text = source if source is not None else SOURCE.read_text(encoding="utf-8")
    page = assemble(
        text, values, pages, install=INSTALL_COMMAND, columns=input_columns(facts),
        runs=read_runs(scenario, results),
    )
    named = set(re.findall(r"`([a-z]+)`", page.section("runs").blocks[0].items[-1]))
    if missing := sorted(named - set(facts["report_formats"])):
        raise LandingError(f"the reports line names formats the code lacks: {missing}")
    return page


# --- the built page ----------------------------------------------------------------------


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
            tag, text = self.found[-1]
            self.found[-1] = (tag, " ".join(text.split()))

    def handle_data(self, data: str) -> None:
        if self._open:
            tag, text = self.found[-1]
            self.found[-1] = (tag, text + data)


def check_headings(dist: Path, source: str | None = None) -> list[str]:
    """Problems with the headings of the built landing page: its ``h2`` headings must be
    the ``## `` sections of the copy, in order, and it must hold one ``h1``."""
    index = dist / "index.html"
    if not index.is_file():
        return [f"{index} is not built"]
    text = source if source is not None else SOURCE.read_text(encoding="utf-8")
    expected = [h.strip().replace("*", "") for h in _HEADING.findall(_LINT_WAIVER.sub("", text))]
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


def check_fonts(dist: Path) -> list[str]:
    """Problems with the bundled fonts of the built site: the SIL Open Font License of
    ``site/src/fonts/OFL.txt`` must sit in the directory of every ``.woff2`` file, so it is
    published with the fonts it covers."""
    fonts = sorted(dist.rglob("*.woff2"))
    if not fonts:
        return [f"{dist} holds no .woff2 file; the page bundles its fonts"]
    return [
        f"{directory} holds fonts but no OFL.txt"
        for directory in sorted({f.parent for f in fonts})
        if not (directory / "OFL.txt").is_file()
    ]


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Check the headings and the font licence of the built landing page."
    )
    parser.add_argument("dist", type=Path, help="the built site, for example site/dist")
    args = parser.parse_args(argv)
    problems = [*check_headings(args.dist), *check_fonts(args.dist)]
    for problem in problems:
        print(f"landing page: {problem}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
