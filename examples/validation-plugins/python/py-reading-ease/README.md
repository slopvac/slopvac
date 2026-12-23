# py-reading-ease

Scores each document by its Flesch reading ease. Short plain sentences score above 100, a valid score. A text that would score below 0 scores 0.0, because the protocol refuses a negative score. A Python SDK example for the docs site.

- Sentinel: Flesch reading ease: `Read the log.` scores 119.2, above 100 and valid, exit 0.
- Refusal: a dense sentence would score below 0; the score stops at 0.0, `below-min` at min 60, exit 1.
- Walk-through cards: S7d.408.
- Fixture: [`fixtures/py-reading-ease`](../../fixtures/py-reading-ease/cases.json). Each case lists its exact exit codes and JSON fields.

## Cases

| Case | Input | Steps: `slopvac` arguments and exit code |
|---|---|---|
| `flesch` | `plain.md` from `plain.md`, `dense.md` from `dense.md` | `lint --format json --min-score 0 plain.md` exits 0; `lint --format json --min-score 0 dense.md` exits 1 |

## Managed install

The pack ships for the managed Python runtime: `runtime = "python"`, `python = "3.12"` and `command = "plugin.py"`. `scripts/validation-plugins/stage.sh py-reading-ease` builds the SDK wheel, copies it to `wheels/` and writes `pylock.toml` with its sha256, for `slopvac --offline plugins add py-reading-ease --source ./py-reading-ease` and `plugins sync`, which exit 0 offline.

Expected to fail: bead slopvac-8l4.9.216.23: plugins trust refuses the managed pack with plugins-trust-inputs-failed and the reason `the managed Python environments are not available`. The CLI never gives plugins add, sync and trust the managed Python environments (crates/slopvac/src/run.rs never calls Runner::with_python), so sync builds no environment. The test `managed::py_reading_ease` installs the managed copy through the offline installer, which checks its lock and wheel hashes. `managed::py_tagger_wiring_gap` checks that `plugins trust` exits 2 with `plugins-trust-inputs-failed` and that reason.

The host and conformance cases run the same `plugin.py` natively: the staged copy's `command` is `bin/probe`, which runs it with `python -I -B` in an SDK environment of the staging.

## Install and reset

`scripts/validation-plugins/stage.sh py-reading-ease` stages both copies. Install one in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
