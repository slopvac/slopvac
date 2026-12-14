#!/usr/bin/env python3
"""Record a file tree, then compare two records: the run-level check of the cli-args job.

The `cli_args` proptest (docs/design/0003-release-validation.md, part 3) checks a sentinel
tree around each case. The `cli-args` job of rust-fuzz.yml also records the checkout and the
runner's home directory before and after the whole run, with this script, and fails on any
added, removed or changed entry.

Each entry is recorded by its path relative to the root: its kind, size, permission bits,
the SHA-256 of a regular file's bytes and the target of a symlink. Links are never
followed, and only regular files are opened, so a FIFO cannot block the walk. An entry the
walk cannot read is recorded with its error, which is stable between two runs.

Usage: tree_snapshot.py snapshot OUT ROOT [--exclude PATH]...
       tree_snapshot.py compare BEFORE AFTER

An excluded PATH is relative to ROOT; the entry and everything under it are left out.
`compare` exits 0 when the records match, 1 with one `::error::` line for each difference,
and 2 when a record cannot be read.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import stat
import sys
from pathlib import Path

CHUNK = 1 << 20
FIELDS = ("kind", "size", "mode", "sha256", "link", "error")


def kind_of(mode: int) -> str:
    if stat.S_ISLNK(mode):
        return "symlink"
    if stat.S_ISDIR(mode):
        return "dir"
    if stat.S_ISREG(mode):
        return "file"
    return "other"


def digest(path: Path) -> str:
    sha = hashlib.sha256()
    with path.open("rb") as f:
        while block := f.read(CHUNK):
            sha.update(block)
    return sha.hexdigest()


def entry(path: Path) -> dict[str, object]:
    """Record one entry without following a symlink."""
    try:
        st = path.lstat()
    except OSError as err:
        return {"kind": "unreadable", "error": err.strerror or str(err)}
    kind = kind_of(st.st_mode)
    record: dict[str, object] = {
        "kind": kind,
        "size": 0 if kind == "dir" else st.st_size,
        "mode": stat.S_IMODE(st.st_mode),
    }
    try:
        if kind == "file":
            record["sha256"] = digest(path)
        elif kind == "symlink":
            record["link"] = os.readlink(path)
    except OSError as err:
        record["error"] = err.strerror or str(err)
    return record


def snapshot(root: Path, exclude: list[str]) -> dict[str, dict[str, object]]:
    """Record every entry under `root`, the root itself under ".", in path order."""
    skipped = {Path(e).as_posix().strip("/") for e in exclude}
    entries: dict[str, dict[str, object]] = {}

    def walk(rel: str) -> None:
        path = root / rel if rel != "." else root
        record = entry(path)
        entries[rel] = record
        if record["kind"] != "dir":
            return
        try:
            names = sorted(os.listdir(path))
        except OSError as err:
            record["error"] = err.strerror or str(err)
            return
        for name in names:
            child = name if rel == "." else f"{rel}/{name}"
            if child not in skipped:
                walk(child)

    walk(".")
    return entries


def compare(before: dict[str, dict], after: dict[str, dict]) -> list[str]:
    """Every difference from `before` to `after`, in path order."""
    changes = []
    for path in sorted(before.keys() | after.keys()):
        old, new = before.get(path), after.get(path)
        if new is None:
            changes.append(f"removed {path}")
        elif old is None:
            changes.append(f"added {path}")
        else:
            fields = [f for f in FIELDS if old.get(f) != new.get(f)]
            if fields:
                changes.append(f"changed {path} ({', '.join(fields)})")
    return changes


def load(path: Path) -> dict:
    document = json.loads(path.read_text(encoding="utf-8"))
    return document["entries"]


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Record or compare a file tree.")
    commands = parser.add_subparsers(dest="command", required=True)
    take = commands.add_parser("snapshot", help="record ROOT into OUT")
    take.add_argument("out", type=Path)
    take.add_argument("root", type=Path)
    take.add_argument("--exclude", action="append", default=[])
    diff = commands.add_parser("compare", help="compare two records")
    diff.add_argument("before", type=Path)
    diff.add_argument("after", type=Path)
    args = parser.parse_args(argv)

    if args.command == "snapshot":
        if not args.root.is_dir():
            print(
                f"::error::tree_snapshot: {args.root} is not a directory", file=sys.stderr
            )
            return 2
        entries = snapshot(args.root, args.exclude)
        document = {"root": str(args.root), "exclude": args.exclude, "entries": entries}
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(
            json.dumps(document, indent=1, sort_keys=True), encoding="utf-8"
        )
        print(f"Recorded {len(entries)} entries under {args.root}.")
        return 0

    try:
        before, after = load(args.before), load(args.after)
    except (OSError, ValueError, KeyError) as err:
        print(f"::error::tree_snapshot: cannot read a record: {err}", file=sys.stderr)
        return 2
    changes = compare(before, after)
    for change in changes:
        print(f"::error::tree_snapshot: {change}", file=sys.stderr)
    if changes:
        return 1
    print(f"No entry changed ({len(after)} entries).")
    return 0


if __name__ == "__main__":
    sys.exit(main())
