"""The pack inventory asks the binary's loader which files a pack provides."""

from __future__ import annotations

import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import build_site
import pack_inventory
import plugin_pages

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


def _real_pack(base: Path) -> Path:
    pack = base / "other-checkout" / "demo"
    (pack / "terms").mkdir(parents=True)
    (pack / "slopvac-plugin.toml").write_text(MANIFEST)
    (pack / "terms" / "a.toml").write_text("x = 1\n")
    return pack


def test_a_pack_root_that_is_a_link_is_refused_at_the_staging_boundary(tmp_path: Path) -> None:
    link = tmp_path / "demo"
    link.symlink_to(_real_pack(tmp_path), target_is_directory=True)

    with pytest.raises(SystemExit, match="is a link"):
        pack_inventory.collect(build_site.slopvac_binary(), {"demo": link})


def test_discovery_refuses_a_pack_root_that_is_a_link_before_it_reads_the_manifest(
    tmp_path: Path,
) -> None:
    packs = tmp_path / "plugins"
    packs.mkdir()
    (packs / "demo").symlink_to(_real_pack(tmp_path), target_is_directory=True)

    with pytest.raises(SystemExit, match="is a link"):
        plugin_pages.load_manifests(packs)


def test_a_link_inside_a_pack_is_not_followed_when_the_tree_is_staged(tmp_path: Path) -> None:
    pack = _real_pack(tmp_path)
    outside = tmp_path / "outside.toml"
    outside.write_text("y = 1\n")
    (pack / "terms" / "link.toml").symlink_to(outside)

    with pytest.raises(SystemExit, match="plugins add"):
        pack_inventory.collect(build_site.slopvac_binary(), {"demo": pack})


def test_an_inventory_the_loader_could_not_produce_stops_with_its_reason(tmp_path: Path) -> None:
    pack = _real_pack(tmp_path)
    (pack / "slopvac-plugin.toml").write_text(MANIFEST.replace("terms/b.toml", "terms/["))

    with pytest.raises(SystemExit, match=r"could not list the files of pack 'demo'.*terms/\["):
        pack_inventory.collect(build_site.slopvac_binary(), {"demo": pack})


def test_a_pack_that_provides_nothing_has_an_empty_inventory(tmp_path: Path) -> None:
    pack = _real_pack(tmp_path)
    (pack / "slopvac-plugin.toml").write_text(MANIFEST.split("[provides]")[0])

    found = pack_inventory.collect(build_site.slopvac_binary(), {"demo": pack})

    assert found["demo"] == {kind: [] for kind in pack_inventory.KINDS}
