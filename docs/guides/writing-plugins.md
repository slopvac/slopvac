# Write a plugin

A plugin adds rules, styles, genres, terms or taggers to slopvac. This guide takes you from an empty directory to a tested plugin. [Publishing a plugin](publishing-plugins.md) covers the release. The contract is [plugins.md](../contract/plugins.md), and the wire protocol is [plugin-protocol.md](../contract/plugin-protocol.md).

## Pick a kind

- A **data plugin** holds declarative files and runs no code. Start here.
- A **code plugin** also names a command that slopvac runs as a subprocess. Use it for a tagger, extractor, reporter, fixer, scorer, provider or recipe that declarative files cannot express.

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

`plugins new --kind code` is refused with `plugin-kind-unsupported`. Write the manifest by hand. [`examples/fence-tagger`](../../packages/slopvac-plugin/examples/fence-tagger) is a complete tagger. Its manifest declares `kind = "code"`, a `[plugin]` table with `command`, `args` and `network`, and one `[[plugin.hooks]]` entry per hook.

The Python SDK in [`packages/slopvac-plugin`](../../packages/slopvac-plugin/README.md) handles framing, the lifecycle, cancellation and output checks:

```python
from slopvac_plugin import Document, Plugin, Tag

plugin = Plugin("my-tagger", "0.1.0")


@plugin.tagger("main")
def tag(doc: Document, ctx) -> list[Tag]:
    return [Tag("prose", doc.span(0, len(doc.text)), 1.0, "whole document")]


if __name__ == "__main__":
    plugin.run()
```

Two values must match the manifest: `Plugin(network=...)` equals `network`, and the hooks you register are a subset of the declared hooks. Spans are UTF-8 byte offsets. `Document.span` converts character offsets.

Test the protocol with the conformance suite, which accepts a plugin in any language:

```sh
pip install "slopvac-plugin[conformance]"
slopvac-plugin-conformance --manifest slopvac-plugin.toml -- python plugin.py
```

Exit 0 means every applicable case passed, 1 means a case failed, and 2 means the suite could not run.

### Make the command packable

`plugins build` refuses a code plugin whose `command` is not a file of the plugin. The fence-tagger example uses `command = "python"`, which is enough for `validate` but not for `build`: building a copy of it exits 2 with `plugin-input-missing`. Pick one of these:

- `runtime = "native"` (the default): `command` names an executable file in the plugin, such as a script with a shebang. Set the execute bit yourself (`chmod +x`) before you test a directory or git source locally: sync preserves the file's mode for those sources and does not change it. Only archive and OCI installs set the bit automatically. The host must provide the interpreter and the SDK.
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
