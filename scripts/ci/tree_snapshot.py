#!/usr/bin/env python3
"""Record a file tree, then compare two records: the run-level check of the cli-args job.

The `cli_args` proptest (docs/design/0003-release-validation.md, part 3) checks a sentinel
tree around each case. The `cli-args` job of rust-fuzz.yml also records the checkout and the
runner's home directory before and after the whole run, with this script, and fails on any
added, removed or changed entry.

Each entry is recorded by its path relative to the root: its kind, size, permission bits,
the SHA-256 of a regular file's bytes and the target of a symlink. Links are never
followed, and only regular files are opened, so a FIFO cannot block the walk. A FIFO, a
socket and a device are recorded by their kind. An entry the walk cannot read is recorded
with its error, and any such entry in either record makes `compare` fail, naming it with
"coverage incomplete": a change there could not be seen.

Usage: tree_snapshot.py snapshot OUT ROOT [--exclude PATTERN]...
       tree_snapshot.py compare BEFORE AFTER

An excluded PATTERN is a path relative to ROOT, such as `work` or `runners/*/_diag`. Each
`/`-separated part is matched against one part of an entry's path with `fnmatch`, so `*`
never crosses a `/`. A matching entry and everything under it are left out.
`compare` exits 0 when the records match and every entry was read, 1 with one `::error::`
line for each difference, and 2 when a record cannot be read or covers an unreadable entry
and nothing else differs.
"""

from __future__ import annotations

import argparse
import fnmatch
import hashlib
import json
import os
import stat
import sys
from pathlib import Path

CHUNK = 1 << 20
FIELDS = ("kind", "size", "mode", "sha256", "link", "error")


KINDS = (
    (stat.S_ISLNK, "symlink"),
    (stat.S_ISDIR, "dir"),
    (stat.S_ISREG, "file"),
    (stat.S_ISFIFO, "fifo"),
    (stat.S_ISSOCK, "socket"),
    (stat.S_ISCHR, "char-device"),
    (stat.S_ISBLK, "block-device"),
)


def kind_of(mode: int) -> str:
    return next((name for test, name in KINDS if test(mode)), "other")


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


def excluded(rel: str, patterns: list[list[str]]) -> bool:
    """Whether the root-relative `rel` matches a pattern, one path part at a time."""
    parts = rel.split("/")
    return any(
        len(pattern) == len(parts)
        and all(fnmatch.fnmatchcase(part, p) for part, p in zip(parts, pattern))
        for pattern in patterns
    )


def snapshot(root: Path, exclude: list[str]) -> dict[str, dict[str, object]]:
    """Record every entry under `root`, the root itself under ".", in path order."""
    patterns = [Path(e).as_posix().strip("/").split("/") for e in exclude]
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
            if not excluded(child, patterns):
                walk(child)

    walk(".")
    return entries


def unreadable(before: dict[str, dict], after: dict[str, dict]) -> list[str]:
    """Every entry that either record could not read, in path order."""
    gaps = []
    for side, entries in (("before", before), ("after", after)):
        for path in sorted(entries):
            record = entries[path]
            if record.get("kind") == "unreadable" or "error" in record:
                gaps.append(
                    f"coverage incomplete: {path} could not be read {side} the run"
                    f" ({record.get('error', 'unreadable')})"
                )
    return gaps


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
    gaps = unreadable(before, after)
    for line in changes + gaps:
        print(f"::error::tree_snapshot: {line}", file=sys.stderr)
    # A coverage gap outranks a change: the run is incomplete either way, and the
    # log above has named every change.
    if gaps:
        return 2
    if changes:
        return 1
    print(f"No entry changed ({len(after)} entries).")
    return 0


if __name__ == "__main__":
    sys.exit(main())
