"""The installer patch (scripts/release/patch_installer.py) against a rendered installer.

The fixture is the installer that cargo-dist 0.34.0 renders for this repository. It embeds no
checksums because the render had no local archives, so the tests add them the way dist does:
a `_checksum_style` and `_checksum_value` pair in every archive arm. The patched installer
runs against local archives through `--download-url file://...`; no test reaches the network.
"""

from __future__ import annotations

import gzip
import hashlib
import importlib.util
import io
import json
import os
import re
import shutil
import stat
import subprocess
import tarfile
import tomllib
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parent.parent
FIXTURE = ROOT / "tests" / "fixtures" / "slopvac-installer.generated.sh"
SCRIPT = ROOT / "scripts" / "release" / "patch_installer.py"

_spec = importlib.util.spec_from_file_location("patch_installer", SCRIPT)
assert _spec is not None and _spec.loader is not None
patcher = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(patcher)

ARCHIVES = (
    "slopvac-aarch64-apple-darwin.tar.gz",
    "slopvac-aarch64-unknown-linux-gnu.tar.gz",
    "slopvac-x86_64-apple-darwin.tar.gz",
    "slopvac-x86_64-unknown-linux-gnu.tar.gz",
    "slopvac-x86_64-unknown-linux-musl.tar.gz",
)
PAYLOAD = b"#!/bin/sh\necho slopvac-from-fixture\n"
DEFAULT_URL = "https://github.com/slopvac/slopvac/releases/download/"
ENV_URLS = (
    "SLOPVAC_DOWNLOAD_URL",
    "INSTALLER_DOWNLOAD_URL",
    "SLOPVAC_INSTALLER_GHE_BASE_URL",
    "SLOPVAC_INSTALLER_GITHUB_BASE_URL",
)


def _archive(payload: bytes) -> bytes:
    """The same bytes on every call: no timestamps, so the embedded checksum stays valid."""
    buffer = io.BytesIO()
    with gzip.GzipFile(fileobj=buffer, mode="wb", mtime=0) as zipped:
        with tarfile.open(fileobj=zipped, mode="w") as tar:
            info = tarfile.TarInfo("slopvac-release/slopvac")
            info.size = len(payload)
            info.mode = 0o755
            info.mtime = 0
            tar.addfile(info, io.BytesIO(payload))
    return buffer.getvalue()


def _embed_checksums(text: str, digest: str) -> str:
    """Add the sha256 pair to each archive arm, as dist does when it has the archives."""
    arch = re.compile(r'^(?P<indent> +)_arch="[^"\n]+"\n(?= +_zip_ext=)', re.MULTILINE)
    patched, count = arch.subn(
        lambda m: m.group(0)
        + f'{m.group("indent")}_checksum_style="sha256"\n'
        + f'{m.group("indent")}_checksum_value="{digest}"\n',
        text,
    )
    assert count == len(ARCHIVES)
    return patched


def _release_dir(path: Path, payload: bytes = PAYLOAD) -> Path:
    path.mkdir()
    for name in ARCHIVES:
        (path / name).write_bytes(_archive(payload))
    return path


@pytest.fixture(scope="module")
def raw() -> str:
    return FIXTURE.read_text(encoding="utf-8")


@pytest.fixture(scope="module")
def signed(raw: str) -> str:
    """The patched installer with the checksum of the genuine archive embedded."""
    digest = hashlib.sha256(_archive(PAYLOAD)).hexdigest()
    return patcher.patch(_embed_checksums(raw, digest))


@pytest.fixture(scope="module")
def unsigned(raw: str) -> str:
    return patcher.patch(raw)


class Run:
    def __init__(self, tmp: Path) -> None:
        self.tmp = tmp
        self.home = tmp / "home"
        self.home.mkdir()
        self.cargo = tmp / "cargo"
        self.release = _release_dir(tmp / "release")

    @property
    def binary(self) -> Path:
        return self.cargo / "bin" / "slopvac"

    def install(
        self,
        script: str,
        *args: str,
        env: dict[str, str] | None = None,
        path: str | None = None,
    ) -> subprocess.CompletedProcess[str]:
        installer = self.tmp / "installer.sh"
        installer.write_text(script, encoding="utf-8")
        base = {
            "PATH": path if path is not None else os.environ["PATH"],
            "HOME": str(self.home),
            "CARGO_HOME": str(self.cargo),
            "XDG_CONFIG_HOME": str(self.home / "config"),
            "SLOPVAC_NO_MODIFY_PATH": "1",
            "SLOPVAC_DISABLE_UPDATE": "1",
        }
        return subprocess.run(
            ["/bin/sh", str(installer), *args],
            env={**base, **(env or {})},
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )


@pytest.fixture
def run(tmp_path: Path) -> Run:
    return Run(tmp_path)


def test_a_download_url_install_verifies_and_installs(run: Run, signed: str) -> None:
    url = run.release.as_uri()
    result = run.install(signed, "--download-url", url)
    assert result.returncode == 0, result.stderr
    assert run.binary.read_bytes() == PAYLOAD

    shutil.rmtree(run.cargo)
    result = run.install(signed, f"--download-url={url}")
    assert result.returncode == 0, result.stderr
    assert run.binary.read_bytes() == PAYLOAD


