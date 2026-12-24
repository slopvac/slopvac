---
section: guides
order: 70
---

# Write a plugin

A plugin adds rules, styles, genres, terms or taggers to slopvac. This guide takes you from an empty directory to a tested plugin. [Publishing a plugin](publishing-plugins.md) covers the release. The contract is [plugins.md](../contract/plugins.md). The wire protocol is [plugin-protocol.md](../contract/plugin-protocol.md).

## Pick a kind

- A **data plugin** holds declarative files and runs no code. Start here.
- A **code plugin** also names a command that slopvac runs as a subprocess. Use it for a tagger, an extractor, a scorer, a fixer, a review provider or a binary extractor that declarative files cannot express.

Code plugins need the user's trust before anything loads (`slopvac plugins trust`). A data plugin needs none.

## Write a data plugin

```sh
slopvac plugins new acme-style
slopvac plugins validate acme-style
slopvac plugins test acme-style
```

`plugins new` writes `slopvac-plugin.toml`, one category file with one rule, and `CHANGELOG.md`. The id must be a lowercase slug that starts with a letter, and `core` is reserved. The command writes into a new directory, or into an empty one that `--dir` names.

On the generated plugin, `validate` prints `acme-style 0.1.0 (data) is valid; rules: 1.` and `test` prints `4 passed, 0 failed, 0 incomplete`. Exit codes differ by command:

- `validate`: exit 0 means the plugin is valid, exit 1 means a file of the plugin has a problem, and exit 2 means the check could not run, such as an unreadable path (`plugin-dir-unreadable`).
- `test`: exit 0 means every case and example passed, and exit 1 means a case or example failed. Exit 2 means the plugin did not load (a problem that `validate` reports as exit 1), the path is unreadable, the case runner could not run (`plugin-test-not-run`), or an active rule had nothing to check (`cases-rule-unchecked`). A script that gates on `test` must treat 2 as a failure too, and not only 1.

Each rule carries `cases` and `examples`. `plugins test` runs them, so a rule with neither has nothing to check. Rule ids are `<plugin>:<category>.<rule>` once loaded.

These commands read no project config, lockfile or network. A `slopvac.toml` near the directory changes nothing.

## Write a code plugin

`plugins new --kind code` is refused with `plugin-kind-unsupported`. Write the manifest by hand. The `fence-tagger` example is a tagger. Its manifest declares `kind = "code"`, a `[plugin]` table with `command`, `args` and `network`, and one `[[plugin.hooks]]` entry per hook.

The manifest of the `fence-tagger` example, with `command` naming the plugin's own executable file:

<!-- embed: file/fence-tagger-manifest -->

A listed code hook runs only when the project config routes to it and its trust hash is trusted. A tagger is routed with `[hooks] taggers`, an extractor with `[hooks.extractors]`, a scorer with `[[hooks.scorers]]` and a fixer with `[[hooks.fixers]]` ([config.md](../contract/config.md), section 1.3.4). Spans are UTF-8 byte offsets. The protocol is in [plugin-protocol.md](../contract/plugin-protocol.md).

### Fix findings with a plugin

A fixer proposes edits for findings that have no built-in fix. `slopvac lint --fix` runs the fixers that `[[hooks.fixers]]` lists, in the order of the list:

<!-- embed: file/fixer-config -->

The `rules` list holds rule ids as the report writes them and `<plugin>:*` patterns. A finding goes to the first fixer that lists its rule. A finding with a built-in fix never goes to a fixer. Each edit names the finding it fixes and lies inside that finding's span.

Slopvac treats the edits as untrusted. It checks each fix the way it checks a built-in fix. It skips a fix whole when one edit touches a protected region, overlaps an accepted edit, or, under `--diff`, touches a line that did not change. Slopvac tries the built-in fixes first, then the plugin fixes in the order of the config. Two insertions at one offset overlap. When they belong to different fixes, the fix tried first applies and the later fix is skipped whole. When one fix holds both, that fix is skipped whole and neither applies.

One result may hold at most 1,000 edits and 1 MiB of inserted text, and so may the fixers of one document together. A single result over a limit is invalid (`plugin-output-invalid`), and the run reports that hook as failed. A result that fits alone but would push the document's total over a limit is dropped whole. The run reports the `fix-plugin-budget` notice. The limit on one result is also at most four times the finding spans plus 4,096 bytes, so a short finding allows less than 1 MiB.

A fixer never edits a protected file: `.git`, `.slopvac`, `.env` files, the CI and editor settings, the config file and the files it extends. The run reports `fix-plugin-protected` for such a file. Source files, standalone HTML files, binary hosts and files read through an extractor get no plugin fix.

Add `--dry-run` to see the unified diff without writing a file. It works with the `text`, `pretty` and `full` formats only. The exit code follows the report of the file as it is.

### Make the command packable

`plugins build` refuses a code plugin whose `command` is not a file of the plugin, and it fails with `plugin-input-missing`. The fence-tagger example passes because `command = "plugin.py"` names its executable script. Pick one of these:

- `runtime = "native"` (the default): `command` names an executable file in the plugin, such as a script with a shebang. Set the execute bit yourself (`chmod +x`) before you test a directory or git source locally: sync preserves the file's mode for those sources and does not change it. Only archive and OCI installs set the bit automatically. The host must provide the interpreter.
- `runtime = "python"`: set `python` to an interpreter version such as `3.12`, name the script in `command`, and ship a `pylock.toml` with its wheels. Sync builds the environment from them. This path follows the contract and this guide did not run it.

Every field of the `[plugin]` table is part of the content hash that `plugins trust` records, so any change needs new trust.

## Layout rules

- Paths in `provides` stay inside the plugin: no absolute path, drive letter, backslash or `..`.
- `validate`, `test` and `build` pass over `target/` and every name that starts with a dot. A manifest that selects a file there fails with `plugin-input-excluded`.
- A plugin holds at most 1024 entries and 16 directory levels.
- A rule id may not collide with a built-in rule (`plugin-rule-id-collision`).

## Try it in a project

From the project, add the plugin by path and lint:

```sh
slopvac plugins add acme-style --source ./acme-style
slopvac lint README.md
```

`plugins add` writes a `[[plugins]]` entry to `slopvac.toml`, locks the plugin in `.slopvac/plugins.lock` and installs it. For a code plugin, run `slopvac plugins trust <id>` afterwards.
