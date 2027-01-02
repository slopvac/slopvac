"""Build the generated reference docs into a source tree for the docs site.

    uv run python scripts/docs/build_site.py          # write build/site-src
    uv run python scripts/docs/build_site.py --check  # compare build/site-src with a fresh build; change nothing

Pages are plain Markdown with no site-generator front matter, so any renderer
can consume the tree. Raw JSON Schema files are written at their identity path,
``schemas/<api>/<name>``, so the file path under the site root plus the site URL
is the schema's URL, and the schema's ``$id`` is ``schema_base`` plus its name.

The site address comes from ``docs/site.toml``. ``site_url`` is where the site is
served; ``schema_base`` is the ``$id`` prefix of every committed schema, a
separate key, because a v3 ``$id`` is fixed within its version. The build
publishes the committed schemas byte for byte and fails when their prefix is not
``schema_base``.

The hand-written guides in ``docs/guides/`` publish as ``guides/<slug>/`` with an index
page; ``guide_pages`` rewrites their links.

Rules, schemas, the plugin protocol and plugin manifest references, the plugin
pages, styles, terms and genres come from real data. The rule pages come from the
typed output of ``slopvac rules --format json``, run on the binary that cargo builds
from this checkout. The styles, terms and
genres pages come from each crate's ``reference`` example, which the builder
runs through cargo.
"""

from __future__ import annotations

import argparse
import html
import json
import os
import posixpath
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from functools import cache
from pathlib import Path
from typing import Any
from urllib.parse import urlsplit

import example_pages
import fragments
import guide_pages
import host_gates
import install_page
import landing
import llms
import mdlinks
import nav
import pack_inventory
import plugin_pages
import recipe_pages
import release_tag
import scenarios
import sdk_pages
import starlight
import validation_plugin_pages
from mdtext import cell as _cell
from mdtext import code, untrusted, untrusted_cell
from mdtext import one_line as _one_line
from mdtext import text as _text
from release_tag import release_version

ROOT = Path(__file__).resolve().parents[2]
sys.path.append(str(ROOT / "scripts" / "contract"))
from convert_rules_v2_to_v3 import TWO_X_LEVEL_MARKER  # noqa: E402 -- the path line above

SCHEMAS_DIR = ROOT / "schemas" / "v3"
REMOVED_RULES_FILE = ROOT / "docs" / "contract" / "compat" / "removed-rules.toml"
DEFAULT_OUT = ROOT / "build" / "site-src"
# Plugin manifests to document: the example plugin and the first-party data
# plugins, plus the core pack the binary embeds. The binary takes the style,
# genre and tagger files of the core pack from other crates, so the page reads
# them there.
# The plugins that the default plugin index lists (docs/contract/plugin-index.md, section 2).
INDEXED_DIR = ROOT / "plugins"
PACKS_DIRS = [ROOT / "packages" / "slopvac-plugin" / "examples", ROOT / "plugins"]


# The loader gives the core pack the version of the binary, the workspace version. The site
# describes the release, so a candidate build publishes the release's version and tag.
def core_version(root: Path = ROOT) -> str:
    return release_version(release_tag.workspace_version(root))


CORE_VERSION = core_version()
CORE_DIR = ROOT / "crates" / "slopvac-plugin-loader" / "core"
CORE_ROOTS = {
    "styles": ROOT / "crates" / "slopvac-styles" / "presets",
    "genres": ROOT / "crates" / "slopvac-context" / "src" / "builtin" / "genres",
    "taggers": ROOT / "crates" / "slopvac-context" / "src" / "builtin" / "taggers",
}
REFERENCE_DIR = ROOT / "docs" / "reference"
GUIDES_DIR = ROOT / "docs" / "guides"
README = ROOT / "README.md"
ACTION_YML = ROOT / "action.yml"
# Repository files that the site publishes as a page. A guide link to one of these
# resolves to the page. Any other repository file is linked at the release tag.
ROUTES = {
    "docs/reference/cli.md": "cli/index.md",
    "docs/reference/error-codes.md": "reference/error-codes.md",
    "README.md": "guides/install.md",
    "docs/reference/error-codes.json": "reference/error-codes.md",
    "docs/genres/index.md": "genres/index.md",
    "docs/plugins/bundled/index.md": "plugins/bundled/index.md",
    "docs/config/index.md": "config/index.md",
}
# Files of the repository that a guide may embed whole, by embed id.
FILE_EMBEDS = {
    "file/fence-tagger-manifest": ("packages/slopvac-plugin/examples/fence-tagger/slopvac-plugin.toml", "toml"),
    "file/fence-tagger-plugin": ("packages/slopvac-plugin/examples/fence-tagger/plugin.py", "python"),
    "file/workflow-lint": ("examples/github-workflow-lint.yml", "yaml"),
    "file/workflow-reviewdog": ("examples/github-workflow-reviewdog.yml", "yaml"),
    "file/workflow-fork-comment": ("examples/github-workflow-fork-comment.yml", "yaml"),
    "file/workflow-fork-lint": ("examples/github-workflow-fork-lint.yml", "yaml"),
    "file/binary-inputs-config": ("examples/binary-inputs.slopvac.toml", "toml"),
    "file/fixer-config": ("examples/fixer.slopvac.toml", "toml"),
    "file/try-plugin": ("examples/try-plugin.sh", "sh"),
}
# The deploy publishes only once this tag is on the remote (release_tag.py).
RELEASE_TAG = release_tag.release_tag(ROOT)
REPO_URL = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["repository"]
SITE_CONFIG = ROOT / "docs" / "site.toml"
CARGO = "cargo"
LISTING_TIMEOUT = 60  # seconds the `rules` command may run
RULES_OUTPUT_SCHEMA = "rules-output.schema.json"

Pages = dict[str, str]  # path relative to the site root -> file text


@dataclass(frozen=True)
class Site:
    """The published address, read from docs/site.toml and nowhere else."""

    url: str
    api_version: str
    schema_base: str
    # The base path of ``legacy_url``, where the site was served before it moved,
    # such as ``/slopvac/``; None when no redirect window is open.
    legacy_base: str | None = None
    # The SDK languages that passed the publication gate (``[sdk]`` in docs/site.toml).
    sdk_published: frozenset[str] = frozenset()

    def versioned_url(self, path: str) -> str:
        return f"{self.url}{self.api_version}/{path}"

    def schema_url(self, name: str) -> str:
        """The ``$id`` of the schema file ``name``."""
        return f"{self.schema_base}{name}"

    def schema_path(self, name: str) -> str:
        return f"schemas/{self.api_version}/{name}"


