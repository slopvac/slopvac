"""The CI plan: which gated job runs on this event, as one JSON boolean per job id.

The `changes` job in test.yml runs this script after it classifies the diff. The shared
ci-gate.yml (sjors-agentic/ci-workflows) reads the `plan` output and passes only when every
planned job succeeded and every other gated job skipped. Each gated job's `if:` reads the
same classification outputs, so a job id added here must also be in ci-gate's `needs`.

The Rust scope only narrows a pull request. The queue and main, and any run whose
routing was edited, must cover the whole workspace; a scope that breaks that rule fails
this script, and with it the plan.

The `heavy` entry is the heavy test tier (heavy.yml): a manual dispatch only. Pull
requests, the merge queue and the schedule never run it here; nightly.yml and
publish-pypi.yml call heavy.yml themselves.

The pytest suite is three plan keys, `test-sdk`, `test-tools` and `test-contracts`
(scripts/ci/pytest_lanes.py). Each has a path class. A change that matches `code` but no
lane class is unknown and selects all three lanes.

The Rust shards are sized here too: `rust_parts` (a JSON list for the matrix) and
`rust_profile`. Each shard restores the warm rust-cache, builds the test binaries itself
and runs its hash partition, so a shard costs its setup, a workspace build and its tests. A pull request whose affected crates are few runs one leg; a
wider one runs PR_PARTS. The merge queue runs the full `ci` profile in QUEUE_PARTS shards.
The counts come from the JUnit timings of PR run 51054148120 (`ci-pr`, 2,152 summed
test-seconds outside the build-tree binaries) and queue run 51056326953 (`ci`, 3,567,
longest test 44 s), with each test mapped to its hash partition; the PR body of the
archive change holds the arithmetic. `rust-doctests` runs the doctests and the test binaries that build
code inside the run, unsharded.

The `stages` output names the stage of each plan key (sjors-agentic/ci-workflows
docs/test-tiers.md#stages). `fast-gate` judges the fast jobs and ci-gate names the stage
gate, but no job waits for it: the slow jobs start right after `changes`, in parallel with
the static checks, and ci-gate still needs every selected result.
"""

from __future__ import annotations

import json
import os
import sys

# Classification outputs of the `changes` job that the plan reads. The env names are the
# output names in upper case, with dashes as underscores.
FLAGS = (
    "code",
    "py-sdk",
    "py-tools",
    "py-contracts",
    "rust",
    "fuzz-locks",
    "generated",
    "action",
    "lint",
    "docs",
    "diagram-adapter",
    "a11y",
    "docs-site",
    "plugins",
)

# The fast stage: lint, static checks and the quick supply-chain and secrets scans. Every
# other plan key is slow: it runs more than about 2 minutes, or starts late in the queue.
# `quick-lint` also holds the fuzz-lock check as a step, so it takes no runner of its own.
FAST = frozenset(
    {
        "quick-lint",
        "hooks",
        "lint",
        "rust-static",
        "generated",
        "supply-chain",
        "workflow-security",
        "secrets-scan",
        "secrets-tree",
        "queue-dependency-review",
        "plugins",
    }
)


# A shard costs its setup, a workspace build from the warm cache and its tests.
# Six shards for both profiles. Eight finished the tests sooner on paper, but each run then
# asked for eight runners at once under the org cap of 20, and the shards waited for
# them; six free two slots per run and keep a shard at about three minutes. The PR body of
# the archive change holds the 5-, 6- and 8-way arithmetic.
PR_PARTS = 6
QUEUE_PARTS = 6
# A pull request whose affected crates number at most this many runs one leg.
SMALL_SELECTION = 3

LANE_KEYS = {
    "test-sdk": "py-sdk",
    "test-tools": "py-tools",
    "test-contracts": "py-contracts",
}


def env_name(flag: str) -> str:
    return flag.upper().replace("-", "_")


def flag(environ: dict[str, str], name: str) -> bool:
    return environ.get(env_name(name), "") == "true"


