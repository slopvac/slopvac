"""The CodSpeed profile links with thin LTO, and the shipped release profile does not change."""

from __future__ import annotations

import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PROFILES = tomllib.loads((ROOT / "Cargo.toml").read_text())["profile"]


def test_the_codspeed_profile_links_with_thin_lto_and_many_codegen_units():
    codspeed = PROFILES["codspeed"]
    assert codspeed["inherits"] == "release"
    assert codspeed["lto"] == "thin"
    assert codspeed["codegen-units"] == 16
    assert codspeed["strip"] == "none"


def test_the_release_and_dist_profiles_keep_fat_lto_and_one_codegen_unit():
    release = PROFILES["release"]
    assert (release["lto"], release["codegen-units"]) == ("fat", 1)
    assert PROFILES["dist"] == {"inherits": "release"}
