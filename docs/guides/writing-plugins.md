---
section: guides
order: 70
---

# Write a plugin

A plugin extends slopvac with your own rules, styles, genres, terms or taggers, so a team can enforce its house style next to the built-in rules. This guide takes you from an empty directory to a tested plugin. When the plugin works, [Publishing a plugin](publishing-plugins.md) covers the release. The contract for plugins is [plugins.md](../contract/plugins.md), and the wire protocol is [plugin-protocol.md](../contract/plugin-protocol.md).

## Pick a kind

Before you start, decide which kind of plugin you need:

- A **data plugin** holds declarative files and runs no code. Most rule sets fit this kind, so start here.
- A **code plugin** also names a command that slopvac runs as a subprocess. Use one for a tagger, an extractor, a scorer, a fixer, a review provider or a binary extractor, when declarative files cannot express what you need.

A plugin needs the user's trust (`slopvac plugins trust <id>`, which needs the plugin id) before anything of it loads: a code plugin runs code on the user's machine, and a data plugin's files change lint results.

## Write a data plugin

Three commands create a data plugin, check its files and run its tests:

```sh
slopvac plugins new acme-style
slopvac plugins validate acme-style
slopvac plugins test acme-style
```

`plugins new` writes a new plugin with three parts: `slopvac-plugin.toml`, one category file holding one rule, and `CHANGELOG.md`. The id must be a lowercase slug that starts with a letter, and `core` is reserved for the built-in rules. The command writes into a new directory, or into an empty directory that `--dir` names.

