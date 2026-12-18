#!/usr/bin/env python3
"""Fetch and validate the CI artifacts that job `comment` of reviewdog.yml posts.

Every artifact is untrusted input. Names outside KNOWN are ignored, because CI
uploads other artifacts (junit, codeclimate) on the same run. A duplicate of any
known name is refused. Archive contents, sizes and compression are checked before
anything is written under the fixed destination names.
"""

from __future__ import annotations

import json
import os
import stat
import subprocess
import sys
import tempfile
import time
import zipfile
from collections.abc import Callable
from pathlib import Path
from typing import IO

# Archive members each 2.x artifact may hold. slopvac-findings belongs to job
# comment-v3: it is never downloaded here, but a duplicate of it is refused.
ALLOWED = {
    "reviewdog-prose": {"pr-number", "findings.sarif"},
    "reviewdog-shellcheck": {"pr-number", "findings.checkstyle"},
}
KNOWN = frozenset(ALLOWED) | {"slopvac-findings"}
MAX_LISTED = 100


class Rejected(Exception):
    """The run's artifacts fail validation."""


def read_capped(stream: IO[bytes], limit: int) -> bytes:
    """Read `stream` to its end, refusing more than `limit` bytes before buffering them."""
    data = bytearray()
    while chunk := stream.read(65536):
        data += chunk
        if len(data) > limit:
            raise Rejected(f"artifact download exceeds {limit} bytes")
    return bytes(data)


def download(
    repo: str,
    art_id: int,
    limit: int,
    timeout: float = 120.0,
    argv: list[str] | None = None,
) -> bytes:
    """Fetch one artifact archive under one deadline and the byte cap.

    gh writes to an unlinked temporary file while this loop watches its size and the
    clock, so neither a stalled gh nor an oversized response can outlast the job's
    bounds: either one kills gh before anything is read into memory.
    """
    argv = argv or ["gh", "api", f"repos/{repo}/actions/artifacts/{art_id}/zip"]
    deadline = time.monotonic() + timeout
    with tempfile.TemporaryFile() as out:
        proc = subprocess.Popen(argv, stdout=out)
        try:
            while proc.poll() is None:
                if os.fstat(out.fileno()).st_size > limit:
                    raise Rejected(f"artifact download exceeds {limit} bytes")
                if time.monotonic() > deadline:
                    raise Rejected(
                        f"artifact {art_id} download timed out after {timeout}s"
                    )
                time.sleep(0.05)
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
        if proc.returncode != 0:
            raise Rejected(f"artifact {art_id} download failed")
        out.seek(0)
        return read_capped(out, limit)


def extract(archive: Path, name: str, destination: Path, limit: int) -> None:
    destination.mkdir()
    total = 0
    with zipfile.ZipFile(archive) as zf:
        infos = zf.infolist()
        names = [i.filename for i in infos]
        if len(set(names)) != len(names) or not set(names) <= ALLOWED[name]:
            raise Rejected(f"artifact {name} has unexpected entries: {names!r}")
        if "pr-number" not in names:
            raise Rejected(f"artifact {name} has no pr-number")
        for info in infos:
            # STORED and DEFLATE only: CPython decompresses BZIP2 and LZMA
            # members without an output bound (CWE-409).
            if info.compress_type not in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED):
                raise Rejected(
                    f"artifact {name} entry {info.filename!r} uses compression {info.compress_type}"
                )
            mode = info.external_attr >> 16
            if info.is_dir() or stat.S_IFMT(mode) not in (0, stat.S_IFREG):
                raise Rejected(
                    f"artifact {name} entry {info.filename!r} is not a regular file"
                )
            total += info.file_size
        if total > limit:
            raise Rejected(f"artifact {name} expands to {total} bytes, limit {limit}")
        for info in infos:
            # Fixed destination names; the archive's own paths are never used.
            # Chunked read under a running cap; header sizes are not trusted.
            data = b""
            with zf.open(info) as handle:
                while chunk := handle.read(8192):
                    data += chunk
                    if len(data) > min(info.file_size, limit):
                        raise Rejected(
                            f"artifact {name} entry {info.filename!r} expands past its size"
                        )
            if len(data) != info.file_size:
                raise Rejected(f"artifact {name} entry {info.filename!r} size mismatch")
            (destination / info.filename).write_bytes(data)


def process(
    listing: dict,
    temp: Path,
    findings: Path,
    limit: int,
    fetch: Callable[[int], bytes],
) -> list[str]:
    """Validate the listing and unpack the known artifacts; return the names taken."""
    if listing["total"] != len(listing["artifacts"]) or listing["total"] > MAX_LISTED:
        raise Rejected("unexpected artifact count on the triggering run")
    seen: set[str] = set()
    taken: list[str] = []
    for art in listing["artifacts"]:
        name = art["name"]
        if name not in KNOWN:
            print(f"Ignoring artifact {name!r}: not one this job reads.")
            continue
        if name in seen:
            raise Rejected(f"duplicate artifact: {name!r}")
        seen.add(name)
        if name == "slopvac-findings":
            continue  # the 3.0 artifact; job comment-v3 handles it
        if art["expired"]:
            continue
        if not 0 < art["size"] <= limit:
            raise Rejected(f"artifact {name} has size {art['size']}, limit {limit}")
        if not isinstance(art["id"], int):
            raise Rejected("artifact id is not an integer")
        # fetch streams under the same cap, so a wrong listed size cannot make it
        # buffer more; the check here covers a fetch that returns too much anyway.
        data = fetch(art["id"])
        if len(data) > limit:
            raise Rejected(f"artifact {name} download exceeds {limit} bytes")
        archive = temp / f"{name}.zip"
        archive.write_bytes(data)
        extract(archive, name, findings / name, limit)
        taken.append(name)
    return taken


def main() -> int:
    temp = Path(os.environ["RUNNER_TEMP"])
    listing = json.loads((temp / "artifacts.json").read_text())
    findings = Path("findings")
    findings.mkdir(exist_ok=True)
    repo = os.environ["REPO"]
    try:
        limit = int(os.environ["MAX_ARCHIVE_BYTES"])
        process(
            listing, temp, findings, limit, lambda art_id: download(repo, art_id, limit)
        )
    except Rejected as err:
        print(f"::error::{err}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
