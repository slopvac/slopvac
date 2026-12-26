"""The no-argument run of tests/a11y/check-report.mjs reads the reviewed HTML report snapshots.

a11y.yml runs the script with no file, so it checks its default inputs. A moved or renamed
snapshot makes that run a setup error (exit 2), and the explicit-fixture self-test still
passes. The axe run itself is in a11y.yml; this offline check needs no browser.
"""

from __future__ import annotations

import re
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
SCRIPT = REPO / "tests" / "a11y" / "check-report.mjs"
SNAPSHOTS = REPO / "crates" / "slopvac-report" / "tests" / "it" / "snapshots"


def test_the_default_inputs_are_the_two_html_snapshots_of_the_report_it_binary():
    text = SCRIPT.read_text(encoding="utf-8")
    (directory,) = re.findall(r"^const snapshots = path\.join\(here, (.+)\);$", text, re.M)
    parts = re.findall(r'"([^"]+)"', directory)
    assert SCRIPT.parent.joinpath(*parts).resolve() == SNAPSHOTS
    inputs = re.findall(r'^  path\.join\(snapshots, "([^"]+)"\),$', text, re.M)
    assert inputs == [
        "it__snapshots_all_formats__html.snap",
        "it__snapshots_all_formats__binary_html.snap",
    ]
    assert all((SNAPSHOTS / name).is_file() for name in inputs)