def load_site(path: Path = SITE_CONFIG) -> Site:
    data = tomllib.loads(path.read_text())
    url = data["site_url"]
    if not url.endswith("/"):
        raise SystemExit(f"{path}: site_url must end with a slash")
    api_version = data["api_version"]
    schema_base = data["schema_base"]
    if not (
        schema_base.startswith("https://")
        and schema_base.endswith(f"/schemas/{api_version}/")
    ):
        raise SystemExit(
            f"{path}: schema_base must be an https URL ending in /schemas/{api_version}/"
        )
    legacy_url = data.get("legacy_url")
    legacy_base = None
    if legacy_url is not None:
        legacy_base = urlsplit(legacy_url).path
        if not (legacy_url.startswith("https://") and legacy_base.endswith("/") and legacy_base != "/"):
            raise SystemExit(
                f"{path}: legacy_url must be an https URL with a base path, such as https://host/old/"
            )
        # The base names a directory of the artifact that the deploy deletes and rewrites.
        if any(part in {"", ".", ".."} for part in legacy_base[1:-1].split("/")):
            raise SystemExit(
                f"{path}: legacy_url must not have an empty, . or .. path segment"
            )
    table = data.get("sdk", {})
    if not isinstance(table, dict) or any(
        key not in guide_pages.SDK_LANGUAGES or not isinstance(flag, bool) for key, flag in table.items()
    ):
        raise SystemExit(
            f"{path}: [sdk] takes only {', '.join(guide_pages.SDK_LANGUAGES)}, each true or false"
        )
    return Site(
        url=url,
        api_version=api_version,
        schema_base=schema_base,
        legacy_base=legacy_base,
        sdk_published=frozenset(lang for lang, flag in table.items() if flag),
    )


def rule_name(category: str, local: str) -> str:
    """The page name of a rule: its local id without the ``<category>.`` prefix.

    This is the rule ``slopvac-report`` uses to build the link a finding carries
    (``RenderOptions::rule_url``), so a page sits where the link points.
    """
    return local.removeprefix(f"{category}.")


def rule_page_path(category: str, local: str) -> str:
    return f"rules/{category}/{rule_name(category, local)}.md"


def rule_url(category: str, local: str, site: Site | None = None) -> str:
    """Stable public URL of a rule page, as outputs link to it."""
    site = site or load_site()
    return site.versioned_url(rule_page_path(category, local).removesuffix(".md") + "/")


_SLOT = re.compile(r"\{(\w+)\}")


def _message(value: object) -> str:
    """A message template with its ``{slot}`` markers shown as ``<slot>`` text."""
    return _SLOT.sub(r"&lt;\1&gt;", _text(value))


def _fenced(text: str) -> list[str]:
    """A specimen as a fenced block longer than any backtick run it holds."""
    longest = max((len(run) for run in re.findall(r"`+", text)), default=0)
    fence = "`" * max(3, longest + 1)
    return [f"{fence}text", *text.strip("\n").splitlines(), fence]


class _SpecimenMark(str):
    """The place of a specimen fence among the lines of a rule page, never page text.

    The value is the number of lines of the fence that follows. ``_rule_page_with_specimens``
    drops the mark and records the fence lines, so only the renderer can mark a specimen.
    """


def _specimen(text: str) -> list[str]:
    """An example text as a fence, marked for the site gate (``site_gate.py``)."""
    fence = _fenced(text)
    return [_SpecimenMark(len(fence)), *fence]


def _example_label(rule: dict, *, keep: bool) -> str:
    """The heading word of an example: kept, flagged, or, for a judgement rule, the reviewer's."""
    if keep:
        return "kept as written"
    # Lint never reports a judgement rule: a reviewer decides.
    return "a reviewer flags this" if rule["kind"] == "judgement" else "flagged"


def _rule_specimen(rule: dict, text: str) -> list[str]:
    """``text`` as a specimen. A heading rule reads headings only, so its example is one."""
    if rule["scope"] == "heading" and not text.startswith("#"):
        text = f"# {text}"
    return _specimen(text)


def _example(number: int, example: dict, rule: dict) -> list[str]:
    note = _one_line(example["note"]) if example.get("note") else ""
    keep = note.startswith("preserve:")
    label = _example_label(rule, keep=keep)

    def specimen(text: str) -> list[str]:
        return _rule_specimen(rule, text)

    lines = ["", f"### Example {number}: {label}", "", *specimen(example["bad"])]
    good = example.get("good")
    if keep:
        pass
    elif good is None:
        lines += ["", "No rewrite is given."]
    elif not good.strip():
        lines += ["", "Rewrite: delete the text."]
    else:
        lines += ["", "Rewrite:", "", *specimen(good)]
    if note:
        text = note.removeprefix("preserve:").strip() if keep else note
        lines += [
            "",
            f"{'Reason' if keep else 'Note'}: {html.escape(text, quote=False)}",
        ]
    return lines


def _guidance(rule: dict[str, Any]) -> list[str]:
    """The what, why, fix and examples sections of a rule page.

    A rule that states what it flags or why reads what, why, examples, then fix. Any other
    rule keeps the fix right after its message. A judgement rule produces no finding, so its
    `what` is headed with what the reviewer checks, and the section ends with the question the
    reviewer answers, which states the check in full.
    """
    what = "What to check" if rule["kind"] == "judgement" else "What it flags"
    reasons = []
    summary = [_text(rule["what"])] if rule.get("what") else []
    question = (rule.get("match") or {}).get("question") if rule["kind"] == "judgement" else None
    if question:
        summary.append(f"The reviewer asks: {_text(question)}")
    if summary:
        reasons += ["", f"## {what}", "", " ".join(summary)]
    if rule.get("why"):
        reasons += ["", "## Why it matters", "", _text(rule["why"])]
    fix = ["", "## Fix", "", _text(rule["fix"])] if rule.get("fix") else []
    examples = []
    if rule.get("examples"):
        examples = ["", "## Examples", *_vocabulary_setup(rule)]
        for number, example in enumerate(rule["examples"], start=1):
            examples += _example(number, example, rule)
    if reasons:
        return reasons + examples + fix
    return fix + examples


# The note of an example of a vocabulary rule: the blocklist entry that makes it a finding.
_BLOCKLIST_ENTRY = re.compile(r'Blocklist entry: "([a-z]+)" as an? (noun|verb|adjective|adverb)\.')


