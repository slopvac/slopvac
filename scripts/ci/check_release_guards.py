#!/usr/bin/env python3
"""Two guards on pull requests that steer a release version.

The rc.13 cut went wrong when a plugin commit with a `Release-As: 0.1.1` footer also
touched a root path, and release-please retargeted the root release PR to 0.1.1.

* Release PR (head branch `release-please--...`): the root entry of
  `.release-please-manifest.json` must be the next candidate of the base entry. A base of
  `X.Y.Z-rc.N` allows `X.Y.Z-rc.N+1`, or the stable `X.Y.Z`; no other version passes.
* Any PR whose body has a `Release-As:` line: the changed paths must fall in one package of
  `release-please-config.json`. A path outside every package belongs to the root package.

Exit 0 passes (or the PR is out of scope), 1 fails. Inputs are files, so the checks run
offline: --base-manifest, --head-manifest, --config, --head-ref, --body-file, --files-file
(one changed path per line).
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

ROOT_PACKAGE = "."
RELEASE_BRANCH = "release-please--"
_RC = re.compile(r"^(?P<core>\d+\.\d+\.\d+)-rc\.(?P<n>\d+)$")
_RELEASE_AS = re.compile(r"^\s*Release-As:\s*\S+", re.IGNORECASE | re.MULTILINE)


def next_candidates(base: str) -> set[str]:
    """Versions a release PR may propose after `base`."""
    match = _RC.match(base)
    if match is None:
        return set()
    return {f"{match['core']}-rc.{int(match['n']) + 1}", match["core"]}


def check_release_version(base: dict[str, str], head: dict[str, str]) -> list[str]:
    base_version, head_version = base.get(ROOT_PACKAGE), head.get(ROOT_PACKAGE)
    if base_version is None or head_version is None:
        return ["the manifest has no root entry"]
    if head_version == base_version:
        return []
    allowed = next_candidates(base_version)
    if head_version in allowed:
        return []
    want = " or ".join(sorted(allowed)) or "a prerelease of the same version"
    return [
        f"the root release version is {head_version}; after {base_version} it must be {want}. "
        "A Release-As footer on a commit that also touches a root path retargets it."
    ]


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
        f"{len(touched)} packages ({', '.join(touched)}); split the PR so a "
        "Release-As targets one package"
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
    if args.head_ref.startswith(RELEASE_BRANCH):
        errors += check_release_version(
            json.loads(args.base_manifest.read_text(encoding="utf-8")),
            json.loads(args.head_manifest.read_text(encoding="utf-8")),
        )
    packages = list(json.loads(args.config.read_text(encoding="utf-8"))["packages"])
    files = [line for line in args.files_file.read_text(encoding="utf-8").splitlines() if line]
    errors += check_release_as(args.body_file.read_text(encoding="utf-8"), files, packages)
    for error in errors:
        print(f"error: {error}", file=sys.stderr)
    return 1 if errors else 0


if __name__ == "__main__":
    raise SystemExit(main())
