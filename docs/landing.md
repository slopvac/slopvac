# Lint prose for AI writing patterns

slopvac reads Markdown and source comments, names the rule behind each weak phrase and fails CI when a file breaks the gate.

- [Quick start](guides/quick-start.md)
- [Install](#install)

## One sentence, before and after

<!-- landing: example -->

## Functionality

- [AI writing patterns](rules/index.md): chat residue, slogan formulae and the shapes of generated text.
- [Prose quality](rules/prose-inflation/index.md): padded wording, inflated vocabulary and claims without evidence.
- [Docs discipline](rules/docs-discipline/index.md): status claims, change narration and internal references in user docs.
- [Simplified Technical English](styles/ste.md): controlled vocabulary and sentence rules, turned on as a style.
- [Fixes](cli/lint.md): `slopvac lint --fix` applies built-in and plugin fixes.
- [Scores](cli/lint.md): a score per category and per file, with `--min-score` as a gate.
- [Judgment review](cli/review.md): judgment rules become a reviewer checklist, and `slopvac review` checks a revision's claims.

## Tooling

- [Command line](cli/index.md): one binary for lint, explain, setup and review.
- [Language server](cli/lsp.md): `slopvac lsp` shows findings in any editor with an LSP client.
- [GitHub Action and CI](guides/ci.md): a workflow step that fails the job on a gate.
<!-- landing: harnesses -->
- [Output formats](guides/output-formats.md): text, JSON, SARIF, JUnit, Checkstyle and more.

## Architecture

<!-- landing: catalog -->
- [Engine](genres/index.md): parses each file into prose blocks, detects its genre and applies the rules for it.
<!-- landing: plugins -->
- [SDKs](guides/writing-plugins.md): Rust, Python and TypeScript SDKs share one Rust driver for the plugin protocol.

## Install

<!-- landing: install -->

Using an agent? Point it at [Set up an agent harness](guides/agent-setup.md) and it can install and configure slopvac for you.

## Read next

- [Quick start](guides/quick-start.md): write the config, lint a note, fix it and lint again.
- [Guides](guides/index.md): CI, agents, output formats and plugins.
- [Command line](cli/index.md): every command and flag.
- [Rules](rules/index.md): one page per rule, grouped by category.
