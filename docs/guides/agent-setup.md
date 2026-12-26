---
section: guides
order: 20
---

# Set up an agent harness

An agent harness, such as Claude Code or OpenCode, reads steering files from the project before it starts work. `slopvac setup` installs project-local steering for a harness, so the harness tells the agent to run slopvac when it writes prose. Setup writes a managed block in the steering file of the harness, the `slopvac-prose` skill and, for `claude` and `opencode`, a reviewer agent. A plugin can add support for more harnesses through a recipe hook.

## Supported harnesses

Slopvac ships support for the harnesses below. The table comes from `slopvac setup --list`, and it shows the files that setup writes for each harness:

<!-- embed: harness-table -->

The `pi` harness is the pi coding agent. It reads `AGENTS.md` and `.agents/skills`, so the built-in `pi` writes the same files as `agents`. `codex` writes them too, except that it targets a non-empty `AGENTS.override.md` when the project has one. A listed recipe that claims `pi` takes precedence: the bare `slopvac setup pi` then plans through the recipe and writes nothing by default. Run `slopvac setup agents` to select the built-in files explicitly.

## Install, check and remove

`slopvac setup <harness>` installs by default, so it writes files as soon as you run it. When you only want to see whether the files are current, run it with `--check` first, which writes nothing. `--root` names the project directory to write into. `--remove` deletes the managed block and the skill again. It keeps a skill that another harness still uses, so removing one harness leaves that skill in place for the other.

The recorded run below checks, installs and removes the steering for `claude`, and then shows that setup refuses to run without a harness name:

<!-- embed: scenario/agent-setup -->

You do not always need to run setup yourself. `slopvac init` runs the same setup for the default harness when it creates a project config. Add `--harness <name>` to set up another harness instead, or `--skip-agents` to skip the steering.

`slopvac init` lists the config and every file the chosen harnesses write or keep, then checks that list before it writes anything. A refusal leaves the project as it was. The check covers these cases:

- Each file is resolved through its links, as the write would follow them. A skill that `--no-skills` keeps is on the list too, so a write cannot turn it into another harness file.
- A symlink whose target is missing, anywhere on the path to a harness file, is refused. An example is `CLAUDE.md` linked to an `AGENTS.md` that does not exist yet: the file that link names depends on which harness writes first. A link out of the project counts when its missing target lies in the project, such as a kept skill linked by an absolute path to that `AGENTS.md`. Fix or remove the link, or create its target, and run `init` again.
- A link to a file or directory that exists keeps working. With `CLAUDE.md` linked to `AGENTS.md`, both harnesses write the block into `AGENTS.md`. One case writes another file than earlier 3.0 release candidates did. With `CLAUDE.md` linked to an existing, empty `AGENTS.override.md`, `--harness codex --harness claude` used to add the block to `AGENTS.md` before Claude filled the override. Now Codex is checked against the override that Claude fills, so both blocks go to the override and `AGENTS.md` stays as it was, in either order of the harnesses.
- Two harnesses can share a steering file or a skill. The config, a steering file and a skill must be different files, and none of them can lie under another. So `--path .omp` with `--harness omp` refuses, since OMP needs `.omp` as a directory, and so does `--path AGENTS.md` with `--harness agents`.
- Codex is checked against the `AGENTS.override.md` that `init` leaves, so `--path AGENTS.override.md` with `--harness codex` refuses when that config gives the override text. An existing, empty `AGENTS.override.md` named by `--path` without `--force` is kept empty, so Codex stays on `AGENTS.md` and `init` goes on. The files themselves decide whether another file is that override: on a filesystem that keeps case, a link to an existing `agents.override.md` leaves Codex on `AGENTS.md`.
- A skill that `--no-skills` keeps may lie under the config, as with `--path .agents`, since `init` does not write it.
- Two new names that differ only in case count as one, so the check holds on a filesystem that ignores case.

Init then writes the files it checked, through the paths they resolved to, so a link changed since the check is not followed again. They are not atomic as a set. A process that replaces a directory on a resolved path after the check can still make a later write fail or land on another file in the project. The config and the files written before that failure then stay, and `init` does not roll them back.

## Set up a harness from a plugin recipe

A plugin recipe supports a harness that slopvac does not ship. The recipe plans the files for that harness, and slopvac writes them only when you ask it to. Follow these steps:

1. Lock, install and trust the plugin, then list its recipe hook in the `[hooks]` table of the project config. The [config contract](../contract/config.md) defines the keys, and [Plugins](../contract/plugins.md) explains trust.
2. Run `slopvac setup <plugin>:<harness>`. With no other flag it prints the plan and writes nothing, so you can read it first. Add `--diff` to see the content of each file.
3. Run the command again with `--apply` to write the plan. Later, `--check` compares the plan with the files in the tree, and `--remove` takes out what the recipe wrote. `--remove` keeps a file that you edited after the recipe wrote it, and it reports that file, so your edits are not lost.
4. To see the harnesses you can name, run `slopvac setup --list`. It shows the route status of each recipe, and it starts no plugin.

The [CLI reference](../reference/cli.md) lists every flag of setup, the flags that conflict and the exit codes. The [plugin protocol](../contract/plugin-protocol.md) defines the recipe hook, and the [error codes](../reference/error-codes.md) name each refusal.

## Read setup from a script

A script that needs the result of setup should read JSON, not the text report. With `--format json`, setup prints one document for every harness, built-in or plugin, and for every mode. `schemas/v3/setup-output.schema.json` describes the document, and [Output policies](../contract/policies.md) say how it may change between versions. Read the `state` of each file in that document instead of parsing the text report.
