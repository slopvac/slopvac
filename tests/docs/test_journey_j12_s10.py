"""Step S10 of journey J12 enforces exit 1 and a fresh report for each PNG fixture."""

from __future__ import annotations

import os
import re
import stat
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
JOURNEY = ROOT / "docs" / "journeys" / "J12-diagrams" / "journey.md"
JLIB = ROOT / "docs" / "journeys" / "lib" / "sv.sh"

# Stands in for the CLI. FAKE_MODE picks the behaviour: "ok" exits 1 with a report that holds the
# findings of the fixture, "exit0" exits 0 with the same report, and "no-report" exits 1 but
# writes no report for `long.excalidraw.png`, so a stale `r.json` of the previous fixture stays.
FAKE_SLOPVAC = """\
#!/bin/sh
out=
for a in "$@"; do
  if [ "$prev" = --out ]; then out=$a; fi
  prev=$a
  last=$a
done
name=$(basename "$last")
if [ "$FAKE_MODE" = no-report ] && [ "$name" = long.excalidraw.png ]; then exit 1; fi
{
  echo "F core:diagram.label-run-on 1:1 x y"
  if [ "$name" = long.png ]; then echo "F core:diagram.note-long 1:1 x y"; fi
} > "$out"
if [ "$FAKE_MODE" = exit0 ]; then exit 0; fi
exit 1
"""

# Stands in for `jfixtures.py report`: prints the report lines, and nothing for a missing file.
FAKE_JFIX = """\
import sys
from pathlib import Path

if sys.argv[1] == "report" and Path(sys.argv[2]).exists():
    sys.stdout.write(Path(sys.argv[2]).read_text())
"""


def s10_block() -> str:
    text = JOURNEY.read_text()
    section = text.split("### S10 ", 1)[1].split("\n### ", 1)[0]
    match = re.search(r"```sh\n(.*?)```", section, re.DOTALL)
    assert match, "S10 has no sh block"
    return match.group(1)


def run_step(tmp_path: Path, mode: str) -> subprocess.CompletedProcess[str]:
    jroot = tmp_path / "jroot"
    (jroot / "work" / "j12" / "png").mkdir(parents=True)
    (jroot / "venv" / "bin").mkdir(parents=True)
    (jroot / "venv" / "bin" / "python").symlink_to(sys.executable)
    jfix = jroot / "jfix.py"
    jfix.write_text(FAKE_JFIX)
    slopvac = jroot / "slopvac"
    slopvac.write_text(FAKE_SLOPVAC)
    slopvac.chmod(slopvac.stat().st_mode | stat.S_IXUSR)
    script = (
        'REP="$JROOT/work/rep12.txt"\n'
        'rep() { "$VENV/bin/python" "$JFIX" report "$1" > "$REP"; }\n' + s10_block()
    )
    env = {
        "PATH": os.environ["PATH"],
        "JROOT": str(jroot),
        "JLIB": str(JLIB),
        "JFIX": str(jfix),
        "VENV": str(jroot / "venv"),
        "SLOPVAC": str(slopvac),
        "FAKE_MODE": mode,
    }
    return subprocess.run(
        ["sh", "-e", "-c", script], env=env, capture_output=True, text=True, check=False
    )


def test_s10_passes_when_every_fixture_exits_1_with_its_own_report(tmp_path: Path) -> None:
    result = run_step(tmp_path, "ok")
    assert result.returncode == 0, result.stdout + result.stderr


def test_s10_fails_when_a_fixture_exits_0(tmp_path: Path) -> None:
    result = run_step(tmp_path, "exit0")
    assert result.returncode != 0, result.stdout
    assert "want 1" in result.stdout


def test_s10_does_not_reuse_the_report_of_the_previous_fixture(tmp_path: Path) -> None:
    result = run_step(tmp_path, "no-report")
    assert result.returncode != 0, result.stdout
    assert "long.excalidraw.png: no label-run-on finding" in result.stdout
