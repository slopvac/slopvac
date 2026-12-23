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
from collections.abc import Callable, Collection, Mapping, Sequence
from dataclasses import dataclass
from functools import cache
from pathlib import Path
from urllib.parse import urlsplit

import example_pages
import fragments
import guide_pages
import host_gates
import landing
import llms
import mdlinks
import pack_inventory
import plugin_pages
import recipe_pages
import scenarios
import sdk_pages
import starlight
import validation_plugin_pages
from mdtext import cell as _cell
from mdtext import code, untrusted, untrusted_cell
from mdtext import one_line as _one_line
from mdtext import text as _text

ROOT = Path(__file__).resolve().parents[2]
SCHEMAS_DIR = ROOT / "schemas" / "v3"
REMOVED_RULES_FILE = ROOT / "docs" / "contract" / "compat" / "removed-rules.toml"
DEFAULT_OUT = ROOT / "build" / "site-src"
# Plugin manifests to document: the example plugin and the first-party data
# plugins, plus the core pack the binary embeds. The binary takes the style,
# genre and tagger files of the core pack from other crates, so the page reads
# them there.
PACKS_DIRS = [ROOT / "packages" / "slopvac-plugin" / "examples", ROOT / "plugins"]
# The loader gives the core pack the version of the binary, the workspace version.
CORE_VERSION = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
CORE_DIR = ROOT / "crates" / "slopvac-plugin-loader" / "core"
CORE_ROOTS = {
    "styles": ROOT / "crates" / "slopvac-styles" / "presets",
    "genres": ROOT / "crates" / "slopvac-context" / "src" / "builtin" / "genres",
    "taggers": ROOT / "crates" / "slopvac-context" / "src" / "builtin" / "taggers",
}
REFERENCE_DIR = ROOT / "docs" / "reference"
GUIDES_DIR = ROOT / "docs" / "guides"
ACTION_YML = ROOT / "action.yml"
# Repository files that the site publishes as a page. A guide link to one of these
# resolves to the page. Any other repository file is linked at the release tag.
ROUTES = {
    "docs/reference/cli.md": "cli/index.md",
    "docs/reference/error-codes.md": "reference/error-codes.md",
    "docs/contract/plugin-protocol.md": "plugins/protocol.md",
}
# Files of the repository that a guide may embed whole, by embed id.
FILE_EMBEDS = {
    "file/fence-tagger-manifest": ("packages/slopvac-plugin/examples/fence-tagger/slopvac-plugin.toml", "toml"),
    "file/fence-tagger-plugin": ("packages/slopvac-plugin/examples/fence-tagger/plugin.py", "python"),
    "file/workflow-lint": ("examples/github-workflow-lint.yml", "yaml"),
    "file/workflow-reviewdog": ("examples/github-workflow-reviewdog.yml", "yaml"),
    "file/binary-inputs-config": ("examples/binary-inputs.slopvac.toml", "toml"),
    "file/fixer-config": ("examples/fixer.slopvac.toml", "toml"),
}
def release_ref(version: str) -> str:
    """The Git ref that holds a release: candidates are tagged ``rc/v<version>``, finals ``v<version>``."""
    return f"rc/v{version}" if "-rc." in version else f"v{version}"


RELEASE_TAG = release_ref(CORE_VERSION)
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


def _example(number: int, example: dict) -> list[str]:
    note = _one_line(example["note"]) if example.get("note") else ""
    keep = note.startswith("preserve:")
    label = "kept as written" if keep else "flagged"
    lines = ["", f"### Example {number}: {label}", "", *_fenced(example["bad"])]
    good = example.get("good")
    if keep:
        pass
    elif good is None:
        lines += ["", "No rewrite is given."]
    elif not good.strip():
        lines += ["", "Rewrite: delete the text."]
    else:
        lines += ["", "Rewrite:", "", *_fenced(good)]
    if note:
        text = note.removeprefix("preserve:").strip() if keep else note
        lines += [
            "",
            f"{'Reason' if keep else 'Note'}: {html.escape(text, quote=False)}",
        ]
    return lines


def _rule_page(category: dict, rule: dict) -> str:
    local = rule["id"].split(":", 1)[1]
    lines = [
        f"# {_text(rule['name'])}",
        "",
        f"Rule `{local}` in the [{_text(category['title'])}](index.md) category.",
        "",
        "| Field | Value |",
        "| --- | --- |",
        f"| Kind | {_cell(rule['kind'])} |",
        f"| Severity | {_cell(rule['severity'])} |",
        f"| Scope | {_cell(rule['scope'])} |",
        f"| Text type | {_cell(rule['text_type'])} |",
        "",
        "## Message",
        "",
        _message(rule["message"]),
    ]
    if rule.get("fix"):
        lines += ["", "## Fix", "", _text(rule["fix"])]
    if rule.get("examples"):
        lines += ["", "## Examples"]
        for number, example in enumerate(rule["examples"], start=1):
            lines += _example(number, example)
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
        lines += ["", "Note:", "", *_fenced(note)]
    if citation.get("url"):
        lines += ["", f"<{citation['url']}>"]
    for key, label in (("ste_ref", "STE reference"), ("orwell_ref", "Orwell reference")):
        if citation.get(key):
            lines += ["", f"{label}: {code(citation[key])}"]
    return "\n".join(lines) + "\n"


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


