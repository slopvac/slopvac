---
section: guides
order: 30
---

# Integrate with an agent

An agent that writes prose can use slopvac at two points: before it writes, to get the current guidance, and when it hands the work over, to get a review plan. Each point has its own command, and the codes those commands return tell the agent what to do next.

## Before writing

Before the agent writes, it runs `slopvac prime write`. The command prints the guidance of the installed version, so the agent never works from a copy that has gone stale. The built-in guidance of the installed version reads:

<!-- embed: prime/write -->

`prime` has other topics as well, listed here:

<!-- embed: prime-topics -->

## At hand-off

When the text is done, the agent runs `slopvac prime review` once. The command tells the agent how to review the revision before it hands the work over:

<!-- embed: prime/review -->

## Plan a review

`slopvac review <revised> --original <old>` plans the review of a revision against its original. Add `--dry-run` to print the plan and the exact payload without calling any provider, which lets you check what would be sent. A real review sends the document text to the provider that the config names, so check that provider before you run one. [Choose a review model](choosing-review-models.md) explains how to choose it. The plan is JSON, and it follows `schemas/v3/review-plan.schema.json`.

The recorded run below plans the review of a short revision with `--dry-run`, and then prints the write guidance with `prime write`:

<!-- embed: scenario/agent-integration -->

## Branch on codes

The next step of an agent should follow machine codes, which stay stable when the wording of a message changes. Lint and the other commands put these codes in their JSON reports. A script reads the exit code first. Exit 0 means the run passed, exit 1 means that a gate failed and the text needs work, and exit 2 means that the run was incomplete. On exit 2 the script reads `notices[].code` to learn why, for example `input-unreadable` for a file that could not be read. The [list of error codes](../reference/error-codes.json) names every code.
