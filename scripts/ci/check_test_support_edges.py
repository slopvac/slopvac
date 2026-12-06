"""Fail when a normal or build dependency edge, or a default feature, enables ``test-support``.

Only a crate's own dev-dependency on itself may turn the seams on (see
docs/engineering.md). A ``[features]`` table that forwards to another crate's
``test-support`` is not a dependency entry and passes.

Usage: python3 scripts/ci/check_test_support_edges.py [METADATA_JSON]
Without an argument the check runs ``cargo metadata``. ``-`` reads stdin.
"""

from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path
from typing import Any

FEATURE = "test-support"


def load(argv: list[str]) -> dict[str, Any]:
    if len(argv) > 1:
        text = sys.stdin.read() if argv[1] == "-" else Path(argv[1]).read_text()
    else:
        text = subprocess.run(
            ["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"],
            capture_output=True,
            text=True,
            check=True,
        ).stdout
    return json.loads(text)


def offenders(meta: dict[str, Any]) -> list[str]:
    edges = [
        f"{pkg['name']} -> {dep['name']}: a non-dev dependency enables {FEATURE}"
        for pkg in meta["packages"]
        for dep in pkg["dependencies"]
        if dep.get("kind") in (None, "build") and FEATURE in dep.get("features", [])
    ]
    # A default feature reaches every normal edge that keeps default features on.
    defaults = [
        f"{pkg['name']}: its default feature turns on {FEATURE}"
        for pkg in meta["packages"]
        if any(
            entry.rsplit("/", 1)[-1] == FEATURE
            for entry in pkg.get("features", {}).get("default", [])
        )
    ]
    return edges + defaults


def main(argv: list[str]) -> int:
    bad = offenders(load(argv))
    for problem in bad:
        print(f"::error::{problem}")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
