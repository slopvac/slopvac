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
import selectors
import stat
import subprocess
import sys
import time
import zipfile
from collections.abc import Callable
from pathlib import Path

# Archive members each 2.x artifact may hold. slopvac-findings belongs to job
# comment-v3: it is never downloaded here, but a duplicate of it is refused.
ALLOWED = {
    "reviewdog-prose": {"pr-number", "findings.sarif"},
    "reviewdog-shellcheck": {"pr-number", "findings.checkstyle"},
}
KNOWN = frozenset(ALLOWED) | {"slopvac-findings"}
MAX_LISTED = 100
CHUNK = 65536


class Rejected(Exception):
    """The run's artifacts fail validation."""


def download(
    repo: str,
    art_id: int,
    limit: int,
    timeout: float = 120.0,
    argv: list[str] | None = None,
) -> bytes:
    """Fetch one artifact archive from a pipe under one deadline and the byte cap.

    Each read asks for at most one byte past the cap, so no more than `limit + 1`
    bytes are ever held, and a stalled gh is killed at the deadline.
    """
    argv = argv or ["gh", "api", f"repos/{repo}/actions/artifacts/{art_id}/zip"]
    deadline = time.monotonic() + timeout
    data = bytearray()
    with subprocess.Popen(argv, stdout=subprocess.PIPE) as proc:
        assert proc.stdout is not None
        fd = proc.stdout.fileno()
        try:
            with selectors.DefaultSelector() as sel:
                sel.register(fd, selectors.EVENT_READ)
                while True:
                    left = deadline - time.monotonic()
                    if left <= 0 or not sel.select(left):
                        raise Rejected(
                            f"artifact {art_id} download timed out after {timeout}s"
                        )
                    chunk = os.read(fd, min(CHUNK, limit + 1 - len(data)))
                    if not chunk:
                        break
                    data += chunk
                    if len(data) > limit:
                        raise Rejected(f"artifact download exceeds {limit} bytes")
            try:
                code = proc.wait(timeout=max(deadline - time.monotonic(), 0))
            except subprocess.TimeoutExpired:
                raise Rejected(
                    f"artifact {art_id} download timed out after {timeout}s"
                ) from None
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
    if code != 0:
        raise Rejected(f"artifact {art_id} download failed")
    return bytes(data)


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
    ignored = 0
    for art in listing["artifacts"]:
        name = art["name"]
        if name not in KNOWN:
            ignored += 1  # never echo the name: it could hold a workflow command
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
    print(f"Ignored {ignored} artifact(s) that this job does not read.")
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
