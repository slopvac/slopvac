"""A model of the required gate: scripts/ci/ci_plan.py, then the shared ci-gate verdict.

test.yml's `changes` job runs ci_plan.py to write the plan, and its `ci-gate` job calls
srobroek/ci-workflows' ci-gate.yml with `plan-adapter: booleans` (the default). `verdict`
follows that workflow's documented rules at the pinned v1.2.0 (docs/ci-gate.md): the
planner succeeded with a JSON object of booleans whose keys equal the gated jobs, every
selected job succeeded, every other one skipped, and a draft pull request fails. The
messages copy that workflow's, so a test can name the job a verdict failed on.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
from collections.abc import Mapping
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PLAN_SCRIPT = ROOT / "scripts" / "ci" / "ci_plan.py"
DRAFT_MESSAGE = "draft PR: CI did not run. Mark the PR ready for review."


def run_plan(env: Mapping[str, str], tmp: Path) -> tuple[dict | None, str]:
    """Run ci_plan.py; return its plan (None when it failed) and its stdout."""
    out = tmp / "github-output"
    out.write_text("")
    proc = subprocess.run(
        [sys.executable, str(PLAN_SCRIPT)],
        env={**os.environ, **env, "GITHUB_OUTPUT": str(out)},
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        return None, proc.stdout + proc.stderr
    (line,) = [entry for entry in out.read_text().splitlines() if entry.startswith("plan=")]
    return json.loads(line.removeprefix("plan=")), proc.stdout


def verdict(
    needs: Mapping[str, Mapping[str, str]],
    plan: object,
    *,
    planner: str = "changes",
    draft: bool = False,
) -> list[str]:
    """The problems ci-gate reports; an empty list is a pass."""
    if draft:
        return [DRAFT_MESSAGE]
    if planner not in needs:
        return [f"{planner}: not in needs"]
    if needs[planner]["result"] != "success":
        return [f"{planner}: {needs[planner]['result']}"]
    if not isinstance(plan, dict):
        return [f"{planner}: no plan"]
    jobs = sorted(name for name in needs if name != planner)
    if sorted(plan) != jobs:
        return [
            f"plan keys {','.join(sorted(plan))} differ from the gated jobs {','.join(jobs)}"
        ]
    problems = [
        f"{name}: plan value {json.dumps(value)} is not a boolean"
        for name, value in plan.items()
        if not isinstance(value, bool)
    ]
    for name in jobs:
        result = needs[name]["result"]
        if plan[name] is True and result != "success":
            problems.append(f"{name}: selected, result {result}")
        elif plan[name] is not True and result != "skipped":
            problems.append(f"{name}: not selected, result {result}")
    return problems
