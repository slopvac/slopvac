"""Decide whether a change touches the TypeScript SDK, for the ts-sdk.yml ``changes`` job.

Reads the JSON array that ``sjors-agentic/ci-workflows/actions/changed-files`` lists in
``CHANGED_FILES``. It adds the files deleted since ``BASE_SHA`` (that action lists none) and
every path changed since ``ENTRY_BASE_SHA``, the two bases that scripts/ci/diff_base.py
resolved: the list's base and the base of the queue entry's own diff.
Writes ``sdk=true`` or ``sdk=false`` to ``$GITHUB_OUTPUT`` and stdout. A list that is missing,
not a JSON array of strings, an unknown diff base or a git lookup that fails answers
``true``: an unreadable diff runs the SDK jobs rather than skip them.

Usage: python3 scripts/ci/ts_sdk_paths.py
"""

from __future__ import annotations

import json
import os
import subprocess
import sys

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


def added_files(base_sha: str, entry_base_sha: str) -> list[str] | None:
    """Files deleted since ``base_sha`` and every path changed since ``entry_base_sha``, or
    None when either base is unknown or git cannot tell.

    The group diff from ``base_sha`` misses a file the entry ahead adds and this entry deletes.
    """
    if not base_sha or not entry_base_sha:
        return None
    deleted = _diff_names(base_sha, "--diff-filter=D")
    own = [] if entry_base_sha == base_sha else _diff_names(entry_base_sha)
    if deleted is None or own is None:
        return None
    return [*deleted, *own]


def _diff_names(base_sha: str, *filters: str) -> list[str] | None:
    result = subprocess.run(
        ["git", "diff", "--name-only", "--no-renames", *filters, "-z", base_sha, "HEAD"],
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        return None
    return [name for name in result.stdout.split("\0") if name]


def classify(raw: str, added: list[str] | None) -> bool:
    """True when the SDK jobs must run."""
    files = parse_files(raw)
    if files is None or added is None:
        return True
    return any(is_sdk_path(path) for path in [*files, *added])


def main() -> int:
    raw = os.environ.get("CHANGED_FILES", "")
    added = added_files(os.environ.get("BASE_SHA", ""), os.environ.get("ENTRY_BASE_SHA", ""))
    sdk = classify(raw, added)
    line = f"sdk={'true' if sdk else 'false'}"
    print(line)
    output = os.environ.get("GITHUB_OUTPUT")
    if output:
        with open(output, "a", encoding="utf-8") as handle:
            handle.write(line + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
