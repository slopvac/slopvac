#!/usr/bin/env python3
"""Scratch profiling helper (scratch/perf-profile only, never lands).

peak: run a command N times, poll /proc/<pid>/smaps_rollup and keep the
snapshot with the highest Rss; at each new high also read /proc/<pid>/smaps and
group Rss by mapping. Prints JSON.

fold: read `perf script` output on stdin and write folded stacks
(`frame;frame;... count`, root first) on stdout.
"""

from __future__ import annotations

import collections
import json
import re
import subprocess
import sys


def read(path: str) -> str | None:
    try:
        with open(path, encoding="utf-8") as handle:
            return handle.read()
    except OSError:
        return None


def rollup_fields(text: str) -> dict[str, int]:
    fields: dict[str, int] = {}
    for line in text.splitlines():
        match = re.match(r"(\w+):\s+(\d+) kB", line)
        if match:
            fields[match.group(1)] = int(match.group(2))
    return fields


def smaps_groups(text: str) -> dict[str, dict[str, int]]:
    groups: dict[str, collections.Counter[str]] = collections.defaultdict(collections.Counter)
    current = "?"
    for line in text.splitlines():
        head = re.match(r"^[0-9a-f]+-[0-9a-f]+ (\S+) \S+ \S+ \S+\s*(.*)$", line)
        if head:
            perms, path = head.groups()
            name = path.strip() or "[anon]"
            current = f"{name} {perms}"
            continue
        match = re.match(r"(\w+):\s+(\d+) kB", line)
        if match and match.group(1) in (
            "Rss",
            "Private_Dirty",
            "Private_Clean",
            "Shared_Clean",
            "Anonymous",
        ):
            groups[current][match.group(1)] += int(match.group(2))
    return {k: dict(v) for k, v in groups.items() if v.get("Rss", 0) > 0}


def peak(runs: int, command: list[str]) -> None:
    best: dict[str, object] = {"Rss": 0}
    for _ in range(runs):
        proc = subprocess.Popen(command, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        base = f"/proc/{proc.pid}"
        while proc.poll() is None:
            text = read(f"{base}/smaps_rollup")
            if not text:
                continue
            fields = rollup_fields(text)
            rss = fields.get("Rss", 0)
            if rss > int(best["Rss"]):  # type: ignore[arg-type]
                smaps = read(f"{base}/smaps") or ""
                groups = smaps_groups(smaps)
                if groups:
                    best = {"Rss": rss, "rollup": fields, "mappings": groups}
    json.dump(best, sys.stdout, indent=2)
    sys.stdout.write("\n")


def fold() -> None:
    counts: collections.Counter[str] = collections.Counter()
    frames: list[str] = []
    for line in sys.stdin:
        line = line.rstrip("\n")
        if not line.strip():
            if frames:
                counts[";".join(reversed(frames))] += 1
            frames = []
            continue
        if not line.startswith((" ", "\t")):
            frames = []
            continue
        parts = line.strip().split(" ", 1)
        sym = parts[1] if len(parts) > 1 else parts[0]
        sym = re.sub(r"\+0x[0-9a-f]+", "", sym)
        sym = sym.replace(";", ",")
        frames.append(sym)
    if frames:
        counts[";".join(reversed(frames))] += 1
    for stack, count in counts.most_common():
        sys.stdout.write(f"{stack} {count}\n")


def main() -> None:
    if sys.argv[1] == "peak":
        peak(int(sys.argv[2]), sys.argv[3:])
    elif sys.argv[1] == "fold":
        fold()
    else:
        sys.exit("usage: profile_helper.py peak N CMD... | fold < perf-script")


if __name__ == "__main__":
    main()
