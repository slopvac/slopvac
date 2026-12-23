# py-counts-reporter

Renders a lint report as one JSON object for a dashboard: `passed`, `documents`, `findings` and `by_rule`, the count of findings of each rule id. A Python SDK example for the docs site.

- Sentinel: `counts` renders `{"passed","documents","findings","by_rule"}` as JSON, exit 1 with a finding and 0 without.
- Refusal: none.
- Walk-through cards: S7d.407, S7b.01.
- Fixture: [`fixtures/py-counts-reporter`](../../fixtures/py-counts-reporter/cases.json). Each case lists its exact exit codes and JSON fields.

## Cases

| Case | Input | Steps: `slopvac` arguments and exit code |
|---|---|---|
| `counts` | `bad.md` from `bad.md`, `clean.md` from `clean.md` | `lint --format plugin:py-counts-reporter:counts --min-score 0 bad.md clean.md` exits 1; `lint --format plugin:py-counts-reporter:counts --min-score 0 clean.md` exits 0 |

## Managed install

The pack ships for the managed Python runtime: `runtime = "python"`, `python = "3.12"` and `command = "plugin.py"`. `scripts/validation-plugins/stage.sh py-counts-reporter` builds the SDK wheel, copies it to `wheels/` and writes `pylock.toml` with its sha256, for `slopvac --offline plugins add py-counts-reporter --source ./py-counts-reporter` and `plugins sync`, which exit 0 offline.

Expected to fail: bead slopvac-8l4.9.216.23: plugins trust refuses the managed pack with plugins-trust-inputs-failed and the reason `the managed Python environments are not available`. The CLI never gives plugins add, sync and trust the managed Python environments (crates/slopvac/src/run.rs never calls Runner::with_python), so sync builds no environment. The test `managed::py_counts_reporter` installs the managed copy through the offline installer, which checks its lock and wheel hashes. `managed::py_tagger_wiring_gap` checks that `plugins trust` exits 2 with `plugins-trust-inputs-failed` and that reason.

The host and conformance cases run the same `plugin.py` natively: the staged copy's `command` is `bin/probe`, which runs it with `python -I -B` in an SDK environment of the staging.

## Install and reset

`scripts/validation-plugins/stage.sh py-counts-reporter` stages both copies. Install one in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
