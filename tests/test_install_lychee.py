"""scripts/ci/install_lychee.sh installs only an archive whose digest is the pinned one."""

from __future__ import annotations

import hashlib
import io
import os
import re
import subprocess
import tarfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "ci" / "install_lychee.sh"
ASSET = "lychee-aarch64-unknown-linux-gnu"


def archive(tmp: Path, version: str = "0.24.2") -> Path:
    """A release-shaped archive whose `lychee` prints `lychee <version>`."""
    path = tmp / "lychee.tar.gz"
    body = f"#!/bin/sh\necho 'lychee {version}'\n".encode()
    with tarfile.open(path, "w:gz") as tar:
        info = tarfile.TarInfo(f"{ASSET}/lychee")
        info.size, info.mode = len(body), 0o755
        tar.addfile(info, io.BytesIO(body))
    return path


def install(tmp: Path, path: Path, digest: str | None) -> subprocess.CompletedProcess[str]:
    env = {**os.environ, "LYCHEE_URL": path.as_uri()}
    if digest is not None:
        env["LYCHEE_SHA256"] = digest
    return subprocess.run(
        ["bash", str(SCRIPT), str(tmp / "bin")], env=env, capture_output=True, text=True, check=False
    )


def sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def test_an_archive_with_the_pinned_digest_installs(tmp_path: Path) -> None:
    path = archive(tmp_path)
    proc = install(tmp_path, path, sha256(path))
    assert proc.returncode == 0, proc.stderr
    assert (tmp_path / "bin" / "lychee").is_file()


def test_a_mismatched_digest_fails_and_installs_nothing(tmp_path: Path) -> None:
    path = archive(tmp_path)
    proc = install(tmp_path, path, "0" * 64)
    assert proc.returncode == 1
    assert "is not the pinned" in proc.stderr
    assert not (tmp_path / "bin").exists()


def test_the_shipped_pin_refuses_any_other_archive(tmp_path: Path) -> None:
    # No override: the script's own digest, which a stand-in archive never has.
    proc = install(tmp_path, archive(tmp_path), None)
    assert proc.returncode == 1
    assert not (tmp_path / "bin").exists()


def test_an_archive_of_another_version_is_removed(tmp_path: Path) -> None:
    path = archive(tmp_path, "0.1.0")
    proc = install(tmp_path, path, sha256(path))
    assert proc.returncode == 1
    assert not (tmp_path / "bin" / "lychee").exists()


def test_the_pins_are_the_release_digest_and_the_test_yml_version() -> None:
    text = SCRIPT.read_text(encoding="utf-8")
    assert re.search(r'LYCHEE_SHA256:-[0-9a-f]{64}\}', text)
    version = re.search(r"^version=(\S+)$", text, re.M)[1]
    assert f"cargo binstall lychee@{version}" in (ROOT / ".github/workflows/test.yml").read_text()
