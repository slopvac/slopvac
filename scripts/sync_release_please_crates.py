#!/usr/bin/env python3
"""Keep release-please-config.json in step with the workspace crates and first-party plugins.

Every workspace crate needs one Cargo.lock version entry on the root package, or
release PRs leave its lock version stale. The same holds for each workspace crate
that a fuzz harness lockfile (fuzz/Cargo.lock, crates/*/fuzz/Cargo.lock) pins. Every first-party plugin under
plugins/<name>/ gets its own release-please package: component plugin-<name>,
tag plugin-<name>-vX.Y.Z, and a version bump in its slopvac-plugin.toml. The
root package excludes each plugin directory, so plugin commits don't bump the
binary. Once a plugin exists, release PRs are separate per package.

Run without arguments to rewrite the generated parts of the config and drop a
.release-please-manifest.json entry whose plugin is gone; use --check to fail on
drift. A new plugin gets no manifest entry: its package's initial-version, kept
equal to the plugin's manifest version until the first release, gives its first
release. Reads TOML with tomllib, so it needs no Rust toolchain.
"""

from __future__ import annotations

import argparse
import difflib
import json
import re
import sys
import tomllib
from fnmatch import fnmatch
from pathlib import Path

CONFIG = "release-please-config.json"
MANIFEST = ".release-please-manifest.json"
COMMAND = "python3 scripts/sync_release_please_crates.py"
JSONPATH = "$.package[?(@.name.value=='{name}')].version"
PLUGINS_DIR = "plugins"
PLUGIN_MANIFEST = "slopvac-plugin.toml"
# The lockfiles of the cargo-fuzz harnesses, outside the workspace.
FUZZ_LOCKS = ("fuzz/Cargo.lock", "crates/*/fuzz/Cargo.lock")
# Same name rule as the plugin tag pattern in scripts/release_ruleset.py.
PLUGIN_NAME = re.compile(r"[a-z0-9]+(?:-[a-z0-9]+)*")
# SemVer 2.0.0 (semver.org). release-please parses a new plugin's initial-version
# and every manifest version as SemVer, and one manifest entry it cannot parse
# stops every package, the root included.
_NUM = r"(?:0|[1-9][0-9]*)"
_PRE_ID = r"(?:0|[1-9][0-9]*|[0-9]*[a-zA-Z-][0-9a-zA-Z-]*)"
_BUILD_ID = r"[0-9a-zA-Z-]+"
SEMVER = re.compile(
    rf"{_NUM}\.{_NUM}\.{_NUM}"
    rf"(?:-{_PRE_ID}(?:\.{_PRE_ID})*)?"
    rf"(?:\+{_BUILD_ID}(?:\.{_BUILD_ID})*)?"
)


class PluginError(ValueError):
    """A plugins/<name>/ directory that cannot become a release-please package."""


def workspace_crate_names(root: Path) -> list[str]:
    """Package names of all workspace members, sorted."""
    manifest = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    members = manifest.get("workspace", {}).get("members", [])
    excluded = {
        p
        for pattern in manifest.get("workspace", {}).get("exclude", [])
        for p in root.glob(pattern)
    }
    names = set()
    for pattern in members:
        for directory in root.glob(pattern):
            cargo = directory / "Cargo.toml"
            if directory in excluded or not cargo.is_file():
                continue
            package = tomllib.loads(cargo.read_text(encoding="utf-8"))["package"]
            names.add(package["name"])
    return sorted(names)


