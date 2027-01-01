"""Plugin protocol, plugin manifest and per-plugin reference pages.

The protocol and manifest pages come from the JSON Schemas in ``schemas/<api>/``,
plus the error-code tables of the protocol contract, which the schema cannot
express. A plugin page comes from one ``slopvac-plugin.toml`` manifest, checked
against the manifest schema first.

The loader is a Rust crate. Which files a pack's ``provides`` globs select comes from
``slopvac plugins list --format json`` (``pack_inventory.py``). This module reads those
files itself, to list the rules, styles, genres, taggers and terms inside. It does not
apply the loader's other checks (name rules, size budgets, rule-id uniqueness).
"""

from __future__ import annotations

import json
import posixpath
import re
import tomllib
from collections.abc import Callable, Collection, Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import TYPE_CHECKING
from urllib.parse import urlsplit

import yaml
from mdtext import cell, code, text, untrusted, untrusted_cell
from pack_inventory import Inventory, Provided, refuse_linked_root

if TYPE_CHECKING:
    from referencing import Registry

Pages = dict[str, str]

PROTOCOL_SCHEMA = "plugin-protocol.schema.json"
MANIFEST_SCHEMA = "plugin-manifest.schema.json"
MANIFEST_FILE = "slopvac-plugin.toml"
# The tables of the error-code section, generated from the host code table by
# `slopvac-schemas write`, with the schema that describes them.
CODES_FILE = "plugin-protocol-codes.json"
CODES_SCHEMA = "plugin-protocol-codes.schema.json"


# ---------------------------------------------------------------------------
# Schema access


def _qualify(node: object, name: str) -> object:
    """Copy of ``node`` with every local ``$ref`` pointing at file ``name``."""
    if isinstance(node, dict):
        return {
            key: (
                f"{name}{value}"
                if key == "$ref" and isinstance(value, str) and value.startswith("#")
                else _qualify(value, name)
            )
            for key, value in node.items()
        }
    if isinstance(node, list):
        return [_qualify(item, name) for item in node]
    return node


class SchemaSet:
    """The committed schemas, with every ``$ref`` made absolute to a file name."""

    def __init__(self, schemas_dir: Path) -> None:
        self.raw: dict[str, dict] = {}
        self.docs: dict[str, dict] = {}
        for path in sorted(schemas_dir.glob("*.schema.json")):
            doc = json.loads(path.read_text())
            self.raw[path.name] = doc
            self.docs[path.name] = _qualify(doc, path.name)  # type: ignore[assignment]

    def registry(self) -> Registry:
        """A ``referencing`` registry that holds every committed schema at its ``$id``."""
        from referencing import Registry, Resource
        from referencing.jsonschema import DRAFT202012

        return Registry().with_resources(
            [(doc["$id"], Resource.from_contents(doc, DRAFT202012)) for doc in self.raw.values()]
        )

    def doc(self, name: str) -> dict:
        if name not in self.docs:
            raise SystemExit(f"schema {name} is missing")
        return self.docs[name]

    def defs(self, name: str) -> dict:
        return self.doc(name).get("$defs", {})

    def resolve(self, node: dict) -> tuple[dict, str | None]:
        """Follow ``$ref`` links. Local keys override the target's."""
        name = None
        while "$ref" in node:
            file, _, fragment = node["$ref"].partition("#")
            target: dict = self.doc(file)
            for part in [p for p in fragment.split("/") if p]:
                target = target[part]
            name = fragment.rsplit("/", 1)[-1] or name
            node = _merge(target, {k: v for k, v in node.items() if k != "$ref"})
        return node, name

    def properties(self, node: dict) -> tuple[dict[str, dict], set[str]]:
        """Properties and required names, with every ``allOf`` branch folded in."""
        merged: dict[str, dict] = {}
        required: set[str] = set()
        node, _ = self.resolve(node)
        for part in node.get("allOf", []):
            props, req = self.properties(part)
            for key, value in props.items():
                merged[key] = _merge(merged.get(key, {}), value)
            required |= req
        for key, value in node.get("properties", {}).items():
            merged[key] = _merge(merged.get(key, {}), value)
        required |= set(node.get("required", []))
        return merged, required


def _merge(base: dict, own: object) -> dict:
    """``own`` over ``base``. A bare ``true`` keeps the base unchanged."""
    if not isinstance(own, dict):
        return base
    merged = dict(base)
    for key, value in own.items():
        if key == "properties" and isinstance(base.get("properties"), dict):
            merged[key] = {
                name: _merge(base["properties"].get(name, {}), item)
                for name, item in {**base["properties"], **value}.items()
            }
        else:
            merged[key] = value
    return merged


# ---------------------------------------------------------------------------
# Field tables


@dataclass(frozen=True)
class Row:
    name: str
    type: str
    required: bool
    constraints: str
    description: str


