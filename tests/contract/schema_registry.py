"""One offline registry of every published ``schemas/v3`` schema, for the contract tests.

Each schema is registered under its ``$id``, so a cross-file ``$ref`` resolves without a
network fetch. The schema harness (``test_schemas.py``), the pattern vectors and the unsafe
sweep all validate through this one registry.
"""

from __future__ import annotations

import json
from functools import cache
from pathlib import Path

from referencing import Registry, Resource

SCHEMA_DIR = Path(__file__).resolve().parents[2] / "schemas" / "v3"
SCHEMA_FILES = sorted(SCHEMA_DIR.glob("*.schema.json"))


def load_schema(path: Path) -> dict:
    return json.loads(path.read_text(encoding="utf-8"))


@cache
def registry() -> Registry:
    """Every published schema, keyed by its ``$id``."""
    resources = [
        (s["$id"], Resource.from_contents(s)) for s in map(load_schema, SCHEMA_FILES)
    ]
    return Registry().with_resources(resources)
