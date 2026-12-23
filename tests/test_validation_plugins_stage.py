"""scripts/validation-plugins/stage.sh publishes a managed Python copy only when it is complete."""

import os
import shutil
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parent.parent
STAGE = ROOT / "scripts" / "validation-plugins" / "stage.sh"
WHEEL = "slopvac_plugin-1.0.0-py3-none-any.whl"


def stage(out: Path, wheel_readable: bool) -> subprocess.CompletedProcess:
    """Stage py-tagger with `--skip-build` over a fake SDK wheel; no uv is run."""
    wheels = out / ".python" / "wheels"
    wheels.mkdir(parents=True)
    wheel = wheels / WHEEL
    wheel.write_bytes(b"not a real wheel")
    if not wheel_readable:
        wheel.chmod(0)
    uv = out / "uv"
    uv.write_text("#!/bin/sh\nexit 0\n")
    uv.chmod(0o755)
    env = {**os.environ, "UV": str(uv)}
    env.pop("CI", None)
    return subprocess.run(
        ["bash", str(STAGE), "--out", str(out), "--skip-build", "py-tagger"],
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )


@pytest.mark.skipif(shutil.which("bash") is None, reason="needs bash")
def test_a_complete_managed_copy_holds_the_plugin_the_lock_and_its_wheel(tmp_path):
    result = stage(tmp_path, wheel_readable=True)
    assert result.returncode == 0, result.stderr
    managed = tmp_path / "managed" / "py-tagger"
    assert (managed / "plugin.py").is_file()
    assert (managed / "wheels" / WHEEL).is_file()
    lock = (managed / "pylock.toml").read_text()
    assert f'path = "wheels/{WHEEL}"' in lock
    assert not list(tmp_path.glob(".stage.*"))


@pytest.mark.skipif(os.geteuid() == 0, reason="root reads a mode 000 file")
def test_an_interrupted_stage_publishes_no_managed_copy(tmp_path):
    result = stage(tmp_path, wheel_readable=False)
    try:
        assert result.returncode != 0
        assert not (tmp_path / "managed" / "py-tagger").exists(), "a manifest-only copy"
        assert not (tmp_path / "py-tagger").exists()
    finally:
        (tmp_path / ".python" / "wheels" / WHEEL).chmod(0o644)
