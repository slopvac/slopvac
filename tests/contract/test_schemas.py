"""Generic v3 contract harness: every schemas/v3/*.schema.json is checked offline.

Conformance instances live in schemas/v3/conformance/<artifact>/{valid,invalid}/
in native JSON, TOML or YAML. For a schema without a root shape (common), an
instance named ``<Def>--<name>.<ext>`` validates against ``#/$defs/<Def>``.
``invalid/cases.toml`` maps each invalid file to a JSON pointer where validation
must report an error. ``schema-only/`` holds documents that the schema refuses and the
reader accepts on purpose; ``schema-only/cases.toml`` maps each to its pointer, and only this
harness reads the directory. ``reader-only/`` is the mirror image: documents the schema accepts
because JSON Schema cannot state the rule (an unsorted index, a repeated pair); the reader refuses
each at the pointer in ``reader-only/cases.toml``. This harness asserts the schema accepts them (a
recorded gap) and that the keys match the files; the Rust reader tests assert the pointers.
"""

from __future__ import annotations

import json
import tomllib
from pathlib import Path
from typing import Any

import pytest
import yaml
from jsonschema import Draft202012Validator
from schema_registry import SCHEMA_DIR, SCHEMA_FILES, load_schema, registry

# Every $id is schema_base from docs/site.toml plus the file name (owner decision D1).
BASE = tomllib.loads((SCHEMA_DIR.parents[1] / "docs" / "site.toml").read_text())["schema_base"]
DIALECT = "https://json-schema.org/draft/2020-12/schema"
CONFORMANCE = SCHEMA_DIR / "conformance"
LOADERS = {
    ".json": json.loads,
    ".toml": tomllib.loads,
    ".yaml": yaml.safe_load,
    ".yml": yaml.safe_load,
}

# A schema whose keys are all in this set only defines $defs and has no root shape.
DEFS_ONLY_KEYS = {"$schema", "$id", "$comment", "title", "description", "$defs"}


def _artifact(path: Path) -> str:
    return path.name.removesuffix(".schema.json")


def _validator(artifact: str, instance_name: str) -> Draft202012Validator:
    schema = load_schema(SCHEMA_DIR / f"{artifact}.schema.json")
    if "--" in instance_name:
        definition = instance_name.split("--", 1)[0]
        assert definition in schema.get("$defs", {}), (
            f"{instance_name}: no $defs/{definition}"
        )
        schema = {"$ref": f"{schema['$id']}#/$defs/{definition}"}
    else:
        assert not set(schema) <= DEFS_ONLY_KEYS, (
            f"{instance_name}: {artifact} has no root shape; name it <Def>--<name>.<ext>"
        )
    return Draft202012Validator(schema, registry=registry())


def _instances(kind: str) -> list[tuple[str, Path]]:
    return [
        (_artifact(s), p)
        for s in SCHEMA_FILES
        for p in sorted((CONFORMANCE / _artifact(s) / kind).glob("*"))
        if p.suffix in LOADERS and p.name != "cases.toml"
    ]


def _load(path: Path) -> Any:
    return LOADERS[path.suffix](path.read_text(encoding="utf-8"))


def _ids(items: list[tuple[str, Path]]) -> list[str]:
    return [f"{a}/{p.name}" for a, p in items]


def _pointer(error) -> str:
    return "".join(
        f"/{str(p).replace('~', '~0').replace('/', '~1')}" for p in error.absolute_path
    )


@pytest.mark.parametrize("path", SCHEMA_FILES, ids=lambda p: p.name)
def test_schema_is_valid_draft_2020_12_with_stable_id(path: Path) -> None:
    schema = load_schema(path)
    Draft202012Validator.check_schema(schema)
    assert schema["$schema"] == DIALECT
    assert schema["$id"] == f"{BASE}{path.name}"


def _reject_repeated_key(pairs: list[tuple[str, object]]) -> dict:
    keys = [key for key, _ in pairs]
    repeated = sorted({key for key in keys if keys.count(key) > 1})
    assert not repeated, f"repeated keys: {repeated}"
    return dict(pairs)


@pytest.mark.parametrize("path", SCHEMA_FILES, ids=lambda p: p.name)
def test_schema_has_no_repeated_object_key(path: Path) -> None:
    json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=_reject_repeated_key)


@pytest.mark.parametrize("path", SCHEMA_FILES, ids=lambda p: p.name)
def test_refs_resolve_offline(path: Path) -> None:
    schema = load_schema(path)
    resolver = registry().resolver(base_uri=schema["$id"])

    def walk(node: object) -> None:
        if isinstance(node, dict):
            ref = node.get("$ref")
            if isinstance(ref, str):
                resolver.lookup(ref)
            for value in node.values():
                walk(value)
        elif isinstance(node, list):
            for value in node:
                walk(value)

    walk(schema)


