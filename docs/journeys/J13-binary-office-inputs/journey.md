---
id: J13
title: Lint Word, PowerPoint, Excel and OpenDocument files
version: 1
status: draft
last_reviewed: 2026-12-12
actors: [cli-user]
surfaces: [binary-inputs]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory]
---

## Goal

A user lints office documents and PNG diagrams as [binary inputs](../../guides/binary-inputs.md) describes. Done means slopvac reads the documented parts of each format, reports each skipped part as an `extract-unsupported` notice, and points each finding at its part.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test.

## Steps

This journey is a stub. Lane S4 writes its steps. The scenarios to write:

- [ ] Word
- [ ] PowerPoint
- [ ] Excel
- [ ] OpenDocument
- [ ] PNG diagrams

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
