"""The files each pack provides, as the binary's loader expands them.

The pack pages list the files a ``provides`` table names. The loader expands the globs of
that table (``crates/slopvac-plugin-loader/src/expand.rs``), so this module asks it: it locks
each pack as a path plugin in a scratch project and reads ``slopvac plugins list --format json``.
It expands no glob itself.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
from collections.abc import Mapping
from pathlib import Path

RUN_TIMEOUT = 60  # seconds one `slopvac` call may run

# The kinds of file the document lists, in the order of the manifest schema.
KINDS = ("categories", "styles", "genres", "terms", "taggers", "configs", "blocklists", "prime")

# What the document holds for each pack: the files of each kind, as pack-relative paths.
Provided = Mapping[str, list[str]]
# The provided files of the core pack under ``core`` and of every other pack under its id.
Inventory = Mapping[str, Provided]


class InventoryError(SystemExit):
    """The binary gave no usable inventory. Stops the build."""


def refuse_linked_root(root: Path, manifest_file: str = "slopvac-plugin.toml") -> None:
    """Stop when a pack root, or the manifest in it, is a link.

    ``copytree(..., symlinks=True)`` keeps the links inside a tree but follows a link at its
    root, and a manifest read through a link names a pack outside the checkout. Both are refused
    before anything reads the pack.
    """
    for path in (root, root / manifest_file):
        if path.is_symlink():
            raise InventoryError(f"{path} is a link; a pack is a real directory in this checkout")


def _run(binary: Path, root: Path, home: Path, *args: str) -> str:
    env = {
        "PATH": os.environ.get("PATH", ""),
        "HOME": str(home),
        "XDG_CONFIG_HOME": str(home),
        "XDG_CACHE_HOME": str(home),
        "XDG_DATA_HOME": str(home),
        "XDG_STATE_HOME": str(home),
        "SLOPVAC_OFFLINE": "1",
        "SLOPVAC_NO_UPDATE_CHECK": "1",
    }
    try:
        result = subprocess.run(
            [str(binary), "--offline", *args],
            cwd=root,
            env=env,
            capture_output=True,
            text=True,
            check=False,
            timeout=RUN_TIMEOUT,
        )
    except (OSError, subprocess.TimeoutExpired) as err:
        raise InventoryError(f"`slopvac {' '.join(args)}` did not run: {err}") from err
    if result.returncode != 0:
        raise InventoryError(
            f"`slopvac {' '.join(args)}` exited {result.returncode}:\n{result.stderr}"
        )
    return result.stdout


def _provided(entry: object, what: str) -> dict[str, list[str]]:
    """The lists of one listing entry.

    A pack that provides nothing has ``provides`` with empty lists. A pack whose listing the
    loader could not produce has ``provides_failure`` instead, and stops the build with its
    reason.
    """
    if not isinstance(entry, dict):
        raise InventoryError(f"`slopvac plugins list` gave no listing for {what}")
    failure = entry.get("provides_failure")
    if isinstance(failure, dict):
        raise InventoryError(
            f"`slopvac plugins list` could not list the files of {what}: "
            f"[{failure.get('code')}] {failure.get('reason')}"
        )
    provides = entry.get("provides")
    if not isinstance(provides, dict):
        raise InventoryError(f"`slopvac plugins list` gave no provides for {what}")
    out: dict[str, list[str]] = {}
    for kind in KINDS:
        files = provides.get(kind)
        if not isinstance(files, list) or not all(isinstance(f, str) for f in files):
            raise InventoryError(f"`slopvac plugins list` gave a bad `{kind}` list for {what}")
        out[kind] = files
    return out


def collect(binary: Path, packs: Mapping[str, Path]) -> Inventory:
    """The provided files of the core pack and of each pack in ``packs``, by id.

    ``packs`` maps a pack id to the directory that holds its manifest.
    """
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp)
        root, home = base / "project", base / "home"
        (root / "packs").mkdir(parents=True)
        home.mkdir()
        (root / "slopvac.toml").write_text("schema_version = 3\n", encoding="utf-8")
        for pack_id, source in packs.items():
            refuse_linked_root(source)
            target = root / "packs" / pack_id
            # The whole tree, links kept as links: the loader's listing skips only the manifest.
            shutil.copytree(source, target, symlinks=True)
            _run(binary, root, home, "plugins", "add", pack_id, "--source", f"packs/{pack_id}")
        text = _run(binary, root, home, "plugins", "list", "--format", "json")
    try:
        document = json.loads(text)
        result = document["result"]
    except (json.JSONDecodeError, KeyError, TypeError) as err:
        raise InventoryError("`slopvac plugins list --format json` gave no result") from err
    inventory = {"core": _provided(result["core"], "the core pack")}
    for plugin in result["plugins"]:
        inventory[plugin["id"]] = _provided(plugin, f"pack {plugin['id']!r}")
    missing = sorted(set(packs) - set(inventory))
    if missing:
        raise InventoryError(f"`slopvac plugins list` left out {', '.join(missing)}")
    return inventory
