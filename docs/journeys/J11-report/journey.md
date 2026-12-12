---
id: J11
title: Report a slopvac problem
version: 1
status: draft
last_reviewed: 2026-12-12
actors: [cli-user, agent]
surfaces: [report]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory]
---

## Goal

A user or an agent previews an issue report for a slopvac problem and records whether agents may report problems. Done means the preview holds the documented fields, offline mode refuses to file, and `report consent show` prints the recorded answer.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test.

## Steps

This journey is a stub. Lane S3 writes its steps. The scenarios to write:

- [ ] `report <CATEGORY>` for each category
- [ ] `report consent on`
- [ ] `report consent off`
- [ ] `report consent show`

## Success criteria

None yet. Lane S3 writes them with the steps.

## Known gaps

None recorded yet.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
