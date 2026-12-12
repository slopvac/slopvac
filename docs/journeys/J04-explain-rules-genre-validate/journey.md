---
id: J04
title: Inspect rules, genres and config without linting
version: 1
status: draft
last_reviewed: 2026-12-12
actors: [cli-user]
surfaces: [explain, rules, genre, validate]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory]
---

## Goal

A user looks up a rule, lists rules, checks the genre of a file and validates a config before a lint run. Done means each command prints the documented fields in each of its formats and exits as its help text states.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test.

## Steps

This journey is a stub. Lane S2 writes its steps. The scenarios to write:

- [ ] `slopvac explain <RULE>` with `--format text`, `json` and `md`, `--json`, `--md` and `--config`
- [ ] `slopvac rules` with `--category`, `--kind`, `--genre`, `--include-excluded`, `--format`, `--json`, `--md` and `--config`
- [ ] `slopvac genre <FILE>...` with `--assign`
- [ ] `slopvac validate` with paths, with no path, `--config`, `--schema frontmatter`, `--schema config` and `--quiet`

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