def _constraints(node: dict) -> str:
    parts = []
    for key, label in (
        ("minimum", "minimum"),
        ("maximum", "maximum"),
        ("minLength", "minimum length"),
        ("minItems", "minimum items"),
    ):
        if key in node:
            parts.append(f"{label} {node[key]}")
    if node.get("uniqueItems"):
        parts.append("unique items")
    if "format" in node:
        parts.append(f"format {node['format']}")
    pattern = node.get("pattern")
    if pattern and len(pattern) <= 60:
        parts.append(f"pattern `{pattern}`")
    return "; ".join(parts)


class Renderer:
    def __init__(self, schemas: SchemaSet, link_defs_of: str | None = None) -> None:
        self.schemas = schemas
        self.link_defs_of = link_defs_of

    def type_text(self, node: dict) -> str:
        resolved, name = self.schemas.resolve(node)
        if "enum" in resolved:
            base = "one of " + ", ".join(f"`{json.dumps(v)}`" for v in resolved["enum"])
        elif "const" in resolved:
            base = f"`{json.dumps(resolved['const'])}`"
        elif variants := resolved.get("oneOf") or resolved.get("anyOf"):
            base = " or ".join(self.type_text(v) for v in variants)
        elif resolved.get("type") == "array":
            base = f"array of {self.type_text(resolved.get('items', {}))}"
        elif "type" in resolved:
            base = str(resolved["type"])
        else:
            structured = {"properties", "allOf"} & resolved.keys()
            base = "object" if structured else "any"
        if name and name != "items":
            prefix = f"{self.link_defs_of}#/$defs/" if self.link_defs_of else None
            linked = prefix is not None and node.get("$ref", "").startswith(prefix)
            label = f"[`{name}`](#{name.lower()})" if linked else f"`{name}`"
            return f"{base} ({label})" if not base.startswith("array") else base
        return base

    def rows(self, node: dict, prefix: str = "") -> list[Row]:
        props, required = self.schemas.properties(node)
        rows = []
        for name, prop in props.items():
            resolved, _ = self.schemas.resolve(prop)
            rows.append(
                Row(
                    prefix + name,
                    self.type_text(prop),
                    name in required,
                    _constraints(resolved),
                    resolved.get("description", ""),
                )
            )
            inline = prop
            suffix = ""
            if resolved.get("type") == "array" and "$ref" not in prop:
                inline, suffix = resolved.get("items", {}), "[]"
            if "$ref" not in inline and ("properties" in inline or "allOf" in inline):
                rows += self.rows(inline, f"{prefix}{name}{suffix}.")
        return rows


def _table(rows: list[Row]) -> list[str]:
    lines = [
        "| Field | Type | Required | Constraints | Description |",
        "| --- | --- | --- | --- | --- |",
    ]
    for row in rows:
        lines.append(
            f"| `{row.name}` | {cell(row.type)} | {'yes' if row.required else 'no'} "
            f"| {cell(row.constraints)} | {cell(row.description)} |"
        )
    return lines


def _first_sentence(value: str) -> str:
    one = " ".join(value.split())
    match = re.search(r"\.(\s|$)", one)
    return one[: match.start() + 1] if match else one


# ---------------------------------------------------------------------------
# Protocol reference


@dataclass(frozen=True)
class Method:
    name: str
    request: bool
    params: str | None
    result: str | None
    summary: str


def _call_methods(schemas: SchemaSet) -> list[Method]:
    defs = schemas.defs(PROTOCOL_SCHEMA)
    methods = []
    for entry in defs["Call"]["allOf"]:
        name = entry["if"]["properties"]["method"]["const"]
        then = entry["then"]
        request = "id" in then.get("required", [])
        ref = then.get("properties", {}).get("params", {}).get("$ref")
        params = ref.rsplit("/", 1)[-1] if ref else None
        result = None
        if request:
            candidate = (params or "").removesuffix("Params") + "Result"
            # A request with no result def, such as shutdown, answers null.
            result = candidate if candidate in defs else None
        summary = ""
        if params:
            description = " ".join(defs[params].get("description", "").split())
            summary = _first_sentence(description.removeprefix(f"{name}. "))
        methods.append(Method(name, request, params, result, summary))
    return methods


def _def_link(name: str | None) -> str:
    return f"[`{name}`](#{name.lower()})" if name else "none"


