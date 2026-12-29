"""The gitleaks archive cache: gitleaks-cache.yml writes it on main, test.yml restores it.

A pull request's or a merge-queue entry's cache is scoped to its own ref and `fast-checks`
skips pushes to main, so both read only what the writer saved. The restore only finds that
entry when its key and path equal the writer's. Both keys hold the version and the pinned
digest, so a pin change reads and writes a new entry. The install step downloads only on a
miss, and a hit that does not hold the pinned archive fails the job.
"""

from __future__ import annotations

import hashlib
import io
import os
import shutil
import subprocess
import sys
import tarfile
from typing import Any

import pytest

from tests.workflow_expr import render
from tests.workflow_files import load

RESTORE = "actions/cache/restore@"
SAVE = "actions/cache/save@"


def _gnu_sha256sum() -> bool:
    if sys.platform != "linux" or shutil.which("sha256sum") is None:
        return False
    version = subprocess.run(["sha256sum", "--version"], capture_output=True, check=False)
    return b"GNU coreutils" in version.stdout


# A test that runs a step's script needs what the Ubuntu runners have: GNU
# `sha256sum --check --strict`. The static contracts run on every host.
gnu_only = pytest.mark.skipif(
    not _gnu_sha256sum(), reason="the workflow steps run GNU tools on Linux"
)


def _fast_steps() -> list[dict[str, Any]]:
    return load("test.yml")["jobs"]["fast-checks"]["steps"]


def _fast_step(name: str) -> dict[str, Any]:
    (step,) = [s for s in _fast_steps() if s.get("name") == name]
    return step


def _writer_steps() -> list[dict[str, Any]]:
    return load("gitleaks-cache.yml")["jobs"]["warm-gitleaks"]["steps"]


def _cache_steps() -> list[dict[str, Any]]:
    return [s for s in _writer_steps() if s.get("uses", "").startswith((RESTORE, SAVE))]


def _key(step: dict[str, Any], env: dict[str, str], arch: str = "X64") -> str:
    context = {"runner.os": "Linux", "runner.arch": arch}
    context.update({f"env.{name}": value for name, value in env.items()})
    return render(step["with"]["key"], context)


def test_the_restore_reads_the_key_and_path_the_writer_saves():
    restore = _fast_step("Restore the gitleaks archive")
    fast_env = load("test.yml")["jobs"]["fast-checks"]["env"]
    writer_env = load("gitleaks-cache.yml")["env"]
    assert restore["uses"].startswith(RESTORE)
    assert "lookup-only" not in restore["with"]
    cache_steps = _cache_steps()
    actions = [s["uses"].split("@", 1)[0] + "@" for s in cache_steps]
    assert actions == [RESTORE, SAVE, RESTORE]
    for step in cache_steps:
        assert _key(step, writer_env) == _key(restore, fast_env)
        assert step["with"]["path"] == restore["with"]["path"]


def test_the_writer_pins_the_version_and_digest_that_fast_checks_checks():
    job_env = load("test.yml")["jobs"]["fast-checks"]["env"]
    writer_env = load("gitleaks-cache.yml")["env"]
    assert writer_env["GITLEAKS_VERSION"] == job_env["GITLEAKS_VERSION"]
    assert writer_env["GITLEAKS_SHA256_X64"] == job_env["GITLEAKS_SHA256_X64"]


@pytest.mark.parametrize("pin", ["GITLEAKS_VERSION", "GITLEAKS_SHA256_X64"])
def test_a_pin_change_changes_both_keys(pin):
    restore = _fast_step("Restore the gitleaks archive")
    fast_env = load("test.yml")["jobs"]["fast-checks"]["env"]
    writer_env = load("gitleaks-cache.yml")["env"]
    (save,) = [s for s in _cache_steps() if s["uses"].startswith(SAVE)]
    assert _key(save, {**writer_env, pin: "changed"}) != _key(save, writer_env)
    assert _key(restore, {**fast_env, pin: "changed"}) != _key(restore, fast_env)


def test_the_restore_key_on_arm64_holds_the_arm64_digest():
    restore = _fast_step("Restore the gitleaks archive")
    fast_env = load("test.yml")["jobs"]["fast-checks"]["env"]
    key = _key(restore, fast_env, arch="ARM64")
    assert key.endswith(fast_env["GITLEAKS_SHA256_ARM64"])


def test_the_writer_restores_the_saved_bytes_and_checks_them_before_it_passes():
    steps = _writer_steps()
    clear, confirm, verify = steps[-3:]
    assert "rm -rf" in clear["run"] and "gitleaks-dl" in clear["run"]
    assert confirm["uses"].startswith(RESTORE)
    assert confirm["with"]["fail-on-cache-miss"] == "true"
    assert "lookup-only" not in confirm["with"]
    # The last step runs on a hit too: a hit passes only with the pinned bytes.
    assert "if" not in verify
    assert "sha256sum --check --strict" in verify["run"]


