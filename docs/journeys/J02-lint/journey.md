---
id: J02
title: Lint files, directories and standard input
version: 1
status: draft
last_reviewed: 2026-12-12
actors: [cli-user]
surfaces: [lint]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory]
---

## Goal

A user lints prose and source comments with `slopvac lint` or with bare paths. Done means the report lists the expected findings for each fixture, each option changes the selection, the gate or the output as its help text states, and the exit code matches the gate result.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test.

## Steps

This journey is a stub. Lane S2 writes its steps. The scenarios to write:

- [ ] targets: files and directories
- [ ] bare paths: `slopvac PATH...`
- [ ] `--stdin` with `--language`
- [ ] `--mode prose`
- [ ] `--mode code-comments`
- [ ] `--category`
- [ ] `--disable`
- [ ] `--min-score`
- [ ] `--max-per-100-words`
- [ ] `--locale` with `en-US`, `en-GB` and `und`
- [ ] `--diff-base`
- [ ] `--diff-working-tree`
- [ ] `--fix`
- [ ] `--verbose`
- [ ] `--explain-config` with `--format text` and `--format json`
- [ ] `--out`
- [ ] `--open`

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
