---
id: J01
title: Global flags and exit codes
version: 1
status: draft
last_reviewed: 2026-12-12
actors: [cli-user]
surfaces: [cli-global, exit-codes]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory]
---

## Goal

A user runs any slopvac command with the global flags and the environment variables that every command reads. Done means each flag and variable changes color and network use as `slopvac --help` states. Each run ends with the documented exit code: 0 pass, 1 a gate failed, 2 the run was incomplete or the invocation was invalid.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test.

## Steps

This journey is a stub. Lane S2 writes its steps. The scenarios to write:

- [ ] `--offline`
- [ ] `--color` with `auto`, `always` and `never`
- [ ] `--no-color`
- [ ] `NO_COLOR`
- [ ] `SLOPVAC_OFFLINE`
- [ ] exit 0
- [ ] exit 1
- [ ] exit 2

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
