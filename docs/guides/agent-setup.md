# Set up an agent harness

`slopvac setup` installs project-local steering for an agent harness: a managed block in the steering file, the `slopvac-prose` skill and, for some harnesses, a reviewer agent. A plugin can add harnesses through a recipe hook.

## Supported harnesses

The table comes from `slopvac setup --list`.

<!-- embed: harness-table -->

## Install, check and remove

Install is the default action, and it writes files. Run `--check` first when you only want to look. `--root` names the project directory. `--remove` deletes the managed block and the skill, and keeps a skill that another harness still uses.

<!-- embed: scenario/agent-setup -->

`slopvac init` runs the same setup for the default harness. Add `--harness <name>` for another, or `--skip-agents` to skip steering.

## Set up a harness from a plugin recipe

A plugin recipe plans the files for a harness that slopvac does not ship. Lock, install and trust the plugin, then list the recipe hook as `recipes = ["acme:kit"]` under `[hooks]` in the project config.

Name the harness as `<plugin>:<harness>`. A bare harness name works when exactly one listed recipe claims it and no built-in harness uses it. When two listed hooks claim one harness, the bare name fails with `setup-harness-collision`, so use the qualified form.

`slopvac setup acme:zed` prints the plan and writes nothing. Each line shows the action, the path, the byte count and a mark for a path that needs `--allow-path`. `--diff` adds each file's content, escaped for a terminal. `--apply` writes the plan, `--check` compares it with the tree and exits 1 on drift, and `--remove` deletes what the recipe wrote. `--list` shows each listed recipe with its route status and starts no plugin.

`--format json` prints the same data as a report with `schema_version` 3, described by `setup-output.schema.json`. Read the `state` of each file there instead of parsing the text.
