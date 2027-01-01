"""`uvx slopvac` runs the binary that the maturin wheel ships (compat row behavior:uvx-install).

The test builds the release wheel from crates/slopvac, so a plain pytest run leaves it out
(the `uvx_real` marker, pyproject.toml addopts). The release gate's `compat-preserve-python`
item selects `-m compat`, which replaces the addopts selection and runs it.
"""

from __future__ import annotations

import json
import os
import subprocess
import zipfile
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]


@pytest.mark.uvx_real
@pytest.mark.compat("behavior:uvx-install")
def test_uvx_runs_the_binary_of_the_maturin_wheel(tmp_path: Path) -> None:
    dist = tmp_path / "dist"
    _ = subprocess.run(
        ["uv", "build", "--wheel", "--out-dir", str(dist), "crates/slopvac"],
        cwd=ROOT,
        check=True,
    )
    (wheel,) = dist.glob("slopvac-*.whl")
    # The wheel ships the notices of what its binary embeds, the tagger model's among them.
    with zipfile.ZipFile(wheel) as archive:
        (notices,) = [
            name
            for name in archive.namelist()
            if name.endswith(".dist-info/licenses/THIRD-PARTY-NOTICES")
        ]
        assert "CC BY-SA 4.0" in archive.read(notices).decode("utf-8")
    _ = (tmp_path / "ok.md").write_text("# Title\n\nThe cat sat on the mat.\n", encoding="utf-8")
    env = {**os.environ, "SLOPVAC_NO_UPDATE_CHECK": "1"}

    def uvx(*args: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            ["uvx", "--isolated", "--from", str(wheel), "slopvac", *args],
            cwd=tmp_path,
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )

    lint = uvx("lint", "--format", "json", "ok.md")
    assert lint.returncode == 0, lint.stderr
    report = json.loads(lint.stdout)
    assert (report["summary"]["documents"], report["summary"]["passed"]) == (1, True)
    version = uvx("--version")
    assert version.returncode == 0, version.stderr
    assert version.stdout == f"slopvac {report['slopvac_version']}\n"
