"""Fail when the packaged release of ``slopvac`` lacks its docs address or its notices.

``crates/slopvac-report/build.rs`` embeds the docs address from the site file. This check
runs the binary that cargo-dist packaged, before it is attested, signed or uploaded, and
requires ``explain core:ai-residue.chat-leakage --format json`` to report exactly
:data:`EXPECTED_URL`, so a release cannot ship rule links to another address or none. The
binary runs in an empty directory: from the checkout it would read the repository's
``slopvac.toml``, whose plugins a clean runner does not trust.

The binary is the one inside an archive, so the archive's THIRD-PARTY-NOTICES lies beside it.
It must be a regular file there, byte for byte crates/slopvac/THIRD-PARTY-NOTICES of the
release checkout that runs this check.

Usage: python3 scripts/ci/check_release_docs_base.py BINARY
Exit 0: the address matches and the notices are there; 1: either differs or is missing; 2: the
binary could not run or its output is not a JSON object.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from release_provenance import NOTICES_FILE, notices_problem, read_notices

RULE = "core:ai-residue.chat-leakage"
EXPECTED_URL = "https://slopvac.dev/v3/rules/ai-residue/chat-leakage/"
TIMEOUT_SECONDS = 60


def packaged_notices_problem(binary: Path) -> str | None:
    notices = binary.parent / NOTICES_FILE
    if notices.is_symlink() or not notices.is_file():
        return f"{binary}: no {NOTICES_FILE} file beside the binary"
    try:
        with notices.open("rb") as stream:
            text = read_notices(stream)
    except (OSError, ValueError) as err:
        return f"{binary}: {err}"
    return notices_problem(text, str(binary))


def main(argv: list[str]) -> int:
    if len(argv) != 2:
        print("usage: check_release_docs_base.py BINARY", file=sys.stderr)
        return 2
    binary = os.path.abspath(argv[1])
    try:
        with tempfile.TemporaryDirectory() as cwd:
            out = subprocess.run(
                [binary, "explain", RULE, "--format", "json"],
                capture_output=True,
                check=True,
                cwd=cwd,
                timeout=TIMEOUT_SECONDS,
                env={
                    **os.environ,
                    "NO_COLOR": "1",
                    "SLOPVAC_NO_UPDATE_CHECK": "1",
                    "SLOPVAC_OFFLINE": "1",
                },
            )
        report = json.loads(out.stdout)
    except (OSError, subprocess.SubprocessError, ValueError) as e:
        print(f"::error::cannot run {binary} explain {RULE}: {e}")
        return 2
    if not isinstance(report, dict):
        print(f"::error::{binary} explain {RULE} printed no JSON object")
        return 2
    url = report.get("url")
    if url != EXPECTED_URL:
        print(f"::error::{binary} links {RULE} to {url!r}, not {EXPECTED_URL}")
        return 1
    problem = packaged_notices_problem(Path(binary))
    if problem:
        print(f"::error::{problem}")
        return 1
    print(f"{binary}: {RULE} links to {EXPECTED_URL}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
