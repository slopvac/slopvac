# py-po-extractor

Lints the translations of a gettext `.po` catalog: the text of each non-empty `msgstr` line is a `prose` segment. The `msgid` lines and the comments are not linted. The sample reads one line per `msgstr`, so it misses a translation continued on the lines after it, as in `msgstr ""` followed by string lines. It lints escapes such as `\n` as written, without decoding them. A Python SDK example for the docs site.

- Sentinel: the `msgstr` of a `.po` catalog is a `prose` segment: `leverage` in it is `core:prose-inflation.slop-lexicon`, `robust` in the `msgid` and the comment is not linted, exit 1.
- Refusal: none.
- Walk-through cards: S7d.406.
- Fixture: [`fixtures/py-po-extractor`](../../fixtures/py-po-extractor/cases.json). Each case lists its exact exit codes and JSON fields.

## Cases

| Case | Input | Steps: `slopvac` arguments and exit code |
|---|---|---|
| `msgstr` | `nl.po` from `nl.po` | `lint --format json --min-score 0 nl.po` exits 1 |

## Managed install

The pack ships for the managed Python runtime: `runtime = "python"`, `python = "3.12"` and `command = "plugin.py"`. `scripts/validation-plugins/stage.sh py-po-extractor` builds the SDK wheel, copies it to `wheels/` and writes `pylock.toml` with its sha256, for `slopvac --offline plugins add py-po-extractor --source ./py-po-extractor` and `plugins sync`, which exit 0 offline once uv has a managed Python 3.12, as [the overview](../../README.md#install-a-python-pack) shows.

The test `managed::py_po_extractor` installs the managed copy through the offline installer, which checks its lock and wheel hashes. It then adds, syncs and trusts the plugin through the CLI, and runs the steps of the first case in the managed environment. It checks each step against the expectations that the case lists for it. `plugins sync` builds the pack's environment from its lock and wheel, and `lint` runs the plugin as `<env>/bin/python -I -B plugin.py` in that environment.

The host and conformance cases run the same `plugin.py` natively: the staged copy's `command` is `bin/probe`, which runs it with `python -I -B` in an SDK environment of the staging.

## Install and reset

`scripts/validation-plugins/stage.sh py-po-extractor` stages both copies. Install one in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
