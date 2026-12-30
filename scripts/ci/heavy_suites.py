#!/usr/bin/env python3
"""Each Rust suite the release gate once ran itself passed in the heavy tier's own run.

The release gate ran six Rust suites as nextest items, each with `--no-tests=fail`: golden,
accuracy, the compatibility preserve rows, conformance, the HTML report snapshots and
migration end-to-end. They now run inside `heavy` (heavy.yml) in the merge queue entry of every
release PR, under the broad `ci` and `nightly` profiles, where a suite whose tests were all
deleted or renamed would drop out with the rest still green. release-build.yml's
`heavy-suites` job runs this script on the JUnit reports of heavy's linux-x64 partitions: the
tests that run did, not a second run. It fails unless each suite has at least one testcase
that ran and passed.

    python3 scripts/ci/heavy_suites.py DIR

reads the report of each profile in PROFILES from each partition in PARTITIONS under DIR.
Exit 0 when every suite passed a test, 1 when one did not, 2 when a report is missing or
cannot be read.
"""

from __future__ import annotations

import re
import sys
import xml.etree.ElementTree as ET
from collections.abc import Iterable
from pathlib import Path

# The module filter of the old gate items: one leading module, the former test file of an
# `it` binary, may stand before the suite's path.
_MODULE = r"^([a-z0-9_]+::)?"
# The tier prefix of .config/nextest.toml: a name segment that starts with `heavy_` or
# `nightly_` moves the test to another profile, so a suite segment may carry one and still
# name its suite.
_TIER = r"((heavy|nightly)_)?"

# Per suite: the binary its tests must be in (None for any) and the test-name pattern, the
# selectors the gate items used, with a tier prefix allowed on each suite segment.
SUITES: dict[str, tuple[str | None, re.Pattern[str]]] = {
    "golden": (None, re.compile(_MODULE + _TIER + "golden::")),
    "accuracy": (None, re.compile(_MODULE + _TIER + "accuracy::")),
    "compat-preserve": (None, re.compile(_MODULE + _TIER + "compat::" + _TIER + "preserve")),
    "conformance": (None, re.compile(_MODULE + _TIER + "conformance::")),
    "html-snapshots": (
        "slopvac-report::it",
        re.compile("^" + _TIER + "snapshots_all_formats::" + _TIER + "(binary_)?html$"),
    ),
    "migration-e2e": (None, re.compile(_MODULE + _TIER + "migration_e2e::")),
}

# A testcase with one of these children did not pass. nextest writes `flakyFailure` and
# `rerunFailure` beside a final pass, so those still count as passed.
_NOT_PASSED = ("failure", "error", "skipped")

# The artifacts release-build.yml's heavy-suites job downloads into DIR, one per linux-x64
# partition of heavy.yml, and the nextest profiles whose report each one holds: heavy.yml's
# upload step keeps `target/nextest/<profile>/junit.xml`, so a report lands at
# `DIR/<partition>/<profile>/junit.xml`. Apart from the perf, TypeScript referee and validation
# plugin selections, which run in profiles of their own, .config/nextest.toml runs every test in
# one of the two: a `nightly_` name segment picks `nightly`, and the rest run in `ci`.
PARTITIONS = ("junit-linux-x64-1of2", "junit-linux-x64-2of2")
PROFILES = ("ci", "nightly")


def passed_tests(report: Path) -> set[tuple[str, str]]:
    """The (binary id, test name) pairs that passed in one nextest JUnit report."""
    root = ET.parse(report).getroot()
    return {
        (case.get("classname", ""), case.get("name", ""))
        for case in root.iter("testcase")
        if not any(case.find(tag) is not None for tag in _NOT_PASSED)
    }


def missing_suites(tests: Iterable[tuple[str, str]]) -> list[str]:
    """The suites none of ``tests`` belongs to, in the order of SUITES."""
    listed = list(tests)
    return [
        suite
        for suite, (binary, pattern) in SUITES.items()
        if not any(
            (binary is None or found == binary) and pattern.search(name)
            for found, name in listed
        )
    ]


def main(argv: list[str] | None = None) -> int:
    args = sys.argv[1:] if argv is None else argv
    if len(args) != 1:
        print("usage: heavy_suites.py DIR", file=sys.stderr)
        return 2
    root = Path(args[0])
    reports = [root / p / profile / "junit.xml" for p in PARTITIONS for profile in PROFILES]
    absent = [report for report in reports if not report.is_file()]
    for report in absent:
        print(f"error: no report at {report}", file=sys.stderr)
    if absent:
        return 2
    tests: set[tuple[str, str]] = set()
    for report in reports:
        try:
            tests |= passed_tests(report)
        except ET.ParseError as err:
            print(f"error: cannot read {report}: {err}", file=sys.stderr)
            return 2
    missing = missing_suites(tests)
    for suite in missing:
        print(f"error: no test of the {suite} suite passed in the heavy tier", file=sys.stderr)
    if missing:
        return 1
    print(f"every suite passed a test ({len(tests)} passed tests in {len(reports)} reports)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
