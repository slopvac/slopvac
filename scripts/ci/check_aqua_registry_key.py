#!/usr/bin/env python3
"""Fail when the aqua registry cache key names another version than the pinned pinact-action.

pinact-action bootstraps aqua from its own aqua/aqua.yaml, whose `standard` registry `ref`
decides which registry directory aqua fetches. The cache key in test.yml and in
aqua-registry-cache.yml, and the directory the writer checks, name that version by hand. A
pinact bump that moves the ref leaves the old key in place: the writer then hits the old key,
skips its probe and never saves the new registry. This check reads the ref at the pinned SHA and
compares it with every version the workflows name.

Usage: check_aqua_registry_key.py   (run from the repository root; it reads one URL, no retry)
"""

from __future__ import annotations

import re
import sys
import urllib.request
from pathlib import Path

WRITER = ".github/workflows/aqua-registry-cache.yml"
KEY_FILES = (".github/workflows/test.yml", WRITER)
PIN = re.compile(r"suzuki-shunsuke/pinact-action@([0-9a-f]{40})")
KEY = re.compile(r"aqua-registry-\$\{\{ runner\.os \}\}-(v[0-9][\w.]*)")
DIR = re.compile(r"/aquaproj/aqua-registry/(v[0-9][\w.]*)")
REF = re.compile(r"^\s*ref:\s*(v[0-9][\w.]*)", re.MULTILINE)


def registry_ref(aqua_yaml: str) -> str | None:
    """The ref of the `standard` registry in an aqua.yaml, or None when it names none."""
    block = aqua_yaml.partition("type: standard")[2]
    found = REF.search(block)
    return found.group(1) if found else None


def named_versions(files: dict[str, str]) -> dict[str, set[str]]:
    """Each registry version that the workflow files name, by the file that names it."""
    return {
        name: set(KEY.findall(text)) | set(DIR.findall(text)) for name, text in files.items()
    }


def problems(pinned: str | None, named: dict[str, set[str]]) -> list[str]:
    """What is wrong when the workflows do not name exactly the pinned registry ref."""
    if pinned is None:
        return ["the pinned pinact-action's aqua.yaml names no standard registry ref"]
    found = [f"{name} names no registry version" for name, v in named.items() if not v]
    found += [
        f"{name} names {sorted(v)}, the pinned action reads {pinned}"
        for name, v in named.items()
        if v and v != {pinned}
    ]
    return found


def main() -> int:
    files = {name: Path(name).read_text() for name in KEY_FILES}
    pin = PIN.search(files[WRITER])
    if pin is None:
        print(f"{WRITER} has no SHA-pinned pinact-action", file=sys.stderr)
        return 1
    url = (
        "https://raw.githubusercontent.com/suzuki-shunsuke/pinact-action/"
        f"{pin.group(1)}/aqua/aqua.yaml"
    )
    with urllib.request.urlopen(url, timeout=30) as response:
        pinned = registry_ref(response.read().decode())
    found = problems(pinned, named_versions(files))
    for line in found:
        print(line, file=sys.stderr)
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