def plan(environ: dict[str, str]) -> dict[str, bool]:
    """One boolean per gated job: true when the job must run and succeed."""
    force_all = environ.get("FORCE_ALL", "") == "true"
    # The scanners run on pull requests, merge groups and a dispatch; nightly.yml runs the
    # scheduled full scans.
    event = environ.get("EVENT_NAME", "")
    scans = event != "schedule"

    def on(*names: str) -> bool:
        return force_all or any(flag(environ, n) for n in names)

    heavy = event == "workflow_dispatch"
    # Any `code` change that no lane class claims is unknown: run every lane.
    unknown = flag(environ, "code") and not any(flag(environ, c) for c in LANE_KEYS.values())
    lanes = {key: on(klass) or unknown for key, klass in LANE_KEYS.items()}

    return {
        "heavy": heavy,
        "quick-lint": True,
        "hooks": True,
        "supply-chain": scans,
        "workflow-security": scans,
        "secrets-scan": scans,
        "secrets-tree": scans,
        "queue-dependency-review": event == "merge_group",
        "codeql": event == "workflow_dispatch",
        **lanes,
        "diagram-adapter": on("diagram-adapter"),
        "a11y": on("a11y"),
        "rust-static": on("rust"),
        "generated": on("generated"),
        # Only a push to main warms the cache; the gate skips on a push and never waits on it.
        "rust-cache-warm": event == "push" and on("rust"),
        "rust": on("rust"),
        "rust-doctests": on("rust"),
        "rust-musl-build": on("rust"),
        "rust-msrv": on("rust"),
        "rust-macos-check": on("rust"),
        "action-contract": on("action"),
        "lint": on("lint"),
        "markdown-audit": on("docs"),
        "docs-site": on("docs-site"),
        "plugins": on("plugins"),
    }


def rust_shards(environ: dict[str, str]) -> tuple[list[int], str]:
    """The matrix parts and the nextest profile of the Rust test job."""
    event = environ.get("EVENT_NAME", "")
    if event == "merge_group":
        return list(range(1, QUEUE_PARTS + 1)), "ci"
    affected = environ.get("RUST_AFFECTED", "")
    crates = affected.count("-p ") if affected.startswith("-p ") else None
    if event == "pull_request" and crates is not None and crates <= SMALL_SELECTION:
        return [1], "ci-pr"
    return list(range(1, PR_PARTS + 1)), "ci-pr"


def stages(gated: dict[str, bool]) -> dict[str, str]:
    """The stage of each plan key, `fast` or `slow`, for ci-gate's `stages` input."""
    return {job: "fast" if job in FAST else "slow" for job in gated}


def scope_problems(environ: dict[str, str]) -> list[str]:
    """Why the Rust scope breaks the whole-workspace rule, if it does."""
    force_all = environ.get("FORCE_ALL", "") == "true"
    if not (force_all or flag(environ, "rust")):
        return []
    scope = environ.get("RUST_SCOPE", "")
    modified = environ.get("RUST_MODIFIED", "")
    affected = environ.get("RUST_AFFECTED", "")
    if scope not in ("all", "scoped"):
        return [f"rust scope was {scope!r}, expected all or scoped"]
    if scope == "all" and (modified != "--workspace" or affected != "--workspace"):
        return ["rust scope is all but the cargo arguments are not --workspace"]
    if scope == "scoped" and (
        force_all
        or environ.get("EVENT_NAME", "") != "pull_request"
        or "--workspace" in (modified, affected)
        or not modified.startswith("-p ")
        or not affected.startswith("-p ")
    ):
        return ["rust scope is scoped where the whole workspace must run"]
    return []


def main() -> int:
    environ = dict(os.environ)
    problems = scope_problems(environ)
    for problem in problems:
        print(f"::error::{problem}")
    if problems:
        return 1
    result = plan(environ)
    text = json.dumps(result, separators=(",", ":"), sort_keys=True)
    stage_text = json.dumps(stages(result), separators=(",", ":"), sort_keys=True)
    parts, profile = rust_shards(environ)
    for job, runs in sorted(result.items()):
        print(f"{job}: {'run' if runs else 'skip'} ({stages(result)[job]})")
    output = environ.get("GITHUB_OUTPUT")
    if output:
        with open(output, "a", encoding="utf-8") as out:
            out.write(f"plan={text}\n")
            out.write(f"stages={stage_text}\n")
            out.write(f"heavy={'true' if result['heavy'] else 'false'}\n")
            for key in LANE_KEYS:
                out.write(f"{key}={'true' if result[key] else 'false'}\n")
            out.write(f"rust_parts={json.dumps(parts)}\n")
            out.write(f"rust_parts_total={len(parts)}\n")
            out.write(f"rust_profile={profile}\n")
    else:
        print(text)
    return 0


if __name__ == "__main__":
    sys.exit(main())
