---
id: J15
title: Run slopvac in git hooks and CI
version: 1
status: draft
last_reviewed: 2026-12-12
actors: [ci-maintainer]
surfaces: [hooks, action, integrations]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory]
---

## Goal

A maintainer runs slopvac on staged files from a git hook and on pull requests from CI. Done means each hook manager and each CI descriptor runs `slopvac lint` on the expected files and passes its exit code through ([hooks](../../hooks.md)).

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test.
- P2: The hook-manager steps (pre-commit, prek, lefthook, hk) inherit `PATH` and run a bare `slopvac`. The `cli-rc-wheel` check proves that `command -v slopvac` is `"$SLOPVAC"` before any step runs.
- P3: The GitHub Action and the `integrations/` descriptors select their own slopvac. Each of their steps sets the candidate (the Action's `binary` or `version` input, or an override of the MegaLinter or Trunk pin) and records that environment's `slopvac --version`. If it cannot set the candidate, the step is `blocked` with triage `environment`.

## Steps

This journey is a stub. Lane S4 writes its steps. The scenarios to write:

- [ ] pre-commit
- [ ] prek
- [ ] lefthook
- [ ] hk
- [ ] the GitHub Action (`action.yml`)
- [ ] the `integrations/` descriptors

## Success criteria

None yet. Lane S4 writes them with the steps.

## Known gaps

None recorded yet.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
