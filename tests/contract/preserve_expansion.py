"""Reference for `slopvac migrate --preserve-behavior` and the 3.0 level resolution.

``expand`` turns a 2.x config into a 3.0 config that selects the generated
``legacy-<profile>`` styles. ``resolve`` applies the 3.0 precedence the profile
mapping relies on. Both are test references: the real ``migrate`` and resolver
replace them and keep the same scenarios.

3.0 level precedence (docs/contract/profiles.md, section 4): among the entries
that name a checked rule or its category, the highest layer wins. In one layer a
rule entry beats a category entry. A category entry that wins is raised to the
merged ``minimum_severity``. Judgement rules take their level from rule entries
only.
"""

from __future__ import annotations

import copy
import importlib.util
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location(
    "profile_mapping", ROOT / "scripts" / "contract" / "profile_mapping.py"
)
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
    from slopvac.config import _path_spec

    return _path_spec(files).match_file(path)


class AmbiguousOverlap(Exception):
    """An override glob outside the supported grammar, so overlaps cannot be stated."""


# The expansion below is a reference for crates/slopvac-migrate (E1 to E6). The glob
# handling is pure functions over a containment forest: parse_glob, relate,
# build_regions. Port those three first.

# Braces are refused: the 3.0 matcher expands `{a,b}`, which 2.x read as literal text.
_SEGMENT = re.compile(r"^[^*?\[\]{}\\!#/]+$")