def _vocabulary_setup(rule: dict[str, Any]) -> list[str]:
    """For a vocabulary rule, the config and the blocklist under which its examples run.

    A vocabulary rule reports only the words that the project blocklist refuses, so each of
    its examples names its blocklist entry in its note, in the form of ``_BLOCKLIST_ENTRY``.
    """
    # The term-casing rules are vocabulary rules too, and read the declared terms instead.
    if rule["kind"] != "vocabulary" or (rule.get("match") or {}).get("check") == "term-casing":
        return []
    entries = []
    for example in rule["examples"]:
        found = _BLOCKLIST_ENTRY.fullmatch(example.get("note") or "")
        if found is None:
            raise SystemExit(
                f"{rule['id']}: an example of a vocabulary rule needs a note that names its "
                'blocklist entry, as `Blocklist entry: "word" as a verb.`'
            )
        entries += ["", "[[entries]]", f'word = "{found[1]}"', f'pos = "{found[2]}"']
        entries.append('reason = "An example entry."')
    local = rule["id"].split(":", 1)[-1]
    return [
        "",
        "With no blocklist, the rule reports nothing, and the run "
        "has the notice `vocabulary-no-blocklist`. The examples run under the `slopvac.toml` "
        "and the `blocklist.toml` below. The config turns the rule on as the only vocabulary "
        "rule, and each example's note names its blocklist entry.",
        "",
        "```toml",
        "schema_version = 3",
        "",
        "[terms]",
        'blocklists = ["blocklist.toml"]',
        "",
        "[rules]",
        f'"{local}" = "warning"',
        "```",
        "",
        "```toml",
        "schema_version = 3",
        *entries,
        "```",
    ]


# A note that quotes a measured count, rate or precision figure. A threshold that a catalog or a
# person chose is not one.
_MEASURED_FIGURES = re.compile(
    r"\bper (?:10k|1,000|1000 words|100 words|21k|README)\b"
    r"|\b(?:eval|accuracy|source|external) corpus\b"
    r"|\b\d[\d,]*k? (?:(?:parsed|human-reviewed|duplicate) )?(?:hits|matches|findings|words of|uses)\b"
    r"|\b\d+ of (?:the )?\d[\d,]*\b"
    r"|\breviewed hits?\b|\bfired (?:twice|(?:three|five) times)\b"
    r"|\bmeasured (?:on|base|over|once|reason|bold|`)|\bMeasured (?:in|on)\b|\bMEASURE"
    r"|\bpercent precision\b|\bPrecision on\b"
)


def _development_counts(note: str) -> list[str]:
    """Under a note that quotes measured figures: which runs they come from."""
    if not _MEASURED_FIGURES.search(note):
        return []
    return [
        "",
        "The measured figures in this note come from development runs on the text sampled at "
        "that time. They are not a measurement of the shipped rules.",
    ]


def _two_x_level(rule: dict[str, Any], note: str) -> list[str]:
    """Under a note that the converter marks as giving a 2.x level: how to set the 3.0 level."""
    if not note.endswith(TWO_X_LEVEL_MARKER):
        return []
    local = rule["id"].split(":", 1)[-1]
    if rule.get("effective_severity") == "off":
        level, action = rule["severity"], "To turn the rule on"
    else:
        level, action = "off", "To lower the rule, or to turn it off"
    return [
        "",
        "A 3.0 profile sets no rule level, so the rule ships as the table at the top says. "
        f"{action}, set its level under `[rules]` in `slopvac.toml`:",
        "",
        "```toml",
        "[rules]",
        f'"{local}" = "{level}"',
        "```",
    ]


def _contexts(rule: dict) -> str:
    """The sentence contexts the rule is limited to or skips, or nothing."""
    gate = rule.get("contexts") or {}
    return "; ".join(
        f"{key} {', '.join(code(name, in_table=True) for name in gate[key])}"
        for key in ("only", "skip")
        if gate.get(key)
    )


@cache
def part_of_speech_lines() -> dict[str, str]:
    """The part-of-speech line of each rule of the rules reference, by rule id.

    ``slopvac reference`` writes ``rules.md`` from the shipped rules, and a test fails when
    the file is stale, so a rule page says what the reference says.
    """
    lines: dict[str, str] = {}
    rule_id = ""
    for line in (REFERENCE_DIR / "rules.md").read_text(encoding="utf-8").splitlines():
        if line.startswith("#### `"):
            rule_id = line.removeprefix("#### `").removesuffix("`")
        elif line.startswith("- **Part of speech.**"):
            lines[rule_id] = line
    return lines


def _rule_page(category: dict, rule: dict) -> str:
    return _rule_page_with_specimens(category, rule)[0]


def _rule_page_with_specimens(category: dict, rule: dict) -> tuple[str, list[list[int]]]:
    """The page of ``rule`` and the 1-based opening and closing line of each example fence."""
    lines: list[str] = []
    specimens: list[list[int]] = []
    line = 1
    for item in _rule_page_lines(category, rule):
        if type(item) is _SpecimenMark:
            specimens.append([line, line + int(item) - 1])
            continue
        lines.append(item)
        line += item.count("\n") + 1
    return "\n".join(lines) + "\n", specimens


def _record_rule_page(
    category: dict, rule: dict, path: str, specimens: dict[str, list[list[int]]] | None
) -> str:
    """The page of ``rule``, with its example fence lines added to ``specimens`` under ``path``."""
    page, fences = _rule_page_with_specimens(category, rule)
    if specimens is not None and fences:
        specimens[path] = fences
    return page


def write_specimens(specimens: Mapping[str, list[list[int]]], path: Path | None) -> None:
    """Write the example fence lines of the rule pages to ``path`` for ``site_gate.py``."""
    if path is not None:
        path.write_text(json.dumps(specimens, indent=1) + "\n", encoding="utf-8")


