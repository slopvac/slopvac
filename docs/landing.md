# Lint the *words*, not just the code. <!-- markdownlint-disable-line MD026 -->

slopvac finds filler, hedges, inflated words and AI tells in your docs, slides and code comments in {{languages}} languages. It names the rule behind each finding, scores each file from 0 to 100 and briefs your agent before it writes.

- [Read the quick start](guides/quick-start.md)
- [Or let your agent set it up](#agents) <!-- markdownlint-disable-line MD051 -->

> Run slopvac on note.md and fix what it finds

The agent rewrote the sentence.

## Reads more than *Markdown*

<!-- landing: inputs -->

Lint Word, PowerPoint and Excel files without converting them. Each finding names the paragraph, slide or cell that holds it.

## Your agent drafts. *slopvac* briefs it and plans the review. <!-- markdownlint-disable-line MD026 -->

<!-- landing: agents -->

{{harnesses}} and any agent that reads `AGENTS.md` get steering and the `slopvac-prose` skill. Add `--agent` to install a reviewer for {{reviewers}}.

1. `slopvac setup claude --agent`: Writes the managed block in `CLAUDE.md`, the skill and the reviewer. `--check` reports drift, `--remove` takes it out.
2. `slopvac prime write`: Prints the installed version's writing guide and lint checklist.
3. `slopvac lint --diff-working-tree .`: Checks only the lines changed since the last commit, new files included.
4. `slopvac review README.md --original old.md --dry-run`: Picks the review type and prints what a reviewer model would receive. No model is called.

### Set up by prompt

> Read {{agent_setup_url}} and set up slopvac in this repository.

[Agent setup guide](guides/agent-setup.md)

## Runs where the *review* happens

<!-- landing: runs -->

- Terminal: One native binary for macOS and Linux, and Windows through WSL. `--fix` applies the safe fixes, and `--min-score` sets the passing score.
- Editor: `slopvac lsp` sends diagnostics and code actions to any LSP client.
- CI: A GitHub Action that reports through reviewdog, SARIF code scanning and Code Climate. Hooks for pre-commit, prek, lefthook and hk. Linter definitions for MegaLinter and Trunk Code Quality.
- Reports: [{{report_formats}} formats](guides/output-formats.md), from `json` and `sarif` to `junit`, `checkstyle` and `html`.

## Tuned to *your* house style

<!-- landing: tune -->

{{rules}} rules in {{categories}} categories ship in the `core` data plugin. One `slopvac.toml` tunes them for your team.

- Style: `core:google` or `core:ste`; the last style listed wins.
- Weight: Give a category more or less weight in the 0 to 100 score.
- Rules: Set any rule to `off`, `suggestion`, `warning` or `error`.
- Terms: Product names and their casing.
- Banned words: Give each banned word a reason and, optionally, a replacement.

Trimmed to the blocklist and terms findings. "Our" raises nothing, because the config turns that rule off.

## Extend it with *plugins*

<!-- landing: plugins -->

When a setting is not enough, a plugin adds rules, formats or reports. Plugins ship as OCI artifacts, release archives, local folders or git commits, and `.slopvac/plugins.lock` pins each one.

### Data plugins

- Your house rules as files: rule categories, styles, genres, terms and taggers

### Code plugins

- A subprocess over JSON-RPC 2.0: {{hook_kinds}}

### SDKs and recipes

- [Rust](api/slopvac_plugin/), [Python](api/python/) and [TypeScript](https://github.com/slopvac/slopvac/tree/main/packages/slopvac-plugin-ts): all on one Rust protocol driver
- [Plugin developer guide](guides/writing-plugins.md): data plugins, code plugins and fixers
- Recipes for new harnesses: `slopvac setup <plugin>:<harness>` prints the plan; `--apply` writes it

### Plugin trust

slopvac loads an installed data or code plugin only after you trust its content hash. Run `slopvac plugins trust <id>` locally, or name the hash in `SLOPVAC_TRUST` in CI. A changed plugin needs trust again, and `plugins sync` and `plugins update` never record it.

```toml
# slopvac.toml
[[plugins]]
id = "acme"
source = "oci://ghcr.io/acme/slopvac-acme"
version = "1.2.0"
```

## Lint your README

<!-- landing: next -->

```sh
slopvac lint README.md
```

- [Quick start](guides/quick-start.md)
- [Office and diagram files](guides/binary-inputs.md)
- [Lint in CI](guides/ci.md)
- [slopvac review](cli/review.md)
- [Configuration](config/index.md)
- [Every rule](rules/index.md)

<!-- landing: footer -->

A passing run means the selected checks stayed within your thresholds. It does not prove the text is true. {{license}}.