def test_a_download_url_does_not_waive_the_checksum(run: Run, signed: str) -> None:
    _release_dir(run.tmp / "tampered", payload=PAYLOAD + b"# tampered\n")
    result = run.install(signed, "--download-url", (run.tmp / "tampered").as_uri())
    assert result.returncode != 0
    assert not run.binary.exists()


def test_an_archive_without_an_embedded_checksum_is_refused(run: Run, unsigned: str) -> None:
    result = run.install(unsigned, "--download-url", run.release.as_uri())
    assert result.returncode != 0
    assert not run.binary.exists()


def test_a_missing_download_url_value_is_refused(run: Run, signed: str) -> None:
    for args in (("--download-url",), ("--download-url=",)):
        result = run.install(signed, *args)
        assert result.returncode != 0
        assert not run.binary.exists()


def _tool_path(tmp: Path, without: str) -> str:
    """A PATH of symlinks to every command on the host PATH except `without`."""
    bin_dir = tmp / "bin"
    bin_dir.mkdir()
    for directory in os.environ["PATH"].split(os.pathsep):
        if not os.path.isdir(directory):
            continue
        for entry in os.scandir(directory):
            if entry.name == without or (bin_dir / entry.name).exists():
                continue
            if entry.is_file() and os.access(entry.path, os.X_OK):
                (bin_dir / entry.name).symlink_to(entry.path)
    return str(bin_dir)


@pytest.mark.skipif(shutil.which("sha256sum") is None, reason="needs the GNU sha256sum")
def test_a_machine_without_sha256sum_is_refused(run: Run, signed: str) -> None:
    path = _tool_path(run.tmp, "sha256sum")
    assert shutil.which("sha256sum", path=path) is None
    result = run.install(signed, "--download-url", run.release.as_uri(), path=path)
    assert result.returncode != 0
    assert not run.binary.exists()


def _recording_curl(tmp: Path) -> tuple[str, Path]:
    """A PATH whose curl records its arguments and fails, so no request leaves the test."""
    shim_dir = tmp / "shim"
    shim_dir.mkdir()
    log = tmp / "requests.jsonl"
    shim = shim_dir / "curl"
    shim.write_text(
        "#!/usr/bin/env python3\n"
        "import json, sys\n"
        f"open({str(log)!r}, 'a').write(json.dumps(sys.argv[1:]) + '\\n')\n"
        "sys.exit(22)\n",
        encoding="utf-8",
    )
    shim.chmod(shim.stat().st_mode | stat.S_IXUSR)
    return f"{shim_dir}{os.pathsep}{os.environ['PATH']}", log


def test_the_environment_cannot_redirect_the_download(run: Run, signed: str) -> None:
    path, log = _recording_curl(run.tmp)
    env = {name: run.release.as_uri() for name in ENV_URLS}
    result = run.install(signed, env=env, path=path)
    assert result.returncode != 0
    assert not run.binary.exists()
    requested = [
        arg
        for line in log.read_text(encoding="utf-8").splitlines()
        for arg in json.loads(line)
        if "://" in arg
    ]
    assert requested
    assert all(url.startswith(DEFAULT_URL) for url in requested), requested


def test_the_flag_wins_over_the_environment(run: Run, signed: str) -> None:
    env = {name: "file:///nonexistent" for name in ENV_URLS}
    result = run.install(signed, "--download-url", run.release.as_uri(), env=env)
    assert result.returncode == 0, result.stderr
    assert run.binary.read_bytes() == PAYLOAD


# --- the patch refuses a template it does not know ---------------------------------


def test_the_fixture_is_the_installer_of_the_pinned_dist(raw: str) -> None:
    pinned = tomllib.loads((ROOT / "dist-workspace.toml").read_text(encoding="utf-8"))
    receipt = next(line for line in raw.splitlines() if '"provider"' in line)
    provider = json.loads(receipt)["provider"]
    assert provider["version"] == pinned["dist"]["cargo-dist-version"], (
        "dist-workspace.toml pins another cargo-dist: render the installer again "
        "(dist build --artifacts=global) into tests/fixtures/slopvac-installer.generated.sh"
    )


@pytest.mark.parametrize(
    "anchor",
    [
        'for arg in "$@"; do',
        "    -h, --help\n            Print help information\n",
        'say "no checksums to verify" 1>&2',
        'if [ -z "$_checksum_value" ]; then',
        'if [ -n "${SLOPVAC_DOWNLOAD_URL:-}" ]; then',
    ],
)
def test_a_changed_template_fails_the_patch(raw: str, anchor: str) -> None:
    assert anchor in raw
    with pytest.raises(ValueError):
        patcher.patch(raw.replace(anchor, "# changed"))


def test_the_command_line_rewrites_the_file_and_reports_a_failed_patch(tmp_path: Path) -> None:
    target = tmp_path / "installer.sh"
    shutil.copy(FIXTURE, target)
    ok = subprocess.run(["python3", str(SCRIPT), str(target)], capture_output=True, check=False)
    assert ok.returncode == 0
    assert target.read_text(encoding="utf-8") != FIXTURE.read_text(encoding="utf-8")
    again = subprocess.run(["python3", str(SCRIPT), str(target)], capture_output=True, check=False)
    assert again.returncode == 1
