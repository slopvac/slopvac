"""Host-test gates: a docs section is published only when its host tests passed.

``docs/host-gates.toml`` maps a gate id to the nextest tests that prove the behavior the
section teaches. The build reads a nextest JUnit report and opens a gate when every test of
it ran and passed. Anything else (no report, a failure, a skip, a test that is not in the
report) leaves the gate shut, so a section never goes out on an unproven claim.
"""

from __future__ import annotations

import os
import tomllib
import xml.etree.ElementTree as ET
from collections.abc import Mapping
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
GATES_FILE = ROOT / "docs" / "host-gates.toml"
ENV_REPORT = "SLOPVAC_HOST_TESTS_JUNIT"


def load_gates(path: Path = GATES_FILE) -> dict[str, tuple[str, ...]]:
    raw = tomllib.loads(path.read_text(encoding="utf-8"))
    unknown = set(raw) - {"gate"}
    if unknown:
        raise SystemExit(f"{path.name}: unknown key(s) {', '.join(sorted(unknown))}")
    gates: dict[str, tuple[str, ...]] = {}
    for gate, body in raw.get("gate", {}).items():
        tests = tuple(body.get("tests", ()))
        if not tests or set(body) != {"tests"}:
            raise SystemExit(
                f"{path.name}: gate {gate} needs a non-empty `tests` list and no other key"
            )
        gates[gate] = tests
    return gates


def passed_tests(report: Path) -> frozenset[str]:
    """The ``<binary id>::<name>`` of every test case that passed in a JUnit report."""
    root = ET.parse(report).getroot()
    passed: set[str] = set()
    for case in root.iter("testcase"):
        if any(
            case.find(tag) is not None
            for tag in ("failure", "error", "skipped", "flakyFailure")
        ):
            continue
        passed.add(f"{case.get('classname')}::{case.get('name')}")
    return frozenset(passed)


def report_from_env(env: Mapping[str, str] | None = None) -> Path | None:
    value = (os.environ if env is None else env).get(ENV_REPORT)
    return Path(value) if value else None


def open_gates(
    gates: Mapping[str, tuple[str, ...]], report: Path | None
) -> frozenset[str]:
    """The gates whose tests all passed in ``report``. No report opens none."""
    if report is None:
        return frozenset()
    passed = passed_tests(report)
    return frozenset(g for g, tests in gates.items() if all(t in passed for t in tests))
