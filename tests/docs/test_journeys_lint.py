"""`journeys.py lint` checks a run's step ids against the journey version the run records."""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

JOURNEYS = Path(__file__).resolve().parents[2] / "docs/journeys"

JOURNEY = """---
id: J99
title: Demo
version: 2
status: draft
last_reviewed: 2026-12-22
---

### S1 -- First {#S1}
"""

RUN = """---
journey: J99
journey_version: {version}
result: pass
steps: {{{steps}}}
---
"""


def lint(tmp_path: Path, version: int, steps: str) -> subprocess.CompletedProcess[str]:
    jdir = tmp_path / "J99-demo"
    (jdir / "runs").mkdir(parents=True)
    (jdir / "journey.md").write_text(JOURNEY, encoding="utf-8")
    (jdir / "runs" / "r.md").write_text(
        RUN.format(version=version, steps=steps), encoding="utf-8"
    )
    return subprocess.run(
        [sys.executable, str(JOURNEYS / "journeys.py"), "lint", str(tmp_path)],
        capture_output=True,
        text=True,
        check=False,
    )


def test_older_run_may_name_a_retired_step(tmp_path: Path) -> None:
    done = lint(tmp_path, 1, "S1: pass, S12a: fail")
    assert done.returncode == 0, done.stdout


def test_current_run_must_name_existing_steps(tmp_path: Path) -> None:
    done = lint(tmp_path, 2, "S1: pass, S12a: fail")
    assert done.returncode == 1
    assert "unknown step id S12a" in done.stdout


def test_run_cannot_claim_a_newer_version(tmp_path: Path) -> None:
    done = lint(tmp_path, 3, "S1: pass")
    assert done.returncode == 1
    assert "journey_version 3 exceeds journey version 2" in done.stdout


def test_run_with_a_repeated_front_matter_key_is_an_error(tmp_path: Path) -> None:
    jdir = tmp_path / "J99-demo"
    (jdir / "runs").mkdir(parents=True)
    (jdir / "journey.md").write_text(JOURNEY, encoding="utf-8")
    run = RUN.format(version=2, steps="S1: pass").replace(
        "result: pass\n", "result: pass\nresult: fail\n"
    )
    (jdir / "runs" / "r.md").write_text(run, encoding="utf-8")
    done = subprocess.run(
        [sys.executable, str(JOURNEYS / "journeys.py"), "lint", str(tmp_path)],
        capture_output=True,
        text=True,
        check=False,
    )
    assert done.returncode == 1
    assert "duplicate key `result`" in done.stdout
