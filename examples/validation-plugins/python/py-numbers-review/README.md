# py-numbers-review

An offline review provider. For each item of a review it answers with the numbers that the item states, so a rewrite that changes a number shows as two lists that differ. A Python SDK example for the docs site.

- Sentinel: `review --type rewrite` lists the numbers of each item: `ten, 3.` against `12, 3.`, exit 0.
- Refusal: none.
- Walk-through cards: S7d.410.
- Fixture: [`fixtures/py-numbers-review`](../../fixtures/py-numbers-review/cases.json). Each case lists its exact exit codes and JSON fields.

## Cases

| Case | Input | Steps: `slopvac` arguments and exit code |
|---|---|---|
| `numbers` | `a.md` from `revised.md`, `old.md` from `original.md` | `review a.md --original old.md --type rewrite` exits 0 |

## Managed install

The pack ships for the managed Python runtime: `runtime = "python"`, `python = "3.12"` and `command = "plugin.py"`. `scripts/validation-plugins/stage.sh py-numbers-review` builds the SDK wheel, copies it to `wheels/` and writes `pylock.toml` with its sha256, for `slopvac --offline plugins add py-numbers-review --source ./py-numbers-review` and `plugins sync`, which exit 0 offline.

Expected to fail: bead slopvac-8l4.9.216.23: plugins trust refuses the managed pack with plugins-trust-inputs-failed and the reason `the managed Python environments are not available`. The CLI never gives plugins add, sync and trust the managed Python environments (crates/slopvac/src/run.rs never calls Runner::with_python), so sync builds no environment. The test `managed::py_numbers_review` installs the managed copy through the offline installer, which checks its lock and wheel hashes. `managed::py_tagger_wiring_gap` checks that `plugins trust` exits 2 with `plugins-trust-inputs-failed` and that reason.

The host and conformance cases run the same `plugin.py` natively: the staged copy's `command` is `bin/probe`, which runs it with `python -I -B` in an SDK environment of the staging.

## Install and reset

`scripts/validation-plugins/stage.sh py-numbers-review` stages both copies. Install one in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
