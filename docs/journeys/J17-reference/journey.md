---
id: J17
title: Generate the rules reference
version: 1
status: draft
last_reviewed: 2026-12-12
actors: [cli-user]
surfaces: [reference]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory]
---

## Goal

A user generates the rules reference and checks a committed copy against it. Done means `slopvac reference` prints the reference, `--write` writes it, and `--check` exits 1 when the file is missing or differs.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test.

## Steps

This journey is a stub. Lane S4 writes its steps. The scenarios to write:

- [ ] `slopvac reference`
- [ ] `slopvac reference --write`
- [ ] `slopvac reference --check`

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
