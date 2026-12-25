"""The dist archives build on every target in dist-workspace.toml, musl included.

dist adds `-Ctarget-feature=+crt-static` to a musl build, and a static musl target cannot
produce a cdylib. Without `precise-builds`, dist runs `cargo build --workspace`, which
builds every member, so a cdylib member such as slopvac-plugin-py fails the musl archive
(the rc.11 candidate run 51744276909). These tests read the parsed Cargo and dist
manifests; they do not run cargo or dist.
"""

from __future__ import annotations

import tomllib
from pathlib import Path
from typing import Any

Table = dict[str, Any]

ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT / "dist-workspace.toml"
WORKSPACE = ROOT / "Cargo.toml"
DEPENDENCY_TABLES = ("dependencies", "build-dependencies")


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


def is_released(manifest: Table, workspace: Table) -> bool:
    """dist releases a package when `metadata.dist.dist` says so, else when it publishes."""
    package = manifest["package"]
    explicit = package.get("metadata", {}).get("dist", {}).get("dist")
    if explicit is not None:
        return bool(explicit)
    publish = package.get("publish", True)
    if isinstance(publish, dict) and publish.get("workspace"):
        publish = workspace["package"].get("publish", True)
    return publish is not False


def dependency_tables(manifest: Table) -> list[Table]:
    tables = [manifest.get(name, {}) for name in DEPENDENCY_TABLES]
    for target in manifest.get("target", {}).values():
        tables.extend(target.get(name, {}) for name in DEPENDENCY_TABLES)
    return tables


def member_dependencies(
    directory: Path, manifest: Table, workspace: Table, by_dir: dict[Path, str]
) -> set[str]:
    """The workspace members this manifest's normal and build dependencies name."""
    shared = workspace.get("dependencies", {})
    names: set[str] = set()
    for table in dependency_tables(manifest):
        for key, spec in table.items():
            if not isinstance(spec, dict):
                continue
            if spec.get("workspace"):
                spec = shared.get(spec.get("package", key), {})
                if not isinstance(spec, dict) or "path" not in spec:
                    continue
                path = (ROOT / spec["path"]).resolve()
            elif "path" in spec:
                path = (directory / spec["path"]).resolve()
            else:
                continue
            if path in by_dir:
                names.add(by_dir[path])
    return names


def built_by_release(found: dict[str, tuple[Path, Table]], workspace: Table) -> set[str]:
    """The members `cargo build --package <released>` compiles: the released ones and their deps."""
    by_dir = {directory.resolve(): name for name, (directory, _) in found.items()}
    pending = [name for name, (_, data) in found.items() if is_released(data, workspace)]
    seen: set[str] = set()
    while pending:
        name = pending.pop()
        if name in seen:
            continue
        seen.add(name)
        directory, data = found[name]
        pending.extend(member_dependencies(directory, data, workspace, by_dir))
    return seen


def test_the_dist_config_still_has_a_musl_target():
    """Guard the premise of the tests below: drop them together with the musl archive."""
    targets = load(DIST)["dist"]["targets"]
    assert any(target.endswith("-musl") for target in targets)


def test_a_workspace_with_a_cdylib_member_builds_each_release_on_its_own():
    """`--workspace` would build the cdylib members for the musl archive too."""
    cdylibs = sorted(
        name for name, (_, data) in members().items() if "cdylib" in crate_types(data)
    )
    assert cdylibs, "no cdylib member is left: this check can go"
    assert load(DIST)["dist"].get("precise-builds") is True, cdylibs


def test_no_released_package_builds_a_cdylib_member():
    """With precise builds, cargo compiles the released packages and their dependency graph."""
    workspace = load(WORKSPACE)["workspace"]
    found = members()
    built = built_by_release(found, workspace)
    assert "slopvac" in built
    assert sorted(name for name in built if "cdylib" in crate_types(found[name][1])) == []