def first_party_plugins(root: Path) -> dict[str, str]:
    """Map each plugins/<name>/ directory with a manifest to its manifest version.

    The directory name is the plugin name. It must match the manifest id and the
    plugin tag name rule, or the tag, the directory and the manifest disagree.
    """
    plugins: dict[str, str] = {}
    base = root / PLUGINS_DIR
    if not base.is_dir():
        return plugins
    for directory in sorted(p for p in base.iterdir() if p.is_dir()):
        manifest_path = directory / PLUGIN_MANIFEST
        if not manifest_path.is_file():
            continue
        name = directory.name
        rel = f"{PLUGINS_DIR}/{name}/{PLUGIN_MANIFEST}"
        if not PLUGIN_NAME.fullmatch(name):
            raise PluginError(
                f"{PLUGINS_DIR}/{name}: the name must match {PLUGIN_NAME.pattern}"
            )
        manifest = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
        if manifest.get("id") != name:
            raise PluginError(
                f"{rel}: id {manifest.get('id')!r} does not match the directory name {name!r}"
            )
        version = manifest.get("version")
        if not isinstance(version, str):
            raise PluginError(f"{rel}: version must be a string")
        if not SEMVER.fullmatch(version):
            raise PluginError(f"{rel}: version {version!r} is not a SemVer version")
        plugins[name] = version
    return plugins


def plugin_package(
    name: str, version: str, existing: dict | None, released: bool = False
) -> dict:
    """The release-please package for one plugin; keeps extra keys a maintainer added.

    Until the plugin has a release, initial-version is the plugin's manifest
    version, so the first release PR proposes the current version. Once the
    manifest has an entry for it, release-please ignores initial-version and the
    value stays as it is.
    """
    package = dict(existing or {})
    if not released or "initial-version" not in package:
        package["initial-version"] = version
    package.update(
        {
            "release-type": "simple",
            "component": f"plugin-{name}",
            "include-component-in-tag": True,
            "changelog-path": "CHANGELOG.md",
            "draft": True,
            "force-tag-creation": True,
            # A plugin release must never become GitHub's latest release: `releases/latest`
            # must stay an app release vX.Y.Z (slopvac-8l4.13.177).
            "make-latest": False,
            "pull-request-title-pattern": "chore: release${component} ${version}",
            "extra-files": [
                {"type": "toml", "path": PLUGIN_MANIFEST, "jsonpath": "$.version"}
            ],
        }
    )
    return package


def _is_lock_entry(entry: object) -> bool:
    """A lock entry this script owns: the root lock or a fuzz harness lock."""
    if not isinstance(entry, dict):
        return False
    path = str(entry.get("path", ""))
    return path == "Cargo.lock" or any(_glob_match(path, glob) for glob in FUZZ_LOCKS)


def _glob_match(path: str, glob: str) -> bool:
    """Match like Path.glob: one `*` stands for one path component, never a `/`."""
    parts, pattern = path.split("/"), glob.split("/")
    return len(parts) == len(pattern) and all(map(fnmatch, parts, pattern))


def fuzz_lock_crates(root: Path, crates: list[str]) -> dict[str, list[str]]:
    """Map each fuzz lockfile to the workspace crates it pins, sorted.

    A fuzz harness is outside the workspace and has its own Cargo.lock. It pins the
    workspace crates it depends on by path, so a release PR has to bump them there
    too, or `cargo check --locked` on the harness fails.
    """
    wanted = set(crates)
    locks: dict[str, list[str]] = {}
    for pattern in FUZZ_LOCKS:
        for path in sorted(root.glob(pattern)):
            lock = tomllib.loads(path.read_text(encoding="utf-8"))
            names = {p["name"] for p in lock.get("package", [])} & wanted
            if names:
                locks[path.relative_to(root).as_posix()] = sorted(names)
    return locks


def _is_plugin_path(path: str) -> bool:
    return path.startswith(f"{PLUGINS_DIR}/")


def _render_lock_entries(root: Path, package: dict) -> None:
    extra = package["extra-files"]
    existing = {
        (e["path"], e["jsonpath"]): e
        for e in extra
        if _is_lock_entry(e) and "jsonpath" in e
    }
    crates = workspace_crate_names(root)
    wanted = [("Cargo.lock", name) for name in crates] + [
        (path, name)
        for path, names in fuzz_lock_crates(root, crates).items()
        for name in names
    ]
    entries = []
    for path, name in wanted:
        jsonpath = JSONPATH.format(name=name)
        entries.append(
            existing.get((path, jsonpath))
            or {"type": "toml", "path": path, "jsonpath": jsonpath}
        )
    first = next((i for i, e in enumerate(extra) if _is_lock_entry(e)), len(extra))
    kept = [e for e in extra if not _is_lock_entry(e)]
    before = sum(1 for e in extra[:first] if not _is_lock_entry(e))
    package["extra-files"] = kept[:before] + entries + kept[before:]


