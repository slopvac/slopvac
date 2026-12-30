"""Run scripts/ci/ci_plan.py the way the `changes` job in test.yml runs it.

The shared ci-gate (sjors-agentic/ci-workflows) reads the plan this script writes. Its own
verdict rules are tested in that repository; these helpers let a test check the plan, and
the caller's wiring around it.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
from collections.abc import Mapping
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PLAN_SCRIPT = ROOT / "scripts" / "ci" / "ci_plan.py"
WHOLE = {"RUST_SCOPE": "all", "RUST_MODIFIED": "--workspace", "RUST_AFFECTED": "--workspace"}
# The release inputs of a merge_group entry that neither moves the root release tag nor
# matches the `release-build` class; ci_plan.py fails a merge_group plan without them.
UNCHANGED_RELEASE = {"RELEASE_BUILD": "false", "RELEASE_TAG": "rc/v0", "BASE_RELEASE_TAG": "rc/v0"}


def unnarrowed_mode(env: Mapping[str, str]) -> str:
    """The Rust test mode scripts/ci/rust_test_filter.py writes when no path narrows it.

    `none` for a pull request whose `rust` class did not match and that nothing forced,
    else `all`.
    """
    closed = (
        env.get("EVENT_NAME") == "pull_request"
        and env.get("FORCE_ALL") != "true"
        and env.get("RUST") != "true"
    )
    return "none" if closed else "all"


def run_plan_outputs(env: Mapping[str, str]) -> tuple[dict[str, str] | None, str]:
    """Run ci_plan.py; return the `name=value` lines it wrote to GITHUB_OUTPUT.

    An `env` without RUST_TESTS_MODE gets the unnarrowed mode for its flags, and one without
    the release inputs gets an unchanged root release tag and no `release-build` match. The
    first element is None when the script failed; the second is its output.
    """
    env = {"RUST_TESTS_MODE": unnarrowed_mode(env), **UNCHANGED_RELEASE, **env}
    with tempfile.TemporaryDirectory() as where:
        out = Path(where) / "github-output"
        out.write_text("")
        proc = subprocess.run(
            [sys.executable, str(PLAN_SCRIPT)],
            env={**os.environ, **env, "GITHUB_OUTPUT": str(out)},
            capture_output=True,
            text=True,
            check=False,
        )
        text = out.read_text()
    if proc.returncode != 0:
        return None, proc.stdout + proc.stderr
    written = dict(entry.split("=", 1) for entry in text.splitlines())
    return written, proc.stdout


def run_plan(env: Mapping[str, str]) -> tuple[dict | None, str]:
    """Run ci_plan.py; return its plan (None when it failed) and its output."""
    written, printed = run_plan_outputs(env)
    if written is None:
        return None, printed
    return json.loads(written["plan"]), printed
