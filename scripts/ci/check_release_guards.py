#!/usr/bin/env python3
"""Three guards on pull requests that steer a release version.

The rc.13 cut went wrong when a plugin commit with a `Release-As: 0.1.1` footer also
touched a root path, and release-please retargeted the root release PR to 0.1.1.

* Release PR (head branch `release-please--...`): the root entry of
  `.release-please-manifest.json` must be the next version of the base entry. In an active
  candidate series, a base of `X.Y.Z-rc.N` allows `X.Y.Z-rc.N+1` or the stable `X.Y.Z`. A
  stable base `X.Y.Z` allows only the first candidate `A.B.C-rc.1` of a later version, the
  start of the next cycle in docs/release/candidates.md. No other version passes.
* Any other PR: the root entry must hold the resting version of `RELEASE_MODE`. In candidate
  mode that is a candidate, `X.Y.Z-rc.N`; in stable mode it is `X.Y.Z` or the last
  candidate. A release PR changes it, so only this guard on other PRs reads it.
* Any PR whose body has a `Release-As:` line: the changed paths must fall in one package of
  `release-please-config.json`. A path outside every package belongs to the root package.
  This check is advisory: release-please reads the footers of the commits on main, and a
  commit message can differ from the PR body.

A version is reported only after it matches `X.Y.Z` or `X.Y.Z-rc.N`, and a package name only
as JSON, so manifest or config text from the pull request never reaches the log raw.

Exit 0 passes (or the PR is out of scope), 1 fails. Inputs are files, so the checks run
offline: --base-manifest, --head-manifest, --config, --head-ref, --body-file, --files-file
(the changed paths, NUL-separated, as `git diff -z --name-only` writes them).
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

ROOT_PACKAGE = "."
RELEASE_BRANCH = "release-please--"
RELEASE_MODES = ("candidate", "stable")
# The root package's release mode, set by hand (docs/release/candidates.md, Promote to stable):
# `candidate` while release-please cuts X.Y.Z-rc.N; `stable` from the going-stable pull request
# until the first candidate of a later version lands. Only check_resting_version reads it.
RELEASE_MODE = "candidate"
# ASCII digits with no leading zero, matched whole: `\d` takes any Unicode digit, and `$` also
# matches before a trailing newline.
_NUMBER = r"(?:0|[1-9][0-9]*)"
_VERSION = re.compile(
    rf"(?P<core>({_NUMBER})\.({_NUMBER})\.({_NUMBER}))(?:-rc\.(?P<n>[1-9][0-9]*))?"
)
_RELEASE_AS = re.compile(r"^\s*Release-As:\s*\S+", re.IGNORECASE | re.MULTILINE)


def _core(match: re.Match[str]) -> tuple[int, int, int]:
    return (int(match[2]), int(match[3]), int(match[4]))


def _version(manifest: object, which: str) -> tuple[re.Match[str] | None, list[str]]:
    """The parsed root version of `manifest`, or the reason it has none."""
    if not isinstance(manifest, dict) or ROOT_PACKAGE not in manifest:
        return None, [f"the {which} manifest has no root entry"]
    value = manifest[ROOT_PACKAGE]
    match = _VERSION.fullmatch(value) if isinstance(value, str) else None
    if match is None:
        return None, [f"the {which} manifest's root version is not X.Y.Z or X.Y.Z-rc.N"]
    return match, []


def is_next_version(base: re.Match[str], head: re.Match[str]) -> bool:
    """Whether a release PR may move the root version from `base` to `head`."""
    if base["n"] is not None:
        # An active candidate series: the next candidate, or the stable release of it.
        same_core = head["core"] == base["core"]
        return same_core and (head["n"] is None or int(head["n"]) == int(base["n"]) + 1)
    # A stable base: only the first candidate of a later version starts the next cycle.
    return head["n"] == "1" and _core(head) > _core(base)


def check_release_version(base: object, head: object) -> list[str]:
    base_version, base_errors = _version(base, "base")
    head_version, head_errors = _version(head, "head")
    if base_version is None or head_version is None:
        return base_errors + head_errors
    if head_version[0] == base_version[0] or is_next_version(base_version, head_version):
        return []
    return [
        f"the root release version is {head_version[0]}; it does not follow "
        f"{base_version[0]}. After X.Y.Z-rc.N it must be X.Y.Z-rc.N+1 or X.Y.Z; after a "
        "stable X.Y.Z, the first candidate of a later version. A Release-As footer on a "
        "commit that also touches a root path retargets it."
    ]


def check_resting_version(head: object, mode: str) -> list[str]:
    """Outside a release PR, the root entry holds the resting version of release ``mode``.

    In candidate mode that is the last candidate, `X.Y.Z-rc.N`: the prerelease strategy bumps
    it to X.Y.Z-rc.N+1, and a stable version at rest would restart the count at rc.1 and reuse
    a published PyPI version. In stable mode it is `X.Y.Z`, or the last candidate until the
    stable release PR merges. A release PR moves the version on purpose, so
    check_release_version judges it instead.
    """
    if mode not in RELEASE_MODES:
        raise ValueError(f"unknown release mode {mode!r}; expected one of {RELEASE_MODES}")
    version, errors = _version(head, "head")
    if version is None:
        return errors
    if mode == "candidate" and version["n"] is None:
        return [
            f"the root release version is {version[0]}, not a candidate; in candidate mode the "
            "manifest holds the last X.Y.Z-rc.N outside a release PR, so the next release PR "
            "bumps N"
        ]
    return []


def package_of(path: str, packages: list[str]) -> str:
    best = ROOT_PACKAGE
    for package in packages:
        if package == ROOT_PACKAGE:
            continue
        if path == package or path.startswith(package + "/"):
            if len(package) > len(best) or best == ROOT_PACKAGE:
                best = package
    return best


def check_release_as(body: str, files: list[str], packages: list[str]) -> list[str]:
    if not _RELEASE_AS.search(body):
        return []
    touched = sorted({package_of(path, packages) for path in files})
    if len(touched) <= 1:
        return []
    return [
        "the body carries Release-As but the changed paths cover "
        f"{len(touched)} packages ({', '.join(json.dumps(p) for p in touched)}); split the "
        "PR so a Release-As targets one package"
    ]


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n\n")[0])
    parser.add_argument("--base-manifest", type=Path, required=True)
    parser.add_argument("--head-manifest", type=Path, required=True)
    parser.add_argument("--config", type=Path, required=True)
    parser.add_argument("--head-ref", required=True)
    parser.add_argument("--body-file", type=Path, required=True)
    parser.add_argument("--files-file", type=Path, required=True)
    args = parser.parse_args(argv)

    errors: list[str] = []
    head = json.loads(args.head_manifest.read_text(encoding="utf-8"))
    if args.head_ref.startswith(RELEASE_BRANCH):
        errors += check_release_version(
            json.loads(args.base_manifest.read_text(encoding="utf-8")), head
        )
    else:
        errors += check_resting_version(head, RELEASE_MODE)
    packages = [
        p
        for p in json.loads(args.config.read_text(encoding="utf-8"))["packages"]
        if isinstance(p, str)
    ]
    files = [p for p in args.files_file.read_text(encoding="utf-8").split("\0") if p]
    errors += check_release_as(args.body_file.read_text(encoding="utf-8"), files, packages)
    for error in errors:
        print(f"error: {error}", file=sys.stderr)
    return 1 if errors else 0


if __name__ == "__main__":
    raise SystemExit(main())
