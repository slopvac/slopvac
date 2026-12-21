"""The frozen 2.x results that `migrate --preserve-behavior` must reproduce.

``record`` runs the 2.x reference engine once per profile and once per scenario file
and returns, for each, the level of every rule and the dials of every category. The
result is committed as ``fixtures/profile_mapping_2x.json``, so the recurring tests
in ``test_profile_mapping.py`` compare 3.0 against data and never start 2.x.
The test marked ``pre30_2x`` records again and compares, once before the 3.0 release.

    uv run --frozen --all-extras --all-packages python tests/contract/profile_mapping_2x.py
"""

from __future__ import annotations

import datetime
import json
import tomllib
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
FROZEN = HERE / "fixtures" / "profile_mapping_2x.json"
PIN = ROOT / "tests" / "golden" / "v3" / "pin.toml"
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


def source_sha256() -> str:
    """The 2.x reference source hash that the parity golden pins."""
    return tomllib.loads(PIN.read_text(encoding="utf-8"))["python_src_sha256"]


def _resolved(mapping, profile: str, config, path: str, removed: set[str]) -> dict:
    ruleset, resolved, states = mapping.engine_states(profile, config, path)
    weights = ruleset.weights
    categories = {}
    for name, settings in sorted(resolved.categories.items()):
        if name in NO_RULE_CATEGORIES:
            continue
        # The weight the 2.x score used: the authored one, else the category's own, else 1.
        weight = (
            settings.weight if settings.weight is not None else weights.get(name, 1.0)
        )
        categories[name] = {
            "severity": settings.severity.value,
            "max_per_100_words": settings.max_per_100_words,
            "weight": weight,
        }
    rules = {
        qid: level for qid, (_, level) in sorted(states.items()) if qid not in removed
    }
    return {"categories": categories, "rules": rules}


def record() -> dict:
    """Run the 2.x reference and return the results, without the header."""
    from preserve_expansion import mapping, to_2x_config

    removed = set(mapping.load_removed_rules())
    profiles = {}
    for profile in PROFILES:
        entry = _resolved(mapping, profile, None, DEFAULT_PATH, removed)
        entry["thresholds"] = mapping.thresholds(profile)
        profiles[profile] = entry
    scenarios = {}
    for name, (config2, paths) in sorted(RECORDED.items()):
        config = to_2x_config(config2)
        scenarios[name] = {
            path: _resolved(mapping, config2["profile"], config, path, removed)
            for path in paths
        }
    return {"profiles": profiles, "scenarios": scenarios}


def load() -> dict:
    return json.loads(FROZEN.read_text(encoding="utf-8"))


def main() -> int:
    data = {
        "_header": {
            "about": "2.x engine results that `slopvac migrate --preserve-behavior` "
            "must reproduce. Recorded once; tests/contract/test_profile_mapping.py "
            "compares 3.0 against them.",
            "reference": "tests/golden/v3/pin.toml python_src_sha256",
            "python_src_sha256": source_sha256(),
            "recorded": datetime.date.today().isoformat(),
            "regenerate": "uv run --frozen --all-extras --all-packages python "
            "tests/contract/profile_mapping_2x.py",
        },
        **record(),
    }
    FROZEN.parent.mkdir(parents=True, exist_ok=True)
    FROZEN.write_text(json.dumps(data, indent=1, sort_keys=True) + "\n", encoding="utf-8")
    return 0


if __name__ == "__main__":
    import sys

    sys.path.insert(0, str(HERE))
    raise SystemExit(main())
