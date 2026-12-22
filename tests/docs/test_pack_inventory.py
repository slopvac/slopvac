"""The pack inventory asks the binary's loader which files a pack provides."""

from __future__ import annotations

import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import build_site
import pack_inventory

MANIFEST = """\
schema_version = 3
id = "demo"
version = "1.0.0"
slopvac_api = 1
kind = "data"

[provides]
terms = ["terms/b.toml", "terms/*.toml", "terms/**/*.toml", "target/*.toml"]
"""


def test_the_inventory_is_what_the_loader_expands_for_the_pack_and_the_core(
    tmp_path: Path,
) -> None:
    pack = tmp_path / "demo"
    (pack / "terms").mkdir(parents=True)
    (pack / "slopvac-plugin.toml").write_text(MANIFEST)
    for name in ("a.toml", "b.toml", "c.txt"):
        (pack / "terms" / name).write_text("x = 1\n")

    found = pack_inventory.collect(build_site.slopvac_binary(), {"demo": pack})

    assert found["demo"]["terms"] == ["terms/b.toml", "terms/a.toml"]
    assert found["demo"]["styles"] == []
    assert "styles/ste.toml" in found["core"]["styles"]


def test_the_staged_tree_keeps_dot_files_and_target_as_the_loader_lists_them(
    tmp_path: Path,
) -> None:
    pack = tmp_path / "demo"
    (pack / "terms" / "target").mkdir(parents=True)
    (pack / "terms" / ".hidden").mkdir()
    (pack / "slopvac-plugin.toml").write_text(MANIFEST)
    (pack / "terms" / "target" / "t.toml").write_text("x = 1\n")
    (pack / "terms" / ".hidden" / "h.toml").write_text("x = 1\n")
    (pack / "terms" / ".d.toml").write_text("x = 1\n")
    (pack / "target").mkdir()
    (pack / "target" / "top.toml").write_text("x = 1\n")

    found = pack_inventory.collect(build_site.slopvac_binary(), {"demo": pack})

    listed = set(found["demo"]["terms"])
    assert {"target/top.toml", "terms/target/t.toml", "terms/.hidden/h.toml", "terms/.d.toml"} <= listed
