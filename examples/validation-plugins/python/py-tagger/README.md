# py-tagger

The `tagger` validation plugin on the Python SDK. It mirrors `rs-tagger` and `ts-tagger` on their shared fixture.

- Sentinel: whole-document tag `vp-tag` gates `<id>:vp.gated`: 1 finding, exit 0.
- Refusal: tag span one byte past the text: `internal-error` in `unchecked`, exit 2.
- Walk-through cards: S7a.05, S7c.71, S7c.73, S7d.405.
- Fixture: [`fixtures/tagger`](../../fixtures/tagger/cases.json). Each case lists its exact exit codes and JSON fields.

## Cases

| Case | Input | Steps: `slopvac` arguments and exit code |
|---|---|---|
| `sentinel` | `a.md` from `sentinel.md` | `lint --format json --min-score 0 a.md` exits 0; `lint --format json --min-score 0 a.md` exits 0 |
| `refusal` | `a.md` from `refusal.md` | `lint --format json --min-score 0 a.md` exits 2 |

## Managed install

The pack ships for the managed Python runtime: `runtime = "python"`, `python = "3.12"` and `command = "plugin.py"`. `scripts/validation-plugins/stage.sh py-tagger` builds the SDK wheel, copies it to `wheels/` and writes `pylock.toml` with its sha256, for `slopvac --offline plugins add py-tagger --source ./py-tagger` and `plugins sync`, which exit 0 offline once uv has a managed Python 3.12, as [the overview](../../README.md#install-a-python-pack) shows.

The test `managed::py_tagger` installs the managed copy through the offline installer, which checks its lock and wheel hashes. It then adds, syncs and trusts the plugin through the CLI, and runs the steps of the first case in the managed environment. It checks each step against the expectations that the case lists for it. `plugins sync` builds the pack's environment from its lock and wheel, and `lint` runs the plugin as `<env>/bin/python -I -B plugin.py` in that environment. It runs on pull requests; the managed test of every other Python pack runs nightly.

The host and conformance cases run the same `plugin.py` natively: the staged copy's `command` is `bin/probe`, which runs it with `python -I -B` in an SDK environment of the staging.

## Install and reset

`scripts/validation-plugins/stage.sh py-tagger` stages both copies. Install one in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
