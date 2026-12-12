---
id: J10
title: Guide an agent through writing and review
version: 1
status: draft
last_reviewed: 2026-12-12
actors: [agent]
surfaces: [prime, setup, review, claims, onboard]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory]
---

## Goal

An agent reads slopvac guidance, installs project steering for its harness, and plans a review of a revision. Done means each command prints or writes the documented output for each topic, level, harness and review type, and no command calls a model provider.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test.

## Steps

This journey is a stub. Lane S3 writes its steps. The scenarios to write:

- [ ] `prime` with no topic
- [ ] `prime write`, `review`, `report`, `diagrams`, `configure`, `migrate`, `setup` and `rules`
- [ ] `prime --level minimal`, `default` and `full`
- [ ] `setup agents`, `codex`, `omp`, `kiro`, `claude` and `opencode`
- [ ] `setup --check`
- [ ] `setup --remove`
- [ ] `review --type auto`, `mechanical`, `update` and `rewrite`, with `--dry-run`
- [ ] `claims`
- [ ] `onboard`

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
