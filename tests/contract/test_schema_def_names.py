"""A `$defs` name means one thing across schemas/v3.

Two artifacts can each define a `ConfigSource`, but a reader and a generator
resolve a bare name by its meaning, so two definitions with one name and
different content invite a wrong `$ref`. This test fails when two schemas
define the same `$defs` name with different content. An identical copy is
allowed only when it is listed in `INTENTIONAL_COPIES` with a reason. When
exactly one schema defines the name with a body other than a lone `$ref`, a
definition that holds only a `$ref` to that owner's definition of the same name
is an alias of it, so it is not a second definition of the name. Any other
`$ref`-only definition still counts, so alias cycles and aliases of aliases fail.
"""

from __future__ import annotations

import json
from collections import defaultdict
from pathlib import Path

SCHEMA_FILES = sorted(
    (Path(__file__).resolve().parents[2] / "schemas" / "v3").glob("*.schema.json")
)

# def name -> the artifact file names whose identical copies are intended.
INTENTIONAL_COPIES: dict[str, tuple[str, ...]] = {}


def _defs_by_name(schemas: dict[str, dict]) -> dict[str, list[tuple[str, object]]]:
    found: dict[str, list[tuple[str, object]]] = defaultdict(list)
    for file, schema in schemas.items():
        for name, body in schema.get("$defs", {}).items():
            found[name].append((file, body))
    for name, copies in found.items():
        # Only a direct alias of the one definition that is not a $ref-only body is
        # exempt; alias cycles and aliases of aliases have no such owner.
        owners = [file for file, body in copies if not _is_ref_only(body)]
        if len(owners) == 1:
            alias = {"$ref": f"{owners[0]}#/$defs/{name}"}
            found[name] = [c for c in copies if c[1] != alias]
    return found


def _is_ref_only(body: object) -> bool:
    return isinstance(body, dict) and set(body) == {"$ref"}


def _conflicts(schemas: dict[str, dict]) -> list[str]:
    conflicts = []
    for name, copies in sorted(_defs_by_name(schemas).items()):
        if len(copies) < 2:
            continue
        files = sorted(file for file, _ in copies)
        bodies = {json.dumps(body, sort_keys=True) for _, body in copies}
        if len(bodies) > 1:
            conflicts.append(f"{name}: {', '.join(files)} differ")
        elif tuple(files) != INTENTIONAL_COPIES.get(name):
            conflicts.append(
                f"{name}: identical copies in {', '.join(files)} not allowed"
            )
    return conflicts


def test_def_names_are_unique_across_schemas():
    schemas = {
        path.name: json.loads(path.read_text(encoding="utf-8")) for path in SCHEMA_FILES
    }
    conflicts = _conflicts(schemas)
    assert not conflicts, "\n".join(conflicts)


def test_an_alias_of_the_same_name_is_not_a_duplicate():
    schemas = {
        "a.schema.json": {"$defs": {"Id": {"type": "string"}}},
        "b.schema.json": {"$defs": {"Id": {"$ref": "a.schema.json#/$defs/Id"}}},
    }
    assert _conflicts(schemas) == []


def test_a_ref_only_def_that_points_at_another_name_is_a_duplicate():
    schemas = {
        "a.schema.json": {"$defs": {"Id": {"type": "string"}, "N": {}}},
        "b.schema.json": {"$defs": {"Id": {"$ref": "a.schema.json#/$defs/N"}}},
    }
    assert _conflicts(schemas) == ["Id: a.schema.json, b.schema.json differ"]


def test_aliases_that_point_at_each_other_are_duplicates():
    schemas = {
        "a.schema.json": {"$defs": {"Id": {"$ref": "b.schema.json#/$defs/Id"}}},
        "b.schema.json": {"$defs": {"Id": {"$ref": "a.schema.json#/$defs/Id"}}},
    }
    assert _conflicts(schemas) != []


def test_an_alias_of_an_alias_is_a_duplicate():
    schemas = {
        "a.schema.json": {"$defs": {"Id": {"type": "string"}}},
        "b.schema.json": {"$defs": {"Id": {"$ref": "a.schema.json#/$defs/Id"}}},
        "c.schema.json": {"$defs": {"Id": {"$ref": "b.schema.json#/$defs/Id"}}},
    }
    assert _conflicts(schemas) != []
