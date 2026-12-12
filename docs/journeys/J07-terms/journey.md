---
id: J07
title: Manage project terms
version: 1
status: draft
last_reviewed: 2026-12-12
actors: [cli-user]
surfaces: [terms]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory]
---

## Goal

A user keeps a list of product names and other terms in `.slopvac/terms.toml` and checks files against it. Done means each subcommand changes or reports the terms file as its help text states, and `terms check` exits 1 when it finds a wrong-case term.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test.

## Steps

This journey is a stub. Lane S2 writes its steps. The scenarios to write:

- [ ] `terms list`
- [ ] `terms search`
- [ ] `terms add`
- [ ] `terms remove`
- [ ] `terms check`
- [ ] `terms suggest`
- [ ] `terms import`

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
