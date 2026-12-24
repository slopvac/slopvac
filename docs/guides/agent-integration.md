---
section: guides
order: 30
---

# Integrate with an agent

An agent that writes prose asks slopvac for guidance before it writes and for a review plan when it hands the work over. Two commands do this. Their exit and notice codes tell the agent what to do next.

## Before writing

Run `slopvac prime write` before writing. It prints the guidance for the installed version, so the text never goes stale. The built-in guidance of the installed version is:

<!-- embed: prime/write -->

The other topics are:

<!-- embed: prime-topics -->

## At hand-off

Run `slopvac prime review` once when the text is done. It tells the agent how to review the revision:

<!-- embed: prime/review -->

## Plan a review

`slopvac review <revised> --original <old>` plans the review of a revision. With `--dry-run` it prints the plan and the exact payload and calls no provider. A real review sends the document text to the provider that the config names, so check the provider first. [Choose a review model](choosing-review-models.md) covers the choice. The plan is JSON that follows `schemas/v3/review-plan.schema.json`.

<!-- embed: scenario/agent-integration -->

## Branch on codes

Lint and the other commands carry machine codes in their JSON reports. A script reads the exit code first: 0 passes, 1 means a gate failed and 2 means the run was incomplete. For exit 2 it reads `notices[].code`, such as `input-unreadable`. The full list is on the [list of error codes](../reference/error-codes.md).
