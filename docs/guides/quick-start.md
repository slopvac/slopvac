# Quick start

This guide takes you from an installed binary to a passing lint. [The README](../../README.md) covers installation. Every command and result below comes from a recorded run that the test suite repeats against the built binary.

## Write the config

`slopvac init` writes a commented `slopvac.toml`. It keeps a file that already exists unless you pass `--force`. With `--skip-agents` it writes only the config, and without it `init` also sets up steering for an agent harness (see [agent setup](agent-setup.md)).

## Lint, fix, lint again

The run below lints a note with padded wording, reads the report fields, fixes the note and lints it again. It ends with a path that does not exist, which is an incomplete run.

<!-- embed: scenario/quick-start -->

## Exit codes

- Exit 0: the document passes the gate.
- Exit 1: a gate failed, for example the score or the error count.
- Exit 2: the run was incomplete or the invocation was invalid. Treat it as a failure, because the report may be missing documents.

Every flag is in the [command-line reference](../reference/cli.md). To choose a report format, read [Choose an output format](output-formats.md). To run the same lint in pull requests, read [Lint in CI](ci.md).
