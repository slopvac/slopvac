"""The pin check prints the version in use, falling back to the mise.toml pin."""

from __future__ import annotations

import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def test_rows_show_current_pin_on_the_left() -> None:
    done = subprocess.run(
        [
            "jq",
            "-r",
            "-f",
            str(ROOT / "scripts/ci/pin-rows.jq"),
            str(ROOT / "tests/fixtures/pin_check/mise-outdated.json"),
        ],
        check=True,
        capture_output=True,
        text=True,
    )
    assert done.stdout.splitlines() == [
        "- python: 3.14 -> 3.15",
        "- uv: 0.11.2 -> 0.11.5",
    ]
