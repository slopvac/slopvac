"""The run blocks behind heavy.yml: the gate step and the SDK setup of a musl leg."""

from __future__ import annotations

import json
import os
import shlex
import subprocess
import tomllib
from pathlib import Path

import pytest

from tests.workflow_files import load

ROOT = Path(__file__).resolve().parents[1]
HEAVY = load("heavy.yml")
JOBS = HEAVY["jobs"]
@pytest.mark.parametrize(
    ("results", "passes"),
    [
        ({"rust": "success"}, True),
        ({"rust": "failure"}, False),
        ({"rust": "skipped"}, False),
        ({"rust": "cancelled"}, False),
    ],
)
def test_the_gate_passes_only_when_every_leg_succeeded(results, passes):
    (step,) = JOBS["heavy-gate"]["steps"]
    needs = {job: {"result": result, "outputs": {}} for job, result in results.items()}
    proc = subprocess.run(
        ["bash", "-c", step["run"]],
        env={**os.environ, "NEEDS": json.dumps(needs)},
        capture_output=True,
        check=False,
    )
    assert (proc.returncode == 0) is passes


FAKE_UV = """#!/usr/bin/env bash
{ printf '%s\\n' "$@"; echo ---; env; } > "$UV_RECORD"
"""


def test_the_sdk_setup_builds_for_the_host_on_a_musl_leg(tmp_path):
    """A musl leg exports CARGO_BUILD_TARGET for the Rust tests; maturin must not inherit it.

    The tests of the installed SDK import `_core` with the host Python, so the setup script
    builds for the host: it drops the target and any target linker before `uv sync`.
    """
    config = tomllib.loads((ROOT / ".config" / "nextest.toml").read_text())
    command = shlex.split(config["scripts"]["setup"]["build-plugin-py-env"]["command"])
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    (bin_dir / "uv").write_text(FAKE_UV)
    (bin_dir / "uv").chmod(0o755)
    record = tmp_path / "record"
    env = {
        "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}",
        "UV_RECORD": str(record),
        "CARGO_BUILD_TARGET": "x86_64-unknown-linux-musl",
        "CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER": "musl-gcc",
        "CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER": "musl-gcc",
        "CARGO_BUILD_JOBS": "2",
    }
    subprocess.run(command, cwd=ROOT, env=env, check=True, timeout=30)
    argv, _, environment = record.read_text().partition("---\n")
    assert argv.split() == [
        "sync",
        "--locked",
        "--extra",
        "dev",
        "--all-packages",
    ]
    names = {line.split("=", 1)[0] for line in environment.splitlines() if "=" in line}
    assert "CARGO_BUILD_TARGET" not in names
    assert not [n for n in names if n.startswith("CARGO_TARGET_") and n.endswith("_LINKER")]
    # Only the target goes: the rest of the build environment still reaches maturin.
    assert "CARGO_BUILD_JOBS=2" in environment.splitlines()
