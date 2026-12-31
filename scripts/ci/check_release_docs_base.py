"""Fail when the release build of ``slopvac`` does not link rules to the published docs.

``crates/slopvac-report/build.rs`` embeds the docs address from the site file. This check
runs the binary that cargo-dist packaged, before it is attested, signed or uploaded, and
requires ``explain core:ai-residue.chat-leakage --format json`` to report exactly
:data:`EXPECTED_URL`, so a release cannot ship rule links to another address or none. The
binary runs in an empty directory: from the checkout it would read the repository's
``slopvac.toml``, whose plugins a clean runner does not trust.

Usage: python3 scripts/ci/check_release_docs_base.py BINARY
Exit 0: the address matches; 1: it differs or is missing; 2: the binary could not run or its
output is not a JSON object.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile

RULE = "core:ai-residue.chat-leakage"
EXPECTED_URL = "https://slopvac.dev/v3/rules/ai-residue/chat-leakage/"
TIMEOUT_SECONDS = 60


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
    print(f"{binary}: {RULE} links to {EXPECTED_URL}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
