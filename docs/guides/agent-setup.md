# Set up an agent harness

`slopvac setup` installs project-local steering for an agent harness: a managed block in the steering file, the `slopvac-prose` skill and, for some harnesses, a reviewer agent. Only built-in harnesses are supported.

## Supported harnesses

The table comes from `slopvac setup --list`.

<!-- embed: harness-table -->

## Install, check and remove

Install is the default action, and it writes files. Run `--check` first when you only want to look. `--root` names the project directory. `--remove` deletes the managed block and the skill, and keeps a skill that another harness still uses.

<!-- embed: scenario/agent-setup -->

`slopvac init` runs the same setup for the default harness. Add `--harness <name>` for another, or `--skip-agents` to skip steering.
