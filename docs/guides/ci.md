---
section: get-started
order: 40
---

# Lint in CI

The GitHub Action installs slopvac, lints the files you choose and reports the findings. The exit code of `slopvac lint` is the gate, whatever the reporters do. The full reference is [github-action.md](../ci/github-action.md).

## A minimal workflow

This workflow lints the files that a pull request changes and reports annotations. `paths` is ignored when `changed-files-only` is true, so the workflow sets only the latter. That mode needs full history, so the checkout uses `fetch-depth: 0`. Pin the action to a full commit SHA with the version as a trailing comment.

<!-- embed: file/workflow-lint -->

## Inputs

The table comes from `action.yml`.

<!-- embed: action-inputs -->

## Forks and permissions

A pull request from a fork gets a read-only token, so the Action falls back to annotations. For review comments on forks, use two workflows as [Report through reviewdog](reviewdog-setup.md) describes. Give the lint job read-only permissions and no secrets.

## What offline lint does not do

The lint steps run with `--offline`. Offline is a launch policy: slopvac opens no connection of its own. It refuses to start a plugin that declares network use. A trusted plugin that does start is not confined by it. The threat model states this as "Trust is not containment" in [threat-model.md](../contract/threat-model.md). Review every plugin you trust.

## Exit codes

Exit 0 passes, exit 1 means a gate failed and exit 2 means the run was incomplete. The job fails on exit 2 even with `fail-on-findings: false`.
