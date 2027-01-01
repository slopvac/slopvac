"""The CI plan: which gated job runs on this event, as one JSON boolean per job id.

The `changes` job in test.yml runs this script after it classifies the diff. The shared
ci-gate.yml (sjors-agentic/ci-workflows) reads the `plan` output and passes only when every
planned job succeeded and every other gated job skipped. Each gated job's `if:` reads the
same classification outputs, so a job id added here must also be in ci-gate's `needs`.

The Rust scope only narrows a pull request. The queue and main, and any run whose
routing was edited, must cover the whole workspace; a scope that breaks that rule fails
this script, and with it the plan.

The `rust-os` entry follows the OS-surface legs that scripts/ci/os_surface.py planned from
the changed files (OS_LEGS): it runs when that list is not empty.

The `heavy` entry is the heavy test tier (heavy.yml): a manual dispatch only. Pull
requests, the merge queue and the schedule never run it here; nightly.yml and
release-build.yml call heavy.yml themselves.

The `release-build` entry is the merge queue's release build (release-build.yml): a
merge_group entry whose diff matches the `release-build` class, or whose manifest gives the root
package another release tag than the manifest of the commit the entry sits on (RELEASE_TAG and
BASE_RELEASE_TAG). It also selects `accuracy`. A merge_group plan without those three inputs
fails, so a missing classification fails the gate instead of skipping the build.

The pytest suite is three lanes, `test-sdk`, `test-tools` and `test-contracts`
(scripts/ci/pytest_lanes.py). Each has a path class. A change that matches `code` but no
lane class is unknown and selects all three lanes. `test-tools` is a job and a plan key of its
own; the `pytest` job holds the other two lanes and the live diagram adapter as its parts, so
its key is true when any of the three is selected. Each lane is also an output of its own, which
the `pytest` job's steps read.

Two more jobs hold parts: `fast-checks` (the quick checks, the prek hooks, the lint suites and
the generated files) runs on every gated event, and `rust-build-checks`
(the musl build and the macOS cross-check) runs on the `rust` class. A part the
change did not select skips inside its job, which still passes.

The Rust shards are sized here too: `rust_parts` (a JSON list for the matrix) and
`rust_profile`. Each shard restores the warm rust-cache, builds the test binaries it runs
and runs its hash partition, so a shard costs its setup, a build and its tests. A pull
request runs PR_PARTS shards of the tests its change can affect
(scripts/ci/rust_test_filter.py), or one shard when that selection is narrowed to at most
SMALL_SELECTION crates; the merge queue runs the full `ci` profile in QUEUE_PARTS shards.
The test selection only narrows a pull request: any other event, and a run whose routing
was edited, must run every test, and a selection that breaks that rule fails this script.
The plan's `rust` key reads the selection's mode, as the job's condition does, and a mode
that disagrees with the `rust` path class (`none` exactly when the class did not match)
fails this script too.
The counts come from the JUnit timings of PR run 51054148120 (`ci-pr`, 2,152 summed
test-seconds outside the build-tree binaries) and queue run 51056326953 (`ci`, 3,567,
longest test 44 s), with each test mapped to its hash partition; the PR body of the
archive change holds the arithmetic. `rust-doctests` runs the doctests and the test binaries that build
code inside the run, unsharded.

The `stages` output names the stage of each plan key (sjors-agentic/ci-workflows
docs/test-tiers.md#stages). There is no fast gate job: ci-gate reads `stages` to name a
slow job that a failed fast job skipped. The selected slow jobs start right after
`changes`, in parallel with the static checks; only `heavy` and `codeql` need the fast jobs
themselves.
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
    "accuracy",
    "docs-site",
    "plugins",
    "release-build",
    "sdk-sdist",
)

# The fast stage: the lint and generated-file checks (`fast-checks`), `dist plan` (`dist-plan`),
# the Rust static checks, the static-checks job (the secrets, supply-chain and workflow-security
# scans) and the hygiene job (cargo-shear, vulture and the complexity report). Every other plan
# key is slow: it runs more than about 2 minutes, or starts late in the queue.
FAST = frozenset(
    {
        "fast-checks",
        "dist-plan",
        "rust-static",
        "static-checks",
        "hygiene",
    }
)


# A shard costs its setup, a workspace build from the warm cache and its tests.
# A pull request and the merge queue both run six shards. Eight queue shards (#1653) were
# slower under the org cap of 20 concurrent jobs: median wall time 1675 s against 875 s with
# six, as the supervisor measured. A pull request runs the lighter `ci-pr` profile.
PR_PARTS = 6
QUEUE_PARTS = 6
# A pull request whose test selection is narrowed to at most this many crates (the changed
# crates and their dependents) runs one leg: each extra leg restores the cache and builds
# the same binaries again. A selection of every test always runs PR_PARTS.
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


def lane_plan(environ: dict[str, str]) -> dict[str, bool]:
    """One boolean per pytest lane: the lane's class, or any `code` change no lane claims."""
    force_all = environ.get("FORCE_ALL", "") == "true"
    unknown = flag(environ, "code") and not any(flag(environ, c) for c in LANE_KEYS.values())
    return {
        key: force_all or flag(environ, klass) or unknown for key, klass in LANE_KEYS.items()
    }