def parse_glob(files: list[str]) -> tuple[tuple[str, ...], bool]:
    """Grammar: anchored literal path segments with an optional trailing ``/**``.

    Returns (segments, is_tree). ``docs/**`` is the tree of ``docs``. ``docs/a.md``
    is a literal path, which gitignore also matches for everything below it. Everything else is rejected: a single pattern is required, it must
    contain a slash (a pattern without one matches in every directory), and no
    segment may hold a wildcard, a brace, a negation, a comment mark, ``.`` or ``..``.
    """
    if len(files) != 1:
        raise AmbiguousOverlap(f"a block with {len(files)} patterns: {files}")
    glob = files[0]
    tree = glob.endswith("/**")
    body = glob.removesuffix("/**")
    segments = tuple(body.split("/"))
    # Both matchers trim the whitespace that ends a pattern, so a region would exclude a
    # child under a spelling that neither matcher reads.
    if "/" not in glob or glob.strip() != glob or any(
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
    root region of the files that no block matches: nodes + 1 regions. A literal
    child is excluded as ``!docs/api`` and ``!docs/api/**``: the 3.0 matcher tries a
    file before its parents, so ``!docs/api`` alone leaves ``docs/api/x.md`` in.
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
        while key is not None:
            members.update(nodes[key])
            key = parent[key]
        return frozenset(members)

    def glob_of(key: tuple) -> str:
        return blocks[nodes[key][0]][0]

    def excluded(key: tuple) -> list[str]:
        glob = glob_of(key)
        _, tree = key
        return [f"!{glob}"] if tree else [f"!{glob}", f"!{glob}/**"]

    regions: list[tuple[frozenset[int], list[str]]] = [
        (frozenset(), ["**", *(p for k in children.get(None, []) for p in excluded(k))])
    ]
    for key in nodes:
        regions.append(
            (
                chain(key),
                [glob_of(key), *(p for k in children.get(key, []) for p in excluded(k))],
            )
        )
    return regions


def expand(config2: dict, ruleset) -> dict:
    """The 3.0 config that reproduces ``config2`` under the legacy styles.

    E1 selects the style of the top-level profile and copies the authored tables.
    E2 states, in each layer that authors a category, the profile rule defaults
    of that category, because a rule default beat an authored category in 2.x.
    E3 folds each profile switch into its own override block: the target style,
    ``none`` where the target has no budget, and the category's own weight where it
    has none. An earlier block that holds the files is restated in it. An earlier
    block inside its files moves to just after it and gives way to what beat it in
    2.x.
    E4 handles an authored rule entry that 2.x ignored. A file matches a set of
    override blocks, and 2.x decides from the final profile and category levels of
    that set. The expansion lists the sets that the block globs allow. An entry
    that is ignored in every set it can see is dropped. An entry that is ignored in
    some sets stays, and a guard block at the end sets the rule to ``off`` for the
    files of each such set. Judgement entries are always dropped.
    E5 gives an authored category without a severity the severity in force.
    """
    top = config2.get("profile", "normal")
    overrides = config2.get("overrides", [])
    styles = {p: style_layer(p) for p in mapping.PROFILES}
    states = {p: mapping.engine_states(p)[2] for p in mapping.PROFILES}
    defaults = {p: mapping.rule_defaults(p) for p in mapping.PROFILES}
    by_category: dict[str, list] = {}
    for rule in ruleset.all_rules:
        by_category.setdefault(rule.category, []).append(rule)
    tier = {r.qualified_id: r for r in ruleset.all_rules}
    # 3.0 names the generated spelling rule by its own id, and 2.x gave it the dials of
    # `ste-words`: an authored `ste-words` entry also reaches `spelling`.
    tier[mapping.SPELLING_3X] = tier[mapping.SPELLING_2X]
    for table in (states, defaults):
        for per_profile in table.values():
            if mapping.SPELLING_2X in per_profile:
                per_profile[mapping.SPELLING_3X] = per_profile[mapping.SPELLING_2X]

    def with_spelling(cats: dict) -> dict:
        if mapping.SPELLING_CATEGORY_2X not in cats:
            return cats
        return {
            **cats,
            mapping.SPELLING_CATEGORY_3X: copy.deepcopy(
                cats[mapping.SPELLING_CATEGORY_2X]
            ),
        }

    budgeted = {
        name
        for st in styles.values()
        for name, d in st["categories"].items()
        if "max_per_100_words" in d
    }
    weighted = {
        name
        for st in styles.values()
        for name, d in st["categories"].items()
        if "weight" in d
    }

    def authored(cats: dict, profile: str) -> dict:
        out = {}
        for name, value in with_spelling(cats).items():
            if name not in styles[profile]["categories"]:
                continue  # no rule belongs to it, so 2.x never read it
            d = dials(value)
            if "severity" not in d:
                d["severity"] = styles[profile]["categories"][name]["severity"]
            out[name] = d
        return out

    def rule_levels(rules: dict) -> dict:
        return {
            k: (v if isinstance(v, str) else v["severity"])
            for k, v in rules.items()
            if tier[k].kind.value != "judgement"
        }

    def sticky_for(categories: dict, profile: str, own_rules: dict) -> dict:
        out = {}
        for name in categories:
            for rule in by_category.get(name, []):
                qid = rule.qualified_id
                if qid in defaults[profile] and qid not in own_rules:
                    out[qid] = defaults[profile][qid]
        return out

    regions = build_regions([b["files"] for b in overrides])
    scopes = [scope for scope, _ in regions]
    region_files = dict(regions)

    top_real = {
        k: dials(v) for k, v in with_spelling(config2.get("categories", {})).items()
    }
    block_real = [
        {k: dials(v) for k, v in with_spelling(b.get("categories", {})).items()}
        for b in overrides
    ]

    def effective(scope: frozenset[int]) -> tuple[str, list[dict]]:
        profile = top
        cats = [top_real]
        for i in sorted(scope):
            profile = overrides[i].get("profile") or profile
            cats.append(block_real[i])
        return profile, cats

    def ignored(qid: str, scope: frozenset[int]) -> bool:
        profile, cats = effective(scope)
        rule = tier[qid]
        if rule.tier_for(profile).value == "excluded":
            return True
        severity = styles[profile]["categories"].get(rule.category, {}).get("severity")
        for layer in cats:
            severity = layer.get(rule.category, {}).get("severity", severity)
        return severity == "off"

    guards: dict[frozenset[int], dict[str, str]] = {}

    def keep(qid: str, visible: list[frozenset[int]]) -> bool:
        flags = [ignored(qid, s) for s in visible]
        if all(flags):
            return False
        for scope, flag in zip(visible, flags):
            if flag:
                guards.setdefault(scope, {})[qid] = "off"
        return True

    top_cat = authored(config2.get("categories", {}), top)
    top_rules = {
        k: v
        for k, v in rule_levels(config2.get("rules", {})).items()
        if keep(k, scopes)
    }
    out: dict = {"profile": top, "styles": [mapping.style_name(top)]}
    out["categories"] = copy.deepcopy(top_cat)
    out["rules"] = {**sticky_for(top_cat, top, top_rules), **top_rules}

    # E2, E4, E5 in each block, under the profile the block selects or the top one.
    kept: list[dict] = []
    own_layers: list[dict] = []
    for index, block in enumerate(overrides):
        in_force = block.get("profile") or top
        cats = authored(block.get("categories", {}), in_force)
        visible = [s for s in scopes if index in s]
        own = {
            k: v
            for k, v in rule_levels(block.get("rules", {})).items()
            if keep(k, visible)
        }
        kept.append(own)
        own_layers.append(
            {"categories": cats, "rules": {**sticky_for(cats, in_force, own), **own}}
        )

    globs = [parse_glob(b["files"]) for b in overrides]
    weights = dict(ruleset.weights)
    # 3.0 gives the `spelling` category the weight of `ste-words`.
    weights[mapping.SPELLING_CATEGORY_3X] = weights.get(
        mapping.SPELLING_CATEGORY_2X, 1.0
    )

    def under(j: int, profile: str) -> dict:
        """Block j for files where 2.x applied ``profile``: E5, E2 and E4 under it."""
        cats = authored(overrides[j].get("categories", {}), profile)
        return {
            "categories": cats,
            "rules": {**sticky_for(cats, profile, kept[j]), **kept[j]},
        }

    def merge_into(base: dict, top_layer: dict) -> None:
        for name, d in top_layer["categories"].items():
            base["categories"].setdefault(name, {}).update(d)
        base["rules"].update(top_layer["rules"])

    def yield_to(layer: dict, over: dict) -> None:
        """Make ``layer``, now above ``over``, give way to it as it did in 2.x."""
        for name, d in over["categories"].items():
            if name in layer["categories"]:
                for key in d:
                    layer["categories"][name].pop(key, None)
        layer["categories"] = {k: v for k, v in layer["categories"].items() if v}
        layer["rules"] = {
            k: v for k, v in layer["rules"].items() if k not in over["rules"]
        }
        for qid, level in over["rules"].items():
            if "severity" in layer["categories"].get(tier[qid].category, {}):
                layer["rules"][qid] = level

    def category_names(indexes) -> set[str]:
        return {n for j in indexes for n in overrides[j].get("categories", {})}

    def switch_layer(profile: str, own: set[str], inner: set[str]) -> dict:
        """E3 and E6: the entries that switch a set of files to ``profile``."""
        target = styles[profile]
        sw_cats = {}
        for name, d in target["categories"].items():
            authored_top = top_real.get(name, {})
            kept_d = {k: v for k, v in d.items() if k not in authored_top}
            if (
                "max_per_100_words" not in d
                and name in budgeted
                and "max_per_100_words" not in authored_top
            ):
                kept_d["max_per_100_words"] = "none"
            # 2.x scored a category with no profile weight at the category's own weight.
            if (
                "weight" not in d
                and name in weighted
                and "weight" not in authored_top
                and name in weights
            ):
                kept_d["weight"] = float(weights[name])
            if kept_d:
                sw_cats[name] = kept_d
        keys = set().union(*(st["rules"] for st in styles.values())) | set(
            config2.get("rules", {})
        )
        sw_rules = {}
        for qid in sorted(keys):
            if qid in top_rules:
                sw_rules[qid] = top_rules[qid]
                continue
            rule = tier[qid]
            judgement = rule.kind.value == "judgement"
            if not judgement:
                excluded = rule.tier_for(profile).value == "excluded"
                if rule.category in own and not excluded and qid not in defaults[profile]:
                    continue
                if rule.category in inner and qid not in target["rules"]:
                    continue
                if (
                    rule.category in top_real
                    and rule.tier_for(profile).value == "advisory"
                    and qid not in defaults[profile]
                ):
                    continue
            if qid in states[profile]:
                sw_rules[qid] = states[profile][qid][1]
        return {"categories": sw_cats, "rules": sw_rules}

    # Each entry: index, layer, profile (the switch it holds), yields_to.
    placed: list[dict] = []

    def place(index: int) -> None:
        """Add block ``index`` to ``placed``, which holds the blocks before it."""
        profile = overrides[index].get("profile")
        if not profile:
            placed.append(
                {
                    "index": index,
                    "layer": copy.deepcopy(own_layers[index]),
                    "profile": None,
                    "yields_to": [],
                }
            )
            return
        containers = [
            j
            for j in range(index)
            if relate(globs[j], globs[index]) in ("contains", "equal")
        ]
        nested = {
            j for j in range(index) if relate(globs[j], globs[index]) == "contained"
        }
        restated = {j: under(j, profile) for j in containers}
        layer = switch_layer(
            profile,
            category_names([*containers, index]),
            category_names(nested),
        )
        for j in containers:
            merge_into(layer, copy.deepcopy(restated[j]))
        merge_into(layer, copy.deepcopy(own_layers[index]))
        moved = [b for b in placed if b["index"] in nested]
        placed[:] = [b for b in placed if b["index"] not in nested]
        placed.append(
            {"index": index, "layer": layer, "profile": profile, "yields_to": []}
        )
        for b in moved:
            j = b["index"]
            # The blocks that beat j in 2.x: those an earlier move put above it, the
            # containers of this block after j, and this block.
            winners = sorted(
                {*b["yields_to"], *(k for k in containers if k > j), index}
            )
            over = {"categories": {}, "rules": {}}
            for k in winners:
                if k == index:
                    merge_into(over, copy.deepcopy(own_layers[index]))
                else:
                    merge_into(over, copy.deepcopy(restated.get(k) or under(k, profile)))
            moved_layer = under(j, profile)
            yield_to(moved_layer, over)
            placed.append(
                {
                    "index": j,
                    "layer": moved_layer,
                    "profile": None,
                    "yields_to": winners,
                }
            )

    for index in range(len(overrides)):
        place(index)

    def fold_guard(files: list[str], rules: dict) -> bool:
        """Put a guard into the last block with the same files, where that is exact."""
        try:
            glob = parse_glob(files)
        except AmbiguousOverlap:
            return False
        at = next(
            (i for i in range(len(placed) - 1, -1, -1) if globs[placed[i]["index"]] == glob),
            None,
        )
        if at is None:
            return False
        for b in placed[at + 1 :]:
            if relate(globs[b["index"]], glob) not in ("contains", "equal"):
                continue
            for qid in rules:
                cat = b["layer"]["categories"].get(tier[qid].category, {})
                if qid in b["layer"]["rules"] or "severity" in cat:
                    return False
        placed[at]["layer"]["rules"].update(rules)
        return True

    unfolded = []
    for scope, rules in sorted(guards.items(), key=lambda kv: sorted(kv[0])):
        if not fold_guard(region_files[scope], rules):
            unfolded.append(
                {"files": region_files[scope], "categories": {}, "rules": rules}
            )
    out["overrides"] = [
        {
            "files": overrides[b["index"]]["files"],
            **({"profile": b["profile"]} if b["profile"] else {}),
            "categories": b["layer"]["categories"],
            "rules": b["layer"]["rules"],
        }
        for b in placed
    ] + unfolded
    return out


def to_2x_config(config2: dict):
    from slopvac.config import Config

    return Config.model_validate(config2)
