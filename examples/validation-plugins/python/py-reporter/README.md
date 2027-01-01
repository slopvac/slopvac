# py-reporter

The `reporter` validation plugin on the Python SDK. It mirrors `rs-reporter` and `ts-reporter` on their shared fixture.

- Sentinel: `probe` renders `{"passed":<bool>,"producer":"VP"}`, exit 0 or 1.
- Refusal: `probe` on a path holding `vp-refuse` fails with `document-invalid`: exit 2, empty stdout, no `--out` file.
- Escaping: `bytes` renders ESC and a line-start `::`: escaped on stdout, raw with `--out`.
- Walk-through cards: S7b.01, S7b.02, S7c.71, S7c.73, S7d.402, S7d.407.
- Fixture: [`fixtures/reporter`](../../fixtures/reporter/cases.json). Each case lists its exact exit codes and the output it expects: standard output, the error code, written files and absent paths.

## Cases

| Case | Input | Steps: `slopvac` arguments and exit code |
|---|---|---|
| `sentinel` | `clean.md` from `clean.md`, `bad.md` from `bad.md` | `lint --format plugin:py-reporter:probe clean.md` exits 0; `lint --format plugin:py-reporter:probe bad.md` exits 1; `lint --format plugin:py-reporter:probe --out gate.json bad.md` exits 1 |
| `escaping` | `clean.md` from `clean.md` | `lint --format plugin:py-reporter:bytes clean.md` exits 0; `lint --format plugin:py-reporter:bytes --out raw.txt clean.md` exits 0 |
| `refusal` | `vp-refuse.md` from `clean.md` | `lint --format plugin:py-reporter:probe --out never.txt vp-refuse.md` exits 2 |

## Managed install

The pack ships for the managed Python runtime: `runtime = "python"`, `python = "3.12"` and `command = "plugin.py"`. `scripts/validation-plugins/stage.sh py-reporter` builds the SDK wheel, copies it to `wheels/` and writes `pylock.toml` with its sha256, for `slopvac --offline plugins add py-reporter --source ./py-reporter` and `plugins sync`, which exit 0 offline once uv has a managed Python 3.12, as [the overview](../../README.md#install-a-python-pack) shows.

The test `managed::py_reporter` installs the managed copy through the offline installer, which checks its lock and wheel hashes. It then adds, syncs and trusts the plugin through the CLI, and runs the steps of the first case in the managed environment. It checks each step against the expectations that the case lists for it. `plugins sync` builds the pack's environment from its lock and wheel, and `lint` runs the plugin as `<env>/bin/python -I -B plugin.py` in that environment.

The host and conformance cases run the same `plugin.py` natively: the staged copy's `command` is `bin/probe`, which runs it with `python -I -B` in an SDK environment of the staging.

## Install and reset

`scripts/validation-plugins/stage.sh py-reporter` stages both copies. Install one in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
