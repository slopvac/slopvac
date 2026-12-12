---
id: J09
title: Lint in an editor through the language server
version: 1
status: draft
last_reviewed: 2026-12-12
actors: [editor-user]
surfaces: [lsp]
interfaces: [lsp-stdio]
trace: [docs/design/0003-release-validation.md#inventory]
---

## Goal

A user's editor starts `slopvac lsp` and shows findings while the user edits a file. Done means the server answers `initialize`, publishes diagnostics for each opened or changed document, and exits after `shutdown` and `exit`.

## Preconditions

- P1: The `lsp-stdio` environment of `docs/journeys/README.md` is set up for the candidate under test.

## Steps

This journey is a stub. Lane S3 writes its steps. The scenarios to write:

- [ ] `slopvac lsp` over standard input and output
- [ ] `textDocument/didOpen`, `didChange`, `didSave` and `didClose` with `textDocument/publishDiagnostics`
- [ ] `textDocument/hover`
- [ ] `textDocument/codeAction`
- [ ] `workspace/didChangeWatchedFiles`
- [ ] exit 2 with `lsp-failed` when the server stops with an error ([policies](../../contract/policies.md))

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
