---
section: guides
order: 20
---

# Set up an agent harness

`slopvac setup` installs project-local steering for an agent harness: a managed block in the steering file, the `slopvac-prose` skill and, for `claude` and `opencode`, a reviewer agent. A plugin can add harnesses through a recipe hook.

## Supported harnesses

The table comes from `slopvac setup --list`.

<!-- embed: harness-table -->

## Install, check and remove

Install is the default action, and it writes files. Run `--check` first when you only want to look. `--root` names the project directory. `--remove` deletes the managed block and the skill, and keeps a skill that another harness still uses.

<!-- embed: scenario/agent-setup -->

`slopvac init` runs the same setup for the default harness. Add `--harness <name>` for another, or `--skip-agents` to skip steering.

## Set up a harness from a plugin recipe

A plugin recipe plans the files for a harness that slopvac does not ship. The steps:

1. Lock, install and trust the plugin, then list its recipe hook in the `[hooks]` table of the project config. The [config contract](../contract/config.md) defines the keys, and [Plugins](../contract/plugins.md) covers trust.
2. Run `slopvac setup <plugin>:<harness>`. With no other flag it prints the plan and writes nothing. Add `--diff` to see each file's content.
3. Run it again with `--apply` to write the plan. `--check` compares the plan with the tree, and `--remove` takes out what the recipe wrote. `--remove` keeps a file you edited after the recipe wrote it, and reports it.
4. `slopvac setup --list` shows the harnesses you can name, with the route status of each recipe. It starts no plugin.

The [CLI reference](../reference/cli.md) lists every flag, its conflicts and its exit codes. The [plugin protocol](../contract/plugin-protocol.md) defines the recipe hook, and the [error codes](../reference/error-codes.md) name each refusal.

With `--format json`, setup prints one document for every harness, built-in or plugin, and for every mode. `schemas/v3/setup-output.schema.json` describes it, and [Output policies](../contract/policies.md) say how it may change. Read the `state` of each file there instead of parsing the text report.
