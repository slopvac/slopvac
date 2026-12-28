"""The generated legacy styles follow the frozen 2.x results.

The legacy styles under ``docs/contract/compat/profiles/`` came from the 2.x engine at the
`slopvac-2x-oracle-final` tag. These tests read them and the reference resolver in ``preserve_expansion``.
The recurring check of the promise runs the 3.0 binary against frozen 2.x results:
``test_preserve_behavior_frozen_2x.py``.
"""

from __future__ import annotations

import json
import tomllib

import pytest
from jsonschema import Draft202012Validator
from preserve_expansion import (
    ROOT,
    mapping,
    matches_files,
    resolve,
    style_layer,
)
from profile_mapping_2x import SCENARIOS
from referencing import Registry, Resource

SCHEMAS = ROOT / "schemas" / "v3"
PROFILES = mapping.PROFILES
# 2.x rules that 3.0 removed: the styles carry no entry, so the 2.x state has no 3.0 twin.
REMOVED = set(mapping.load_removed_rules())


def _style(profile: str, suffix: str = "") -> dict:
    path = mapping.OUT / f"{mapping.style_name(profile)}{suffix}.toml"
    return tomllib.loads(path.read_text(encoding="utf-8"))


# --- generated files -------------------------------------------------------


def test_no_shipped_legacy_preset_sets_a_removed_rule():
    # Read both files directly, not through the generator.
    removed_file = ROOT / "docs" / "contract" / "compat" / "removed-rules.toml"
    removed = {
        entry["id"] for entry in tomllib.loads(removed_file.read_text("utf-8"))["rules"]
    }
    assert removed
    for profile in PROFILES:
        path = (
            ROOT
            / "docs"
            / "contract"
            / "compat"
            / "profiles"
            / f"legacy-{profile}.toml"
        )
        rules = tomllib.loads(path.read_text("utf-8")).get("rules", {})
        assert removed & set(rules) == set(), profile


# --- default config, every rule -------------------------------------------


def test_a_judgement_rule_in_an_off_category_keeps_its_tier_level():
    # prose-scope is off at relaxed, and code-change-prose-scope is advisory there.
    style = _style("relaxed")
    assert style["categories"]["prose-scope"]["severity"] == "off"
    assert style["rules"]["prose-scope.code-change-prose-scope"] == "suggestion"


@pytest.mark.parametrize("category", ["diagram", "terms"])
@pytest.mark.parametrize("profile", PROFILES)
def test_a_legacy_style_sets_a_3x_category_off(profile, category):
    # A literal expectation, independent of the generator's ADDED_IN_3: 2.x had no
    # `diagram` or `terms` category, so every legacy style must switch each one off.
    entry = _style(profile).get("categories", {}).get(category)
    severity = entry.get("severity") if isinstance(entry, dict) else entry
    assert severity == "off", f"{profile}: categories.{category} is {entry!r}, not off"


def _core_rule_ids() -> set[str]:
    core = ROOT / "crates" / "slopvac-plugin-loader" / "core" / "categories"
    return {
        f"{category['id']}.{rule['id']}"
        for path in core.glob("*.json")
        for category in [json.loads(path.read_text(encoding="utf-8"))]
        for rule in category["rules"]
    }


@pytest.fixture(scope="module")
def added_core_rules() -> set[str]:
    """The shipped core rules that the 2.x catalogue lacks, read once for the module."""
    catalogue = ROOT / "crates" / "slopvac-migrate" / "data" / "legacy" / "catalogue.toml"
    legacy = set(tomllib.loads(catalogue.read_text(encoding="utf-8"))["rules"])
    return _core_rule_ids() - legacy


@pytest.mark.parametrize("profile", PROFILES)
def test_a_legacy_style_sets_every_3x_only_core_rule_off(profile, added_core_rules):
    # Independent of the generator: a shipped core rule that the 2.x catalogue lacks
    # reported nothing in 2.x, so every legacy style must switch it off.
    added = added_core_rules
    assert added, "the catalogue holds no 3.x-only core rule"
    rules = _style(profile).get("rules", {})
    assert {r: rules.get(r) for r in sorted(added)} == dict.fromkeys(sorted(added), "off")


