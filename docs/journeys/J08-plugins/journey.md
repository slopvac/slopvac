---
id: J08
title: Add, trust and publish plugins
version: 1
status: draft
last_reviewed: 2026-12-12
actors: [cli-user, plugin-author]
surfaces: [plugins]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory]
---

## Goal

A user adds data plugins and code plugins to a project, and a plugin author creates, tests and publishes one. Done means the config, the lock, the plugin store and the trust store hold the documented state after each subcommand, and each refusal reports its documented code.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test.

## Steps

This journey is a stub. Lane S3 writes its steps. The scenarios to write:

- [ ] `plugins list`
- [ ] `plugins add`
- [ ] `plugins search`
- [ ] `plugins sync`
- [ ] `plugins status`
- [ ] `plugins outdated`
- [ ] `plugins update`
- [ ] `plugins trust`
- [ ] `plugins untrust`
- [ ] `plugins pin`
- [ ] `plugins rotate`
- [ ] `plugins new`
- [ ] `plugins validate`
- [ ] `plugins test`
- [ ] `plugins build`
- [ ] `plugins publish`
- [ ] data plugins
- [ ] code plugins
- [ ] locks
- [ ] indexes
- [ ] the trust store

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
