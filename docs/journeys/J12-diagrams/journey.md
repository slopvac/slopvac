---
id: J12
title: Lint diagram sources
version: 1
status: draft
last_reviewed: 2026-12-12
actors: [cli-user]
surfaces: [diagrams]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory]
---

## Goal

A user lints the labels of diagrams kept as source files or as images with their source embedded. Done means each diagram form gives findings on its label text and reports the location of each finding.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test.

## Steps

This journey is a stub. Lane S4 writes its steps. The scenarios to write:

- [ ] Mermaid
- [ ] PlantUML
- [ ] Excalidraw
- [ ] draw.io
- [ ] `.drawio.svg`
- [ ] PNG with an embedded draw.io source
- [ ] PNG with an embedded Excalidraw source
- [ ] PNG with an embedded PlantUML source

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
