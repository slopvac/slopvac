"""A passing accuracy ratchet keeps its stderr in the log.

The ratchet passes when a rule improved beyond the noise and prints a `stale` line that names
it (crates/slopvac-engine/tests/it/accuracy.rs). Nextest hides the output of a passing test
unless the override that selects the ratchet sets `success-output = "final"`.
"""

from __future__ import annotations

import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
NEXTEST = tomllib.loads((ROOT / ".config" / "nextest.toml").read_text(encoding="utf-8"))
RATCHET = "test(=accuracy::accuracy::no_rule_regressed_against_the_baseline)"
# A test name under the wrong binary matches nothing, so the whole selector is compared.
SELECTOR = f"binary_id(slopvac-engine::it) & {RATCHET}"


def test_every_override_that_selects_the_ratchet_shows_its_passing_output() -> None:
    overrides = {
        profile: [o for o in body.get("overrides", []) if RATCHET in o["filter"]]
        for profile, body in NEXTEST["profile"].items()
    }
    selecting = {profile: found for profile, found in overrides.items() if found}
    assert set(selecting) >= {"default", "ci"}
    for profile, found in selecting.items():
        assert [o["filter"] for o in found] == [SELECTOR] * len(found), profile
        assert [o.get("success-output") for o in found] == ["final"] * len(found), profile
