# py-drawio-labels

Lints the cell labels of a draw.io diagram saved as a PNG with its source in an `mxfile` `tEXt` chunk. A compressed diagram is listed in `unsupported` with the locator `diagram[N]`. A Python SDK example for the docs site.

- Sentinel: a `.drawio.png` cell label is linted with the locator `drawio/label[1]`: 1 finding, exit 1; a compressed diagram is listed as unsupported: `extract-unsupported` notice, exit 0.
- Refusal: a `.drawio.png` without an `mxfile` chunk: `binary-no-source` in `unchecked`, exit 2.
- Walk-through cards: S7d.412.
- Fixture: [`fixtures/py-drawio-labels`](../../fixtures/py-drawio-labels/cases.json). Each case lists its exact exit codes and JSON fields.
- Conformance: P1 to P24 as the SDK examples of its hook kind, and P7 skips: the suite has no corrupt drawio-png file to send.

## Cases

| Case | Input | Steps: `slopvac` arguments and exit code |
|---|---|---|
| `labels` | `diagram.drawio.png` from `diagram.drawio.png` | `lint --format json --min-score 0 diagram.drawio.png` exits 1 |
| `no-source` | `plain.drawio.png` from `plain.drawio.png` | `lint --format json --min-score 0 plain.drawio.png` exits 2 |
| `compressed` | `compressed.drawio.png` from `compressed.drawio.png` | `lint --format json --min-score 0 compressed.drawio.png` exits 0 |

`diagram.drawio.png` has the labels `We leverage the cache.` and `Read the log.`; `plain.drawio.png` has no `mxfile` chunk; `compressed.drawio.png` has one plain diagram and one compressed one.

## Managed install

The pack ships for the managed Python runtime: `runtime = "python"`, `python = "3.12"` and `command = "plugin.py"`. `scripts/validation-plugins/stage.sh py-drawio-labels` builds the SDK wheel, copies it to `wheels/` and writes `pylock.toml` with its sha256, for `slopvac --offline plugins add py-drawio-labels --source ./py-drawio-labels` and `plugins sync`, which exit 0 offline.

Expected to fail: bead slopvac-8l4.9.216.23: plugins trust refuses the managed pack with plugins-trust-inputs-failed and the reason `the managed Python environments are not available`. The CLI never gives plugins add, sync and trust the managed Python environments (crates/slopvac/src/run.rs never calls Runner::with_python), so sync builds no environment. The test `managed::py_drawio_labels` installs the managed copy through the offline installer, which checks its lock and wheel hashes. `managed::py_tagger_wiring_gap` checks that `plugins trust` exits 2 with `plugins-trust-inputs-failed` and that reason.

The host and conformance cases run the same `plugin.py` natively: the staged copy's `command` is `bin/probe`, which runs it with `python -I -B` in an SDK environment of the staging.

## Install and reset

`scripts/validation-plugins/stage.sh py-drawio-labels` stages both copies. Install one in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
