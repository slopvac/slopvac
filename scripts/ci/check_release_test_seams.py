"""Fail when the release build of ``slopvac`` carries a test seam.

The recipe stage hook (``crates/slopvac-agents/src/recipe/hook.rs``) reads the variable
``SLOPVAC_TEST_SETUP_HOOK`` only in a build with the ``test-support`` feature.
``check_test_support_edges.py`` proves that no normal dependency edge turns the feature on;
this check proves the built artifact itself: the variable's name must not occur in the
binary's bytes, so the binary cannot read it.

Usage: python3 scripts/ci/check_release_test_seams.py [BINARY]
Without an argument the check builds ``cargo build --release --locked -p slopvac`` and reads
``target/release/slopvac``. Exit 0: no seam; 1: a seam is present; 2: the build or the read
failed.
"""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

#: The names that only a build with a test seam contains.
MARKERS: tuple[bytes, ...] = (b"SLOPVAC_TEST_SETUP_HOOK",)


def build() -> Path:
    subprocess.run(
        ["cargo", "build", "--release", "--locked", "-p", "slopvac"],
        cwd=ROOT,
        check=True,
    )
    return ROOT / "target" / "release" / "slopvac"


def present(binary: Path) -> list[str]:
    data = binary.read_bytes()
    return [m.decode() for m in MARKERS if m in data]


def main(argv: list[str]) -> int:
    try:
        binary = Path(argv[1]) if len(argv) > 1 else build()
        found = present(binary)
    except (OSError, subprocess.CalledProcessError) as e:
        print(f"::error::cannot check the release binary: {e}")
        return 2
    for marker in found:
        print(f"::error::{binary} carries the test seam {marker}")
    if found:
        return 1
    print(f"{binary}: no test seam")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
