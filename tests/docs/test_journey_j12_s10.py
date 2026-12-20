"""J12 S10 must enforce exit 1 and a fresh report for each PNG fixture.

The step's shell block runs for real against a stub `slopvac`. A run that exits with another
status, or that writes no report, must fail the step even when an earlier fixture left a report.
"""

from __future__ import annotations

import re
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
JOURNEY = ROOT / "docs/journeys/J12-diagrams/journey.md"
JLIB = ROOT / "docs/journeys/lib/sv.sh"

# The stub writes the `--out` file when STUB_WRITE allows it for the fixture, then exits STUB_RC.
STUB = """#!/bin/sh
while [ $# -gt 0 ]; do
  case $1 in --out) out=$2; shift ;; png/*) fixture=${1#png/} ;; esac
  shift
done
case " $STUB_WRITE " in *" $fixture "*) printf '%s\\n' "$fixture" > "$out" ;; esac
exit "${STUB_RC:-1}"
"""
FIXTURES = "long.drawio.png long.excalidraw.png long.png"


def s10_block() -> str:
    text = JOURNEY.read_text(encoding="utf-8")
    section = re.search(r"^### S10 .*?(?=^## )", text, re.S | re.M)
    assert section, "S10 not found"
    block = re.search(r"^```sh\n(.*?)^```$", section.group(0), re.S | re.M)
    assert block, "S10 shell block not found"
    return block.group(1)


def run_step(tmp_path: Path, write: str, rc: str = "1", stale: bool = False) -> subprocess.CompletedProcess[str]:
    work = tmp_path / "work/j12"
    (work / "png").mkdir(parents=True)
    stub = tmp_path / "slopvac"
    stub.write_text(STUB)
    stub.chmod(0o755)
    if stale:
        # A report left by an earlier run, in the old shared name and the per-fixture name.
        for name in ["r.json", *(f"r-{f}.json" for f in FIXTURES.split())]:
            (work / name).write_text("stale\n")
        (tmp_path / "work/rep12.txt").write_text("F core:prose-inflation.slop-lexicon 1:1\n")
    # `rep` stands for the helper of the journey's Preconditions: it prints one finding per report.
    script = (
        'set -eu\nREP="$JROOT/work/rep12.txt"\n'
        'rep() { printf "F core:prose-inflation.slop-lexicon 1:1 %s\\n" "$(cat "$1")" > "$REP"; }\n'
        f"{s10_block()}"
    )
    env = {
        "PATH": "/usr/bin:/bin",
        "JROOT": str(tmp_path),
        "JLIB": str(JLIB),
        "SLOPVAC": str(stub),
        "STUB_WRITE": write,
        "STUB_RC": rc,
    }
    return subprocess.run(["sh", "-c", script], env=env, capture_output=True, text=True, check=False, cwd=work)


def test_step_passes_when_every_fixture_exits_1_with_its_own_report(tmp_path: Path) -> None:
    done = run_step(tmp_path, FIXTURES)
    assert done.returncode == 0, done.stdout + done.stderr


@pytest.mark.parametrize("rc", ["0", "2"])
def test_step_fails_when_the_exit_status_is_not_1(tmp_path: Path, rc: str) -> None:
    done = run_step(tmp_path, FIXTURES, rc=rc)
    assert done.returncode != 0
    assert f"exit {rc}, expected 1" in done.stdout


def test_step_fails_when_a_fixture_writes_no_report_despite_stale_reports(tmp_path: Path) -> None:
    done = run_step(tmp_path, "long.drawio.png", stale=True)
    assert done.returncode != 0
    assert "long.excalidraw.png: no report written" in done.stdout
    assert "long.png: no report written" in done.stdout
    assert "long.drawio.png: no report written" not in done.stdout
