"""The frozen 2.x results that `migrate --preserve-behavior` must reproduce.

The 2.x engine results are data in ``fixtures/profile_mapping_2x.json``, recorded once
from the `slopvac-2x-oracle-final` tag (see ``fixtures/README`` in ``tests/golden/v3/README.md`` for how
to record again from a checkout of that tag). This module holds the scenarios and the
loader; ``test_preserve_behavior_frozen_2x.py`` compares the 3.0 binary with the data.
"""

from __future__ import annotations

import json
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
FROZEN = HERE / "fixtures" / "profile_mapping_2x.json"
PROFILES = ("strict", "normal", "relaxed")
# Categories that the 2.x profile tables name but no 2.x rule belongs to.
NO_RULE_CATEGORIES = frozenset(
    {"meta", "orwell-voice", "prose-density", "ste-vocabulary"}
)
# The 2.x path that the default config of each profile resolves for.
DEFAULT_PATH = "doc.md"

# Each scenario is a 2.x config and the files it is resolved for. They are the scenarios
# that test_profile_mapping.py held before the results were frozen.
SCENARIOS: dict[str, tuple[dict, list[str]]] = {
    "profile-override": (
        {
            "profile": "normal",
            "overrides": [{"files": ["docs/**"], "profile": "relaxed"}],
        },
        ["docs/a.md", "src/a.md"],
    ),
    "authored-category-severity": (
        {"profile": "normal", "categories": {"prose-craft": {"severity": "error"}}},
        ["a.md"],
    ),
    "authored-category-floor-only": (
        {
            "profile": "normal",
            "categories": {"ste-verbs": {"minimum_severity": "warning"}},
        },
        ["a.md"],
    ),
    "authored-category-off": (
        {"profile": "strict", "categories": {"prose-inflation": "off"}},
        ["a.md"],
    ),
    "authored-category-revives-off": (
        {"profile": "relaxed", "categories": {"prose-craft": "warning"}},
        ["a.md"],
    ),
    "authored-rule": (
        {"profile": "normal", "rules": {"prose-craft.spacing": "error"}},
        ["a.md"],
    ),
    "rule-default-survives-authored-category": (
        {"profile": "normal", "categories": {"prose-inclusive": "error"}},
        ["a.md"],
    ),
    "override-authors-category": (
        {
            "profile": "normal",
            "overrides": [{"files": ["docs/**"], "categories": {"prose-craft": "error"}}],
        },
        ["docs/a.md", "src/a.md"],
    ),
    "profile-override-keeps-top-authored-category": (
        {
            "profile": "normal",
            "categories": {"prose-craft": {"severity": "warning", "weight": 3.0}},
            "overrides": [{"files": ["docs/**"], "profile": "relaxed"}],
        },
        ["docs/a.md", "src/a.md"],
    ),
    "profile-override-keeps-top-authored-rule": (
        {
            "profile": "normal",
            "rules": {"ste-verbs.passive-voice": "error"},
            "overrides": [{"files": ["docs/**"], "profile": "relaxed"}],
        },
        ["docs/a.md"],
    ),
    "profile-override-with-own-category": (
        {
            "profile": "normal",
            "overrides": [
                {
                    "files": ["docs/**"],
                    "profile": "strict",
                    "categories": {"orwell-voice": "error"},
                }
            ],
        },
        ["docs/a.md"],
    ),
    "judgement-entries-are-ignored": (
        {
            "profile": "normal",
            "rules": {"orwell.concrete-floor": "off"},
            "overrides": [
                {"files": ["docs/**"], "rules": {"orwell.concrete-floor": "error"}}
            ],
        },
        ["a.md", "docs/a.md"],
    ),
    "top-rule-ignored-at-baseline-valid-in-override": (
        {
            "profile": "relaxed",
            "rules": {"orwell.not-un": "error"},
            "overrides": [{"files": ["docs/**"], "profile": "strict"}],
        },
        ["a.md", "docs/a.md"],
    ),
    "top-rule-valid-at-baseline-ignored-in-override": (
        {
            "profile": "strict",
            "rules": {"orwell.not-un": "warning"},
            "overrides": [{"files": ["docs/**"], "profile": "relaxed"}],
        },
        ["a.md", "docs/a.md"],
    ),
    "override-revives-category-and-rule": (
        {
            "profile": "relaxed",
            "overrides": [
                {
                    "files": ["docs/**"],
                    "categories": {"prose-craft": "warning"},
                    "rules": {"prose-craft.spacing": "error"},
                }
            ],
        },
        ["a.md", "docs/a.md"],
    ),
    "budget-cleared-after-an-earlier-switch": (
        {
            "profile": "strict",
            "overrides": [
                {"files": ["docs/**"], "profile": "normal"},
                {"files": ["docs/api/**"], "profile": "strict"},
            ],
        },
        ["docs/api/a.md", "docs/b.md", "c.md"],
    ),
    "budget-restored-by-the-reverse-switch": (
        {
            "profile": "strict",
            "overrides": [{"files": ["docs/**"], "profile": "normal"}],
        },
        ["docs/a.md", "c.md"],
    ),
    "authored-budget-survives-a-switch": (
        {
            "profile": "normal",
            "categories": {"orwell-voice": {"max_per_100_words": 2.0}},
            "overrides": [{"files": ["docs/**"], "profile": "strict"}],
        },
        ["docs/a.md", "c.md"],
    ),
    "later-block-rule-ignored-by-an-earlier-profile-switch": (
        {
            "profile": "relaxed",
            "overrides": [
                {"files": ["docs/**"], "profile": "strict"},
                {"files": ["docs/api/**"], "rules": {"orwell.not-un": "warning"}},
            ],
        },
        ["docs/api/a.md", "docs/b.md", "c.md"],
    ),
    "later-block-rule-revived-by-an-earlier-category": (
        {
            "profile": "relaxed",
            "overrides": [
                {"files": ["docs/**"], "categories": {"prose-craft": "warning"}},
                {"files": ["docs/api/**"], "rules": {"prose-craft.spacing": "error"}},
            ],
        },
        ["docs/api/a.md", "docs/b.md", "c.md"],
    ),
    "later-block-rule-ignored-after-a-switch-to-relaxed": (
        {
            "profile": "strict",
            "overrides": [
                {"files": ["docs/**"], "profile": "relaxed"},
                {"files": ["docs/api/**"], "rules": {"orwell.not-un": "warning"}},
            ],
        },
        ["docs/api/a.md", "docs/b.md", "c.md"],
    ),
    "top-rule-ignored-only-in-a-nested-scope": (
        {
            "profile": "strict",
            "rules": {"orwell.not-un": "warning"},
            "overrides": [
                {"files": ["docs/**"], "profile": "normal"},
                {"files": ["docs/api/**"], "profile": "relaxed"},
            ],
        },
        ["docs/api/a.md", "docs/b.md", "c.md"],
    ),
    "literal-path-also-matches-its-descendants": (
        {
            "profile": "strict",
            "rules": {"orwell.not-un": "warning"},
            "overrides": [
                {"files": ["docs/api"], "profile": "relaxed"},
                {"files": ["docs/api/**"], "profile": "strict"},
            ],
        },
        ["docs/api", "docs/api/a.md", "docs/b.md"],
    ),
    "two-profile-overrides": (
        {
            "profile": "normal",
            "overrides": [
                {"files": ["docs/**"], "profile": "relaxed"},
                {"files": ["docs/api/**"], "profile": "strict"},
            ],
        },
        ["docs/api/a.md", "docs/b.md", "c.md"],
    ),
}
# Recorded on top of SCENARIOS. `crates/slopvac-migrate/tests/fixtures/generate.py` reads
# SCENARIOS for its vectors, so a scenario that only this record needs goes here.
RECORDED = SCENARIOS | {
    "ignored-rule-entry": (
        # 2.x ignored an entry for a rule that the relaxed tier excludes.
        {
            "profile": "relaxed",
            "rules": {"ai-tells-structure.contrastive-appositive": "error"},
        },
        ["a.md"],
    ),
}


def load() -> dict:
    return json.loads(FROZEN.read_text(encoding="utf-8"))