def _error_tables(
    reference: Path, schemas: SchemaSet
) -> tuple[list[tuple[str, str, str]], list[tuple[str, str]]]:
    """Numeric error codes and host-only diagnostics, from the generated data file.

    `slopvac-schemas` writes the file from the host's code table, so the site reads data
    and parses no Markdown. The file must match its generated schema.
    """
    path = reference / CODES_FILE
    if not path.is_file():
        raise SystemExit(f"{path}: plugin-protocol-codes data file not found")
    try:
        data = json.loads(path.read_text())
    except (OSError, ValueError) as err:
        raise SystemExit(f"{path}: plugin-protocol-codes data file is not JSON: {err}") from err
    _check_codes(path, data, schemas)
    codes = [(str(r["code"]), r["slopvac_code"], r["meaning"]) for r in data["rpc"]]
    diagnostics = [(r["slopvac_code"], r["cause"]) for r in data["host"]]
    if not codes or not diagnostics:
        raise SystemExit(f"{path}: plugin-protocol-codes data file has an empty table")
    return codes, diagnostics


def _check_codes(path: Path, data: object, schemas: SchemaSet) -> None:
    from jsonschema import Draft202012Validator

    schema = schemas.raw.get(CODES_SCHEMA)
    if schema is None:
        raise SystemExit(f"schema {CODES_SCHEMA} is missing")
    errors = sorted(
        Draft202012Validator(schema).iter_errors(data),
        key=lambda e: list(e.absolute_path),
    )
    if errors:
        detail = "; ".join(
            f"{'/'.join(map(str, e.absolute_path)) or '(root)'}: {e.message}"
            for e in errors
        )
        raise SystemExit(
            f"{path}: plugin-protocol-codes data file does not match {CODES_SCHEMA}: {detail}"
        )


def _protocol_intro(description: str, contract_url: str | None) -> list[str]:
    lines = ["# Plugin protocol v1", "", description, ""]
    if contract_url:
        lines += [f"This page lists the wire messages. The [protocol contract]({contract_url}) states what they mean.", ""]
    return lines


def generate_protocol(schemas: SchemaSet, reference_dir: Path, contract_url: str | None = None) -> Pages:
    root = schemas.doc(PROTOCOL_SCHEMA)
    defs = schemas.defs(PROTOCOL_SCHEMA)
    renderer = Renderer(schemas, link_defs_of=PROTOCOL_SCHEMA)
    methods = _call_methods(schemas)
    lines = _protocol_intro(text(root["description"]), contract_url)

    lifecycle = [m for m in methods if "/" not in m.name or m.name.startswith("$/")]
    hooks = [m for m in methods if m not in lifecycle]
    lines += [
        "## Lifecycle methods",
        "",
        "| Method | Type | Params | Result | Summary |",
        "| --- | --- | --- | --- | --- |",
    ]
    for m in lifecycle:
        kind = "request" if m.request else "notification"
        result = (
            _def_link(m.result) if m.result else ("`null`" if m.request else "none")
        )
        lines.append(
            f"| `{m.name}` | {kind} | {_def_link(m.params)} | {result} | {cell(m.summary)} |"
        )

    lines += [
        "",
        "## Hook points",
        "",
        text(defs["HookKind"]["description"]),
        "",
        "| Kind | Method | Params | Result | Summary |",
        "| --- | --- | --- | --- | --- |",
    ]
    for m in hooks:
        kind = m.name.split("/", 1)[0]
        lines.append(
            f"| `{kind}` | `{m.name}` | {_def_link(m.params)} "
            f"| {_def_link(m.result)} | {cell(m.summary)} |"
        )
    lines += ["", text(defs["HookId"]["description"])]

    lines += [
        "",
        "## Capabilities",
        "",
        text(defs["FeatureName"]["description"]),
        "",
        "### Declaration before spawn",
        "",
        text(defs["PluginDeclaration"]["description"]),
        "",
        *_table(renderer.rows(defs["PluginDeclaration"])),
        "",
        "### Offer from the host",
        "",
        text(defs["InitializeParams"]["description"]),
        "",
        *_table(renderer.rows(defs["InitializeParams"])),
        "",
        "### Reply from the plugin",
        "",
        text(defs["InitializeResult"]["description"]),
        "",
        *_table(renderer.rows(defs["InitializeResult"])),
    ]

    codes, diagnostics = _error_tables(reference_dir, schemas)
    lines += [
        "",
        "## Errors",
        "",
        text(defs["ErrorObject"]["description"]),
        "",
        "| Code | `slopvac_code` | Meaning |",
        "| --- | --- | --- |",
    ]
    lines += [f"| {num} | `{slug}` | {cell(meaning)} |" for num, slug, meaning in codes]
    lines += [
        "",
        "The host raises these codes in its own diagnostics. They have no numeric code.",
        "",
        "| `slopvac_code` | Cause |",
        "| --- | --- |",
    ]
    lines += [f"| `{slug}` | {cell(cause)} |" for slug, cause in diagnostics]
    lines += ["", text(defs["ErrorResponse"]["description"])]

    lines += ["", "## Definitions"]
    for name, definition in defs.items():
        lines += ["", f"### {name}", "", text(definition.get("description", ""))]
        rows = renderer.rows(definition)
        if rows:
            lines += ["", *_table(rows)]
        else:
            lines += ["", f"Type: {renderer.type_text(definition)}."]
            constraints = _constraints(definition)
            if constraints:
                lines += ["", f"Constraints: {text(constraints)}."]
    return {"plugins/protocol.md": "\n".join(lines).replace("\n\n\n", "\n\n") + "\n"}


