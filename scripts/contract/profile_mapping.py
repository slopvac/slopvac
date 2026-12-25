"""Names and paths of the generated 2.x to 3.0 profile mapping.

2.x resolved a rule's state from the profile's category table, the profile's per-rule
table and the rule's tier. 3.0 keeps that in one style per profile, ``core:legacy-strict``,
``core:legacy-normal`` and ``core:legacy-relaxed``, committed under
``docs/contract/compat/profiles/``. The styles came from the 2.x engine at the
`slopvac-2x-oracle-final` tag. This module holds only the constants and loaders that tests read; it runs no 2.x code.
"""

from __future__ import annotations

import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "docs" / "contract" / "compat" / "profiles"
REMOVED_RULES_FILE = ROOT / "docs" / "contract" / "compat" / "removed-rules.toml"
PROFILES = ("strict", "normal", "relaxed")


def load_removed_rules(path: Path = REMOVED_RULES_FILE) -> dict[str, str]:
    """Map each removed 3.0 rule id to its decision source; a missing file raises."""
    entries = tomllib.loads(path.read_text(encoding="utf-8"))["rules"]
    return {entry["id"]: entry["source"] for entry in entries}


def style_name(profile: str) -> str:
    return f"legacy-{profile}"


# Categories that 3.0 ships and 2.x lacked. 2.x reported nothing in them, so each legacy
# style sets them off, and an off category weighs 0 in the score (slopvac-8l4.12.71). The
# experimental `diagram` rules ship off, but their category keeps its pack weight unless a
# layer sets it off (slopvac-24f4).
ADDED_IN_3 = ("diagram", "terms")
# The generated spelling rule moved out of `ste-words` in 3.0 (lead ruling 2026-12-12). 2.x
# gave it the dials of `ste-words`, so the 3.0 `spelling` category copies them.
SPELLING_2X = "ste-words.spelling"
SPELLING_3X = "spelling.locale-variant"
SPELLING_CATEGORY_2X = "ste-words"
SPELLING_CATEGORY_3X = "spelling"


def vocabulary_style_name(profile: str) -> str:
    return f"legacy-{profile}-vocabulary"