def _rule_page_lines(category: dict, rule: dict) -> list[str]:
    level = _cell(rule["severity"])
    if rule.get("effective_severity") == "off":
        level = f"off ({level} when enabled)"
    lines = [
        f"# {_text(rule['name'])}",
        "",
        f"Rule {code(rule['id'])} in the [{_text(category['title'])}](index.md) category.",
        "",
        "| Field | Value |",
        "| --- | --- |",
        f"| Kind | {_cell(rule['kind'])} |",
        f"| Ships as | {level} |",
        f"| Scope | {_cell(rule['scope'])} |",
        f"| Text type | {_cell(rule['text_type'])} |",
    ]
    contexts = _contexts(rule)
    if contexts:
        lines.append(f"| Contexts | {contexts} |")
    pos = part_of_speech_lines().get(rule["id"])
    if pos:
        lines += ["", pos]
    lines += [
        "",
        "## Message",
        "",
        _message(rule["message"]),
    ]
    lines += _guidance(rule)
    if rule.get("exceptions"):
        lines += ["", "## Exceptions", ""]
        lines += [_exception(item) for item in rule["exceptions"]]
    citation = rule["citation"]
    lines += ["", "## Provenance", "", _text(citation["source"])]
    if citation.get("note"):
        # The note quotes slop phrases, so it sits in a fence the prose gate skips.
        # Unicode dashes become ASCII, as `text` does for other prose, because the page
        # gate counts them even inside a fence.
        note = _one_line(citation["note"]).replace("\u2014", "--").replace("\u2013", "--")
        lines += ["", "Note:", "", *_fenced(note), *_development_counts(note)]
        lines += _two_x_level(rule, note)
    if citation.get("url"):
        lines += ["", f"<{citation['url']}>"]
    for key, label in (("ste_ref", "STE reference"), ("orwell_ref", "Orwell reference")):
        if citation.get(key):
            lines += ["", f"{label}: {code(citation[key])}"]
    return lines


def _exception(item: dict) -> str:
    text = f"- {_text(item['name'])}"
    if item.get("description"):
        text += f": {_text(item['description'])}"
    return text


class RulesListingError(SystemExit):
    """The ``rules`` command did not give a usable listing. Stops the build."""