_VALID = _instances("valid")
_INVALID = _instances("invalid")


@pytest.mark.parametrize(("artifact", "path"), _VALID, ids=_ids(_VALID))
def test_valid_instance_is_accepted(artifact: str, path: Path) -> None:
    errors = list(_validator(artifact, path.name).iter_errors(_load(path)))
    assert errors == []


@pytest.mark.parametrize(("artifact", "path"), _INVALID, ids=_ids(_INVALID))
def test_invalid_instance_fails_at_declared_pointer(artifact: str, path: Path) -> None:
    cases = tomllib.loads((path.parent / "cases.toml").read_text(encoding="utf-8"))
    assert path.name in cases, f"{path.name} missing from cases.toml"
    errors = list(_validator(artifact, path.name).iter_errors(_load(path)))
    assert errors, "instance was accepted"
    assert cases[path.name] in {_pointer(e) for e in errors}


_MANIFESTS = sorted(CONFORMANCE.glob("*/invalid/cases.toml"))

# Documents the published schema refuses and the reader accepts on purpose. Only this harness
# reads them: the reader corpora read ``valid/`` and ``invalid/`` and nothing else.
_SCHEMA_ONLY = [
    (_artifact(s), p)
    for s in SCHEMA_FILES
    for p in sorted((CONFORMANCE / _artifact(s) / "schema-only").glob("*.json"))
]


@pytest.mark.parametrize(
    ("artifact", "path"),
    _SCHEMA_ONLY,
    ids=lambda v: v if isinstance(v, str) else v.name,
)
def test_schema_only_instance_fails_at_declared_pointer(
    artifact: str, path: Path
) -> None:
    cases = tomllib.loads((path.parent / "cases.toml").read_text(encoding="utf-8"))
    assert path.name in cases, f"{path.name} missing from cases.toml"
    errors = list(_validator(artifact, path.name).iter_errors(_load(path)))
    assert errors, "instance was accepted"
    assert cases[path.name] in {_pointer(e) for e in errors}


@pytest.mark.parametrize(
    "folder",
    sorted(CONFORMANCE.glob("*/schema-only")),
    ids=lambda p: p.parent.name,
)
def test_schema_only_cases_toml_keys_match_instance_files(folder: Path) -> None:
    cases = tomllib.loads((folder / "cases.toml").read_text(encoding="utf-8"))
    files = {p.name for p in folder.iterdir() if p.name != "cases.toml"}
    assert set(cases) == files


@pytest.mark.parametrize("manifest", _MANIFESTS, ids=lambda p: p.parts[-3])
def test_cases_toml_keys_match_instance_files(manifest: Path) -> None:
    cases = tomllib.loads(manifest.read_text(encoding="utf-8"))
    files = {p.name for p in manifest.parent.iterdir() if p.name != "cases.toml"}
    assert set(cases) == files


def test_every_conformance_dir_has_a_schema_and_manifest() -> None:
    artifacts = {_artifact(s) for s in SCHEMA_FILES}
    for folder in CONFORMANCE.iterdir():
        if not (folder / "valid").exists() and not (folder / "invalid").exists():
            continue  # a vector suite such as positions/, checked by its own test
        assert folder.name in artifacts, f"{folder.name}: no schema"
        if any((folder / "invalid").glob("*")):
            assert (folder / "invalid" / "cases.toml").is_file()


_READER_ONLY = [
    (_artifact(s), p)
    for s in SCHEMA_FILES
    for p in sorted((CONFORMANCE / _artifact(s) / "reader-only").glob("*.json"))
]


@pytest.mark.parametrize(
    ("artifact", "path"),
    _READER_ONLY,
    ids=lambda v: v if isinstance(v, str) else v.name,
)
def test_reader_only_instance_is_accepted_by_the_schema(
    artifact: str, path: Path
) -> None:
    errors = list(_validator(artifact, path.name).iter_errors(_load(path)))
    assert errors == []


@pytest.mark.parametrize(
    "folder",
    sorted(CONFORMANCE.glob("*/reader-only")),
    ids=lambda p: p.parent.name,
)
def test_reader_only_cases_toml_keys_match_instance_files(folder: Path) -> None:
    cases = tomllib.loads((folder / "cases.toml").read_text(encoding="utf-8"))
    files = {p.name for p in folder.iterdir() if p.name != "cases.toml"}
    assert set(cases) == files