@pytest.mark.parametrize(
    ("profile", "level"),
    [("strict", "error"), ("normal", "suggestion"), ("relaxed", "off")],
)
def test_the_vocabulary_companion_keeps_the_2x_level_of_each_vocabulary_rule(
    profile, level
):
    # The legacy styles leave the vocabulary rules off. The companion style sets the level
    # that the 2.x profile gave them, which `migrate --preserve-behavior` lists after the
    # legacy style when a word blocklist moves. The levels are the category levels that the
    # styles carried before the rules went off.
    path = mapping.OUT / f"{mapping.vocabulary_style_name(profile)}.toml"
    companion = tomllib.loads(path.read_text(encoding="utf-8"))
    assert companion["rules"] == {
        "ste-verbs.verb-form-not-listed": level,
        "ste-words.verb-or-adjective-form-not-permitted": level,
        "ste-words.word-outside-controlled-vocabulary": level,
        "ste-words.word-used-in-wrong-part-of-speech": level,
    }


def test_per_rule_default_under_an_error_category_keeps_its_warning():
    # profiles.py documents negative-guarantee-core as a warning inside the
    # error category ai-tells-structure at normal.
    normal = _style("normal")
    assert normal["categories"]["ai-tells-structure"]["severity"] == "error"
    assert normal["rules"]["ai-tells-structure.negative-guarantee-core"] == "warning"


@pytest.mark.parametrize("profile", PROFILES)
def test_latin_abbreviation_is_off_in_every_profile(profile):
    # profiles.py ships this rule off at every profile (_OFF_BY_DEFAULT).
    assert (
        resolve(
            [style_layer(profile)],
            "ste-practices",
            "ste-practices.latin-abbreviation",
            "suggestion",
            False,
        )
        == "off"
    )


def test_genres_keep_their_2x_profile():
    assert json.loads((mapping.OUT / "mapping.json").read_text("utf-8"))["genres"] == {
        "consumer": "normal",
        "reference": "strict",
        "change-comms": "normal",
        "internal": "normal",
        "informal": "relaxed",
    }


@pytest.mark.parametrize("profile", PROFILES)
@pytest.mark.parametrize("name", ["", "-vocabulary"])
def test_generated_style_validates_against_the_style_schema(profile, name):
    resources = [
        (s["$id"], Resource.from_contents(s))
        for s in (
            json.loads(p.read_text("utf-8")) for p in SCHEMAS.glob("*.schema.json")
        )
    ]
    registry = Registry().with_resources(resources)
    schema = json.loads((SCHEMAS / "style.schema.json").read_text("utf-8"))
    errors = list(
        Draft202012Validator(schema, registry=registry).iter_errors(
            _style(profile, name)
        )
    )
    assert errors == []


# --- configs with overrides and authored settings -------------------------