The manifest that `plugins new` writes sets `slopvac_api = 2`, the highest extension API that slopvac implements. API 2 adds `pos`, a list of [part-of-speech conditions](../contract/rules.md#part-of-speech-conditions) on a pattern rule, and a plugin whose rules set `pos` must declare it.

On the generated plugin, `validate` prints `acme-style 0.1.0 (data) is valid; rules: 1.` and `test` prints `4 passed, 0 failed, 0 incomplete`. The two commands use their exit codes differently, so a script must read each one on its own terms:

- `validate` exits 0 when the plugin is valid and 1 when a file of the plugin has a problem. It exits 2 when the check could not run, such as on an unreadable path (`plugin-dir-unreadable`).
- `test` exits 0 when every case and example passed, and 1 when a case or an example failed. It exits 2 in four situations: the plugin did not load (a problem that `validate` reports as exit 1), the path is unreadable, the case runner could not run (`plugin-test-not-run`), or an active rule had nothing to check (`cases-rule-unchecked`). A script that gates on `test` must treat 2 as a failure too, not only 1.

Each rule carries `cases` and `examples`, and `plugins test` runs them. A rule with neither has nothing to check, which is why `test` reports it. Once the plugin loads, its rule ids take the form `<plugin>:<category>.<rule>`.

These commands read no project config, lockfile or network, so the result is the same with or without a `slopvac.toml` near the plugin directory.

## Write a code plugin

A code plugin has no generator: `plugins new --kind code` is refused with `plugin-kind-unsupported`, so you write the manifest by hand. The [validation plugins](../../examples/validation-plugins/README.md) hold a working code plugin for each hook kind that you can start from. The `fence-tagger` example is a tagger you can copy. Its manifest declares `kind = "code"`, a `[plugin]` table with `command`, `args` and `network`, and one `[[plugin.hooks]]` entry for each hook.

<!-- embed: sdk-links -->

Here is the manifest of the `fence-tagger` example. Its `command` names the plugin's own executable file:

<!-- embed: file/fence-tagger-manifest -->

The executable it names is this script. Set its execute bit with `chmod +x plugin.py`:

<!-- embed: file/fence-tagger-plugin -->

Declaring a hook in the manifest does not run it. A listed code hook runs only when the project config routes to it and its trust hash is trusted. The config routes each kind of hook from its own key: a tagger from `[hooks] taggers`, an extractor from `[hooks.extractors]`, a scorer from `[[hooks.scorers]]` and a fixer from `[[hooks.fixers]]` ([config.md](../contract/config.md), section 1.3.4). Spans in the protocol are UTF-8 byte offsets. The full protocol is in [plugin-protocol.md](../contract/plugin-protocol.md).

### Fix findings with a plugin

A fixer plugin proposes edits for findings that have no built-in fix. When you run `slopvac lint --fix`, slopvac runs the fixers that `[[hooks.fixers]]` lists, in the order of the list:

<!-- embed: file/fixer-config -->

The `rules` list of each fixer holds rule ids, written as the report writes them, and `<plugin>:*` patterns. A finding goes to the first fixer that lists its rule. A finding with a built-in fix never goes to a fixer. Each edit that a fixer returns names the finding it fixes, and it must lie inside that finding's span.

Slopvac treats the edits of a fixer as untrusted, and it checks each fix the way it checks a built-in fix. It skips a fix whole when one of its edits touches a protected region or overlaps an edit it already accepted. In a run scoped to a diff (`--diff-base` or `--diff-working-tree`), it also skips a fix whole when an edit touches a line that did not change. Slopvac tries the built-in fixes first, and then the plugin fixes in the order of the config. Two insertions at the same offset count as overlapping. When they belong to different fixes, the fix tried first applies and the later fix is skipped whole. When one fix holds both, that fix is skipped whole and neither insertion applies.

Fixers also have size limits, so one plugin cannot flood a document with edits. One result may hold at most 1,000 edits and 1 MiB of inserted text, and the same limits apply to all fixers of one document together. A single result over a limit is invalid (`plugin-output-invalid`), and the run reports that hook as failed. A result that fits on its own but would push the document's total over a limit is dropped whole, and the run reports the `fix-plugin-budget` notice. The limit on one result is also at most four times the length of the finding spans plus 4,096 bytes, so a short finding allows less than 1 MiB.

Slopvac refuses every fixer edit to a protected file. The protected files are `.git`, `.slopvac`, `.env` files, the CI and editor settings, the config file and the files it extends. When a fix targets one of them, the run reports `fix-plugin-protected`. Some files get no plugin fix at all: source files, standalone HTML files, binary hosts and files read through an extractor.

To see what the fixes would change before they touch any file, add `--dry-run`. It prints the unified diff and leaves the linted files as they were. It works with the `text`, `pretty` and `full` formats only. The exit code follows the report of the file as it is now, not as it would be after the fixes.

### Make the command packable

`plugins build` packs only the files of the plugin, so the plugin's `command` must be one of them. It refuses a code plugin whose `command` is not a file of the plugin, and it fails with `plugin-input-missing`. The fence-tagger example passes because `command = "plugin.py"` names its executable script. Pick one of these runtimes:

- With `runtime = "native"`, the default, `command` names an executable file in the plugin, such as a script with a shebang line. Set the execute bit yourself (`chmod +x`) before you test a directory or git source locally, because sync preserves the file's mode for those sources and does not change it. Only archive and OCI installs set the bit automatically. The host must provide the interpreter.
- With `runtime = "python"`, set `python` to an interpreter version such as `3.12`, name the script in `command`, and ship a `pylock.toml` with its wheels. Sync builds the environment from them. This path follows the contract, but this guide did not run it.

Every field of the `[plugin]` table is part of the content hash that `plugins trust` records. Any change to the table therefore needs the user to trust the plugin again.

## Layout rules

Whatever the kind, the files of a plugin must follow these rules:

- Paths in `provides` stay inside the plugin, so they hold no absolute path, drive letter, backslash or `..`.
- `validate`, `test` and `build` pass over `target/` and every name that starts with a dot. A manifest that selects a file there fails with `plugin-input-excluded`.
- A plugin holds at most 1024 entries and 16 directory levels.
- A plugin holds regular files and directories only. A symlink anywhere in the tree that the commands read is refused with `plugin-file-link`, so replace each link with a copy of its target.
- A rule id may not collide with a built-in rule (`plugin-rule-id-collision`).

## Try it in a project

To see the plugin at work, add it to a project by its path, trust it and lint a file. Run these commands from the directory that holds `acme-style`, where the project starts with no `slopvac.toml`. `slopvac init --skip-agents` writes the config, and the `printf` line creates the `acme-style-sample.md` that the last command lints. The `&&` chain stops at the first command that fails, and the `test` line stops it when `acme-style-sample.md` already exists, so the commands overwrite no document. Read the plugin's files before you trust it:

<!-- embed: file/try-plugin -->

The run exits 0 and reports `acme-style:words.utilize` on line 1, with the message `Use "use" instead of utilize.`, next to the findings of the built-in rules. The plugin's rule is a warning, so the gate passes.

`plugins add` writes a `[[plugins]]` entry to `slopvac.toml`, locks the plugin in `.slopvac/plugins.lock` and installs it. It records no trust, and until `plugins trust` does, `lint` refuses the plugin with `plugin-untrusted`.

A plugin that you add by the path of a project directory is used in place. The lock records its path and no digest. A data plugin stays trusted through your edits, so the next lint applies a valid edit that keeps the version in the manifest. Trust of a code plugin covers its files: after an edit changes them, run `slopvac plugins trust <id>` again, or its hooks do not run.

If the plugin reads an environment variable, list its name in `env` in the manifest and tell users to grant it in their `[[plugins]]` entry; without both, the plugin does not see it. The trust hash covers the granted value, so a user trusts the plugin again after the value changes, such as after a token rotation. Slopvac redacts exact copies of a granted value of 8 bytes or more from its own output, and leaves a shorter value as it is. The plugin can still write the value elsewhere, so ask users for a credential with the narrowest scope the plugin needs.

To install a published plugin that an index lists, run `slopvac plugins add <name>`. For one that no index lists, give its source: `slopvac plugins add <name> --source oci://ghcr.io/<namespace>/<name>`. [Publishing a plugin](publishing-plugins.md) covers the key and trust steps that follow. The GitHub package page of a published plugin shows a `docker pull` snippet: ignore it, and install with `slopvac plugins add`.
