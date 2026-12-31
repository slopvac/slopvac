"""Decide whether a change touches the TypeScript SDK, for the ts-sdk.yml ``changes`` job.

Reads the JSON array that ``sjors-agentic/ci-workflows/actions/changed-files`` lists in
``CHANGED_FILES`` and adds the files deleted since the diff base (that action lists none;
scripts/ci/deleted_base.py picks the base).
Writes ``sdk=true`` or ``sdk=false`` to ``$GITHUB_OUTPUT`` and stdout. A list that is missing,
not a JSON array of strings, or a deleted-file lookup that fails answers ``true``: an unreadable
diff runs the SDK jobs rather than skip them.

Usage: python3 scripts/ci/ts_sdk_paths.py
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from deleted_base import deleted_base

# A path is in the SDK when it is a root file, equals an entry of EXACT or lies under a
# prefix of PREFIXES. Keep this in step with the paths of the `push` trigger in ts-sdk.yml.
PREFIXES = (
    ".cargo/",
    ".github/workflows/",
    ".github/actions/",
    "crates/slopvac-plugin/",
    "crates/slopvac-plugin-node/",
    "packages/slopvac-plugin-ts/",
    "scripts/ci/",
    "tests/conformance/",
)
EXACT = ("schemas/v3/plugin-protocol.schema.json",)


def is_sdk_path(path: str) -> bool:
    """True for a root-level file, an exact SDK file or a file below an SDK directory."""
    return "/" not in path or path in EXACT or path.startswith(PREFIXES)


def parse_files(raw: str) -> list[str] | None:
    """The listed files, or None when ``raw`` is not a JSON array of strings."""
    try:
        files = json.loads(raw)
    except ValueError:
        return None
    if not isinstance(files, list) or not all(isinstance(f, str) for f in files):
        return None
    return files


def deleted_files(base_sha: str | None) -> list[str] | None:
    """Files deleted between ``base_sha`` and HEAD, or None when git cannot tell."""
    if not base_sha:
        return None
    result = subprocess.run(
        ["git", "diff", "--name-only", "--no-renames", "--diff-filter=D", "-z", base_sha, "HEAD"],
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        return None
    return [name for name in result.stdout.split("\0") if name]


def classify(raw: str, deleted: list[str] | None) -> bool:
    """True when the SDK jobs must run."""
    files = parse_files(raw)
    if files is None or deleted is None:
        return True
    return any(is_sdk_path(path) for path in [*files, *deleted])


def main() -> int:
    raw = os.environ.get("CHANGED_FILES", "")
    sdk = classify(raw, deleted_files(deleted_base(os.environ, Path.cwd())))
    line = f"sdk={'true' if sdk else 'false'}"
    print(line)
    output = os.environ.get("GITHUB_OUTPUT")
    if output:
        with open(output, "a", encoding="utf-8") as handle:
            handle.write(line + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