# Hand-derived from the E3 rule, not generated by the reference: a profile switch folds into its
# own block; an earlier block that holds its files stays in place and is restated in it; an
# earlier block inside its files moves to just after it; a guard with the same files as the last
# block that matches them, with no later block stating its rules or the severity of their
# categories, folds into that block; otherwise it stays a block at the end. Each entry is one
# migrated block as (files, profile).
LAYOUTS = {
    "block-moved-twice-keeps-a-rule-entry-it-lost": [
        (["docs/**"], "relaxed"),
        (["docs/api/**"], None),
        (["docs/api/v1/**"], None),
    ],
    "budget-cleared-after-an-earlier-switch": [
        (["docs/**"], "normal"),
        (["docs/api/**"], "strict"),
    ],
    "budget-restored-by-the-reverse-switch": [
        (["docs/**"], "normal"),
    ],
    "later-block-rule-ignored-after-a-switch-to-relaxed": [
        (["docs/**"], "relaxed"),
        (["docs/api/**"], None),
    ],
    "later-block-rule-ignored-by-an-earlier-profile-switch": [
        (["docs/**"], "strict"),
        (["docs/api/**"], None),
    ],
    "literal-path-also-matches-its-descendants": [
        (["docs/api"], "relaxed"),
        (["docs/api/**"], "strict"),
        (["docs/api", "!docs/api/**"], None),
    ],
    "profile-override": [
        (["docs/**"], "relaxed"),
    ],
    "profile-override-clears-a-budget-with-none": [
        (["docs/**"], "strict"),
    ],
    "profile-override-keeps-top-authored-rule": [
        (["docs/**"], "relaxed"),
    ],
    "profile-override-with-own-category": [
        (["docs/**"], "strict"),
    ],
    "top-rule-ignored-at-baseline-valid-in-override": [
        (["docs/**"], "strict"),
        (["**", "!docs/**"], None),
    ],
    "top-rule-ignored-only-in-a-nested-scope": [
        (["docs/**"], "normal"),
        (["docs/api/**"], "relaxed"),
    ],
    "top-rule-valid-at-baseline-ignored-in-override": [
        (["docs/**"], "relaxed"),
    ],
    "two-profile-overrides": [
        (["docs/**"], "relaxed"),
        (["docs/api/**"], "strict"),
    ],
}


# Layout scenarios that SCENARIOS above does not hold.
LAYOUT_ONLY = {
    "profile-override-clears-a-budget-with-none": {
        "profile": "normal",
        "overrides": [{"files": ["docs/**"], "profile": "strict"}],
    },
    "block-moved-twice-keeps-a-rule-entry-it-lost": {
        "profile": "strict",
        "overrides": [
            {
                "files": ["docs/api/v1/**"],
                "rules": {"prose-inflation.business-jargon": "suggestion"},
            },
            {
                "files": ["docs/api/**"],
                "profile": "normal",
                "rules": {"prose-inflation.business-jargon": "error"},
            },
            {"files": ["docs/**"], "profile": "relaxed"},
        ],
    },
}


def test_every_hand_derived_layout_has_a_scenario():
    held = {name: SCENARIOS[name][0] for name in SCENARIOS} | LAYOUT_ONLY
    assert set(LAYOUTS) <= set(held)


def test_many_disjoint_blocks_expand_to_one_region_each_plus_the_root():
    from preserve_expansion import build_regions

    blocks = [[f"dir{i}/**"] for i in range(40)]
    regions = build_regions(blocks)
    assert len(regions) == 41


REGION_PATHS = [
    "docs/a.md",
    "docs/api",
    "docs/api/a.md",
    "docs/api/v1/a.md",
    "docs/guide/a.md",
    "docs/guide/api/a.md",
    "docsx/a.md",
    "a.md",
    "src/a.md",
    "src/docs/a.md",
]


@pytest.mark.parametrize(
    "blocks",
    [
        [["docs/**"], ["docs/api/**"]],
        [["docs/api/**"], ["docs/**"]],
        [["docs/**"], ["docs/api/**"], ["docs/api/v1/**"], ["docs/guide/**"]],
        [["docs/**"], ["docs/a.md"], ["docs/**"], ["src/**"]],
        [["docs/api"], ["docs/api/**"]],
        [["docs/api/**"], ["docs/api"], ["docs/**"]],
    ],
    ids=[
        "nested",
        "reversed",
        "forest",
        "equal-and-file",
        "path-and-tree",
        "tree-path-and-parent",
    ],
)
def test_each_path_falls_in_exactly_one_region_that_names_its_blocks(blocks):
    from preserve_expansion import build_regions

    regions = build_regions(blocks)
    for path in REGION_PATHS:
        matching = frozenset(
            i for i, files in enumerate(blocks) if matches_files(files, path)
        )
        hit = [scope for scope, files in regions if matches_files(files, path)]
        assert hit == [matching], path

