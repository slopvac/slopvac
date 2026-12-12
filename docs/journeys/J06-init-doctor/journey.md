---
id: J06
title: Set up a project and check its health
version: 1
status: draft
last_reviewed: 2026-12-12
actors: [cli-user]
surfaces: [init, doctor]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory]
---

## Goal

A user creates a starter config and steering with `slopvac init`, then checks the install with `slopvac doctor`. Done means `init` writes the documented files and nothing else, and `doctor` reports the state of the binary, the config and the plugins in text and JSON.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test.

## Steps

This journey is a stub. Lane S2 writes its steps. The scenarios to write:

- [ ] `slopvac init` with no options
- [ ] `slopvac init --force`
- [ ] `slopvac init --path`
- [ ] `slopvac init --skip-agents`
- [ ] `slopvac init --harness`
- [ ] `slopvac init --no-skills`
- [ ] `slopvac doctor` with `--format text`, `--format json`, `--json` and `--config`

## Success criteria

None yet. Lane S2 writes them with the steps.

## Known gaps

None recorded yet.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
