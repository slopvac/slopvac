# py-recipe

The `recipe` validation plugin on the Python SDK. It mirrors `rs-recipe` and `ts-recipe` on their shared fixture.

- Sentinel: plans `docs/VP.md` = `VP-body\n` for `zed`: plan, diff, apply, check, remove.
- Refusal: harness `vim` plans `../outside.md`: `internal-error`, nothing written, exit 2.
- Walk-through cards: S7c.71, S7c.73, S7d.403, S7d.411, S7d.414.
- Fixture: [`fixtures/recipe`](../../fixtures/recipe/cases.json). Each case lists its exact exit codes and JSON fields.

## Cases

| Case | Input | Steps: `slopvac` arguments and exit code |
|---|---|---|
| `sentinel` | none | `setup py-recipe:zed --format json` exits 0; `setup py-recipe:zed --format json --diff` exits 0; `setup py-recipe:zed --format json --apply` exits 0; `setup py-recipe:zed --format json --check` exits 0; `setup py-recipe:zed --format json --remove` exits 0 |
| `refusal` | none | `setup py-recipe:vim --format json` exits 2; `setup py-recipe:vim --format json --apply` exits 2 |

## Managed install

The pack ships for the managed Python runtime: `runtime = "python"`, `python = "3.12"` and `command = "plugin.py"`. `scripts/validation-plugins/stage.sh py-recipe` builds the SDK wheel, copies it to `wheels/` and writes `pylock.toml` with its sha256, for `slopvac --offline plugins add py-recipe --source ./py-recipe` and `plugins sync`, which exit 0 offline.

The test `managed::py_recipe` installs the managed copy through the offline installer, which checks its lock and wheel hashes, then adds, syncs and trusts it through the CLI and runs the steps of the first case in the managed environment, checking each step's exit code and JSON report. `plugins sync` builds the pack's environment from its lock and wheel, and `lint` runs the plugin as `<env>/bin/python -I -B plugin.py` in that environment.

The host and conformance cases run the same `plugin.py` natively: the staged copy's `command` is `bin/probe`, which runs it with `python -I -B` in an SDK environment of the staging.

## Install and reset

`scripts/validation-plugins/stage.sh py-recipe` stages both copies. Install one in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
