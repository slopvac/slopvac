"""Complexity ratchet: no function may exceed a cognitive complexity of 15 unless the baseline lists it.

`complexity-baseline.json` records every function above the limit with its score. The
check fails for a function that is not listed or that scores higher than its entry; the
baseline may only shrink. Scores come from the standard tools, pinned here:

- Python: complexipy (cognitive complexity).
- Rust, TypeScript, JavaScript and Go: lizard's cognitive extension.

    python scripts/complexity_baseline.py check     # fails when the baseline would grow
    python scripts/complexity_baseline.py update    # rewrites it, refusing any growth
    python scripts/complexity_baseline.py init      # first write, or a deliberate reset

Needs `uvx` on PATH. `packages/slopvac-lint` is the frozen 2.x reference (hash-pinned by the
golden contract) and stays in the baseline as it is.
"""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
from pathlib import Path

LIMIT = 15
COMPLEXIPY = "complexipy==9.0.0"
LIZARD = "lizard==1.26.2"
ROOT = Path(__file__).resolve().parent.parent
BASELINE = ROOT / "complexity-baseline.json"
PYTHON_PATHS = ["packages", "tests", "scripts", "evals"]
OTHER_PATHS = ["crates", "packages/slopvac-plugin-ts", "examples", "tests/golden"]
OTHER_EXCLUDES = ["*/fixtures/*", "*/target/*", "*/node_modules/*", "*/.build/*"]
OTHER_LANGUAGES = ["rust", "typescript", "javascript", "go"]


def python_scores() -> dict[str, int]:
    with tempfile.TemporaryDirectory() as out:
        target = Path(out) / "results.json"
        subprocess.run(
            [
                "uvx", COMPLEXIPY, *PYTHON_PATHS,
                "--max-complexity-allowed", str(LIMIT),
                "--output-format", "json", "--output", str(target),
            ],
            cwd=ROOT, check=False, capture_output=True,
        )  # fmt: skip
        rows = json.loads(target.read_text("utf-8"))
    return _worst(
        (f"{row['path']}::{row['function_name']}", row["complexity"])
        for row in rows
        if row["complexity"] > LIMIT
    )


def other_scores() -> dict[str, int]:
    """Run this file under uvx with lizard installed and read its JSON."""
    proc = subprocess.run(
        ["uvx", "--from", LIZARD, "python", str(Path(__file__).resolve()), "--lizard"],
        cwd=ROOT, check=True, capture_output=True, text=True,
    )  # fmt: skip
    return json.loads(proc.stdout)


def lizard_scores() -> dict[str, int]:
    import fnmatch

    import lizard  # pyright: ignore[reportMissingImports]  (only present under uvx --from lizard)

    files = [
        f
        for f in lizard.get_all_source_files(OTHER_PATHS, OTHER_EXCLUDES, OTHER_LANGUAGES)
        if not any(fnmatch.fnmatch(f, pat) for pat in OTHER_EXCLUDES)
    ]
    extensions = lizard.get_extensions(["cognitive"])
    analyzer = lizard.FileAnalyzer(extensions)
    rows: list[tuple[str, int]] = []
    for path in files:
        source = Path(path).read_text("utf-8", errors="replace")
        for fn in analyzer.analyze_source_code(path, source).function_list:
            if fn.cognitive_complexity > LIMIT:
                rows.append(
                    (f"{Path(path).as_posix()}::{fn.name}", fn.cognitive_complexity)
                )
    return _worst(rows)


def _worst(rows) -> dict[str, int]:
    scores: dict[str, int] = {}
    for key, score in rows:
        scores[key] = max(score, scores.get(key, 0))
    return dict(sorted(scores.items()))


def current() -> dict[str, dict[str, int]]:
    return {"python": python_scores(), "other": other_scores()}


def growth(now: dict[str, dict[str, int]], base: dict[str, dict[str, int]]) -> list[str]:
    problems = []
    for lang, found in now.items():
        listed = base.get(lang, {})
        for key, score in found.items():
            if key not in listed:
                problems.append(f"new function above {LIMIT}: {key} scores {score}")
            elif score > listed[key]:
                problems.append(f"{key} grew from {listed[key]} to {score}")
    return problems


def write(now: dict[str, dict[str, int]]) -> None:
    doc = {"limit": LIMIT, "tools": {"python": COMPLEXIPY, "other": LIZARD}, **now}
    BASELINE.write_text(json.dumps(doc, indent=2) + "\n", "utf-8")


def main(argv: list[str]) -> int:
    if argv[1:] == ["--lizard"]:
        print(json.dumps(lizard_scores()))
        return 0
    mode = argv[1] if len(argv) == 2 else ""
    if mode not in {"check", "update", "init"}:
        print(__doc__, file=sys.stderr)
        return 2
    now = current()
    if mode == "init":
        write(now)
        return 0
    base = json.loads(BASELINE.read_text("utf-8"))
    problems = growth(now, base)
    if problems:
        print("\n".join(problems), file=sys.stderr)
        print("Simplify the function; the baseline may only shrink.", file=sys.stderr)
        return 1
    if mode == "update":
        write(now)
    elif now != {k: base[k] for k in now}:
        print("the baseline lists functions that are now fine; run `update` to shrink it")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
