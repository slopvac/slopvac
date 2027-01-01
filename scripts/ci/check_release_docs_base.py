"""Fail when the packaged release of ``slopvac`` lacks its docs address or its notices.

``crates/slopvac-report/build.rs`` embeds the docs address from the site file. This check
runs the binary that cargo-dist packaged, before it is attested, signed or uploaded, and
requires ``explain core:ai-residue.chat-leakage --format json`` to report exactly
:data:`EXPECTED_URL`, so a release cannot ship rule links to another address or none. The
binary runs in an empty directory: from the checkout it would read the repository's
``slopvac.toml``, whose plugins a clean runner does not trust.

The binary is the one extracted from ARCHIVE, and the archive must hold THIRD-PARTY-NOTICES
beside the binary's member. The check reads the archive's members, not the extracted files: it
requires exactly one member at that path, a regular file (no link), byte for byte
crates/slopvac/THIRD-PARTY-NOTICES of the release checkout that runs this check. A link to a
good copy, or a second member that an extraction writes last, would pass a check of the
extracted file.

Usage: python3 scripts/ci/check_release_docs_base.py BINARY ARCHIVE
Exit 0: the address matches and the notices are there; 1: either differs or is missing; 2: the
binary could not run or its output is not a JSON object.
"""

from __future__ import annotations

import json
import os
import posixpath
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from release_provenance import (
    COMMITTED_NOTICES,
    NOTICES_FILE,
    THIS_CHECKOUT,
    notices_problem,
    read_notices,
)

RULE = "core:ai-residue.chat-leakage"
EXPECTED_URL = "https://slopvac.dev/v3/rules/ai-residue/chat-leakage/"
TIMEOUT_SECONDS = 60


def packaged_notices_problem(binary: str, archive: Path) -> str | None:
    """Why ``archive`` lacks one regular THIRD-PARTY-NOTICES member beside the member that
    ``binary`` was extracted from, or None."""
    try:
        with tarfile.open(archive) as tar:
            members = [(posixpath.normpath(m.name), m) for m in tar.getmembers()]
            # The binary's member is the longest member path that ends the binary's path.
            ran = Path(binary).as_posix()
            names = sorted({name for name, _ in members if ran.endswith(f"/{name}")}, key=len)
            if not names:
                return f"{archive}: no member is the binary {binary}"
            notices = posixpath.join(posixpath.dirname(names[-1]), NOTICES_FILE)
            found = [member for name, member in members if name == notices]
            if len(found) != 1:
                return f"{archive}: {len(found)} {notices} members, not one"
            if not found[0].isreg():
                return f"{archive}: {notices} is not a regular file"
            stream = tar.extractfile(found[0])
            if stream is None:
                return f"{archive}: {notices} has no content"
            text = read_notices(stream)
    except (OSError, tarfile.TarError, ValueError) as err:
        return f"{archive}: {err}"
    return notices_problem(text, str(archive), THIS_CHECKOUT, COMMITTED_NOTICES)


def main(argv: list[str]) -> int:
    if len(argv) != 3:
        print("usage: check_release_docs_base.py BINARY ARCHIVE", file=sys.stderr)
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
    problem = packaged_notices_problem(binary, Path(argv[2]))
    if problem:
        print(f"::error::{problem}")
        return 1
    print(f"{binary}: {RULE} links to {EXPECTED_URL}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
