"""The prose gate trusts the repository's `terms` plugin by a pinned hash, and only by it.

The gate runs in a fresh state directory that records no trust. It names the hash in
`SLOPVAC_TRUST`, read from `.slopvac/ci-trust.txt`, which `scripts/generated.py` keeps in step
with `plugins/terms`. These tests run the built binary, so they belong to the contracts lane.
"""

from __future__ import annotations

import json
import os
import subprocess
from pathlib import Path

from tests.real_binary import slopvac_binary  # noqa: F401  (fixture)

ROOT = Path(__file__).resolve().parents[2]
PIN = ROOT / ".slopvac" / "ci-trust.txt"


def _lint_in_empty_state(binary: Path, tmp_path: Path, trust: str | None) -> tuple[int, set]:
    """Lint one document of this repository with no recorded trust; return exit and codes."""
    env = {
        "PATH": os.environ.get("PATH", ""),
        "HOME": str(tmp_path),
        "XDG_DATA_HOME": str(tmp_path / "data"),
        "XDG_STATE_HOME": str(tmp_path / "state"),
        "XDG_CONFIG_HOME": str(tmp_path / "config"),
        "XDG_CACHE_HOME": str(tmp_path / "cache"),
        "SLOPVAC_NO_UPDATE_CHECK": "1",
        "SLOPVAC_OFFLINE": "1",
    }
    if trust is not None:
        env["SLOPVAC_TRUST"] = trust
    done = subprocess.run(
        [str(binary), "lint", "SUPPORT.md", "--format", "json"],
        cwd=ROOT, env=env, capture_output=True, text=True, timeout=60, check=False,
    )
    report = json.loads(done.stdout)
    return done.returncode, {n.get("code") for n in report.get("notices", [])}


def test_the_prose_gate_trusts_the_terms_plugin_by_its_pinned_hash(slopvac_binary, tmp_path):  # noqa: F811
    pinned = PIN.read_text(encoding="utf-8").strip()
    assert pinned.startswith("sha256:")
    code, notices = _lint_in_empty_state(slopvac_binary, tmp_path / "with", pinned)
    assert "plugin-untrusted" not in notices
    assert code == 0


def test_the_prose_gate_fails_with_plugin_untrusted_without_the_pinned_hash(
    slopvac_binary, tmp_path  # noqa: F811
):
    code, notices = _lint_in_empty_state(slopvac_binary, tmp_path / "without", None)
    assert code == 2
    assert "plugin-untrusted" in notices
