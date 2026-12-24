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
from typing import NamedTuple

ROOT = Path(__file__).resolve().parents[2]
GATES_FILE = ROOT / "docs" / "host-gates.toml"
ENV_REPORT = "SLOPVAC_HOST_TESTS_JUNIT"


class HostTest(NamedTuple):
    """One nextest test: its binary id (`slopvac`, `slopvac::it`) and its name within it."""

    binary: str
    name: str


def load_gates(path: Path = GATES_FILE) -> dict[str, tuple[HostTest, ...]]:
    """Each gate with its tests, read from `[gate.<id>.tests]` tables of binary id -> names."""
    raw = tomllib.loads(path.read_text(encoding="utf-8"))
    unknown = set(raw) - {"gate"}
    if unknown:
        raise SystemExit(f"{path.name}: unknown key(s) {', '.join(sorted(unknown))}")
    gates: dict[str, tuple[HostTest, ...]] = {}
    for gate, body in raw.get("gate", {}).items():
        by_binary = body.get("tests")
        if (
            set(body) != {"tests"}
            or not isinstance(by_binary, dict)
            or not by_binary
            or not all(
                isinstance(names, list) and names and all(isinstance(n, str) for n in names)
                for names in by_binary.values()
            )
        ):
            raise SystemExit(
                f"{path.name}: gate {gate} needs a `tests` table of binary id -> non-empty"
                " list of test names, and no other key"
            )
        gates[gate] = tuple(
            HostTest(binary, name) for binary, names in by_binary.items() for name in names
        )
    return gates


_NOT_PASS = ("failure", "error", "skipped", "flakyFailure", "flakyError", "rerunFailure")


def test_results(report: Path) -> dict[HostTest, bool]:
    """Each test case (its classname is the binary id) -> whether it passed, from a JUnit report.

    A report that cannot be read or parsed, or that holds one identity twice, aborts the
    build: a gate never opens on a report that two records of one test can contradict.
    """
    try:
        root = ET.parse(report).getroot()
    except (OSError, ET.ParseError) as err:
        raise SystemExit(f"host-test report {report}: {err}") from err
    results: dict[HostTest, bool] = {}
    for case in root.iter("testcase"):
        identity = HostTest(case.get("classname", ""), case.get("name", ""))
        if identity in results:
            raise SystemExit(
                f"host-test report {report}: {identity.binary} {identity.name} appears more than once"
            )
        results[identity] = not any(case.find(tag) is not None for tag in _NOT_PASS)
    return results


def passed_tests(report: Path) -> frozenset[HostTest]:
    """The identity of every test case that passed in a JUnit report."""
    return frozenset(t for t, ok in test_results(report).items() if ok)


def report_from_env(env: Mapping[str, str] | None = None) -> Path | None:
    value = (os.environ if env is None else env).get(ENV_REPORT)
    return Path(value) if value else None


def open_gates(
    gates: Mapping[str, tuple[HostTest, ...]], report: Path | None
) -> frozenset[str]:
    """The gates whose tests all passed in ``report``. No report opens none."""
    if report is None:
        return frozenset()
    passed = passed_tests(report)
    return frozenset(g for g, tests in gates.items() if all(t in passed for t in tests))


def nextest_filter(gates: Mapping[str, tuple[HostTest, ...]]) -> str:
    """A nextest filter expression that selects exactly the tests that the gates name."""
    terms = []
    for tests in gates.values():
        for binary, name in tests:
            terms.append(f"(binary_id({binary}) & test(={name}))")
    return " | ".join(sorted(set(terms)))


if __name__ == "__main__":
    import sys

    if sys.argv[1:] != ["nextest-filter"]:
        raise SystemExit("usage: host_gates.py nextest-filter")
    print(nextest_filter(load_gates()))
