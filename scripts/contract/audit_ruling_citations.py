"""Audit the rulings that the reasons of deltas.toml cite against a base revision.

A ruling approves the derived deltas a change moves. This script compares the derived
deltas of ``--base`` (default ``origin/main``) with the working tree by transition: where a
delta applies, the values it moves to and the values it moves away from (its baseline,
read from each revision's own goldens). It prints three kinds of row:

- ``unchanged``: a delta with the same transition as on the base whose reason cites a
  ruling the base reason lacks; nothing moved, so the new ruling is credited falsely.
- ``uncited``: a delta with a transition that the base lacks whose reason cites no ruling
  by date (``golden.RULING_PATTERN``), such as one ``derive`` rewrote with its default reason.
- ``mixed``: a delta whose reason contains ``--cite`` (default ``rule 134``) and names the
  values that citation moves in backticks, when that list is not exactly the values whose
  transition differs from the base.

It needs the base in the local repository (``git fetch origin main``), so it runs by
hand and is not part of the contract tests; it exits 1 when it prints a row.
"""

from __future__ import annotations

import argparse
import importlib.util
import io
import re
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location("golden", ROOT / "scripts" / "contract" / "golden.py")
assert _spec is not None and _spec.loader is not None
golden = importlib.util.module_from_spec(_spec)
sys.modules["golden"] = golden
_spec.loader.exec_module(golden)

NAMED_PATH = re.compile(r"`((?:document|run)\.[^`]+|exit_code)`")


def leaves(value: object, path: str = "") -> dict[str, object]:
    """``value`` flattened to dotted paths; a ``clear`` list reads as cleared keys."""
    if isinstance(value, dict):
        out: dict[str, object] = {}
        for k, v in value.items():
            if k == "clear" and isinstance(v, list):
                v = dict.fromkeys(v, "<cleared>")
            out |= leaves(v, f"{path}.{k}" if path else k)
        return out
    return {path: golden.unsigned_zero(value)}


def group_of(path: str) -> str:
    """The value a reason names for leaf ``path``: a category row or a top-level key."""
    parts = [p for p in path.split(".") if p != "clear"]
    if parts[0] == "exit_code":
        return "exit_code"
    if parts[0] == "run":
        parts = parts[1:]
        if parts[0] == "exit_code":
            return "run.exit_code"
        depth = 3 if parts[1:2] == ["categories"] else 2
        return "run." + ".".join(parts[:depth])
    depth = 3 if parts[1:2] == ["categories"] else 2
    return ".".join(parts[:depth])


def transitions(text: str) -> dict[tuple, tuple[dict, dict[str, tuple]]]:
    """Each derived delta of deltas.toml ``text`` by where it applies, with its leaf
    transitions ``path -> (moves to, moves from)``, against the goldens under ``GOLDEN``."""
    out = {}
    for d, moved in golden.baseline_values(text)[1]:
        where = (d["input"], d["profile"], d["kind"], d.get("run", {}).get("group"))
        body = {k: d[k] for k in ("document", "exit_code") if k in d}
        if "run" in d:
            body = {"run": {k: v for k, v in d["run"].items() if k != "group"}}
            moved = {"run": moved}
        to, start = leaves(body), leaves(moved)
        out[where] = (d, {p: (v, start.get(p)) for p, v in to.items()})
    return out


def base_text(base: str) -> str:
    path = golden.DELTAS_TOML.relative_to(ROOT).as_posix()
    return subprocess.run(
        ["git", "show", f"{base}:{path}"], cwd=ROOT, capture_output=True, text=True, check=True
    ).stdout


def base_transitions(base: str) -> dict:
    """``transitions`` of the base deltas, each baseline read from the base goldens."""
    text = base_text(base)
    with tempfile.TemporaryDirectory() as tree:
        archive = subprocess.run(
            ["git", "archive", base, golden.GOLDEN.relative_to(ROOT).as_posix()],
            cwd=ROOT,
            capture_output=True,
            check=True,
        )
        with tarfile.open(fileobj=io.BytesIO(archive.stdout)) as tar:
            tar.extractall(tree, filter="data")
        saved = golden.GOLDEN
        golden.GOLDEN = Path(tree) / golden.GOLDEN.relative_to(ROOT)
        try:
            return transitions(text)
        finally:
            golden.GOLDEN = saved


def row(where: tuple, d: dict, moves: dict, old: tuple, cite: str) -> str | None:
    """The row of one head delta against ``old``, its base delta and transitions, or None."""
    old_d, old_moves = old
    reason = d.get("reason", "")
    rulings = set(golden.RULING_PATTERN.findall(reason))
    old_rulings = set(golden.RULING_PATTERN.findall(old_d.get("reason", ""))) if old_d else set()
    if old_d is not None and moves == old_moves and rulings - old_rulings:
        return f"unchanged {where}: gains {sorted(rulings - old_rulings)}"
    if moves != old_moves and not rulings:
        return f"uncited {where}: moves {sorted(set(map(group_of, moves)))}"
    if cite not in reason:
        return None
    changed = {group_of(p) for p, t in moves.items() if old_moves.get(p) != t}
    changed |= {group_of(p) for p in old_moves if p not in moves}
    named = set(NAMED_PATH.findall(reason))
    if old_d is not None and not changed:
        # An inherited citation claims nothing new.
        if cite in old_d.get("reason", ""):
            return None
        return f"unchanged {where}: cites {cite!r} and moves nothing"
    if named and named != changed:
        return f"mixed {where}: names {sorted(named)}, moves {sorted(changed)}"
    if not named and old_d is not None and set(map(group_of, moves)) != changed:
        return f"mixed {where}: names no value, moves only {sorted(changed)}"
    return None


def audit(base: dict, head: dict, cite: str) -> list[str]:
    rows = (row(where, d, moves, base.get(where, (None, {})), cite) for where, (d, moves) in head.items())
    return [r for r in rows if r is not None]


def main() -> int:
    parser = argparse.ArgumentParser(description="Audit the rulings that delta reasons cite against a base revision.")
    parser.add_argument("--base", default="origin/main")
    parser.add_argument("--cite", default="rule 134")
    args = parser.parse_args()
    try:
        head = transitions(golden.DELTAS_TOML.read_text(encoding="utf-8"))
    except ValueError as error:
        print(error, file=sys.stderr)
        return 1
    rows = audit(base_transitions(args.base), head, args.cite)
    cited = sum(args.cite in d.get("reason", "") for d, _ in head.values())
    for row in rows:
        print(row)
    print(f"{len(head)} derived deltas, {cited} cite {args.cite!r}, {len(rows)} rows")
    return 1 if rows else 0


if __name__ == "__main__":
    sys.exit(main())
