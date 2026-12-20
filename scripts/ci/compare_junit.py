#!/usr/bin/env python3
"""Compare the node IDs and outcomes of two JUnit reports.

The CI speed-up pilots run the same tests in another way (nextest partitions,
an optimized profile). A collection total cannot show that they run the same tests: one test
dropped and another added keeps the total, and two tests can swap outcomes. This script
compares each test case with its outcome (`passed`, `failed`, `error`, `xfailed` or
`skipped`).

A case is keyed by its `file`, `classname` and `name` attributes. pytest's default report
leaves out `file`, and its `classname` encodes `tests/foo/test_bar.py` and
`tests/foo.test_bar.py` the same way, so a pytest comparison needs both reports written with
`-o junit_family=xunit1`, which records the file. A report without `file` (nextest) keys on
`classname` and `name` alone; when one report has `file` and the other does not, every key
differs and the comparison fails.

Usage: compare_junit.py BASELINE.xml CANDIDATE.xml

Exit 0 when both reports hold the same node IDs with the same outcomes, 1 when they differ
(each difference is printed), 2 when a report cannot be read or holds no test case.
"""

from __future__ import annotations

import sys
import xml.etree.ElementTree as ET
from collections import Counter
from pathlib import Path


def outcome(case: ET.Element) -> str:
    """`error`, `failed`, `xfailed`, `skipped` or `passed`; a test holding several takes the first.

    pytest reports an expected failure as `<skipped type="pytest.xfail">`, so it is told
    apart from a skip by that type.
    """
    for tag, name in (("error", "error"), ("failure", "failed")):
        if case.find(tag) is not None:
            return name
    skipped = case.find("skipped")
    if skipped is not None:
        return "xfailed" if skipped.get("type") == "pytest.xfail" else "skipped"
    return "passed"


def node_id(case: ET.Element) -> str:
    """`file::classname::name`, or `classname::name` when the report leaves out `file`."""
    parts = [case.get("file", ""), case.get("classname", ""), case.get("name", "")]
    return "::".join(parts if parts[0] else parts[1:])


def read_cases(path: Path) -> Counter[tuple[str, str]]:
    """Count `(node ID, outcome)` pairs; a repeated node ID counts each time."""
    root = ET.parse(path).getroot()
    cases = Counter((node_id(case), outcome(case)) for case in root.iter("testcase"))
    if not cases:
        raise ValueError(f"{path} holds no test case")
    return cases


def differences(baseline: Counter, candidate: Counter) -> list[str]:
    lines = []
    for (node, got), n in sorted((baseline - candidate).items()):
        other = sorted({o for (m, o) in candidate if m == node})
        note = f"candidate: {', '.join(other)}" if other else "candidate: missing"
        lines.append(f"baseline only: {node} [{got}] x{n} ({note})")
    for (node, got), n in sorted((candidate - baseline).items()):
        other = sorted({o for (m, o) in baseline if m == node})
        note = f"baseline: {', '.join(other)}" if other else "baseline: missing"
        lines.append(f"candidate only: {node} [{got}] x{n} ({note})")
    return lines


def main(argv: list[str]) -> int:
    if len(argv) != 2:
        print("usage: compare_junit.py BASELINE.xml CANDIDATE.xml", file=sys.stderr)
        return 2
    try:
        baseline, candidate = (read_cases(Path(a)) for a in argv)
    except (OSError, ET.ParseError, ValueError) as err:
        print(f"compare_junit: {err}", file=sys.stderr)
        return 2
    lines = differences(baseline, candidate)
    for line in lines:
        print(line)
    if lines:
        print(f"{len(lines)} difference(s)")
        return 1
    print(f"same: {sum(baseline.values())} test cases, same node IDs and outcomes")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
