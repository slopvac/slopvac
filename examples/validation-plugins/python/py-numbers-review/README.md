# py-numbers-review

A local review provider that answers from the item text alone, with `network = false` in its manifest. For each item of a review it answers with the numbers that the item states: runs of digits, such as `12` or `3.5`, and the words zero to twenty. A rewrite that changes one of those forms shows as two lists that differ; a number in another form, such as `thirty` or `a dozen`, is not listed. A Python SDK example for the docs site.

- Sentinel: `review --type rewrite` lists the numbers of each item: `ten, 3.` against `12, 3.`, exit 0.
- Refusal: none.
- Walk-through cards: S7d.410.
- Fixture: [`fixtures/py-numbers-review`](../../fixtures/py-numbers-review/cases.json). Each case lists its exact exit codes and JSON fields.

## Cases

| Case | Input | Steps: `slopvac` arguments and exit code |
|---|---|---|
| `numbers` | `a.md` from `revised.md`, `old.md` from `original.md` | `review a.md --original old.md --type rewrite` exits 0 |

## Managed install

The pack ships for the managed Python runtime: `runtime = "python"`, `python = "3.12"` and `command = "plugin.py"`. `scripts/validation-plugins/stage.sh py-numbers-review` builds the SDK wheel, copies it to `wheels/` and writes `pylock.toml` with its sha256, for `slopvac --offline plugins add py-numbers-review --source ./py-numbers-review` and `plugins sync`, which exit 0 offline once uv has a managed Python 3.12, as [the overview](../../README.md#install-a-python-pack) shows.

The test `managed::py_numbers_review` installs the managed copy through the offline installer, which checks its lock and wheel hashes. It then adds, syncs and trusts the plugin through the CLI, and runs the steps of the first case in the managed environment. It checks each step against the expectations that the case lists for it. `plugins sync` builds the pack's environment from its lock and wheel, and `review` runs the plugin as `<env>/bin/python -I -B plugin.py` in that environment.

The host and conformance cases run the same `plugin.py` natively: the staged copy's `command` is `bin/probe`, which runs it with `python -I -B` in an SDK environment of the staging.

## Install and reset

`scripts/validation-plugins/stage.sh py-numbers-review` stages both copies. Install one in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
