"""The Action's install step: pinned by hash when `version` is empty.

The step runs for real (`scripts/action_v3.py install`) with a stubbed `uv` on
PATH and a stubbed PyPI JSON response read through a `file://` URL.
"""

from __future__ import annotations

import hashlib
import json
import os
import stat
import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "action_v3.py"

WHEEL = b"fake wheel bytes"
WHEEL_SHA = hashlib.sha256(WHEEL).hexdigest()
OTHER_SHA = hashlib.sha256(b"another platform").hexdigest()

# A stand-in for uv: it logs each call and, like `uv pip install
# --require-hashes`, fails unless the requirements file lists the sha256 of
# the bytes in $FAKE_WHEEL.
UV = """#!/usr/bin/env bash
printf '%s\\n' "$*" >> "$UV_LOG"
if [[ "$1 $2" == "pip install" ]]; then
  req=""
  while (( $# )); do
    [[ "$1" == "-r" ]] && req="$2"
    shift
  done
  want="$(sha256sum "$FAKE_WHEEL" | cut -d' ' -f1)"
  grep -q -- "--hash=sha256:$want" "$req" || { echo "hash mismatch" >&2; exit 1; }
elif [[ "$1" == "venv" ]]; then
  mkdir -p "${@: -1}/bin"
  : > "${@: -1}/bin/slopvac"
fi
"""


def pypi(version: str = "3.0.0", hashes: tuple[str, ...] = (WHEEL_SHA, OTHER_SHA)) -> str:
    files = [{"digests": {"sha256": h}, "yanked": False} for h in hashes]
    return json.dumps({"info": {"version": version}, "urls": files})


@pytest.fixture
def step(tmp_path: Path):
    bin_dir = tmp_path / "stubs"
    bin_dir.mkdir()
    uv = bin_dir / "uv"
    uv.write_text(UV)
    uv.chmod(uv.stat().st_mode | stat.S_IEXEC)
    wheel = tmp_path / "wheel"
    wheel.write_bytes(WHEEL)
    log = tmp_path / "uv.log"
    log.touch()

    def run(version: str, response: str | None) -> tuple[subprocess.CompletedProcess[str], list[str]]:
        env = {
            "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}",
            "VERSION": version,
            "RUNNER_TEMP": str(tmp_path),
            "UV_TOOL_BIN_DIR": str(tmp_path / "bin"),
            "UV_LOG": str(log),
            "FAKE_WHEEL": str(wheel),
        }
        if response is not None:
            (tmp_path / "pypi.json").write_text(response)
            env["PYPI_JSON_URL"] = (tmp_path / "pypi.json").as_uri()
        else:
            env["PYPI_JSON_URL"] = (tmp_path / "missing.json").as_uri()
        done = subprocess.run(
            [sys.executable, str(SCRIPT), "install"], env=env, capture_output=True, text=True, check=False
        )
        return done, log.read_text().splitlines()

    return run, tmp_path


def test_empty_version_installs_the_latest_stable_pinned_with_hashes(step):
    run, tmp = step
    done, calls = run("", pypi("3.0.0"))
    assert done.returncode == 0, done.stderr
    assert "slopvac 3.0.0" in done.stdout
    assert WHEEL_SHA in done.stdout
    requirements = (tmp / "slopvac-requirements.txt").read_text()
    assert requirements.startswith("slopvac==3.0.0 ")
    assert f"--hash=sha256:{WHEEL_SHA}" in requirements
    assert f"--hash=sha256:{OTHER_SHA}" in requirements
    install = next(c for c in calls if c.startswith("pip install"))
    assert "--require-hashes" in install
    assert (tmp / "bin" / "slopvac").is_symlink()


def test_a_hash_mismatch_fails_and_installs_nothing(step):
    run, tmp = step
    done, _ = run("", pypi("3.0.0", hashes=(OTHER_SHA,)))
    assert done.returncode == 2
    assert "refusing an unpinned install" in done.stdout
    assert not (tmp / "bin" / "slopvac").exists()


@pytest.mark.parametrize(
    "response",
    [None, "not json", pypi("3.0.0rc1"), pypi("3.0.0", hashes=()), pypi("3.0.0", hashes=("abc",))],
    ids=["unreachable", "bad-json", "prerelease", "no-hashes", "bad-hash"],
)
def test_a_failed_resolve_never_falls_back_to_an_unpinned_install(step, response):
    run, tmp = step
    done, calls = run("", response)
    assert done.returncode == 2
    assert calls == []
    assert not (tmp / "bin" / "slopvac").exists()


def test_an_explicit_version_passes_through_unchanged(step):
    run, _ = step
    done, calls = run("3.0.0rc9", None)
    assert done.returncode == 0
    assert calls == ["tool install --quiet slopvac==3.0.0rc9"]