@gnu_only
@pytest.mark.parametrize(
    ("archive", "passes"),
    [(b"pinned", True), (None, False), (b"not the pinned archive", False)],
)
def test_the_writers_verify_step_passes_only_on_the_pinned_bytes(
    tmp_path, archive, passes
):
    version = load("gitleaks-cache.yml")["env"]["GITLEAKS_VERSION"]
    cache = tmp_path / "gitleaks-dl"
    cache.mkdir()
    if archive is not None:
        (cache / f"gitleaks_{version}_linux_x64.tar.gz").write_bytes(archive)
    env = {
        "PATH": os.environ["PATH"],
        "RUNNER_TEMP": str(tmp_path),
        "GITLEAKS_VERSION": str(version),
        "GITLEAKS_SHA256_X64": hashlib.sha256(b"pinned").hexdigest(),
    }
    verify = _writer_steps()[-1]
    done = subprocess.run(
        ["bash", "-c", verify["run"]], env=env, capture_output=True, check=False
    )
    assert (done.returncode == 0) is passes, done.stderr


# --- the install step, run for real with a stub curl ------------------------------------


@pytest.fixture
def installer(tmp_path):
    """Run the install step of fast-checks with a stub curl.

    Returns the pinned archive's bytes and a function of (cache hit, restored bytes or None)
    that gives the exit code, the download count and whether gitleaks was installed.
    """
    member = tarfile.TarInfo("gitleaks")
    payload = b"#!/bin/sh\necho gitleaks\n"
    member.size = len(payload)
    member.mode = 0o755
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode="w:gz") as archive:
        archive.addfile(member, io.BytesIO(payload))
    good = buffer.getvalue()
    digest = hashlib.sha256(good).hexdigest()
    release = tmp_path / "release.tar.gz"
    release.write_bytes(good)
    stubs = tmp_path / "bin"
    stubs.mkdir()
    calls = tmp_path / "curl-calls"
    curl = stubs / "curl"
    curl.write_text(
        "#!/usr/bin/env bash\n"
        f'echo "$*" >> "{calls}"\n'
        'while [ "$#" -gt 0 ]; do\n'
        f'  if [ "$1" = -o ]; then cp "{release}" "$2"; fi\n'
        "  shift\n"
        "done\n"
    )
    curl.chmod(0o755)
    step = _fast_step("Install gitleaks")
    version = load("test.yml")["jobs"]["fast-checks"]["env"]["GITLEAKS_VERSION"]

    def run(hit: str, restored: bytes | None) -> tuple[int, int, bool]:
        runner_temp = tmp_path / "runner"
        cache = runner_temp / "gitleaks-dl"
        cache.mkdir(parents=True)
        arch = "arm64" if os.uname().machine in ("aarch64", "arm64") else "x64"
        if restored is not None:
            (cache / f"gitleaks_{version}_linux_{arch}.tar.gz").write_bytes(restored)
        env = {
            "PATH": f"{stubs}:{os.environ['PATH']}",
            "RUNNER_TEMP": str(runner_temp),
            "GITHUB_PATH": str(tmp_path / "github-path"),
            "GITLEAKS_VERSION": version,
            "GITLEAKS_SHA256_X64": digest,
            "GITLEAKS_SHA256_ARM64": digest,
            "GITLEAKS_CACHE_HIT": hit,
        }
        done = subprocess.run(
            ["bash", "-c", step["run"]], env=env, capture_output=True, check=False
        )
        downloads = len(calls.read_text().splitlines()) if calls.exists() else 0
        installed = (runner_temp / "gitleaks" / "gitleaks").is_file()
        return done.returncode, downloads, installed

    return good, run


@gnu_only
def test_a_hit_installs_the_restored_archive_with_no_download(installer):
    good, run = installer
    assert run("true", good) == (0, 0, True)


@gnu_only
def test_a_miss_downloads_the_archive_once(installer):
    _, run = installer
    assert run("", None) == (0, 1, True)


@gnu_only
@pytest.mark.parametrize("restored", [None, b"", b"not the pinned archive"])
def test_a_hit_without_the_pinned_archive_fails_and_downloads_nothing(installer, restored):
    _, run = installer
    code, downloads, installed = run("true", restored)
    assert code != 0
    assert (downloads, installed) == (0, False)


def test_the_install_step_reads_the_hit_from_the_restore():
    restore = _fast_step("Restore the gitleaks archive")
    install = _fast_step("Install gitleaks")
    expected = f"${{{{ steps.{restore['id']}.outputs.cache-hit }}}}"
    assert install["env"]["GITLEAKS_CACHE_HIT"] == expected