def released_plugin_paths(root: Path) -> set[str]:
    """Package paths that have an entry in the release-please manifest."""
    path = root / MANIFEST
    if not path.is_file():
        return set()
    return set(json.loads(path.read_text(encoding="utf-8")))


def _render_plugins(config: dict, plugins: dict[str, str], released: set[str]) -> None:
    packages = config["packages"]
    root_package = packages["."]
    kept_excludes = [
        p for p in root_package.get("exclude-paths", []) if not _is_plugin_path(p)
    ]
    excludes = kept_excludes + [f"{PLUGINS_DIR}/{name}" for name in plugins]
    if excludes:
        root_package["exclude-paths"] = excludes
    else:
        root_package.pop("exclude-paths", None)

    others = {k: v for k, v in packages.items() if k != "." and not _is_plugin_path(k)}
    rendered = {".": root_package, **others}
    for name, version in plugins.items():
        path = f"{PLUGINS_DIR}/{name}"
        rendered[path] = plugin_package(
            name, version, packages.get(path), path in released
        )
    config["packages"] = rendered
    # One release PR per package once a plugin exists, so a plugin release
    # never rides along with a binary release. Without plugins, keep the single
    # combined PR the root package has always had.
    if plugins:
        config["separate-pull-requests"] = True


def render(root: Path) -> str:
    """The config text with the generated crate entries and plugin packages."""
    config = json.loads((root / CONFIG).read_text(encoding="utf-8"))
    _render_lock_entries(root, config["packages"]["."])
    _render_plugins(config, first_party_plugins(root), released_plugin_paths(root))
    return json.dumps(config, indent=2, ensure_ascii=False) + "\n"


def render_manifest(root: Path) -> str | None:
    """The release-please manifest without entries for removed plugins.

    An entry belongs to release-please, which adds it with a plugin's first release
    and never has it changed here. A new plugin gets no entry: with one, release-please
    would take that version as already released and propose the next one. An entry
    for a removed plugin is dropped. Returns None when there is no manifest.
    """
    path = root / MANIFEST
    plugins = first_party_plugins(root)
    if not path.is_file():
        return None
    manifest = json.loads(path.read_text(encoding="utf-8"))
    rendered = {
        k: v
        for k, v in manifest.items()
        if not _is_plugin_path(k) or k.removeprefix(f"{PLUGINS_DIR}/") in plugins
    }
    return json.dumps(rendered, indent=2, ensure_ascii=False) + "\n"


def _sync(root: Path, name: str, wanted: str, check: bool) -> bool:
    """Write or diff one file; return True when it was already in sync."""
    path = root / name
    current = path.read_text(encoding="utf-8") if path.is_file() else ""
    if current == wanted:
        return True
    if check:
        sys.stdout.writelines(
            difflib.unified_diff(
                current.splitlines(keepends=True),
                wanted.splitlines(keepends=True),
                name,
                f"{name} (expected)",
            )
        )
        print(f"\n{name} is out of sync with the workspace crates and plugins.")
        return False
    path.write_text(wanted, encoding="utf-8")
    print(f"updated {name}")
    return False


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Sync release-please-config.json with the crates and plugins."
    )
    parser.add_argument("--check", action="store_true", help="fail on drift")
    parser.add_argument("--root", type=Path, default=Path(__file__).parents[1])
    args = parser.parse_args(argv)
    try:
        config = render(args.root)
        manifest = render_manifest(args.root)
    except PluginError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    in_sync = _sync(args.root, CONFIG, config, args.check)
    if manifest is not None:
        in_sync = _sync(args.root, MANIFEST, manifest, args.check) and in_sync
    if args.check and not in_sync:
        print(f"Regenerate with: {COMMAND}")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