# The branch prefix of release-please's pull requests, which it writes in lower case.
RELEASE_BRANCH_PREFIX = "release-please--"


def release_pr(environ: dict[str, str]) -> bool:
    """A release-please pull request from this repository.

    It reads EVENT_NAME, HEAD_REF (the event's head branch), HEAD_REPO (the head repository)
    and REPO (this repository). A fork's branch never counts, whatever its name, and the prefix
    must match in case. GitHub's `startsWith` ignores case, so the jobs and steps that skip on a
    release pull request read this answer, the `release-pr` output, instead of testing the ref.
    """
    head_repo = environ.get("HEAD_REPO", "")
    return (
        environ.get("EVENT_NAME", "") == "pull_request"
        and head_repo != ""
        and head_repo == environ.get("REPO", "")
        and environ.get("HEAD_REF", "").startswith(RELEASE_BRANCH_PREFIX)
    )


RELEASE_INPUTS = ("RELEASE_BUILD", "RELEASE_TAG", "BASE_RELEASE_TAG")


def release_build_problems(environ: dict[str, str]) -> list[str]:
    """The release classification a merge_group plan lacks: each input must be set."""
    if environ.get("EVENT_NAME", "") != "merge_group":
        return []
    problems = [
        f"{name} is empty: the release build cannot be planned"
        for name in RELEASE_INPUTS
        if not environ.get(name, "")
    ]
    if environ.get("RELEASE_BUILD", "") not in ("", "true", "false"):
        problems.append(f"RELEASE_BUILD was {environ['RELEASE_BUILD']!r}, expected true or false")
    return problems


def release_build(environ: dict[str, str]) -> bool:
    """A merge_group entry of the `release-build` class, or one that moves the root release tag."""
    return environ.get("EVENT_NAME", "") == "merge_group" and (
        flag(environ, "release-build")
        or environ.get("RELEASE_TAG", "") != environ.get("BASE_RELEASE_TAG", "")
    )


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
    releases = release_build(environ)
    lanes = lane_plan(environ)
    # The test build and the shards follow the one Rust test selection
    # (scripts/ci/rust_test_filter.py), as their own `if:` conditions do.
    rust_tests = environ.get("RUST_TESTS_MODE", "") in ("all", "filtered")

    return {
        "heavy": heavy,
        "fast-checks": True,
        "static-checks": scans,
        "hygiene": scans,
        "codeql": event == "workflow_dispatch",
        "test-tools": lanes["test-tools"],
        "pytest": lanes["test-sdk"] or lanes["test-contracts"] or on("diagram-adapter"),
        "a11y": on("a11y"),
        # Its own class on every event: the queue's forced run does not select it, so a
        # docs-only batch adds no accuracy run. A dispatch runs the ratchet in `heavy`. The
        # release build relies on it, so that path selects it too.
        "accuracy": flag(environ, "accuracy") or releases,
        "rust-static": on("rust"),
        # Only a push to main warms the cache; the gate skips on a push and never waits on it.
        "rust-cache-warm": event == "push" and on("rust"),
        "rust": rust_tests,
        "rust-doctests": on("rust"),
        "rust-build-checks": on("rust"),
        # The OS-surface legs that scripts/ci/os_surface.py planned from the changed files.
        "rust-os": environ.get("OS_LEGS", "") not in ("", "[]"),
        # A release-please pull request bumps versions and changelogs only. Its run of the Action
        # contract failed on the bot's token alone; the merge queue runs it on the merged tree.
        "action-contract": on("action") and not release_pr(environ),
        "docs-site": on("docs-site"),
        # The SDK sdist and a wheel built from it alone, on a change to what the sdist packs.
        "sdk-sdist": on("sdk-sdist"),
        # The merge queue's release build (release-build.yml): a merge_group entry that changes
        # the root release version or a release build or publish workflow. A pull request and a
        # dispatch never run it; the tag's workflows fetch what it built.
        "release-build": releases,
        # `dist plan` and `dist generate --check` on every pull request and merge queue entry,
        # whatever the change touched; a dispatch and the schedule skip it.
        "dist-plan": event in ("pull_request", "merge_group"),
    }


