#!/usr/bin/env python3
"""Helpers for the release install smoke test (.github/workflows/release-smoke.yml).

Subcommands:
  parse-tag TAG [--latest-tag LATEST]
      validate a release tag and print ``version=``, ``stable=``, ``dist=`` and
      ``latest=`` lines for ``$GITHUB_OUTPUT``; exit 1 for any tag that is not
      vX.Y.Z or vX.Y.Z-rc.N. ``dist`` is false before major 3, which release.yml
      does not build with dist. ``latest`` is true only for a stable tag equal to
      LATEST, the repository's latest release: the tap serves only that one.
  expect-version TAG OUTPUT
      exit 0 when OUTPUT is exactly what ``slopvac --version`` prints for TAG
  verify-sha256 FILE CHECKSUM_FILE
      exit 0 when FILE hashes to the digest in CHECKSUM_FILE
  check-installer INSTALLER ARCHIVES TAG --work DIR
      run the release shell installer twice through ``--download-url``: against the
      release archives in ARCHIVES, where it must install the binary of one of them
      that prints the TAG version, and against copies whose binary was changed, where
      it must fail and install nothing. The changed copies are valid archives, so only
      the embedded sha256 can stop them.

The tag arrives from a release event or a workflow input, so the workflow passes
it only through the environment and this script is the single place that decides
whether it is well formed.
"""

from __future__ import annotations

import argparse
import gzip
import hashlib
import io
import os
import re
import subprocess
import sys
import tarfile
from collections.abc import Sequence
from dataclasses import dataclass
from pathlib import Path

# No leading zeros in any numeric field (SemVer); kept in step with release_provenance.py.
_NUM = r"(?:0|[1-9][0-9]*)"
_TAG = re.compile(rf"v(?P<version>{_NUM}\.{_NUM}\.{_NUM}(?P<pre>-rc\.[1-9][0-9]*)?)")
# Same value as GATED_FROM_MAJOR in release_provenance.py (a test keeps them equal).
DIST_FROM_MAJOR = 3
_DIGEST = re.compile(r"[0-9a-fA-F]{64}")


@dataclass(frozen=True)
class ReleaseTag:
    version: str
    stable: bool
    dist: bool


def parse_tag(tag: str) -> ReleaseTag:
    match = _TAG.fullmatch(tag)
    if match is None:
        raise ValueError(f"not a release tag (expected vX.Y.Z or vX.Y.Z-rc.N): {tag!r}")
    major = int(match["version"].split(".")[0])
    return ReleaseTag(
        version=match["version"],
        stable=match["pre"] is None,
        dist=major >= DIST_FROM_MAJOR,
    )


def is_latest(tag: str, latest_tag: str) -> bool:
    """True when ``tag`` is a stable release and is the repository's latest release."""
    return parse_tag(tag).stable and tag == latest_tag


def expect_version(tag: str, output: str) -> None:
    """``slopvac --version`` prints ``slopvac <version>``; the tag names that version."""
    expected = f"slopvac {parse_tag(tag).version}"
    actual = output.strip()
    if actual != expected:
        raise ValueError(f"expected {expected!r}, got {actual!r}")


