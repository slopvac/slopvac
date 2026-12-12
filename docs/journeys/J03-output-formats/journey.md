---
id: J03
title: Choose a report format
version: 1
status: draft
last_reviewed: 2026-12-12
actors: [cli-user, ci-maintainer]
surfaces: [output-formats]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory]
---

## Goal

A user or a CI job asks `slopvac lint` for a report in each format. Done means each format writes a report that its consumer accepts, each shorthand flag gives the same bytes as its `--format` value, and the default format follows the rule in `slopvac lint --help`.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test.

## Steps

This journey is a stub. Lane S2 writes its steps. The scenarios to write:

- [ ] `--format text`
- [ ] `--format pretty`
- [ ] `--format full`
- [ ] `--format json` and `--json`
- [ ] `--format github` and `--github`
- [ ] `--format sarif` and `--sarif`
- [ ] `--format rdjsonl` and `--rdjsonl`
- [ ] `--format codeclimate` and `--codeclimate`
- [ ] `--format junit` and `--junit`
- [ ] `--format checkstyle` and `--checkstyle`
- [ ] `--format markdown` and `--markdown`
- [ ] `--format html` and `--html`
- [ ] the default format: `html` with `--out` or `--open`, `pretty` on a terminal, `text` otherwise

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
