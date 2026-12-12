---
id: J05
title: Configure a project
version: 1
status: draft
last_reviewed: 2026-12-12
actors: [cli-user]
surfaces: [config]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory]
---

## Goal

A user configures slopvac for a project and checks which settings apply to each file. Done means `slopvac lint --explain-config` names the expected value and source of each setting, and a lint run applies them.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test.

## Steps

This journey is a stub. Lane S2 writes its steps. The scenarios to write:

- [ ] the nearest `slopvac.toml`
- [ ] `--config`
- [ ] `extends` chains
- [ ] front matter
- [ ] `[[genres]]`
- [ ] `[[overrides]]`
- [ ] styles
- [ ] profiles
- [ ] the input caps of [policies 1.9](../../contract/policies.md#19-input-size-caps)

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
