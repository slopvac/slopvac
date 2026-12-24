---
section: get-started
order: 40
---

# Lint in CI

Running slopvac in CI checks each pull request that the workflow runs on with the same settings. The GitHub Action installs slopvac, lints the files you choose and reports the findings on the pull request. The job result comes from the exit code of `slopvac lint` and the `fail-on-findings` input, and not from the reporters: a reporter that cannot post only adds a warning. Exit 1 fails the job unless you set `fail-on-findings: false`, and exit 2 fails it either way (see [Exit codes](#exit-codes)). A failing job blocks a merge only when you make it a required status check in your branch protection, which this example does not set up. The full reference for the Action is [github-action.md](../ci/github-action.md).

## A minimal workflow

The workflow below lints only the files that a pull request changes, and it reports the findings as annotations. It sets `changed-files-only` to true and does not set `paths`, because `paths` is ignored in that mode. Finding the changed files needs the full history, so the checkout uses `fetch-depth: 0`. Pin the action to a full commit SHA, with the version as a trailing comment, so that a moved tag cannot change the code your CI runs.

<!-- embed: file/workflow-lint -->

Copy the file into `.github/workflows/` and adjust the inputs to your project.

## Inputs

The Action accepts the inputs in the following table, which comes from its `action.yml` file. Every input has a default, so you only set the ones you want to change.

<!-- embed: action-inputs -->

## Forks and permissions

A pull request from a fork gets a read-only token, so the Action cannot post review comments on it and falls back to annotations. If you want review comments on fork pull requests too, use two workflows, as [Report through reviewdog](reviewdog-setup.md) describes. Whichever setup you choose, give the lint job read-only permissions and no secrets, because it runs on text that the pull request author controls.

## What offline lint does not do

The Action runs its lint steps with `--offline`. Offline mode is a launch policy: Slopvac opens no network connection of its own, and it refuses to start a plugin that declares network use. It does not confine a trusted plugin that does start, so such a plugin can still reach the network. The threat model states this limit as "Trust is not containment" in [threat-model.md](../contract/threat-model.md). Review every plugin before you trust it.

## Exit codes

The job result follows the exit code of `slopvac lint`. Exit 0 means that every document passed, so the job succeeds. Exit 1 means that a gate failed, so the job fails, unless you set `fail-on-findings: false`. Exit 2 means that the run was incomplete, for example because a file could not be read. The job fails on exit 2 even with `fail-on-findings: false`, because an incomplete run proves nothing about the files it skipped.
