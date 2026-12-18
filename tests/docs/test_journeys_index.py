"""The checked-in journeys INDEX.md equals what `journeys.py index` generates."""

from __future__ import annotations

import shutil
import subprocess
import sys
from pathlib import Path

JOURNEYS = Path(__file__).resolve().parents[2] / "docs/journeys"


def test_index_is_current(tmp_path: Path) -> None:
    copy = tmp_path / "journeys"
    shutil.copytree(JOURNEYS, copy)
    subprocess.run(
        [sys.executable, str(copy / "journeys.py"), "index", str(copy)],
        check=True,
        capture_output=True,
    )
    assert (copy / "INDEX.md").read_text(encoding="utf-8") == (
        JOURNEYS / "INDEX.md"
    ).read_text(encoding="utf-8")
