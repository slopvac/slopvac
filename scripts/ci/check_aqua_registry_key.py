#!/usr/bin/env python3
"""Fail when the aqua registry cache key names another version than the pinned pinact-action.

pinact-action bootstraps aqua from its own aqua/aqua.yaml, whose `standard` registry `ref`
decides which registry directory aqua fetches. The cache key in test.yml and in
aqua-registry-cache.yml, and the directory the writer checks, name that version by hand. A
pinact bump that moves the ref leaves the old key in place: the writer then hits the old key,
skips its probe and never saves the new registry. This check reads the ref at the pinned SHA and
compares it whole with the version in each key and in the directory probe.

Usage: check_aqua_registry_key.py   (run from the repository root; it reads one URL, no retry)
"""

from __future__ import annotations

import re
import sys
import urllib.request
from pathlib import Path

import yaml

WRITER = ".github/workflows/aqua-registry-cache.yml"
KEY_FILES = (".github/workflows/test.yml", WRITER)
PIN = re.compile(r"^suzuki-shunsuke/pinact-action@([0-9a-f]{40})$")
KEY_PREFIX = "aqua-registry-${{ runner.os }}-"
PROBE_DIR = "/aquaproj/aqua-registry/"


def registry_ref(aqua_yaml: str) -> str | None:
    """The ref of the `standard` registry in an aqua.yaml, or None when it names none."""
    registries = (yaml.safe_load(aqua_yaml) or {}).get("registries") or []
    for registry in registries:
        if registry.get("type") == "standard" and registry.get("ref") is not None:
            return str(registry["ref"])
    return None


def registry_fields(workflow: dict) -> list[tuple[str, str]]:
    """Each (place, version) where a parsed workflow names the registry version: the key of an
    aqua registry cache step, and the directory a `run` step probes."""
    found = []
    for job_name, job in (workflow.get("jobs") or {}).items():
        for step in job.get("steps") or []:
            place = f"{job_name} / {step.get('name', step.get('uses', '?'))}"
            key = (step.get("with") or {}).get("key", "")
            if key.startswith(KEY_PREFIX):
                found.append((f"{place}: key", key.removeprefix(KEY_PREFIX)))
            run = step.get("run", "")
            if PROBE_DIR in run:
                found.append((f"{place}: run", run.partition(PROBE_DIR)[2].split()[0]))
    return found


def problems(pinned: str | None, fields: dict[str, list[tuple[str, str]]]) -> list[str]:
    """Each field that does not name the pinned registry ref exactly, by file."""
    if pinned is None:
        return ["the pinned pinact-action's aqua.yaml names no standard registry ref"]
    found = []
    for name, named in fields.items():
        if not named:
            found.append(f"{name} names no registry version")
        found += [
            f"{name}: {place} names {version}, the pinned action reads {pinned}"
            for place, version in named
            if version != pinned
        ]
    return found


def pinact_sha(writer: dict) -> str | None:
    for job in (writer.get("jobs") or {}).values():
        for step in job.get("steps") or []:
            pin = PIN.match(step.get("uses", ""))
            if pin:
                return pin.group(1)
    return None


def main() -> int:
    workflows = {name: yaml.safe_load(Path(name).read_text()) for name in KEY_FILES}
    sha = pinact_sha(workflows[WRITER])
    if sha is None:
        print(f"{WRITER} has no SHA-pinned pinact-action", file=sys.stderr)
        return 1
    url = f"https://raw.githubusercontent.com/suzuki-shunsuke/pinact-action/{sha}/aqua/aqua.yaml"
    with urllib.request.urlopen(url, timeout=30) as response:
        pinned = registry_ref(response.read().decode())
    found = problems(pinned, {name: registry_fields(w) for name, w in workflows.items()})
    for line in found:
        print(line, file=sys.stderr)
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
