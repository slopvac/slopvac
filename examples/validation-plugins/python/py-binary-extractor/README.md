# py-binary-extractor

The `binary-extractor` validation plugin on the Python SDK. It mirrors `rs-binary-extractor` and `ts-binary-extractor` on their shared fixture.

- Sentinel: synthetic DOCX through the mapped hook: finding with locator `VP-part-1`, exit 1.
- Refusal: unmapped: `binary-format-ambiguous`, untrusted: `plugin-untrusted`; neither starts the plugin, exit 2.
- Walk-through cards: S7c.71, S7c.72, S7d.412.
- Fixture: [`fixtures/binary-extractor`](../../fixtures/binary-extractor/cases.json). Each case lists its exact exit codes and JSON fields.

## Cases

| Case | Input | Steps: `slopvac` arguments and exit code |
|---|---|---|
| `sentinel` | `a.docx` from `sample.docx` | `lint --format json --min-score 0 a.docx` exits 1 |
| `unmapped` | `a.docx` from `sample.docx` | `lint --format json --min-score 0 a.docx` exits 2 |
| `untrusted` | `a.docx` from `sample.docx` | `plugins untrust py-binary-extractor` exits 0; `lint --format json --min-score 0 a.docx` exits 2 |

## Managed install

The pack ships for the managed Python runtime: `runtime = "python"`, `python = "3.12"` and `command = "plugin.py"`. `scripts/validation-plugins/stage.sh py-binary-extractor` builds the SDK wheel, copies it to `wheels/` and writes `pylock.toml` with its sha256, for `slopvac --offline plugins add py-binary-extractor --source ./py-binary-extractor` and `plugins sync`, which exit 0 offline once uv has a managed Python 3.12, as [the overview](../../README.md#install-a-python-pack) shows.

The test `managed::py_binary_extractor` installs the managed copy through the offline installer, which checks its lock and wheel hashes. It then adds, syncs and trusts the plugin through the CLI, and runs the steps of the first case in the managed environment. It checks each step against the expectations that the case lists for it. `plugins sync` builds the pack's environment from its lock and wheel, and `lint` runs the plugin as `<env>/bin/python -I -B plugin.py` in that environment.

The host and conformance cases run the same `plugin.py` natively: the staged copy's `command` is `bin/probe`, which runs it with `python -I -B` in an SDK environment of the staging.

## Install and reset

`scripts/validation-plugins/stage.sh py-binary-extractor` stages both copies. Install one in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