# ---------------------------------------------------------------------------
# Manifest reference


def _kind_rules(schemas: SchemaSet) -> list[str]:
    """Plain-language form of the manifest's ``kind`` / ``plugin`` condition."""
    rules = []
    for entry in schemas.doc(MANIFEST_SCHEMA).get("allOf", []):
        try:
            kind = entry["if"]["properties"]["kind"]["const"]
            needs = entry["then"]["required"]
            forbids = entry["else"]["not"]["required"]
        except KeyError as error:
            raise SystemExit(
                f"{MANIFEST_SCHEMA}: unrecognised condition in allOf (missing {error})"
            ) from error
        rules.append(
            f"- When `kind` is `{kind}`, the manifest requires "
            f"{', '.join(f'`{n}`' for n in needs)}."
        )
        rules.append(
            f"- For any other kind, the manifest forbids "
            f"{', '.join(f'`{n}`' for n in forbids)}."
        )
    return rules


def _extension_note(node: dict) -> str:
    patterns = list(node.get("patternProperties", {}))
    if patterns == ["^x-"] and node.get("additionalProperties") is False:
        return (
            "Keys that start with `x-` are extensions and readers ignore them. "
            "Every other undeclared key is an error."
        )
    return ""


def generate_manifest(schemas: SchemaSet) -> Pages:
    root = schemas.doc(MANIFEST_SCHEMA)
    renderer = Renderer(schemas)
    lines = [
        "# Plugin manifest",
        "",
        text(root["description"]),
        "",
        "## Top-level fields",
        "",
        *_table(renderer.rows(root)),
    ]
    rules = _kind_rules(schemas)
    note = _extension_note(root)
    if rules or note:
        lines += ["", "## Rules", "", *rules]
        if note:
            lines += ["", text(note)]

    props, _ = schemas.properties(root)
    for name, prop in props.items():
        target = prop
        resolved, _ = schemas.resolve(prop)
        if resolved.get("type") == "array":
            target = resolved.get("items", {})
        section, _ = schemas.resolve(target)
        if "$ref" not in target or not ("properties" in section or "allOf" in section):
            continue
        described = resolved.get("description") or section.get("description", "")
        lines += ["", f"## `{name}`", "", text(described)]
        lines += ["", *_table(renderer.rows(target))]
        note = _extension_note(section)
        if note:
            lines += ["", text(note)]
    return {"plugins/manifest.md": "\n".join(lines) + "\n"}


# ---------------------------------------------------------------------------
# Plugin pages


def load_manifests(
    packs_dirs: Path | Sequence[Path], extra: Sequence[Path] = ()
) -> dict[str, tuple[Path, dict]]:
    """Every ``<packs_dir>/*/slopvac-plugin.toml`` and every manifest in ``extra``,
    keyed by pack id."""
    dirs = [packs_dirs] if isinstance(packs_dirs, Path) else list(packs_dirs)
    paths = [m for d in dirs for m in sorted(d.glob(f"*/{MANIFEST_FILE}"))] + list(extra)
    manifests: dict[str, tuple[Path, dict]] = {}
    for path in paths:
        refuse_linked_root(path.parent, path.name)
        data = tomllib.loads(path.read_text())
        pack_id = data.get("id")
        if not isinstance(pack_id, str):
            raise SystemExit(f"{path}: manifest has no string id")
        if pack_id in manifests:
            raise SystemExit(
                f"{path}: plugin id {pack_id} also appears in {manifests[pack_id][0]}"
            )
        manifests[pack_id] = (path, data)
    return manifests


def _validate(schemas: SchemaSet, path: Path, manifest: dict) -> None:
    from jsonschema import Draft202012Validator

    validator = Draft202012Validator(
        schemas.raw[MANIFEST_SCHEMA], registry=schemas.registry()
    )
    errors = sorted(
        validator.iter_errors(manifest), key=lambda e: list(e.absolute_path)
    )
    if errors:
        detail = "; ".join(
            f"{'/'.join(map(str, e.absolute_path)) or '(root)'}: {e.message}"
            for e in errors
        )
        raise SystemExit(f"{path}: manifest does not match {MANIFEST_SCHEMA}: {detail}")
    _check_homepage(path, manifest.get("homepage"))


