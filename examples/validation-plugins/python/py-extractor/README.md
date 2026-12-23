# py-extractor

The `extractor` validation plugin on the Python SDK. It mirrors `rs-extractor` and `ts-extractor` on their shared fixture.

- Sentinel: one `vp-segment` segment of a `.vp` file gates `<id>:vp.gated`: 1 finding, exit 0.
- Refusal: segment span one byte past the text: `internal-error` in `unchecked`, exit 2.
- Walk-through cards: S7a.04, S7a.05, S7c.71, S7c.73, S7d.406.
- Fixture: [`fixtures/extractor`](../../fixtures/extractor/cases.json). Each case lists its exact exit codes and JSON fields.

## Cases

| Case | Input | Steps: `slopvac` arguments and exit code |
|---|---|---|
| `sentinel` | `a.vp` from `sentinel.vp` | `lint --format json --min-score 0 a.vp` exits 0 |
| `refusal` | `a.vp` from `refusal.vp` | `lint --format json --min-score 0 a.vp` exits 2 |

## Managed install

The pack ships for the managed Python runtime: `runtime = "python"`, `python = "3.12"` and `command = "plugin.py"`. `scripts/validation-plugins/stage.sh py-extractor` builds the SDK wheel, copies it to `wheels/` and writes `pylock.toml` with its sha256, for `slopvac --offline plugins add py-extractor --source ./py-extractor` and `plugins sync`, which exit 0 offline.

Expected to fail: bead slopvac-8l4.9.216.23: plugins trust refuses the managed pack with plugins-trust-inputs-failed and the reason `the managed Python environments are not available`. The CLI never gives plugins add, sync and trust the managed Python environments (crates/slopvac/src/run.rs never calls Runner::with_python), so sync builds no environment. The test `managed::py_extractor` installs the managed copy through the offline installer, which checks its lock and wheel hashes. `managed::py_tagger_wiring_gap` checks that `plugins trust` exits 2 with `plugins-trust-inputs-failed` and that reason.

The host and conformance cases run the same `plugin.py` natively: the staged copy's `command` is `bin/probe`, which runs it with `python -I -B` in an SDK environment of the staging.

## Install and reset

`scripts/validation-plugins/stage.sh py-extractor` stages both copies. Install one in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
