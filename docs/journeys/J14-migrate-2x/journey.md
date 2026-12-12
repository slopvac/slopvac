---
id: J14
title: Migrate a 2.x project to 3.0
version: 1
status: draft
last_reviewed: 2026-12-12
actors: [cli-user]
surfaces: [migrate]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory]
---

## Goal

A user with a 2.x project follows [the migration guide](../../migrate-2-to-3.md) from the first search to verify and undo. Done means each step gives the output and the exit code that the guide states, and `slopvac migrate --restore` puts the project back as it was.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test.

## Steps

This journey is a stub. Lane S4 writes its steps. The scenarios to write:

- [ ] 1. Find the 2.x surfaces
- [ ] 2. Preview: `slopvac migrate`
- [ ] 3. Resolve blockers: `config-legacy-dropped`
- [ ] 4. Apply: `slopvac migrate --write` and `--preserve-behavior`
- [ ] 5. Verify and undo: `slopvac migrate --restore` and `--force`
- [ ] 6. Removed in 3.0: each removed surface exits 2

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