def _check_homepage(path: Path, homepage: object) -> None:
    """The schema marks homepage as a URI but does not check it. A page shows
    it as text, so it must be a plain http(s) URL with nothing odd in it."""
    if homepage is None:
        return
    parts = urlsplit(str(homepage))
    plain = (
        parts.scheme in ("http", "https")
        and parts.netloc
        and not re.search(r"[\s\x00-\x1f\x7f`]", str(homepage))
        and ".." not in str(homepage)
    )
    if not plain:
        raise SystemExit(
            f"{path}: homepage must be an http or https URL without whitespace, "
            f"backticks or '..': {str(homepage)!r}"
        )


def free(value: object) -> str | None:
    return None if value is None else code(value, in_table=True)


# The format of each kind of file, which the kind fixes. Categories are the exception:
# the loader picks their format by suffix (``pack.rs:514``, ``ruleset.rs:795``).
FORMATS = {
    "categories": "suffix",
    "styles": "toml",
    "terms": "toml",
    "genres": "yaml",
    "taggers": "yaml",
}


CATEGORY_SUFFIXES = {
    ".json": "json",
    ".yaml": "yaml",
    ".yml": "yaml",
    ".toml": "toml",
}


def _read_data(path: Path, key: str) -> dict:
    try:
        raw = path.read_text(encoding="utf-8")
        fmt = FORMATS[key]
        if fmt == "suffix":
            fmt = CATEGORY_SUFFIXES.get(path.suffix)
            if fmt is None:
                raise ValueError("category files end in .json, .yaml, .yml or .toml")
        if fmt == "json":
            data = json.loads(raw)
        elif fmt == "toml":
            data = tomllib.loads(raw)
        else:
            data = yaml.safe_load(raw)
    except (OSError, ValueError, yaml.YAMLError) as err:
        raise SystemExit(f"{path}: cannot read pack file: {err}") from err
    if not isinstance(data, dict):
        raise SystemExit(f"{path}: pack file is not a mapping")
    return data


# The kinds whose files a pack page opens, with the list each one shows.
CONTENT_KEYS = ("categories", "styles", "genres", "taggers", "terms")


@dataclass(frozen=True)
class PackFiles:
    """Where a pack's files are. ``roots`` maps a ``provides`` key to the directory
    that holds the files of that kind, with the leading ``<key>/`` of each path
    dropped. A key not in ``roots`` reads under ``root``."""

    root: Path
    roots: dict[str, Path] | None = None

    def path(self, key: str, entry: str, pack: str) -> Path:
        """The file that the loader found for ``entry``, a path it listed under ``key``."""
        if entry.startswith("/") or ".." in entry.split("/") or "\\" in entry:
            raise SystemExit(f"{pack}: provides path leaves the pack: {entry!r}")
        override = (self.roots or {}).get(key)
        if override is None:
            return self.root / entry
        _, _, rest = entry.partition("/")
        return override / rest


@dataclass
class PackContents:
    categories: list[dict]
    styles: list[tuple[str, dict]]
    genres: list[dict]
    taggers: list[dict]
    terms: list[dict]


def load_contents(manifest: dict, files: PackFiles, provided: Provided) -> PackContents:
    """Open every data file the loader found for a manifest, for the kinds a page lists.

    ``provided`` holds the files of each kind with the globs expanded and each file once, as
    ``slopvac plugins list --format json`` gives them.
    """
    pack = str(manifest["id"])
    loaded: dict[str, list[tuple[Path, dict]]] = {}
    for key in CONTENT_KEYS:
        paths = [files.path(key, entry, pack) for entry in provided[key]]
        loaded[key] = [(path, _read_data(path, key)) for path in paths]
    terms = []
    for path, data in loaded["terms"]:
        entries = data.get("terms", [])
        if not isinstance(entries, list):
            raise SystemExit(f"{path}: `terms` is not a list")
        terms += [t for t in entries if isinstance(t, dict)]
    return PackContents(
        categories=[d for _, d in loaded["categories"]],
        styles=[(p.stem, d) for p, d in loaded["styles"]],
        genres=[d for _, d in loaded["genres"]],
        taggers=[d for _, d in loaded["taggers"]],
        terms=terms,
    )


RuleLink = Callable[[str, str], "str | None"]


def _tagger_scope(tagger: dict) -> str:
    """The scope a structural tagger tags at: ``sentence`` unless it sets one.

    A lexical tagger (``match``) has no scope, so its cell stays empty
    (``declarative.rs:230``, ``docs/contract/plugins.md:84``).
    """
    if "when" not in tagger:
        return ""
    return str(tagger.get("scope") or "sentence")


SEVERITIES = ("error", "warning", "suggestion")


def _severity(category: str, rule: dict) -> str:
    """The level the loader gives `rule`, or a refusal of a level outside the contract.

    A rule that omits `severity` gets `suggestion` when it is a judgement rule and
    `warning` otherwise (`crates/slopvac-rules/src/model.rs:1439-1444`). The contract
    has three levels (`docs/contract/rules.md`, "Severity").
    """
    value = rule.get("severity")
    if value is None:
        match = rule.get("match")
        judgement = isinstance(match, dict) and match.get("kind") == "judgement"
        return "suggestion" if judgement else "warning"
    if value not in SEVERITIES:
        raise SystemExit(
            f"category {category!r}, rule {rule.get('id', '')!r}: severity {value!r} "
            f"is not one of {', '.join(SEVERITIES)}"
        )
    return value