def generate_rules(listing: dict, site: Site | None = None) -> Pages:
    """One page per ``core`` rule of ``listing``, plus a category and a root index.

    The ``url`` a rule prints must end with the path of its page, so a report never
    links to a page that is not there.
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
            pages[path] = _rule_page(category, rule)
            cat_lines.append(
                f"- [{_text(rule['name'])}]({rule_name(category_id, local)}.md): `{local}`"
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
            return f"array of {self.kind(node.get('items', {}))}"
        if kind == "object" and isinstance(node.get("additionalProperties"), dict):
            return f"table of {self.kind(node['additionalProperties'])}"
        if kind in (None, "object"):
            return "table"
        return kind if isinstance(kind, str) else " or ".join(kind)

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
                    "none" if default is None else self.literal(default),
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
        key_row = (f"{path}.<name>", self.kind(values), "none", description)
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
        "| Key | Type | Default | Description |",
        "| --- | --- | --- | --- |",
    ]
    for path, kind, default, description in _ConfigSchema(config, common).rows(config):
        key, _, note = path.partition(" ")
        label = code(key, in_table=True) + (" " + note if note else "")
        lines.append(
            f"| {label} | {kind} | {default} | {untrusted_cell(description)} |"
        )
    return {"config/index.md": "\n".join(lines) + "\n"}


SECTIONS = (
    ("Rules", "rules/index.md"),
    ("Styles", "styles/index.md"),
    ("Genres", "genres/index.md"),
    ("Built-in terms", "terms/index.md"),
    ("Plugin protocol", "plugins/protocol.md"),
    ("Plugin manifest", "plugins/manifest.md"),
    ("Bundled plugins", "plugins/bundled/index.md"),
    ("Command line", "cli/index.md"),
    ("Error codes", "reference/error-codes.md"),
    ("Configuration", "config/index.md"),
    ("Schemas", "schemas/index.md"),
)


INDEX_GROUPS = (
    ("Start", ("guides/quick-start.md", "guides/examples.md")),
    ("Integrate", ("guides/ci.md", "guides/agent-integration.md", "guides/agent-setup.md", "guides/output-formats.md", "guides/reviewdog-setup.md")),
    ("Extend", ("guides/writing-plugins.md", "guides/publishing-plugins.md", "guides/binary-inputs.md", "guides/plugin-recipes.md", "guides/validation-plugins.md")),
)


def index_page(pages: Collection[str] | bool = True) -> str:
    """The reference index: start, integrate, extend, then the reference sections.

    It links only pages that exist. A boolean stands for "guides exist" (tests).
    """
    have = (lambda p: pages) if isinstance(pages, bool) else (lambda p: p in pages)
    lines = ["# slopvac reference", ""]
    placed = set()
    for group, members in INDEX_GROUPS:
        shown = [m for m in members if have(m)]
        if shown:
            lines += [f"## {group}", ""]
            lines += [f"- [{_page_title(m)}]({m})" for m in shown]
            lines.append("")
            placed.update(shown)
    if have("guides/index.md"):
        lines += ["- [Guides](guides/index.md)", ""]
    if have("sdk/index.md"):
        lines += ["- [SDKs](sdk/index.md)", ""]
    lines += ["## Reference", ""]
    lines += [f"- [{title}]({path})" for title, path in SECTIONS]
    return "\n".join(lines) + "\n"


def _page_title(path: str) -> str:
    slug = path.removeprefix("guides/").removesuffix(".md")
    return TITLES.get(slug) or slug.replace("-", " ").capitalize()


TITLES = {
    "quick-start": "Quick start",
    "examples": "Examples",
    "ci": "Lint in CI",
    "agent-integration": "Integrate with an agent",
    "agent-setup": "Set up an agent harness",
    "output-formats": "Choose an output format",
    "reviewdog-setup": "Report through reviewdog",
    "writing-plugins": "Write a plugin",
    "publishing-plugins": "Publish a plugin",
    "binary-inputs": "Lint binary inputs",
    "validation-plugins": "Validation plugins",
    "plugin-recipes": "Plugin recipes",
}


def guide_embeds(binary: Path | None) -> dict[str, str]:
    """Every id a guide may embed: CLI fragments, the Action inputs, files and scenarios."""
    out = dict(fragments.cli_fragments(binary or slopvac_binary()))
    out["action-inputs"] = fragments.action_inputs(ACTION_YML)
    for key, (path, lang) in FILE_EMBEDS.items():
        out[key] = fragments.fence((ROOT / path).read_text(encoding="utf-8"), lang)
    for sid, scenario in scenarios.load_all().items():
        # A gated scenario is published only through its own page, when its gate is open.
        if scenario.gate:
            continue
        out[f"scenario/{sid}"] = scenarios.render_scenario(scenario, 3)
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
) -> Pages:
    pages: Pages = {}
    schemas = plugin_pages.SchemaSet(schemas_dir)
    rule_pages = generate_rules(rules if rules is not None else rules_listing(), site)

    def rule_link(category: str, rule: str) -> str | None:
        path = rule_page_path(category, f"{category}.{rule_name(category, rule)}")
        return path if path in rule_pages else None

    generated = (
        rule_pages,
        generate_schemas(site, schemas_dir),
        plugin_pages.generate_protocol(schemas, reference_dir),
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
    examples = {
        **example_pages.generate_examples(scenarios.load_all()),
        **(
            validation_plugin_pages.generate_validation_plugins()
            if validation_plugin_pages.publishable()
            else {}
        ),
    }
    # A section that teaches a host behavior waits for the host tests that prove it.
    gates = host_gates.open_gates(
        host_gates.load_gates(),
        host_tests_junit if host_tests_junit is not None else host_gates.report_from_env(),
    )
    examples.update(recipe_pages.generate_recipe_pages(scenarios.load_all(), gates))
    guides = guide_pages.generate_guides(
        guides_dir,
        REPO_URL,
        tag=RELEASE_TAG,
        embeds=embeds if embeds is not None else guide_embeds(None),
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
    pages["index.md"] = index_page(set(pages))
    pages.update(llms.generate_llms(
            pages, site.url, site.api_version, docs_base=os.environ.get("DOCS_BASE"),
            published=site.sdk_published,
        ))
    return pages


def landing_page(
    pages: Mapping[str, str],
    listing: dict | None = None,
    install: str = "preview",
    published: Callable[[], str | None] = landing.published_version,
) -> landing.Landing:
    """The site's landing page, from ``docs/landing.md``, the rule listing and a real run.

    ``pages`` maps each neutral page path to its text, so the landing page's links can be
    checked against the pages they name. ``install`` is ``"published"`` for a production
    build, which pins the newest wheel on PyPI (``published`` looks it up) and leaves the
    pin out when the lookup fails, or ``"preview"``, which pins the checkout's version and
    says so.
    """
    listing = listing if listing is not None else rules_listing()

    def rule_link(finding: dict) -> str | None:
        plugin, _, local = finding["rule_id"].partition(":")
        path = rule_page_path(finding["category"], local)
        return path if plugin == "core" and path in pages else None

    categories = [c for c in listing["categories"] if c["plugin"] == "core"]
    preview = install != "published"
    version = landing.pypi_version(CORE_VERSION) if preview else published()
    return landing.build(
        pages, page_rules(listing), categories, version, preview, landing.load_facts(),
        slopvac_binary(), rule_link,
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
        "--no-landing",
        action="store_true",
        help="with --starlight, skip the landing page (for builds from test data)",
    )
    parser.add_argument(
        "--install",
        choices=("preview", "published"),
        default="preview",
        help="with --starlight, the landing page's install version: the checkout's, "
        "labelled a preview, or the newest wheel on PyPI (the Pages deploy)",
    )
    args = parser.parse_args(argv)
    site = load_site(args.config)
    # --plugins-dir selects the whole pack set, so it leaves out the core pack of this checkout.
    if args.plugins_dir:
        pages = build(site, None, args.schemas_dir, args.plugins_dir, args.reference_dir, core=None, guides_dir=args.guides_dir, host_tests_junit=args.host_tests_junit)
    else:
        pages = build(
            site, None, args.schemas_dir, PACKS_DIRS, args.reference_dir, guides_dir=args.guides_dir,
            host_tests_junit=args.host_tests_junit,
        )
    problems = broken_links(pages) + schema_id_problems(pages, site)
    if args.check:
        problems += stale_problems(pages, args.out)
    elif not problems:
        write(pages, args.out)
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
                        landing_page(pages, install=args.install), args.starlight, site.api_version
                    )
                except landing.LandingError as err:
                    problems.append(f"landing page: {err}")
    for problem in problems:
        print(problem, file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    raise SystemExit(main())