@cache
def slopvac_binary() -> Path:
    """The ``slopvac`` binary that cargo builds from this checkout, as an absolute path.

    No override exists: a binary from another commit could list other rules than the
    checkout ships, and the pages would follow it. The build runs in the checkout, so it
    uses the checkout's cargo settings and toolchain pin. It is a no-op when the binary is
    current.
    """
    result = subprocess.run(
        [CARGO, "build", "--quiet", "--locked", "-p", "slopvac", "--message-format=json"],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        raise RulesListingError(f"building the slopvac binary failed:\n{result.stderr}")
    for line in result.stdout.splitlines():
        message = json.loads(line) if line.startswith("{") else {}
        target = message.get("target") or {}
        if (
            message.get("reason") == "compiler-artifact"
            and target.get("name") == "slopvac"
            and "bin" in target.get("kind", [])
            and message.get("executable")
        ):
            return Path(message["executable"]).resolve()
    raise RulesListingError("cargo did not report a slopvac binary")


def isolated_run(binary: Path, *args: str) -> subprocess.CompletedProcess[str]:
    """Run ``binary`` in an empty directory with an empty home, so no project or user
    settings reach it. A launch failure or a timeout stops the build with a clear error.

    The command gets ``--config`` with a minimal file written in that directory. Without
    it the CLI looks for the nearest ``slopvac.toml`` above its directory, and a project
    file above the temporary directory would reach the run. The command must take
    ``--config``, as ``rules`` does.
    """
    with tempfile.TemporaryDirectory() as tmp:
        config = Path(tmp) / "isolated.toml"
        config.write_text("schema_version = 3\n", encoding="utf-8")
        env = {
            "PATH": os.environ.get("PATH", ""),
            "HOME": tmp,
            "XDG_CONFIG_HOME": tmp,
            "XDG_CACHE_HOME": tmp,
            "XDG_DATA_HOME": tmp,
            "XDG_STATE_HOME": tmp,
            "SLOPVAC_OFFLINE": "1",
            "SLOPVAC_NO_UPDATE_CHECK": "1",
        }
        try:
            return subprocess.run(
                [str(binary), *args, "--config", str(config)],
                cwd=tmp,
                env=env,
                capture_output=True,
                text=True,
                check=False,
                timeout=LISTING_TIMEOUT,
            )
        except subprocess.TimeoutExpired:
            raise RulesListingError(
                f"`slopvac {' '.join(args)}` timed out after {LISTING_TIMEOUT} seconds"
            ) from None
        except OSError as err:
            raise RulesListingError(f"could not run {binary}: {err}") from err


def _check_against_schema(listing: dict) -> None:
    """Stop the build when ``listing`` breaks ``rules-output.schema.json``.

    The message names the JSON path of the first error and the keyword that failed,
    and the field names a ``required`` error lists. It repeats no value of the document.
    """
    from jsonschema import Draft202012Validator

    schemas = plugin_pages.SchemaSet(SCHEMAS_DIR)
    validator = Draft202012Validator(
        schemas.raw[RULES_OUTPUT_SCHEMA], registry=schemas.registry()
    )
    errors = sorted(
        validator.iter_errors(listing), key=lambda e: [str(p) for p in e.absolute_path]
    )
    if errors:
        first = errors[0]
        where = "/" + "/".join(str(p) for p in first.absolute_path)
        if first.validator == "required":
            missing = [k for k in first.validator_value if k not in first.instance]
            reason = f"missing {', '.join(missing)}"
        else:
            reason = f"fails `{first.validator}`"
        raise RulesListingError(
            f"`slopvac rules` output does not match {RULES_OUTPUT_SCHEMA} at {where}: {reason}"
        )


@cache
def rules_listing() -> dict:
    """The typed ``slopvac rules --format json`` document of the checkout's binary.

    The pages use only what a rule ships with, never the level a configuration sets.
    """
    result = isolated_run(slopvac_binary(), "rules", "--format", "json")
    if result.returncode != 0:
        raise RulesListingError(
            f"`slopvac rules` exited {result.returncode}:\n{result.stderr}"
        )
    try:
        listing = json.loads(result.stdout)
    except json.JSONDecodeError as err:
        raise RulesListingError(f"`slopvac rules` did not print JSON: {err}") from err
    if not isinstance(listing, dict):
        raise RulesListingError("`slopvac rules` did not print a JSON object")
    if listing.get("schema_version") != 3:
        raise RulesListingError("`slopvac rules` did not print a version 3 document")
    for key in ("categories", "rules"):
        if not isinstance(listing.get(key), list):
            raise RulesListingError(f"`slopvac rules` output lacks `{key}`")
    _check_against_schema(listing)
    return listing


def removed_rules() -> frozenset[str]:
    """The 2.x rules that 3.0 does not ship, as ``<category>.<rule>``."""
    text = REMOVED_RULES_FILE.read_text(encoding="utf-8")
    return frozenset(entry["id"] for entry in tomllib.loads(text)["rules"])


def core_rules(listing: dict) -> list[dict]:
    """The rules of the built-in ``core`` plugin: the only rules that have pages."""
    return [r for r in listing["rules"] if r["id"].startswith("core:")]


def page_rules(listing: dict) -> list[dict]:
    """The ``core`` rules that get a page: every one that 3.0 still ships."""
    removed = removed_rules()
    return [r for r in core_rules(listing) if r["id"].split(":", 1)[1] not in removed]


def _check_rule_url(rule: dict, page: str, site: Site) -> None:
    """The ``url`` of a rule must end with the URL path of the page written for it."""
    url = rule.get("url")
    if not url:
        raise RulesListingError(f"rule {rule['id']} has no `url`")
    want = f"/{site.api_version}/{page.removesuffix('.md')}/"
    try:
        path = urlsplit(url).path
    except ValueError:
        # The message names no part of the URL: it is untrusted binary output.
        raise RulesListingError(f"the `url` of rule {rule['id']} is not a valid URL") from None
    if not path.endswith(want):
        raise RulesListingError(f"the `url` of rule {rule['id']} does not end with {want}")


def core_categories(listing: dict) -> list[dict]:
    """The ``core`` categories of ``listing`` with their rules, in the shape of a category file."""
    rules: dict[str, list[dict]] = {}
    for rule in page_rules(listing):
        local = rule["id"].split(":", 1)[1]
        rules.setdefault(rule["category"], []).append(
            {"id": rule_name(rule["category"], local), "name": rule["name"], "severity": rule["severity"]}
        )
    return [
        {
            "id": category["id"],
            "title": category["title"],
            "description": category["description"],
            "rules": sorted(rules[category["id"]], key=lambda r: r["id"]),
        }
        for category in listing["categories"]
        if category["plugin"] == "core" and category["id"] in rules
    ]


def generate_rules(
    listing: dict, site: Site | None = None, specimens: dict[str, list[list[int]]] | None = None
) -> Pages:
    """One page per ``core`` rule of ``listing``, plus a category and a root index.

    The ``url`` a rule prints must end with the path of its page, so a report never
    links to a page that is not there. ``specimens``, when given, receives the example fence
    lines of each rule page, which the site gate blanks (``site_gate.py``).
    """
    site = site or load_site()
    if not core_rules(listing):
        raise RulesListingError("the rules listing has no `core:` rule, so no page can be built")
    pages: Pages = {}
    index = ["# Rules", "", "One page per rule, grouped by category.", ""]
    by_category: dict[str, list[dict]] = {}
    for rule in page_rules(listing):
        by_category.setdefault(rule["category"], []).append(rule)
    categories = {c["id"]: c for c in listing["categories"] if c["plugin"] == "core"}
    for category_id in sorted(by_category):
        if category_id not in categories:
            raise RulesListingError(
                f"rules of category {category_id} have no such category in the listing"
            )
        category = categories[category_id]
        rules = sorted(by_category[category_id], key=lambda r: r["id"])
        cat_lines = [
            f"# {_text(category['title'])}",
            "",
            _text(category["description"]),
            "",
        ]
        if category["recommended_for"]:
            genres = ", ".join(code(g) for g in category["recommended_for"])
            cat_lines += [f"Recommended for: {genres}.", ""]
        for rule in rules:
            local = rule["id"].split(":", 1)[1]
            path = rule_page_path(category_id, local)
            if path in pages:
                raise SystemExit(f"two rules write {path}")
            _check_rule_url(rule, path, site)
            pages[path] = _record_rule_page(category, rule, path, specimens)
            cat_lines.append(
                f"- [{_text(rule['name'])}]({rule_name(category_id, local)}.md): {code(rule['id'])}"
            )
        pages[f"rules/{category_id}/index.md"] = "\n".join(cat_lines) + "\n"
        index.append(
            f"- [{_text(category['title'])}]({category_id}/index.md): {len(rules)} rules"
        )
    pages["rules/index.md"] = "\n".join(index) + "\n"
    return pages


def generate_schemas(site: Site, schemas_dir: Path = SCHEMAS_DIR) -> Pages:
    """Publish each committed schema at its identity path, plus an index.

    Every schema's ``$id`` must be ``schema_base`` plus its own file name; a
    schema with another prefix stops the build. The files publish unchanged, so
    the published bytes are the committed bytes.
    """
    # The site publishes the committed schemas; `slopvac-schemas check` keeps them equal to the generator output.
    sources = {
        path.name: path.read_text()
        for path in sorted(schemas_dir.glob("*.schema.json"))
    }
    prefixes = set()
    for name, text in sources.items():
        schema_id = json.loads(text).get("$id", "")
        if not schema_id.endswith(f"/{name}"):
            raise SystemExit(f"{name}: $id {schema_id!r} does not end with /{name}")
        prefixes.add(schema_id.removesuffix(name))
    if len(prefixes) > 1:
        raise SystemExit(f"schemas use different $id prefixes: {sorted(prefixes)}")
    if prefixes and prefixes != {site.schema_base}:
        raise SystemExit(
            f"schemas use the $id prefix {prefixes.pop()!r}, but schema_base is "
            f"{site.schema_base!r}; run `python3 scripts/generated.py`"
        )
    pages: Pages = {}
    index = ["# Schemas", "", f"JSON Schema files for API {site.api_version}.", ""]
    index += [
        (
            "A `$ref` in a schema is relative to the `$id` of that file, such as "
            "`common.schema.json#/$defs/...`. A validator that works offline needs the files that "
            "its schema refers to, directly or through another file, each registered under its "
            "`$id`."
        ),
        "",
        (
            "A document that passes its schema can still be refused: slopvac also checks rules "
            "that a schema does not express."
        ),
        "",
    ]
    for name, text in sources.items():
        pages[site.schema_path(name)] = text
        title = _text(json.loads(text).get("title", ""))
        index.append(f"- [{name}]({site.api_version}/{name}): {title}")
    pages["schemas/index.md"] = "\n".join(index) + "\n"
    return pages


@cache
def rust_reference(crate: str, example: str) -> Pages:
    """Pages printed by a crate's reference example, keyed by site path."""
    with tempfile.TemporaryDirectory() as tmp:
        command = [CARGO, "run", "--quiet", "-p", crate, "--example", example]
        result = subprocess.run(
            [*command, "--", tmp], cwd=ROOT, capture_output=True, text=True, check=False
        )
        if result.returncode != 0:
            raise SystemExit(f"{crate} reference example failed:\n{result.stderr}")
        return {
            path.relative_to(tmp).as_posix(): path.read_text()
            for path in sorted(Path(tmp).rglob("*.md"))
        }


def generate_styles() -> Pages:
    return rust_reference("slopvac-styles", "slopvac_styles_reference")


def generate_terms() -> Pages:
    return rust_reference("slopvac-terms", "slopvac_terms_reference")


def generate_genres() -> Pages:
    return rust_reference("slopvac-context", "slopvac_context_reference")


def generate_cli() -> Pages:
    return rust_reference("slopvac", "cli-reference")


def generate_error_codes() -> Pages:
    return rust_reference("slopvac", "slopvac_reference")


class _ConfigSchema:
    """Walks ``config.schema.json`` into one row per key path."""

    def __init__(self, config: dict, common: dict) -> None:
        self.config = config
        self.common = common

    def resolve(self, node: dict) -> dict:
        """The node with a local or ``common.schema.json`` ``$ref`` followed."""
        ref = node.get("$ref")
        if not ref:
            return node
        base, _, pointer = ref.partition("#")
        target = self.common if base == "common.schema.json" else self.config
        for part in pointer.strip("/").split("/"):
            target = target[part]
        own = {k: v for k, v in node.items() if k != "$ref"}
        return {**self.resolve(target), **own}

    def _parts(self, node: dict) -> list[dict]:
        """The node and every schema merged into it by ``allOf`` or ``then``."""
        node = self.resolve(node)
        parts = [node]
        for sub in [
            *node.get("allOf", []),
            *([node["then"]] if "then" in node else []),
        ]:
            parts += self._parts(sub)
        return parts

    def properties(self, node: dict) -> dict[str, dict]:
        found: dict[str, dict] = {}
        for part in self._parts(node):
            found.update(part.get("properties", {}))
        return found

    def required(self, node: dict) -> set[str]:
        return {key for part in self._parts(node) for key in part.get("required", [])}

    @staticmethod
    def literal(value: object) -> str:
        return code(
            value if isinstance(value, str) else json.dumps(value), in_table=True
        )

    def kind(self, node: dict) -> str:
        node = self.resolve(node)
        if "enum" in node:
            return "one of " + ", ".join(self.literal(v) for v in node["enum"])
        if "const" in node:
            return self.literal(node["const"])
        if "oneOf" in node:
            return " or ".join(self.kind(n) for n in node["oneOf"])
        if "then" in node:
            return f"{self.kind(node['else'])} or table"
        kind = node.get("type")
        if kind == "array":
            return f"array of {self.kind(node.get('items', {}))}{self.bounds(node)}"
        if kind == "object" and isinstance(node.get("additionalProperties"), dict):
            return f"table of {self.kind(node['additionalProperties'])}"
        if kind in (None, "object"):
            return "table"
        return (kind if isinstance(kind, str) else " or ".join(kind)) + self.bounds(node)

    @staticmethod
    def bounds(node: dict) -> str:
        """The numeric range or item count that the schema sets on ``node``, or nothing."""
        low, high = node.get("minimum"), node.get("maximum")
        if low is not None and high is not None:
            return f", {low} to {high}"
        parts = []
        for key, words in (
            ("minimum", "at least {}"),
            ("exclusiveMinimum", "above {}"),
            ("maximum", "at most {}"),
            ("exclusiveMaximum", "below {}"),
            ("minItems", "at least {} item(s)"),
            ("maxItems", "at most {} items"),
        ):
            if key in node:
                parts.append(words.format(node[key]))
        return "".join(f", {part}" for part in parts)

    def rows(self, node: dict, prefix: str = "") -> list[tuple[str, str, str, str]]:
        found = []
        required = self.required(node)
        for key, child in self.properties(node).items():
            path = prefix + key
            resolved = self.resolve(child)
            default = resolved.get("default")
            found.append(
                (
                    path + (" (required)" if key in required else ""),
                    self.kind(child),
                    "not set" if default is None else self.literal(default),
                    resolved.get("description", ""),
                )
            )
            found += self.children(resolved, path)
        return found

    def map_rows(
        self, node: dict, values: dict, path: str
    ) -> list[tuple[str, str, str, str]]:
        """A row for the user-chosen key, then rows for the keys of each value.

        The key row carries the ``propertyNames`` metadata: which names are
        allowed and that ``x-`` has no special meaning for them.
        """
        names = self.resolve(node.get("propertyNames", {}))
        pattern = names.get("pattern")
        description = names.get("description", "A name chosen by the user.")
        if pattern:
            description += f" Names match the pattern {pattern}"
        key_row = (f"{path}.<name>", self.kind(values), "not set", description)
        return [key_row, *self.rows(values, path + ".<name>.")]

    def children(self, node: dict, path: str) -> list[tuple[str, str, str, str]]:
        if node.get("type") == "array" and "items" in node:
            return self.rows(node["items"], path + "[].")
        extra = node.get("additionalProperties")
        if isinstance(extra, dict):
            return self.map_rows(node, extra, path)
        return self.rows(node, path + ".")


def generate_config(schemas_dir: Path = SCHEMAS_DIR) -> Pages:
    config = json.loads((schemas_dir / "config.schema.json").read_text())
    common = json.loads((schemas_dir / "common.schema.json").read_text())
    lines = [
        "# Configuration reference",
        "",
        untrusted(config.get("description", "")),
        "",
        "This page writes a key inside an array of tables as `name[].key`.",
        "It writes a key inside a table of user-chosen names as `table.<name>.key`.",
        "",
        (
            "The schema default column holds the default that the schema declares. A key that "
            "shows `not set` can still have a value in a run, from the core defaults, a genre or "
            "a style. `slopvac lint <file> --explain-config` prints each value in effect and its "
            "source."
        ),
        "",
        "| Key | Type | Schema default | Description |",
        "| --- | --- | --- | --- |",
    ]
    for path, kind, default, description in _ConfigSchema(config, common).rows(config):
        key, _, note = path.partition(" ")
        label = code(key, in_table=True) + (" " + note if note else "")
        lines.append(
            f"| {label} | {kind} | {default} | {untrusted_cell(description)} |"
        )
    return {"config/index.md": "\n".join(lines) + "\n"}


def _sdk_links(published: frozenset[str]) -> str:
    """Links to the published SDK pages, or nothing while no SDK is published."""
    links = [
        f"the [{sdk_pages.TITLES[lang]}](../sdk/{lang}.md)"
        for lang in guide_pages.SDK_LANGUAGES
        if lang in published
    ]
    if not links:
        return ""
    return f"To write a plugin against a library, start from {' or '.join(links)}."


def guide_embeds(
    binary: Path | None, sdk_published: frozenset[str] = frozenset()
) -> dict[str, str]:
    """Every id a guide may embed: CLI fragments, the Action inputs, SDK links, files and
    scenarios."""
    out = dict(fragments.cli_fragments(binary or slopvac_binary()))
    out["sdk-links"] = _sdk_links(sdk_published)
    out["action-inputs"] = fragments.action_inputs(ACTION_YML)
    for key, (path, lang) in FILE_EMBEDS.items():
        out[key] = fragments.fence((ROOT / path).read_text(encoding="utf-8"), lang)
    out.update(scenarios.scenario_embeds(scenarios.load_all()))
    return out


def build(
    site: Site,
    rules: dict | None = None,
    schemas_dir: Path = SCHEMAS_DIR,
    packs_dir: Path | Sequence[Path] = PACKS_DIRS,
    reference_dir: Path = REFERENCE_DIR,
    core: tuple[Path, dict[str, Path]] | None = (CORE_DIR, CORE_ROOTS),
    guides_dir: Path = GUIDES_DIR,
    embeds: Mapping[str, str] | None = None,
    host_tests_junit: Path | None = None,
    readme: Path = README,
    specimens: dict[str, list[list[int]]] | None = None,
) -> Pages:
    """Every page of the site. ``specimens``, when given, receives the example fence lines of
    each rule page (``generate_rules``)."""
    pages: Pages = {}
    schemas = plugin_pages.SchemaSet(schemas_dir)
    listing = rules if rules is not None else rules_listing()
    rule_pages = generate_rules(listing, site, specimens)

    def rule_link(category: str, rule: str) -> str | None:
        path = rule_page_path(category, f"{category}.{rule_name(category, rule)}")
        return path if path in rule_pages else None

    generated = (
        rule_pages,
        generate_schemas(site, schemas_dir),
        plugin_pages.generate_protocol(
            schemas, reference_dir, f"{REPO_URL}/blob/{RELEASE_TAG}/docs/contract/plugin-protocol.md"
        ),
        plugin_pages.generate_manifest(schemas),
        generate_styles(),
        generate_terms(),
        generate_genres(),
        plugin_pages.generate_packs(
            schemas,
            packs_dir,
            core=core,
            core_version=CORE_VERSION,
            rule_link=rule_link,
            inventory=lambda packs: pack_inventory.collect(slopvac_binary(), packs),
            indexed_dir=INDEXED_DIR,
            source_url=f"{REPO_URL}/tree/{RELEASE_TAG}",
            core_categories=core_categories(listing),
            core_off_rules={
                r["id"] for r in page_rules(listing) if r.get("effective_severity") == "off"
            },
        ),
        generate_cli(),
        generate_error_codes(),
        generate_config(schemas_dir),
    )
    for group in generated:
        for path, text in group.items():
            if path in pages:
                raise SystemExit(f"two generators wrote {path}")
            pages[path] = text
    # Guides come last: they need the inventory, the examples and every fragment.
    tree = f"{REPO_URL}/tree/{RELEASE_TAG}"
    examples = {
        **example_pages.generate_examples(scenarios.load_all(), tree),
        **validation_plugin_pages.generate_validation_plugins(site.sdk_published, source_url=tree),
    }
    # A section that teaches a host behavior waits for the host tests that prove it.
    gates = host_gates.open_gates(
        host_gates.load_gates(),
        host_tests_junit if host_tests_junit is not None else host_gates.report_from_env(),
    )
    examples.update(recipe_pages.generate_recipe_pages(scenarios.load_all(), gates))
    examples.update(install_page.generate_install(readme, RELEASE_TAG))
    guides = guide_pages.generate_guides(
        guides_dir,
        REPO_URL,
        tag=RELEASE_TAG,
        embeds=embeds if embeds is not None else guide_embeds(None, site.sdk_published),
        routes={**ROUTES, **{k: k for k in pages if k.startswith('schemas/') and k.endswith('.json')}},
        inventory=set(pages),
        extra=examples,
        base_blocks=_grandfathered_blocks(guides_dir),
    )
    for path, text in guides.items():
        if path in pages:
            raise SystemExit(f"two generators wrote {path}")
        pages[path] = text
    for path, text in sdk_pages.generate_sdk(site.sdk_published).items():
        if path in pages:
            raise SystemExit(f"two generators wrote {path}")
        pages[path] = text
    gate = guide_pages.sdk_gate_problems(pages, site.sdk_published)
    if gate:
        raise SystemExit("SDK publication gate:\n" + "\n".join(gate))
    pages.update(navigation(pages, guides_dir))
    pages.update(llms.generate_llms(
            pages, site.url, site.api_version, docs_base=os.environ.get("DOCS_BASE"),
            published=site.sdk_published,
        ))
    return pages


def navigation(pages: Mapping[str, str], guides_dir: Path) -> Pages:
    """The site index and ``nav.json``, both rendered from the one navigation tree.

    The tree places each page by its metadata (``nav.py``). A Markdown page that it misses
    stops the build, so the sidebar reaches every page.
    """
    sections = nav.tree(pages, guide_pages.guide_meta(guides_dir), nav.links(REPO_URL, RELEASE_TAG))
    missing = nav.unplaced(pages, sections)
    if missing:
        raise SystemExit("navigation: no entry reaches " + ", ".join(missing))
    return {
        "index.md": nav.index_page(sections),
        nav.NAV_FILE: json.dumps(nav.as_json(sections), indent=2) + "\n",
    }


def landing_page(
    pages: Mapping[str, str],
    site: Site,
) -> landing.Landing:
    """The site's landing page, from ``docs/landing.md``, the rules listing and a real run.

    ``pages`` maps each neutral page path to its text, so the landing page's links can be
    checked against the pages they name. ``site`` gives the published address of the
    agent-setup guide.
    """
    return landing.build(
        pages, landing.load_facts(), slopvac_binary(),
        site.versioned_url("guides/agent-setup/"), rules_listing(), RELEASE_TAG,
    )


def base_required(env: Mapping[str, str]) -> bool:
    """Whether a missing merge base must fail the build: always in CI."""
    if env.get("SLOPVAC_DOCS_REQUIRE_BASE") == "1":
        return True
    return any(env.get(k, "").strip().lower() in {"1", "true"} for k in ("CI", "GITHUB_ACTIONS"))


def _grandfathered_blocks(guides_dir: Path) -> dict[str, list[str]] | None:
    """Hand-written blocks the merge base holds, to check that the baseline never grows.

    Only the repository's own guides are checked. Without a resolvable base ref the build
    warns and goes on, except in CI (``CI`` or ``GITHUB_ACTIONS`` set to a true value, or
    ``SLOPVAC_DOCS_REQUIRE_BASE=1``), where the missing base is an error.
    """
    if guides_dir != GUIDES_DIR:
        return None
    ref = os.environ.get("SLOPVAC_DOCS_BASE_REF", "origin/main")
    base = guide_pages.merge_base(ROOT, ref)
    if base is None:
        message = f"provenance gate: no merge base with {ref}; baseline growth is unchecked"
        if base_required(os.environ):
            raise SystemExit(message)
        print(f"warning: {message}", file=sys.stderr)
        return None
    return guide_pages.base_fences(ROOT, guide_pages.load_baseline(guides_dir), base)


def broken_links(pages: Pages) -> list[str]:
    """Relative links that point at no generated file."""
    problems = []
    for path, text in pages.items():
        if not path.endswith(".md"):
            continue
        for link in mdlinks.find_links(text):
            resolved = posixpath.normpath(
                posixpath.join(posixpath.dirname(path), link.target)
            )
            if resolved not in pages:
                problems.append(f"{path}: broken link {link.target}")
    return problems


def schema_id_problems(pages: Pages, site: Site) -> list[str]:
    """Published schema files whose ``$id`` is not ``schema_base`` plus their name."""
    problems = []
    for path, text in pages.items():
        if path.endswith(".schema.json"):
            schema_id = json.loads(text).get("$id")
            expected = site.schema_url(posixpath.basename(path))
            if path != site.schema_path(posixpath.basename(path)) or schema_id != expected:
                problems.append(f"{path}: $id is {schema_id!r}, expected {expected!r}")
    return problems


# A candidate of slopvac: its version (``1.2.3-rc.4``, ``1.2.3rc4`` on PyPI) or its tag
# (``rc/v1.2.3-rc.4``). The guard reads it only where it names slopvac itself, so a plugin's
# own prerelease in the bundled inventory or an example passes.
_CANDIDATE = r"(?:rc/)?v?\d+\.\d+\.\d+(?:-rc\.|rc)\d+"
# A link into this repository at a candidate ref, the action pinned to a candidate, or a
# version pin of slopvac (``slopvac 1.2.3-rc.4``, ``slopvac@1.2.3-rc.4``, ``slopvac==1.2.3rc4``),
# either part possibly in inline code (``slopvac `1.2.3-rc.4` ``).
_CANDIDATE_PIN = re.compile(
    rf"{re.escape(REPO_URL)}/[^\s)\"'>]*?{_CANDIDATE}"
    rf"|\b{re.escape(REPO_URL.removeprefix('https://github.com/'))}@{_CANDIDATE}"
    rf"|\bslopvac`?(?:@|==|\s+)`?{_CANDIDATE}"
)


def candidate_pin_problems(pages: Pages) -> list[str]:
    """Published files that name a release candidate: the site describes releases only."""
    return [
        f"{path}: names the release candidate {found[0]!r}"
        for path, text in pages.items()
        if (found := _CANDIDATE_PIN.search(text))
    ]


def stale_problems(pages: Pages, out: Path) -> list[str]:
    """Differences between a fresh build and the files under ``out``. Reads only."""
    if not out.is_dir():
        return [f"{out}: no generated output; run `task docs`"]
    problems = []
    existing = {p.relative_to(out).as_posix() for p in out.rglob("*") if p.is_file()}
    for path in sorted(existing - pages.keys()):
        problems.append(f"{path}: obsolete file")
    for path, text in sorted(pages.items()):
        if path not in existing:
            problems.append(f"{path}: missing")
        elif (out / path).read_text() != text:
            problems.append(f"{path}: out of date")
    return problems


def write(pages: Pages, out: Path) -> None:
    if out.exists():
        shutil.rmtree(out)
    for path, text in pages.items():
        target = out / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text)


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    parser.add_argument("--out", type=Path, default=DEFAULT_OUT)
    parser.add_argument("--config", type=Path, default=SITE_CONFIG)
    parser.add_argument("--schemas-dir", type=Path, default=SCHEMAS_DIR)
    parser.add_argument("--plugins-dir", type=Path, action="append", default=None)
    parser.add_argument("--reference-dir", type=Path, default=REFERENCE_DIR)
    parser.add_argument("--guides-dir", type=Path, default=GUIDES_DIR)
    parser.add_argument(
        "--host-tests-junit",
        type=Path,
        metavar="REPORT",
        default=None,
        help="nextest JUnit report that opens the host-test gates (default: $SLOPVAC_HOST_TESTS_JUNIT)",
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="compare --out with a fresh build and change nothing; exit 1 on a difference",
    )
    parser.add_argument(
        "--starlight",
        type=Path,
        metavar="SITE_DIR",
        help="also adapt the pages for the Starlight project in SITE_DIR",
    )
    parser.add_argument(
        "--specimens",
        type=Path,
        metavar="FILE",
        help=(
            "also write the example fence lines of each rule page to FILE, as JSON, "
            "for scripts/docs/site_gate.py"
        ),
    )
    parser.add_argument(
        "--no-landing",
        action="store_true",
        help="with --starlight, skip the landing page (for builds from test data)",
    )
    args = parser.parse_args(argv)
    site = load_site(args.config)
    specimens: dict[str, list[list[int]]] = {}
    # --plugins-dir selects the whole pack set, so it leaves out the core pack of this checkout.
    if args.plugins_dir:
        pages = build(site, None, args.schemas_dir, args.plugins_dir, args.reference_dir, core=None, guides_dir=args.guides_dir, host_tests_junit=args.host_tests_junit, specimens=specimens)
    else:
        pages = build(
            site, None, args.schemas_dir, PACKS_DIRS, args.reference_dir, guides_dir=args.guides_dir,
            host_tests_junit=args.host_tests_junit, specimens=specimens,
        )
    problems = broken_links(pages) + schema_id_problems(pages, site) + candidate_pin_problems(pages)
    if args.check:
        problems += stale_problems(pages, args.out)
    elif not problems:
        write(pages, args.out)
        write_specimens(specimens, args.specimens)
        if args.starlight:
            parts = urlsplit(site.url)
            starlight.write_site(
                pages,
                args.starlight,
                site.api_version,
                site_url=f"{parts.scheme}://{parts.netloc}",
                base=parts.path.rstrip("/") or "/",
            )
            if not args.no_landing:
                try:
                    starlight.write_home(
                        landing_page(pages, site), args.starlight, site.api_version
                    )
                except landing.LandingError as err:
                    problems.append(f"landing page: {err}")
    for problem in problems:
        print(problem, file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    raise SystemExit(main())