def _provides_summary(contents: PackContents) -> str:
    """What a pack provides, as counts of the files the loader found: one short cell."""
    parts = []
    if contents.categories:
        rules = sum(len(c.get("rules", [])) for c in contents.categories)
        parts.append(f"{rules} rules in {len(contents.categories)} categories")
    for count, noun in (
        (len(contents.styles), "styles"),
        (len(contents.genres), "genres"),
        (len(contents.taggers), "taggers"),
        (len(contents.terms), "terms"),
    ):
        if count:
            parts.append(f"{count} {noun}")
    return "; ".join(parts)


def _index_row(manifest: dict, contents: PackContents, install: str) -> str:
    """One row of the plugins index. Every manifest value is untrusted."""
    pack_id = manifest["id"]
    return (
        f"| [{pack_id}]({pack_id}/index.md) | {cell(manifest['version'])} "
        f"| {cell(manifest['kind'])} "
        f"| {untrusted_cell(manifest.get('description', ''))} "
        f"| {_provides_summary(contents) or 'No data files'} | {install} |"
    )


AVAILABILITY = ("Built in", "In the plugin index", "Source only")


def _availability_tables(rows: Mapping[str, list[str]]) -> list[str]:
    """One table of plugins for each availability that has any."""
    lines: list[str] = []
    for heading, found in rows.items():
        if found:
            lines += ["", f"## {heading}", "", "| Plugin | Version | Kind | Description | Provides | Install |",
                      "| --- | --- | --- | --- | --- | --- |", *found]
    return lines


def _install_cell(
    pack_id: str, is_core: bool, manifest: Path, indexed_dir: Path | None, source_url: str | None
) -> tuple[str, str]:
    """The availability group and install column: how a user gets the plugin."""
    if is_core:
        return "Built in", "Built in"
    if indexed_dir is not None and manifest.parent.parent.resolve() == indexed_dir.resolve():
        return "In the plugin index", code(f"slopvac plugins add {pack_id}", in_table=True)
    root = Path(__file__).resolve().parents[2]
    directory = manifest.parent.resolve()
    if source_url is None or not directory.is_relative_to(root):
        return "Source only", "Not in the plugin index"
    link = f"[source]({source_url}/{directory.relative_to(root).as_posix()})"
    return "Source only", f"Not in the plugin index. Copy it from its {link}."


@dataclass(frozen=True)
class RuleFacts:
    """What a pack page knows of its rules beyond the files: the page each rule links to, and
    the qualified ids of the rules that ship off. Only the core pack has either."""

    link: RuleLink | None = None
    off: Collection[str] = ()


# The facts of a pack other than core.
NO_RULE_FACTS = RuleFacts()


@dataclass(frozen=True)
class RuleTable:
    """How a pack page names its rules: by the qualified id ``<plugin>:<category>.<rule>``
    (contract plugins.md section 2), with the pack's ``RuleFacts``."""

    pack_id: str
    page: str
    facts: RuleFacts

    def row(self, category: str, rule: dict) -> str:
        rid = str(rule.get("id", ""))
        qualified = f"{self.pack_id}:{category}.{rid}"
        target = self.facts.link(category, rid) if self.facts.link else None
        label = code(qualified, in_table=True)
        if target:
            label = f"[{label}]({posixpath.relpath(target, posixpath.dirname(self.page))})"
        level = code(_severity(category, rule), in_table=True)
        if qualified in self.facts.off:
            level = f"{code('off', in_table=True)} ({level} when enabled)"
        return f"| {label} | {untrusted_cell(rule.get('name', ''))} | {level} |"


def _rule_lines(categories: Sequence[dict], table: RuleTable) -> list[str]:
    """The Rules section: one table per category, each rule by its qualified id."""
    total = sum(len(c.get("rules", [])) for c in categories)
    lines = ["", "## Rules", "", f"{total} rules in {len(categories)} categories."]
    for category in categories:
        cid = str(category.get("id", ""))
        lines += ["", f"### {code(cid)}", ""]
        for key in ("title", "description"):
            if category.get(key):
                lines += [untrusted(category[key]), ""]
        lines += ["| Rule | Name | Severity |", "| --- | --- | --- |"]
        lines += [table.row(cid, rule) for rule in category.get("rules", [])]
    return lines


