"""The CI plan: which gated job runs on this event, as one JSON boolean per job id.

The `changes` job in test.yml runs this script after it classifies the diff. The shared
ci-gate.yml (sjors-agentic/ci-workflows) reads the `plan` output and passes only when every
planned job succeeded and every other gated job skipped. Each gated job's `if:` reads the
same classification outputs, so a job id added here must also be in ci-gate's `needs`.

The Rust scope only narrows a pull request. The queue and main, and any run whose
routing was edited, must cover the whole workspace; a scope that breaks that rule fails
this script, and with it the plan.

The `heavy` entry is the heavy test tier (heavy.yml): a manual dispatch, or a pull
request with the `ci:heavy` label. The merge queue and the schedule never run it here;
nightly.yml and publish-pypi.yml call heavy.yml themselves.

The `stages` output names the stage of each plan key (sjors-agentic/ci-workflows
docs/test-tiers.md#stages). The fast jobs run first and `fast-gate` judges them; each slow
job needs `fast-gate` and runs only when it passes. A fast job must fit the fast budget,
about 5 minutes from the start of the run.
"""

from __future__ import annotations

import json
import os
import sys

# Classification outputs of the `changes` job that the plan reads. The env names are the
# output names in upper case, with dashes as underscores.
FLAGS = (
    "code",
    "package",
    "rust",
    "fuzz-locks",
    "generated",
    "action",
    "lint",
    "docs",
    "evals",
    "diagram-adapter",
    "a11y",
    "docs-site",
    "plugins",
)

# The fast stage: lint, static checks and the quick supply-chain and secrets scans. Every
# other plan key is slow: it runs more than about 2 minutes, or starts late in the queue.
FAST = frozenset(
    {
        "quick-lint",
        "hooks",
        "lint",
        "lint-package",
        "rust-static",
        "fuzz-locks",
        "generated",
        "supply-chain",
        "workflow-security",
        "secrets-scan",
        "secrets-tree",
        "queue-dependency-review",
        "plugins",
    }
)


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

    # HEAVY_LABEL is `true` when the pull request carries the `ci:heavy` label.
    heavy = event == "workflow_dispatch" or (
        event == "pull_request" and environ.get("HEAVY_LABEL", "") == "true"
    )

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
        "test": on("code"),
        "diagram-adapter": on("diagram-adapter"),
        "a11y": on("a11y"),
        "rust-static": on("rust"),
        "fuzz-locks": on("fuzz-locks"),
        "generated": on("generated"),
        "rust": on("rust"),
        "rust-musl-build": on("rust"),
        "rust-msrv": on("rust"),
        "rust-macos-check": on("rust"),
        "lint-package": on("package"),
        "cli-e2e": on("package", "docs"),
        "action-contract": on("action"),
        "lint": on("lint"),
        "markdown-audit": on("docs"),
        "evals-ratchet": on("evals"),
        "docs-site": on("docs-site"),
        "plugins": on("plugins"),
        "golden": on("code"),
    }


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
    for job, runs in sorted(result.items()):
        print(f"{job}: {'run' if runs else 'skip'} ({stages(result)[job]})")
    output = environ.get("GITHUB_OUTPUT")
    if output:
        with open(output, "a", encoding="utf-8") as out:
            out.write(f"plan={text}\n")
            out.write(f"stages={stage_text}\n")
            out.write(f"heavy={'true' if result['heavy'] else 'false'}\n")
    else:
        print(text)
    return 0


if __name__ == "__main__":
    sys.exit(main())
