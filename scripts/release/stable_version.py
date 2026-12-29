"""Check that the tree of a stable tag carries the tag's version.

A stable ``vX.Y.Z`` tag starts two release workflows. ``publish-pypi.yml`` sets the version
of its build from the tag, so its wheels say ``X.Y.Z`` whatever the tree holds. cargo-dist
in ``release.yml`` releases the workspace version that the tree holds, and refuses a tag
that names another version. A stable tag on a tree that still carries ``X.Y.Z-rc.N``
would therefore publish ``X.Y.Z`` to PyPI, which cannot be undone, while no GitHub
release, archive or Homebrew formula follows. ``publish-pypi.yml`` runs this check in
its ``validate`` job, before any build, on every run that publishes a stable tag::

    python3 scripts/release/stable_version.py vX.Y.Z Cargo.toml

Exit 0 when ``[workspace.package] version`` in the manifest equals ``X.Y.Z``, and 1 for
anything else: another version, a tag that is not ``vX.Y.Z``, or a manifest that cannot
be read, is not UTF-8 TOML or has no string workspace version.
"""

from __future__ import annotations

import re
import sys
import tomllib
from collections.abc import Sequence
from pathlib import Path

_NUM = r"(?:0|[1-9][0-9]*)"
_STABLE_TAG = re.compile(rf"v(?P<version>{_NUM}\.{_NUM}\.{_NUM})")


def problem(tag: str, manifest: bytes) -> str | None:
    """Why the tree whose ``Cargo.toml`` is ``manifest`` may not ship ``tag``, or None."""
    match = _STABLE_TAG.fullmatch(tag)
    if match is None:
        return f"not a stable tag (expected vX.Y.Z): {tag}"
    try:
        # From bytes: text mode would read a bare carriage return, which TOML forbids,
        # as a line break.
        data = tomllib.loads(manifest.decode("utf-8"))
    except (UnicodeDecodeError, tomllib.TOMLDecodeError) as err:
        return f"Cargo.toml is not UTF-8 TOML: {err}"
    workspace = data.get("workspace")
    package = workspace.get("package") if isinstance(workspace, dict) else None
    version = package.get("version") if isinstance(package, dict) else None
    if not isinstance(version, str):
        return "Cargo.toml has no string [workspace.package] version"
    if version != match["version"]:
        return (
            f'the tagged tree has the workspace version "{version}", not '
            f'"{match["version"]}": cargo-dist cannot release {tag} from it, so it must '
            "not reach PyPI either. Tag the merge commit of the stable release PR"
        )
    return None


def main(argv: Sequence[str] | None = None) -> int:
    args = list(sys.argv[1:] if argv is None else argv)
    if len(args) != 2:
        print("usage: stable_version.py vX.Y.Z MANIFEST", file=sys.stderr)
        return 1
    tag, path = args
    try:
        found = problem(tag, Path(path).read_bytes())
    except OSError as err:
        found = f"cannot read {path}: {err}"
    if found is not None:
        print(f"error: {found}", file=sys.stderr)
        return 1
    print(f"{path} carries the version of {tag}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
