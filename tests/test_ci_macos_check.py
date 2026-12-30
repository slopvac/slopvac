"""scripts/install_zig.sh, the C compiler of the Rust macOS cross-check.

Pull requests type-check the darwin targets from a Linux runner, with zig as the C compiler
for the build scripts.
"""

from __future__ import annotations

import io
import os
import re
import stat
import subprocess
import tarfile
from pathlib import Path

import pytest

from tests.test_ci_routing import (
    ROOT,
)

INSTALLER = ROOT / "scripts" / "install_zig.sh"
ZIG_PUBKEY = "RWSGOq2NVecA2UPNdBUZykf1CCb147pkmdtYxgb3Ti+JO/wCYvhbAb/U"


# --- The zig installer -------------------------------------------------------

# A stand-in for `curl`: writes the prepared archive, or the prepared .minisig, to `-o FILE`.
FAKE_CURL = """#!/usr/bin/env bash
out=""
url=""
while [[ $# -gt 0 ]]; do
	case "$1" in
	-o) out="$2"; shift ;;
	https://*) url="$1" ;;
	esac
	shift
done
case "$url" in
*.minisig) cp "$FAKE_SIG" "$out" ;;
*) cp "$FAKE_ARCHIVE" "$out" ;;
esac
"""

ARCHIVE_ROOT = "zig-x86_64-linux-0.17.1"


def fake_archive(path: Path) -> None:
    """A real tar.xz with the layout of the zig release, so only the checks can stop it."""
    zig = b"#!/bin/sh\necho 0.17.1\n"
    with tarfile.open(path, "w:xz") as tar:
        info = tarfile.TarInfo(f"{ARCHIVE_ROOT}/zig")
        info.size = len(zig)
        info.mode = 0o755
        tar.addfile(info, io.BytesIO(zig))


def run_installer(tmp_path: Path, *, sha256_ok: bool, signature_ok: bool):
    """Run install_zig.sh against fake downloads.

    The fake archive cannot match the pinned digest, so `sha256_ok` swaps in a
    `sha256sum` that accepts it; `signature_ok` picks a `minisign` that accepts or
    rejects the signature.
    """
    fakebin = tmp_path / "bin"
    fakebin.mkdir()
    stubs = {
        "curl": FAKE_CURL,
        "uname": '#!/bin/sh\ncase "$1" in -s) echo Linux ;; *) echo x86_64 ;; esac\n',
        "minisign": f"#!/bin/sh\nexit {0 if signature_ok else 1}\n",
    }
    if sha256_ok:
        stubs["sha256sum"] = "#!/bin/sh\ncat >/dev/null\nexit 0\n"
    for name, body in stubs.items():
        path = fakebin / name
        path.write_text(body)
        path.chmod(path.stat().st_mode | stat.S_IEXEC)
    archive = tmp_path / "archive.tar.xz"
    fake_archive(archive)
    signature = tmp_path / "archive.minisig"
    signature.write_text("untrusted comment: fake\n")
    runner = tmp_path / "runner"
    runner.mkdir()
    github_env = tmp_path / "github_env"
    github_env.write_text("")
    proc = subprocess.run(
        ["bash", str(INSTALLER)],
        env={
            **os.environ,
            "PATH": f"{fakebin}{os.pathsep}{os.environ['PATH']}",
            "RUNNER_TEMP": str(runner),
            "GITHUB_ENV": str(github_env),
            "FAKE_ARCHIVE": str(archive),
            "FAKE_SIG": str(signature),
        },
        capture_output=True,
        text=True,
        check=False,
    )
    (dest,) = runner.iterdir()
    return proc, dest, github_env.read_text()


def test_the_installer_pins_a_digest_for_each_linux_runner():
    text = INSTALLER.read_text()
    assert re.search(r"^VERSION=\d+\.\d+\.\d+$", text, re.MULTILINE)
    digests = re.findall(r"^\s*sha256=([0-9a-f]{64})$", text, re.MULTILINE)
    assert len(set(digests)) == 2


def test_the_installer_commits_the_zig_release_key():
    # The key published on https://ziglang.org/download/; it must never be fetched.
    assert re.search(
        f"^ZIG_PUBKEY={re.escape(ZIG_PUBKEY)}$", INSTALLER.read_text(), re.MULTILINE
    )


def test_the_installer_extracts_an_archive_that_passes_both_checks(tmp_path):
    # The control case: the fake archive is extractable, so the failures below come
    # from the checks and not from tar.
    proc, dest, github_env = run_installer(tmp_path, sha256_ok=True, signature_ok=True)
    assert proc.returncode == 0, proc.stderr
    assert (dest / ARCHIVE_ROOT / "zig").is_file()
    assert "CC_aarch64_apple_darwin=" in github_env
    assert "x86_64" not in github_env


@pytest.mark.parametrize(
    ("sha256_ok", "signature_ok", "message"),
    [
        (False, True, "zig sha256 check failed"),
        (True, False, "zig minisign signature check failed"),
    ],
    ids=["wrong-digest", "bad-signature"],
)
def test_the_installer_refuses_an_archive_that_fails_a_check(
    tmp_path, sha256_ok, signature_ok, message
):
    proc, dest, github_env = run_installer(
        tmp_path, sha256_ok=sha256_ok, signature_ok=signature_ok
    )
    assert proc.returncode != 0
    assert message in proc.stderr
    assert not (dest / ARCHIVE_ROOT).exists()
    assert github_env == ""
