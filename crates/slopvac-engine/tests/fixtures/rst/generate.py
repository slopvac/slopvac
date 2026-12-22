#!/usr/bin/env python3
"""Regenerate the driver output for each fixture `*.rst.in`.

The sources end in `.in` so that tools which lint `*.rst` as prose (the 2.x action selects
changed files by suffix) do not pick them up.

The Rust tests feed this JSON to the position mapper through a fake interpreter, so the
mapping runs on real docutils output without docutils on the test machine.

    uv run --with docutils==0.23.2 python generate.py

`generate.py --compat` checks the supported floor instead: under any docutils (CI uses 0.21.2,
from `requirements-docutils-floor.pip`) it runs the driver on each source and fails when the
output differs from the committed JSON, which docutils 0.23.2 recorded. It writes nothing.

`just generated` runs it and fails on a git difference. It owns every `*.json` here: one whose
`*.rst.in` source is gone is deleted, so the removal shows up in git.

The program is `src/rst/driver.py`, the file the adapter embeds, run the way the adapter
runs it: `python -E -B -X utf8 -c <driver>`.
"""

from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
DRIVER = HERE.parents[2] / "src" / "rst" / "driver.py"
DOCUTILS_VERSION = "0.23.2"


def convert(source: Path, compat: bool = False) -> str:
    done = subprocess.run(
        [
            sys.executable,
            "-E",
            "-B",
            "-X",
            "utf8",
            "-c",
            DRIVER.read_text(encoding="utf-8"),
        ],
        input=source.read_bytes(),
        capture_output=True,
        check=True,
    )
    result = json.loads(done.stdout.decode("utf-8"))
    if compat:
        result["docutils"] = DOCUTILS_VERSION
    elif result["docutils"] != DOCUTILS_VERSION:
        sys.exit(f"docutils {DOCUTILS_VERSION} required, found {result['docutils']}")
    return json.dumps(result, ensure_ascii=False, indent=1) + "\n"


def compat() -> int:
    """Fail when the driver output under this docutils differs from the committed JSON."""
    failed = []
    for source in sorted(HERE.glob("*.rst.in")):
        target = source.with_name(source.name.removesuffix(".rst.in") + ".json")
        if convert(source, compat=True) != target.read_text(encoding="utf-8"):
            failed.append(source.name)
    for name in failed:
        print(f"driver output differs from the committed JSON: {name}", file=sys.stderr)
    return 1 if failed else 0


def main() -> int:
    if sys.argv[1:] == ["--compat"]:
        return compat()
    sources = sorted(HERE.glob("*.rst.in"))
    wanted = {s.with_name(s.name.removesuffix(".rst.in") + ".json") for s in sources}
    for source in sources:
        target = source.with_name(source.name.removesuffix(".rst.in") + ".json")
        target.write_text(convert(source), encoding="utf-8")
    for orphan in sorted(set(HERE.glob("*.json")) - wanted):
        orphan.unlink()
    return 0


if __name__ == "__main__":
    sys.exit(main())