def _content_lines(contents: PackContents, table: RuleTable) -> list[str]:
    """The sections that list what a pack provides. Every value is untrusted."""
    lines: list[str] = []
    if contents.categories:
        lines += _rule_lines(contents.categories, table)
    if contents.styles:
        lines += ["", "## Styles", "", "| Style | Description |", "| --- | --- |"]
        lines += [
            f"| {code(name, in_table=True)} | {untrusted_cell(data.get('description', ''))} |"
            for name, data in contents.styles
        ]
    if contents.genres:
        lines += ["", "## Genres", "", "| Genre | Extends | Description |", "| --- | --- | --- |"]
        lines += [
            f"| {code(g.get('id', ''), in_table=True)} "
            f"| {', '.join(code(e, in_table=True) for e in g.get('extends', [])) or ''} "
            f"| {untrusted_cell(g.get('description', ''))} |"
            for g in contents.genres
        ]
    if contents.taggers:
        lines += ["", "## Taggers", "", "| Tagger | Tag | Scope |", "| --- | --- | --- |"]
        lines += [
            f"| {code(t.get('id', ''), in_table=True)} "
            f"| {code(t.get('tag', ''), in_table=True)} "
            f"| {code(_tagger_scope(t), in_table=True) if 'when' in t else ''} |"
            for t in contents.taggers
        ]
    if contents.terms:
        lines += ["", "## Terms", "", "| Term | Kind | Case sensitive |", "| --- | --- | --- |"]
        lines += [
            f"| {code(t.get('term', ''), in_table=True)} "
            f"| {untrusted_cell(t.get('kind', ''))} "
            f"| {'yes' if t.get('case_sensitive') else 'no'} |"
            for t in contents.terms
        ]
    return lines


def _pack_page(
    manifest: dict,
    known: set[str],
    artifact_keys: list[str],
    contents: PackContents | None = None,
    rule_facts: RuleFacts = NO_RULE_FACTS,
) -> str:
    """One pack's page. Every manifest value is untrusted, so none is written raw."""
    plugin = manifest.get("plugin")
    # The schema pins version, kind and API to safe forms. License and homepage are free text.
    facts = [
        ("Version", cell(manifest["version"])),
        ("Kind", cell(manifest["kind"])),
        ("Extension API", cell(manifest["slopvac_api"])),
        ("License", free(manifest.get("license"))),
        ("Homepage", free(manifest.get("homepage"))),
    ]
    lines = [f"# {untrusted(manifest['id'])}", ""]
    if manifest.get("description"):
        lines += [untrusted(manifest["description"]), ""]
    lines += ["| Field | Value |", "| --- | --- |"]
    lines += [f"| {label} | {value} |" for label, value in facts if value is not None]

    lines += ["", "## Provides", ""]
    provides = manifest.get("provides", {})
    declared = [(key, provides[key]) for key in artifact_keys if provides.get(key)]
    if declared:
        for kind, paths in declared:
            lines.append(f"- {kind}: " + ", ".join(code(p) for p in paths))
    else:
        lines.append("This plugin declares no data files.")
    if contents is not None:
        page = f"plugins/bundled/{manifest['id']}/index.md"
        lines += _content_lines(
            contents, RuleTable(str(manifest["id"]), page, rule_facts)
        )

    requires = manifest.get("requires", [])
    if requires:
        lines += ["", "## Requires", ""]
        for item in requires:
            name = (
                f"[{code(item['id'])}](../{item['id']}/index.md)"
                if item["id"] in known
                else code(item["id"])
            )
            lines.append(f"- {name} {code(item['version'])}")

    if plugin:
        command = " ".join([plugin["command"], *plugin.get("args", [])])
        features = plugin.get("features", {})
        lines += [
            "",
            "## Plugin",
            "",
            f"Command: {code(command)}",
            "",
            f"Declared network requirement: {'yes' if plugin.get('network') else 'no'}",
            "",
            (
                "An offline run does not start a plugin that declares one. The declaration "
                "does not limit what a started plugin can reach."
            ),
        ]
        if plugin.get("env"):
            lines += ["", "Environment variables the plugin may receive:", ""]
            lines += [f"- {code(name)}" for name in plugin["env"]]
        lines += ["", "### Hooks", ""]
        if plugin.get("hooks"):
            lines += ["| Kind | Id |", "| --- | --- |"]
            lines += [
                f"| {code(h['kind'], in_table=True)} | {code(h['id'], in_table=True)} |"
                for h in plugin["hooks"]
            ]
        else:
            lines.append("The plugin declares no hooks.")
        for label in ("required", "optional"):
            names = features.get(label, [])
            shown = ", ".join(code(n) for n in names) if names else "none"
            lines += ["", f"Features {label}: {shown}"]
    lines += [
        "",
        (
            "See the [manifest reference](../../manifest.md) for every field and the "
            "[protocol reference](../../protocol.md) for hook kinds."
        ),
    ]
    return "\n".join(lines) + "\n"


