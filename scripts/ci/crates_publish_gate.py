#!/usr/bin/env python3
"""Decide whether publish-crates.yml may publish (bead slopvac-8l4.9.216.5).

A run publishes only when it is a manual dispatch with dry-run off, started on a tag
that scripts/release_provenance.py accepts (`rc/vX.Y.Z-rc.N` or `vX.Y.Z`) and whose
version is exactly the crate version, on a commit that is on origin/main.

Environment: EVENT, DRY_RUN, REF_TYPE, REF_NAME, VERSION. Writes `publish=true|false`
to $GITHUB_OUTPUT. Exit 0 decided, 1 a publishing run broke a rule.
"""

from __future__ import annotations

import os
import subprocess
import sys
from collections.abc import Callable
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import release_provenance


class GateError(Exception):
    """A run that asked to publish did not meet a rule."""


def head_is_on_main(repo: Path | str = ".") -> bool:
    """True when HEAD is an ancestor of (or equal to) refs/remotes/origin/main."""
    done = subprocess.run(
        ["git", "-C", str(repo), "merge-base", "--is-ancestor", "HEAD", "refs/remotes/origin/main"],
        capture_output=True,
        check=False,
    )
    return done.returncode == 0


def decide(
    *,
    event: str,
    dry_run: str,
    ref_type: str,
    ref_name: str,
    version: str,
    on_main: Callable[[], bool],
) -> bool:
    if event != "workflow_dispatch" or dry_run != "false":
        return False
    if ref_type != "tag":
        raise GateError(f"dry-run is off: run this workflow on a release tag, not on {ref_name}")
    try:
        tag_version = release_provenance.parse_release_tag(ref_name).cargo_version
    except ValueError as error:
        raise GateError(f"{ref_name} is not a canonical release tag: {error}") from error
    if tag_version != version:
        raise GateError(f"tag {ref_name} names {tag_version}, not the crate version {version}")
    if not on_main():
        raise GateError("the tagged commit is not on main")
    return True


def main() -> int:
    env = os.environ
    try:
        publish = decide(
            event=env["EVENT"],
            dry_run=env["DRY_RUN"],
            ref_type=env["REF_TYPE"],
            ref_name=env["REF_NAME"],
            version=env["VERSION"],
            on_main=head_is_on_main,
        )
    except GateError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    with open(env["GITHUB_OUTPUT"], "a", encoding="utf-8") as out:
        out.write(f"publish={'true' if publish else 'false'}\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
