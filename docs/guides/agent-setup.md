---
section: guides
order: 20
---

# Set up an agent harness

An agent harness, such as Claude Code or OpenCode, reads steering files from the project before it starts work. `slopvac setup` installs project-local steering for a harness, so the harness tells the agent to run slopvac when it writes prose. Setup writes a managed block in the steering file of the harness and the `slopvac-prose` skill. With `--agent`, it also writes a reviewer agent for `claude` and `opencode`. A plugin can add support for more harnesses through a recipe hook.

## Supported harnesses

Slopvac ships support for the harnesses below. The table comes from `slopvac setup --list`, and it shows the files that setup writes for each harness:

<!-- embed: harness-table -->

The `pi` harness is the pi coding agent. It reads `AGENTS.md` and `.agents/skills`, so the built-in `pi` writes the same files as `agents`. `codex` writes them too, except that it targets a non-empty `AGENTS.override.md` when the project has one. A listed recipe that claims `pi` wins: the bare `slopvac setup pi` then plans through the recipe and, by default, prints the plan and does not apply its file changes. With `--apply` it applies them. Run `slopvac setup agents` to select the built-in files explicitly.

## Install, check and remove

For a built-in harness, `slopvac setup <harness>` installs by default, so it writes files as soon as you run it. To see whether the managed files are current, run it with `--check` first. `--check` reports their state and leaves the files as they are. `--root` names the project directory to write into. `--remove` deletes the managed block, the skill and the reviewer again, with or without `--agent`. It keeps a skill that another harness still uses, so removing one harness leaves that skill in place for the other.

The reviewer is opt-in, and each run states the whole selection. To install it, run `slopvac setup claude --agent`, with `--reviewer-model <model>` when you pin a model. Repeat the same `--agent` and `--reviewer-model` flags when you check or install again. A plain `slopvac setup claude` removes an installed reviewer. A plain `slopvac setup claude --check` reports an installed reviewer as `stale` and exits 1, and so does a check with `--agent` but another model than the install.

The recorded run below checks, installs and removes the steering for `claude`, and then shows that setup refuses to run without a harness name:

<!-- embed: scenario/agent-setup -->

You do not always need to run setup yourself. `slopvac init` runs the same setup for the default harness. It keeps an existing config and still brings the steering files up to date, so pass `--skip-agents` on a later run when you want the files left alone. Add `--harness <name>` to set up another harness instead, or `--skip-agents` to skip the steering.

## Set up a harness from a plugin recipe

A plugin recipe supports a harness that slopvac does not ship. The recipe plans the files for that harness, and slopvac writes them only when you ask it to. Follow these steps:

1. Lock, install and trust the plugin, then list its recipe hook in the `[hooks]` table of the project config. The [config contract](../contract/config.md) defines the keys, and [Plugins](../contract/plugins.md) explains trust.
2. Run `slopvac setup <plugin>:<harness>`. With no other flag it prints the plan for you to read. The preview runs the plugin with your rights, and slopvac itself writes no file. Add `--diff` to see the content of each file.
3. A plan that writes a tool or CI configuration path, such as `.github/workflows/slopvac.yml`, marks that file with `needs_allow_path` (`[needs --allow-path]` in the text report). Without approval, the preview exits 2 with `recipe-path-needs-allow`. To approve a path, pass `--allow-path` with that exact path, and repeat the flag for each path.
4. Run the command again with `--apply`, and with the same `--allow-path` flags, which `--check` and `--remove` need too. It runs the recipe again and writes the plan that this run returns, which is not a saved copy of the preview. Later, `--check` compares the plan with the files in the tree, and `--remove` takes out what the recipe wrote. `--remove` keeps a file that you edited after the recipe wrote it, and it reports that file, so your edits are not lost.
5. To see the harnesses you can name, run `slopvac setup --list`. It shows the route status of each recipe, and it starts no plugin.

The [CLI reference](../reference/cli.md) lists the setup flags, the flags that conflict and the exit codes. The [plugin protocol](../contract/plugin-protocol.md) defines the recipe hook, and the [error codes](../reference/error-codes.json) name each refusal.

## Read setup from a script

A script that needs the result of setup should read JSON, not the text report. With `--format json`, a setup run that reports its result prints one document, for built-in and plugin harnesses and for every mode. `schemas/v3/setup-output.schema.json` describes the document, and [Output policies](../contract/policies.md) say how it may change between versions. For an install, check or removal, read the `state` of each file instead of parsing the text report. `--list` differs: one document holds `harnesses`, and each harness lists its files as paths, with no state.

A built-in run that stops with an error prints no document. It exits 2 with empty standard output, and the reason goes to standard error as an `error[<code>]` line. A run can stop before setup has a plan, for an unknown harness, a flag that applies to a plugin recipe only or an invalid `--reviewer-model`. It can also stop after the plan. An install or removal refuses a malformed steering block before it writes. A write can also fail after an earlier write succeeded, and the earlier write stays in place. The setup document has no error field. A script therefore reads the exit status first and keeps standard error for the code. Empty standard output means that there is no report, not that setup wrote nothing, so run `slopvac setup <harness> --check` to see the state of the files.
