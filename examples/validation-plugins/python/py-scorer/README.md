# py-scorer

The `scorer` validation plugin on the Python SDK. It mirrors `rs-scorer` and `ts-scorer` on their shared fixture.

- Sentinel: score 142.5: `below-min` at min 143 (exit 1), passes at min 100 (exit 0).
- Refusal: score -1: `internal-error` in `unchecked`, score status `failed`, exit 2.
- Walk-through cards: S7a.05, S7c.71, S7c.73, S7d.408.
- Fixture: [`fixtures/scorer`](../../fixtures/scorer/cases.json). Each case lists its exact exit codes and JSON fields.

## Cases

| Case | Input | Steps: `slopvac` arguments and exit code |
|---|---|---|
| `sentinel` | `a.md` from `sentinel.md` | `lint --format json --min-score 0 a.md` exits 1 |
| `above-100` | `a.md` from `sentinel.md` | `lint --format json --min-score 0 a.md` exits 0 |
| `refusal` | `a.md` from `refusal.md` | `lint --format json --min-score 0 a.md` exits 2 |

## Managed install

The pack ships for the managed Python runtime: `runtime = "python"`, `python = "3.12"` and `command = "plugin.py"`. `scripts/validation-plugins/stage.sh py-scorer` builds the SDK wheel, copies it to `wheels/` and writes `pylock.toml` with its sha256, for `slopvac --offline plugins add py-scorer --source ./py-scorer` and `plugins sync`, which exit 0 offline.

Expected to fail: bead slopvac-8l4.9.216.23: plugins trust refuses the managed pack with plugins-trust-inputs-failed and the reason `the managed Python environments are not available`. The CLI never gives plugins add, sync and trust the managed Python environments (crates/slopvac/src/run.rs never calls Runner::with_python), so sync builds no environment. The test `managed::py_scorer` installs the managed copy through the offline installer, which checks its lock and wheel hashes. `managed::py_tagger_wiring_gap` checks that `plugins trust` exits 2 with `plugins-trust-inputs-failed` and that reason.

The host and conformance cases run the same `plugin.py` natively: the staged copy's `command` is `bin/probe`, which runs it with `python -I -B` in an SDK environment of the staging.

## Install and reset

`scripts/validation-plugins/stage.sh py-scorer` stages both copies. Install one in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
