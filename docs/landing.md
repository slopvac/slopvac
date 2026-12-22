# Catch AI writing patterns in docs and comments

slopvac also checks prose quality: padded wording, claims without evidence and inflated vocabulary. Each finding names its rule, its line and its column, in Markdown files and in source comments.

- [Install slopvac](#install)
- [See a finding](#see-a-finding)

## See a finding

The site build runs the quick start below with slopvac built from the same commit as this page.

<!-- landing: finding -->

## Install

<!-- landing: install -->

Then follow the [quick start](guides/quick-start.md).

## What it checks

<!-- landing: families -->

## Exit codes

<!-- landing: exits -->

## Where it fits

- [Lint in CI](guides/ci.md) with the GitHub Action.
- [Set up an agent harness](guides/agent-setup.md), or [integrate with an agent](guides/agent-integration.md) yourself.
- [Choose an output format](guides/output-formats.md): text, JSON, SARIF and more.
- [Write a plugin](guides/writing-plugins.md) for your own rules.

Offline mode stops every connection that slopvac makes itself, but it does not sandbox a trusted plugin. [Lint in CI](guides/ci.md#what-offline-lint-does-not-do) explains the limit.

## Reference

- [Reference index](index.md)
- [Command line](cli/index.md)
- [Rules](rules/index.md)
- [Schemas](schemas/index.md)
- [llms.txt](llms.txt)