def sha256_of(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for block in iter(lambda: handle.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def verify_sha256(path: Path, checksum_file: Path) -> None:
    """The checksum file holds ``<digest>  <name>`` (or just the digest)."""
    words = checksum_file.read_text(encoding="utf-8").split()
    if not words or _DIGEST.fullmatch(words[0]) is None:
        raise ValueError(f"{checksum_file} holds no sha256 digest")
    actual = sha256_of(path)
    if actual != words[0].lower():
        raise ValueError(
            f"{path.name}: sha256 {actual} does not match {words[0].lower()}"
        )


def _binary_of(archive: Path) -> bytes:
    with tarfile.open(archive, mode="r:gz") as tar:
        for member in tar.getmembers():
            if member.isfile() and Path(member.name).name == "slopvac":
                handle = tar.extractfile(member)
                if handle is not None:
                    return handle.read()
    raise ValueError(f"{archive.name} holds no slopvac binary")


def _tamper(archive: Path, target: Path) -> None:
    """Write a valid copy of `archive` whose slopvac binary has one more line."""
    buffer = io.BytesIO()
    with tarfile.open(archive, mode="r:gz") as source:
        with gzip.GzipFile(fileobj=buffer, mode="wb", mtime=0) as zipped:
            with tarfile.open(fileobj=zipped, mode="w") as copy:
                for member in source.getmembers():
                    handle = source.extractfile(member) if member.isfile() else None
                    data = handle.read() if handle is not None else b""
                    if member.isfile() and Path(member.name).name == "slopvac":
                        data += b"\n# tampered\n"
                    member.size = len(data)
                    copy.addfile(member, io.BytesIO(data) if member.isfile() else None)
    target.write_bytes(buffer.getvalue())


def _run_installer(
    installer: Path, archives: Path, root: Path
) -> tuple[subprocess.CompletedProcess[str], Path]:
    home, cargo = root / "home", root / "cargo"
    home.mkdir(parents=True)
    env = {
        "PATH": os.environ.get("PATH", ""),
        "HOME": str(home),
        "CARGO_HOME": str(cargo),
        "XDG_CONFIG_HOME": str(home / "config"),
        "SLOPVAC_NO_MODIFY_PATH": "1",
        "SLOPVAC_DISABLE_UPDATE": "1",
    }
    result = subprocess.run(
        ["sh", str(installer), "--download-url", archives.resolve().as_uri()],
        env=env,
        capture_output=True,
        text=True,
        timeout=300,
        check=False,
    )
    return result, root


def _files(root: Path) -> list[Path]:
    return sorted(p for p in root.rglob("*") if p.is_file())


def check_installer(installer: Path, archives: Path, tag: str, work: Path) -> None:
    """See ``check-installer`` in the module docstring."""
    genuine = sorted(archives.glob("slopvac-*.tar.gz"))
    if not genuine:
        raise ValueError(f"{archives} holds no slopvac-*.tar.gz archive")
    binaries = {_binary_of(archive) for archive in genuine}

    result, root = _run_installer(installer, archives, work / "genuine")
    if result.returncode != 0:
        raise ValueError(
            f"the installer refused the release archives (exit {result.returncode}):\n"
            + result.stderr
        )
    installed = root / "cargo" / "bin" / "slopvac"
    if not installed.is_file() or installed.read_bytes() not in binaries:
        raise ValueError("the installer did not install the binary of a release archive")
    version = subprocess.run(
        [str(installed), "--version"], capture_output=True, text=True, check=True
    )
    expect_version(tag, version.stdout)

    tampered = work / "tampered-archives"
    tampered.mkdir(parents=True)
    for archive in genuine:
        _tamper(archive, tampered / archive.name)
    result, root = _run_installer(installer, tampered, work / "tampered")
    if result.returncode == 0:
        raise ValueError("the installer installed a tampered archive")
    left = _files(root)
    if left:
        raise ValueError(f"the refused install left files: {[str(p) for p in left]}")


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    parse = sub.add_parser("parse-tag")
    parse.add_argument("tag")
    parse.add_argument("--latest-tag", default="")
    expect = sub.add_parser("expect-version")
    expect.add_argument("tag")
    expect.add_argument("output")
    verify = sub.add_parser("verify-sha256")
    verify.add_argument("file", type=Path)
    verify.add_argument("checksum_file", type=Path)
    check = sub.add_parser("check-installer")
    check.add_argument("installer", type=Path)
    check.add_argument("archives", type=Path)
    check.add_argument("tag")
    check.add_argument("--work", type=Path, required=True)
    args = parser.parse_args(argv)
    try:
        if args.command == "parse-tag":
            release = parse_tag(args.tag)
            latest = is_latest(args.tag, args.latest_tag)
            print(f"version={release.version}")
            print(f"stable={str(release.stable).lower()}")
            print(f"dist={str(release.dist).lower()}")
            print(f"latest={str(latest).lower()}")
        elif args.command == "expect-version":
            expect_version(args.tag, args.output)
        elif args.command == "check-installer":
            check_installer(args.installer, args.archives, args.tag, args.work)
        else:
            verify_sha256(args.file, args.checksum_file)
    except (ValueError, OSError, subprocess.SubprocessError, tarfile.TarError) as err:
        print(f"error: {err}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
