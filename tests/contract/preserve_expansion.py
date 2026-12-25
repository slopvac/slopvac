"""Reference for `slopvac migrate --preserve-behavior` and the 3.0 level resolution.

``resolve`` applies the 3.0 precedence the profile mapping relies on, and the region
functions state how override globs overlap. They are test references: the real
``migrate`` and resolver replace them.

3.0 level precedence (docs/contract/profiles.md, section 4): among the entries
that name a checked rule or its category, the highest layer wins. In one layer a
rule entry beats a category entry. A category entry that wins is raised to the
merged ``minimum_severity``. Judgement rules take their level from rule entries
only.
"""

from __future__ import annotations

import importlib.util
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location(
    "profile_mapping", ROOT / "scripts" / "contract" / "profile_mapping.py"
)
assert _spec is not None and _spec.loader is not None
mapping = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(mapping)

RANK = {"suggestion": 0, "warning": 1, "error": 2}


def dials(value) -> dict:
    return {"severity": value} if isinstance(value, str) else dict(value)


def style_layer(profile: str) -> dict:
    import tomllib

    path = mapping.OUT / f"{mapping.style_name(profile)}.toml"
    data = tomllib.loads(path.read_text(encoding="utf-8"))
    return {
        "categories": {k: dials(v) for k, v in data["categories"].items()},
        "rules": dict(data.get("rules", {})),
    }


def resolve(layers: list[dict], category: str, qid: str, shipped: str, judgement: bool):
    """Level of one rule under ordered layers (lowest first).

    A rule entry beats a category entry unless the category entry sits in a higher
    layer and the rule entry is not ``off``. An ``off`` rule entry holds against any
    category entry; only a rule entry in a higher layer revives it.
    """
    rule_hit = cat_hit = None
    for index, layer in enumerate(layers):
        if qid in layer.get("rules", {}):
            rule_hit = (index, layer["rules"][qid])
        if not judgement:
            sev = dials(layer.get("categories", {}).get(category, {})).get("severity")
            if sev is not None:
                cat_hit = (index, sev)
    if rule_hit and (rule_hit[1] == "off" or not cat_hit or cat_hit[0] <= rule_hit[0]):
        return rule_hit[1]
    if not cat_hit:
        return shipped
    level = cat_hit[1]
    if level != "off":
        floor = None
        for layer in layers:
            floor = dials(layer.get("categories", {}).get(category, {})).get(
                "minimum_severity", floor
            )
        if floor not in (None, "off") and RANK[level] < RANK[floor]:
            level = floor
    return level


def category_dial(layers: list[dict], category: str, key: str):
    """Merged dial. The string none clears a budget set by a lower layer."""
    value = None
    for layer in layers:
        value = dials(layer.get("categories", {}).get(category, {})).get(key, value)
    return None if value == "none" else value


def matches_files(files: list[str], path: str) -> bool:
    """The gitignore matcher that 2.x used for ``[[overrides]] files``."""
    import pathspec

    return pathspec.PathSpec.from_lines("gitwildmatch", files).match_file(path)


class AmbiguousOverlap(Exception):
    """An override glob outside the supported grammar, so overlaps cannot be stated."""


# The expansion below is a reference for crates/slopvac-migrate (E1 to E6). The glob
# handling is pure functions over a containment forest: parse_glob, relate,
# build_regions. Port those three first.

_SEGMENT = re.compile(r"^[^*?\[\]\\!#/]+$")


def parse_glob(files: list[str]) -> tuple[tuple[str, ...], bool]:
    """Grammar: anchored literal path segments with an optional trailing ``/**``.

    Returns (segments, is_tree). ``docs/**`` is the tree of ``docs``. ``docs/a.md``
    is a literal path, which gitignore also matches for everything below it. Everything else is rejected: a single pattern is required, it must
    contain a slash (a pattern without one matches in every directory), and no
    segment may hold a wildcard, a negation, a comment mark, ``.`` or ``..``.
    """
    if len(files) != 1:
        raise AmbiguousOverlap(f"a block with {len(files)} patterns: {files}")
    glob = files[0]
    tree = glob.endswith("/**")
    body = glob.removesuffix("/**")
    segments = tuple(body.split("/"))
    if "/" not in glob or any(
        not _SEGMENT.match(seg) or seg in (".", "..") for seg in segments
    ):
        raise AmbiguousOverlap(f"unsupported pattern {glob!r}")
    return segments, tree


def _holds(a: tuple[tuple[str, ...], bool], b: tuple[tuple[str, ...], bool]) -> bool:
    """Whether every path that b matches is also matched by a (a differs from b).

    A tree ``docs/**`` matches the proper descendants of ``docs``. A literal path
    ``docs/api`` matches that path and, under gitignore rules, everything below it.
    """
    (sa, ta), (sb, _) = a, b
    if a == b or sb[: len(sa)] != sa:
        return False
    if ta:
        return len(sb) > len(sa)
    return True


def relate(a: tuple[tuple[str, ...], bool], b: tuple[tuple[str, ...], bool]) -> str:
    """equal, contains (a holds b), contained (a lies in b) or disjoint."""
    if a == b:
        return "equal"
    if _holds(a, b):
        return "contains"
    if _holds(b, a):
        return "contained"
    return "disjoint"


def build_regions(blocks: list[list[str]]) -> list[tuple[frozenset[int], list[str]]]:
    """The regions of files that the blocks cut out, as (blocks matching, files list).

    Equal globs form one node. A node's parent is the smallest node that holds it,
    so the nodes form a forest. A region is a node minus its children, plus the
    root region of the files that no block matches: nodes + 1 regions.
    """
    parsed = [parse_glob(files) for files in blocks]
    nodes: dict[tuple[tuple[str, ...], bool], list[int]] = {}
    for index, key in enumerate(parsed):
        nodes.setdefault(key, []).append(index)
    parent: dict[tuple, tuple | None] = {}
    for key in nodes:
        holders = [o for o in nodes if o != key and relate(o, key) == "contains"]
        parent[key] = next(
            (h for h in holders if all(o == h or _holds(o, h) for o in holders)), None
        )
    children: dict[tuple | None, list[tuple]] = {}
    for key, up in parent.items():
        children.setdefault(up, []).append(key)

    def chain(key: tuple) -> frozenset[int]:
        members: set[int] = set()
        cursor: tuple | None = key
        while cursor is not None:
            members.update(nodes[cursor])
            cursor = parent[cursor]
        return frozenset(members)

    def glob_of(key: tuple) -> str:
        return blocks[nodes[key][0]][0]

    regions: list[tuple[frozenset[int], list[str]]] = [
        (frozenset(), ["**", *(f"!{glob_of(k)}" for k in children.get(None, []))])
    ]
    for key in nodes:
        regions.append(
            (
                chain(key),
                [glob_of(key), *(f"!{glob_of(k)}" for k in children.get(key, []))],
            )
        )
    return regions


