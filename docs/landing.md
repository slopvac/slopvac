# Lint the *words*, not just the code. <!-- markdownlint-disable-line MD026 -->

slopvac finds filler, hedges, inflated words and AI tells in your docs, slides and the comments of source files in {{languages}} programming languages. It names the rule behind each finding, scores each file from 0 to 100 and briefs your agent before it writes.

- [Read the quick start](guides/quick-start.md)
- [Or let your agent set it up](#agents) <!-- markdownlint-disable-line MD051 -->

> Run slopvac on note.md and fix what it finds

One possible rewrite, from a fixture:

## Reads more than *Markdown*

<!-- landing: inputs -->

Lint Word, PowerPoint and Excel files without converting them. Each finding names the part of the file and the location that holds it, such as a paragraph, slide or cell. slopvac does not rewrite these files, so you fix them by hand, and it reports unsupported parts, such as an embedded object or a chart sheet. See [Office and diagram files](guides/binary-inputs.md).

## Your agent drafts. *slopvac* briefs it and plans the review. <!-- markdownlint-disable-line MD026 -->

<!-- landing: agents -->

{{harnesses}} and any agent that reads `AGENTS.md` get steering and the `slopvac-prose` skill. Add `--agent` to install a reviewer for {{reviewers}}.

1. `slopvac setup claude --agent`: Writes the managed block in `CLAUDE.md`, the skill and the reviewer. `slopvac setup claude --agent --check` reports drift, `--remove` takes it out.
2. `slopvac prime write`: Prints the installed version's writing guide and lint checklist.
3. `slopvac lint --diff-working-tree .`: Lints the files changed since the last commit, new files included, and reports the findings that touch a changed line. The repository needs at least one commit.
4. `slopvac review README.md --original old.md --dry-run`: Picks the review type and prints what a reviewer model would receive. No model is called.

### Set up by prompt

> Read {{agent_setup_url}} and set up slopvac in this repository.

[Agent setup guide](guides/agent-setup.md)

## Runs where the *review* happens

<!-- landing: runs -->

- Terminal: One native binary for macOS (arm64) and Linux, and Windows through WSL. `--fix` applies the safe fixes, and `--min-score` sets a score floor. Error and density limits still apply, and an incomplete run exits 2.
- Editor: `slopvac lsp` sends diagnostics and code actions to any LSP client. It runs no code-plugin hooks, so run `slopvac lint` for a finding that comes from a hook.
- CI: A GitHub Action that reports through reviewdog, SARIF code scanning and Code Climate. [Git hooks](https://github.com/slopvac/slopvac/blob/{{release}}/docs/hooks.md) for pre-commit, prek, lefthook and hk. [Linter definitions](https://github.com/slopvac/slopvac/blob/{{release}}/docs/ci/megalinter-trunk.md) for MegaLinter and Trunk Code Quality.
- Reports: [{{report_formats}} formats](guides/output-formats.md), from `json` and `sarif` to `junit`, `checkstyle` and `html`.

## Tuned to *your* house style

<!-- landing: tune -->

{{rules}} rules in {{categories}} categories ship in the built-in `core` plugin. One `slopvac.toml` tunes them for your team.

- Style: `core:google` or `core:ste`; the last style listed wins.
- Weight: Give a category more or less weight in the 0 to 100 score.
- Rules: Set any rule to `off`, `suggestion`, `warning` or `error`.
- Terms: Product names and their casing.
- Banned words: Give each banned word a reason and, optionally, a replacement.

Trimmed to the blocklist and terms findings. "Our" raises nothing, because the config turns that rule off.

## Extend it with *plugins*

<!-- landing: plugins -->

When a setting is not enough, a plugin adds rules, formats or reports. Plugins ship as OCI artifacts, release archives, local folders or git commits. `.slopvac/plugins.lock` pins the content of each artifact, archive and commit, and the path of a local folder, so commit the folder's contents along with the lock.

### Data plugins

- Your house rules as files: rule categories, styles, genres, terms and taggers

### Code plugins

- A subprocess over JSON-RPC 2.0: {{hook_kinds}}

### SDKs and recipes

- [SDK overview](sdk/index.md): Python and TypeScript have published SDKs. The Python SDK has its [reference](api/python/). The TypeScript SDK is `@slopvac/plugin` on npm, with its [source](https://github.com/slopvac/slopvac/tree/{{release}}/packages/slopvac-plugin-ts) linked at the release tag. The [Rust API](api/slopvac_plugin/) is built from the release, and the Rust SDK isn't a published package. All use one Rust protocol driver
- [Plugin developer guide](guides/writing-plugins.md): data plugins, code plugins and fixers
- Recipes for new harnesses: `slopvac setup <plugin>:<harness>` runs the trusted recipe code and prints its plan. slopvac leaves the plan's files as they are until `--apply`, which runs the recipe again and writes what it plans then

### Plugin trust

slopvac loads an external data or code plugin only after you trust it. The built-in `core` plugin needs no trust. Run `slopvac plugins trust <id>` locally. In CI, name the portable hash of a data plugin in `SLOPVAC_TRUST`. For a data plugin read in place, that is the `env_hash` that `slopvac plugins list --format json` prints, not the local trust hash; [Lint in CI](guides/ci.md) covers installed data plugins. A code plugin has no portable hash: its hash covers the install path and the `PATH`, and no saved hash matches a fresh runner when the plugin receives an environment value. [Code plugins in CI](https://github.com/slopvac/slopvac/blob/{{release}}/docs/ci/github-action.md) says which runners can approve one. A code plugin and an installed data plugin are trusted by content hash, so a change needs trust again. A data plugin read in place from a project directory is trusted by its location, so an edit needs no new trust. `plugins sync` and `plugins update` never record trust.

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
- [Input and output formats](guides/formats.md)
- [Lint in CI](guides/ci.md)
- [slopvac review](cli/review.md)
- [Configure a project](guides/configuration.md)
- [Configuration reference](config/index.md)
- [Every rule](rules/index.md)
- [Text export for agents](llms.txt)

<!-- landing: footer -->

A passing run means the selected checks stayed within your thresholds. It does not prove the text is true. {{license}}. Text exports for agents: [llms.txt](llms.txt) and [llms-full.txt](llms-full.txt).