def _add_engine_categories(
    contents: PackContents, categories: Sequence[dict], *, is_core: bool
) -> None:
    """Add to the core ``contents`` the listed categories that no category file holds."""
    if not is_core:
        return
    in_files = {c.get("id") for c in contents.categories}
    contents.categories += [c for c in categories if c["id"] not in in_files]


def generate_packs(
    schemas: SchemaSet,
    packs_dir: Path | Sequence[Path],
    *,
    core: tuple[Path, dict[str, Path]] | None = None,
    core_version: str | None = None,
    rule_link: RuleLink | None = None,
    inventory: Callable[[dict[str, Path]], Inventory],
    indexed_dir: Path | None = None,
    source_url: str | None = None,
    core_categories: Sequence[dict] = (),
    core_off_rules: Collection[str] = (),
) -> Pages:
    """One page per pack, listing the rules, styles, genres, taggers and terms it provides.

    ``core`` is the core pack: its ``slopvac-plugin.toml`` and the directories that
    hold the style, genre and tagger files, which the binary embeds from other
    crates. ``rule_link`` maps a category id and rule id to the page of that rule,
    or None when the rule has no page. Only the core pack links its rules.
    ``indexed_dir`` is the directory whose plugins the default plugin index lists
    (``plugins/<name>/slopvac-plugin.toml``, plugin-index.md section 2). Only a plugin there gets
    an install line. ``inventory`` maps the id and directory of each pack to the files the loader finds for
    it (``pack_inventory.collect``). ``core_version`` is the binary's version, which the loader writes over the
    ``version`` of the core manifest (pack.rs:445-447, contract plugins.md section 9).
    ``core_categories`` are the categories of the core plugin as the binary lists them, in the
    shape of a category file. The engine builds some, such as ``terms`` and ``diagram``, with no
    file in the core pack, and the core page lists those too. ``core_off_rules`` are the
    qualified ids of the core rules that ship off (``effective_severity`` in the binary's
    listing); the core page shows them as off, with the level they take when enabled.
    """
    if core and not core_version:
        raise SystemExit("the core pack needs the binary's version")
    core_manifest = core[0] / MANIFEST_FILE if core else None
    manifests = load_manifests(packs_dir, [core_manifest] if core_manifest else [])
    # The loader accepts the reserved id `core` for the built-in pack alone
    # (manifest.rs:585-594, `parse_allowing_core`). Every other rule of the schema
    # applies to it, so check it under a stand-in id.
    for path, data in manifests.values():
        if path == core_manifest:
            _validate(schemas, path, {**data, "id": "core-pack"})
            data["version"] = core_version
        else:
            _validate(schemas, path, data)
    # The artifact kinds a manifest may list, in schema order. Extension keys
    # (x-) are not file lists and never reach the page.
    provides_schema = schemas.defs(MANIFEST_SCHEMA)["Provides"]
    artifact_keys = list(schemas.properties(provides_schema)[0])
    inventoried = inventory(
        {i: p.parent for i, (p, _) in manifests.items() if p != core_manifest}
    )
    pages: Pages = {}
    known = set(manifests)
    core_facts = RuleFacts(rule_link, core_off_rules)
    index = ["# Bundled plugins", ""]
    if manifests:
        index += [
            "One page per bundled plugin, generated from its manifest and the files it provides.",
            "",
            "The install line adds the plugin to the project config, locks its version and "
            "installs it. Slopvac loads an installed plugin only after its content hash is "
            "trusted: run `slopvac plugins trust <id>`, or in CI name the hash in "
            "`SLOPVAC_TRUST`.",
            "",
            "To use a source-only plugin, copy its directory into the project and add it with "
            "`slopvac plugins add <id> --source ./<dir>`. A data plugin added that way is read in "
            "place and trusted by its location, so an edit needs no new trust.",
        ]
    else:
        index.append("No plugins are bundled with this build.")
    rows: dict[str, list[str]] = {heading: [] for heading in AVAILABILITY}
    for pack_id, (path, data) in sorted(manifests.items()):
        is_core = core is not None and path == core_manifest
        files = PackFiles(path.parent, core[1] if is_core and core else None)
        contents = load_contents(data, files, inventoried["core" if is_core else pack_id])
        _add_engine_categories(contents, core_categories, is_core=is_core)
        # A folder per plugin keeps the page clear of bundled/index.md, whatever the
        # id, and the public route stays /plugins/bundled/<id>/.
        pages[f"plugins/bundled/{pack_id}/index.md"] = _pack_page(
            data, known, artifact_keys, contents, core_facts if is_core else NO_RULE_FACTS
        )
        heading, install = _install_cell(pack_id, is_core, path, indexed_dir, source_url)
        rows[heading].append(_index_row(data, contents, install))
    index += _availability_tables(rows)
    pages["plugins/bundled/index.md"] = "\n".join(index) + "\n"
    return pages
