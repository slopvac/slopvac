"""Fail when a fuzz lock resolves a crate to a version the workspace lock does not.

The fuzz crates sit outside the workspace, so each has a lock of its own. A newer
`toml_parser` in one of them made the TOML parser panic on inputs that the shipped build
rejects with an error. This check compares the `[[package]]` name and version pairs of
`Cargo.lock` with each fuzz lock. For every crate that both hold, each version in the fuzz
lock must also be in the workspace lock. A crate only the fuzz lock holds is free.

Usage: python3 scripts/ci/check_fuzz_locks.py [ROOT]
"""

from __future__ import annotations

import sys
import tomllib
from collections import defaultdict
from pathlib import Path

FUZZ_LOCKS = (
    "fuzz/Cargo.lock",
    "crates/slopvac-comments/fuzz/Cargo.lock",
    "crates/frontmatter-spans/fuzz/Cargo.lock",
)


def versions(lock: Path) -> dict[str, set[str]]:
    """Map each package name in a lock file to the versions it resolves to."""
    found: dict[str, set[str]] = defaultdict(set)
    for package in tomllib.loads(lock.read_text()).get("package", []):
        found[str(package["name"])].add(str(package["version"]))
    return found


def mismatches(workspace: dict[str, set[str]], fuzz: dict[str, set[str]]) -> list[str]:
    """Describe each shared crate whose fuzz version the workspace lock lacks."""
    problems = []
    for name in sorted(fuzz.keys() & workspace.keys()):
        extra = fuzz[name] - workspace[name]
        if extra:
            problems.append(
                f"{name}: fuzz lock has {', '.join(sorted(extra))}, "
                f"workspace lock has {', '.join(sorted(workspace[name]))}"
            )
    return problems


def main(argv: list[str]) -> int:
    root = Path(argv[1]) if len(argv) > 1 else Path.cwd()
    workspace = versions(root / "Cargo.lock")
    failed = False
    for relative in FUZZ_LOCKS:
        lock = root / relative
        if not lock.is_file():
            print(f"{relative}: the lock file is missing", file=sys.stderr)
            failed = True
            continue
        for problem in mismatches(workspace, versions(lock)):
            print(f"{relative}: {problem}", file=sys.stderr)
            failed = True
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
