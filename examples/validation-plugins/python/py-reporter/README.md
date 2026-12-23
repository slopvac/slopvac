# py-reporter

The `reporter` validation plugin on the Python SDK. It mirrors `rs-reporter` and `ts-reporter` on their shared fixture.

- Sentinel: `probe` renders `{"passed":<bool>,"producer":"VP"}`, exit 0 or 1.
- Refusal: `bytes` renders ESC and a line-start `::`: escaped on stdout, raw with `--out`.
- Walk-through cards: S7b.01, S7b.02, S7c.71, S7c.73, S7d.402, S7d.407.
- Fixture: [`fixtures/reporter`](../../fixtures/reporter/cases.json). Each case lists its exact exit codes and JSON fields.

## Cases

| Case | Input | Steps: `slopvac` arguments and exit code |
|---|---|---|
| `sentinel` | `clean.md` from `clean.md`, `bad.md` from `bad.md` | `lint --format plugin:py-reporter:probe clean.md` exits 0; `lint --format plugin:py-reporter:probe bad.md` exits 1; `lint --format plugin:py-reporter:probe --out gate.json bad.md` exits 1 |
| `refusal` | `clean.md` from `clean.md` | `lint --format plugin:py-reporter:bytes clean.md` exits 0; `lint --format plugin:py-reporter:bytes --out raw.txt clean.md` exits 0 |

## Managed install

The pack ships for the managed Python runtime: `runtime = "python"`, `python = "3.12"` and `command = "plugin.py"`. `scripts/validation-plugins/stage.sh py-reporter` builds the SDK wheel, copies it to `wheels/` and writes `pylock.toml` with its sha256, for `slopvac --offline plugins add py-reporter --source ./py-reporter` and `plugins sync`, which exit 0 offline.

Expected to fail: bead slopvac-8l4.9.216.23: plugins trust refuses the managed pack with plugins-trust-inputs-failed. The CLI never gives plugins add, sync and trust the managed Python environments (crates/slopvac/src/run.rs never calls Runner::with_python), so sync builds no environment. The test `managed::py_reporter` checks that `plugins trust` exits 2 with `plugins-trust-inputs-failed`.

The host and conformance cases run the same `plugin.py` natively: the staged copy's `command` is `bin/probe`, which runs it with `python -I -B` in an SDK environment of the staging.

## Install and reset

`scripts/validation-plugins/stage.sh py-reporter` stages both copies. Install one in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
