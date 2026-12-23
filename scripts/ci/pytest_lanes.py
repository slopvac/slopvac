"""The pytest lanes of the CI `test-*` jobs: which roots and ignores each job passes to pytest.

The pytest suite splits into three lanes, so that each installs only what its tests need. The
`sdk` and `contracts` lanes, with the live diagram adapter test, run one after another as steps
of the `pytest` job in test.yml; `tools` runs as the separate `test-tools` job, beside it:

* `sdk`: the plugin SDK package tests. Needs Python, uv and Node.
* `tools`: the repository tooling tests under tests/. Needs the pinned toolchain, cargo-delta,
  nextest, minisign and Node, and no built binary.
* `contracts`: the tests that run the built `slopvac` binary (tests/contract and the files in
  CONTRACT_FILES), or the pinned Vale. Needs the binary, Vale, nextest and Node.

`full` is the union of the three: the roots that the queue, the nightly run and the release
gate cover. tests/test_ci_pytest_lanes.py checks that the lanes together cover every test
file exactly once.

`tools` and `sdk` run with SLOPVAC_REQUIRE_BIN=1 and no binary, so a test that needs the
binary and sits in the wrong lane fails there instead of skipping.

Usage: `python3 scripts/ci/pytest_lanes.py LANE` prints one pytest argument per line.
"""

from __future__ import annotations

import sys

SDK_ROOT = "packages/slopvac-plugin/tests"
TESTS_ROOT = "tests"
CONTRACT_ROOT = "tests/contract"
# tests/docs runs in docs-site.yml, where the Rust cache is warm.
DOCS_ROOT = "tests/docs"

# Test files outside tests/contract that need the built binary or the pinned Vale. Without
# either they fail under SLOPVAC_REQUIRE_BIN=1 or skip.
CONTRACT_FILES = (
    "tests/test_action_v3.py",
    "tests/test_binary_bench.py",
    "tests/test_evals_runner.py",
    "tests/test_evals_strings.py",
    "tests/test_fork_review.py",
    "tests/test_prime_prose_gate.py",
)

LANES = ("sdk", "tools", "contracts", "full")


def lane_args(lane: str) -> list[str]:
    """The pytest roots and `--ignore` options of `lane`."""
    ignores = [f"--ignore={DOCS_ROOT}"]
    if lane == "sdk":
        return [SDK_ROOT]
    if lane == "contracts":
        return [CONTRACT_ROOT, *CONTRACT_FILES]
    if lane == "tools":
        ignores += [f"--ignore={path}" for path in (CONTRACT_ROOT, *CONTRACT_FILES)]
        return [*ignores, TESTS_ROOT]
    if lane == "full":
        return [*ignores, TESTS_ROOT, SDK_ROOT]
    raise ValueError(f"unknown lane {lane!r}; expected one of {', '.join(LANES)}")


def main(argv: list[str]) -> int:
    if len(argv) != 2 or argv[1] not in LANES:
        print(f"usage: pytest_lanes.py {{{'|'.join(LANES)}}}", file=sys.stderr)
        return 2
    print("\n".join(lane_args(argv[1])))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
