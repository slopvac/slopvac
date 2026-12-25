"""The dist archives build on every target in dist-workspace.toml, musl included.

dist adds `-Ctarget-feature=+crt-static` to a musl build, and a static musl target cannot
produce a cdylib. Without `precise-builds`, dist runs `cargo build --workspace`, which
builds every member, so a cdylib member such as slopvac-plugin-py fails the musl archive
(the rc.11 candidate run 51744276909). This test reads the parsed Cargo and dist
manifests; it does not run cargo or dist.
"""

from __future__ import annotations

import tomllib
from pathlib import Path
from typing import Any

Table = dict[str, Any]

ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT / "dist-workspace.toml"
WORKSPACE = ROOT / "Cargo.toml"


def load(path: Path) -> Table:
    return tomllib.loads(path.read_text(encoding="utf-8"))


def members() -> dict[str, tuple[Path, Table]]:
    """Every workspace member by package name, with its directory and parsed manifest."""
    workspace = load(WORKSPACE)["workspace"]
    excluded = {ROOT / entry for entry in workspace.get("exclude", [])}
    found: dict[str, tuple[Path, Table]] = {}
    for pattern in workspace["members"]:
        for manifest in sorted(ROOT.glob(f"{pattern}/Cargo.toml")):
            if manifest.parent in excluded:
                continue
            data = load(manifest)
            found[data["package"]["name"]] = (manifest.parent, data)
    return found


def crate_types(manifest: Table) -> set[str]:
    return set(manifest.get("lib", {}).get("crate-type", []))


def test_the_dist_config_still_has_a_musl_target():
    """Guard the premise of the test below: drop them together with the musl archive."""
    targets = load(DIST)["dist"]["targets"]
    assert any(target.endswith("-musl") for target in targets)


def test_a_workspace_with_a_cdylib_member_builds_each_release_on_its_own():
    """`--workspace` would build the cdylib members for the musl archive too."""
    cdylibs = sorted(
        name for name, (_, data) in members().items() if "cdylib" in crate_types(data)
    )
    assert cdylibs, "no cdylib member is left: this check can go"
    assert load(DIST)["dist"].get("precise-builds") is True, cdylibs