def rust_shards(environ: dict[str, str]) -> tuple[list[int], str]:
    """The matrix parts and the nextest profile of the Rust test job."""
    event = environ.get("EVENT_NAME", "")
    if event == "merge_group":
        return list(range(1, QUEUE_PARTS + 1)), "ci"
    narrowed = environ.get("RUST_TESTS_MODE", "") == "filtered"
    packages = environ.get("RUST_TESTS_PACKAGES", "")
    crates = packages.count("-p ") if packages.startswith("-p ") else None
    small = crates is not None and crates <= SMALL_SELECTION
    if event == "pull_request" and narrowed and small:
        return [1], "ci-pr"
    return list(range(1, PR_PARTS + 1)), "ci-pr"


def stages(gated: dict[str, bool]) -> dict[str, str]:
    """The stage of each plan key, `fast` or `slow`, for ci-gate's `stages` input."""
    return {job: "fast" if job in FAST else "slow" for job in gated}


def scope_problems(environ: dict[str, str]) -> list[str]:
    """Why the Rust scope breaks the whole-workspace rule, if it does."""
    force_all = environ.get("FORCE_ALL", "") == "true"
    problems = selection_problems(environ, force_all)
    if not (force_all or flag(environ, "rust")):
        return problems
    scope = environ.get("RUST_SCOPE", "")
    modified = environ.get("RUST_MODIFIED", "")
    affected = environ.get("RUST_AFFECTED", "")
    if scope not in ("all", "scoped"):
        return [*problems, f"rust scope was {scope!r}, expected all or scoped"]
    if scope == "all" and (modified != "--workspace" or affected != "--workspace"):
        return [*problems, "rust scope is all but the cargo arguments are not --workspace"]
    if scope == "scoped" and (
        force_all
        or environ.get("EVENT_NAME", "") != "pull_request"
        or "--workspace" in (modified, affected)
        or not modified.startswith("-p ")
        or not affected.startswith("-p ")
    ):
        return [*problems, "rust scope is scoped where the whole workspace must run"]
    return problems


def selection_problems(environ: dict[str, str], force_all: bool) -> list[str]:
    """Why the Rust test selection breaks the whole-suite rule or the gate, if it does.

    The plan and the Rust test jobs run on the selection's mode alone, so the mode must
    agree with the `rust` path class: `none` exactly when the gate is closed.
    """
    mode = environ.get("RUST_TESTS_MODE", "")
    selection = environ.get("RUST_TESTS_FILTER", "")
    if mode not in ("all", "filtered", "none"):
        return [f"rust test selection was {mode!r}, expected all, filtered or none"]
    if (mode == "filtered") != bool(selection):
        return ["rust test selection and its filterset disagree"]
    packages = environ.get("RUST_TESTS_PACKAGES", "")
    if (mode == "filtered") != packages.startswith("-p "):
        return ["rust test selection and the packages it builds disagree"]
    if mode != "all" and (force_all or environ.get("EVENT_NAME", "") != "pull_request"):
        return ["rust test selection is narrowed where the whole suite must run"]
    # The selection opens the gate for every event but a pull request, as for a forced run.
    event = environ.get("EVENT_NAME", "")
    gate_open = force_all or event != "pull_request" or flag(environ, "rust")
    if (mode == "none") == gate_open:
        return ["rust test selection disagrees with the rust path class"]
    return []


def main() -> int:
    environ = dict(os.environ)
    problems = [*scope_problems(environ), *release_build_problems(environ)]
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
            out.write(f"rust-os={'true' if result['rust-os'] else 'false'}\n")
            out.write(f"release-pr={json.dumps(release_pr(environ))}\n")
            out.write(f"release-build={json.dumps(result['release-build'])}\n")
            for key, runs in lane_plan(environ).items():
                out.write(f"{key}={'true' if runs else 'false'}\n")
            out.write(f"rust_parts={json.dumps(parts)}\n")
            out.write(f"rust_parts_total={len(parts)}\n")
            out.write(f"rust_profile={profile}\n")
    else:
        print(text)
    return 0


if __name__ == "__main__":
    sys.exit(main())
