# py-provider

The `provider` validation plugin on the Python SDK. It mirrors `rs-provider` and `ts-provider` on their shared fixture.

- Sentinel: Completion `VP-REVIEW` under the requested model, `review` exit 0.
- Refusal: model `vp-malformed` gets an empty model name: `internal-error`, exit 2.
- Walk-through cards: S7c.71, S7c.73, S7d.410.
- Fixture: [`fixtures/provider`](../../fixtures/provider/cases.json). Each case lists its exact exit codes and the output it expects.

## Cases

| Case | Input | Steps: `slopvac` arguments and exit code |
|---|---|---|
| `sentinel` | `a.md` from `revised.md`, `old.md` from `original.md` | `review a.md --original old.md --type rewrite` exits 0 |
| `refusal` | `a.md` from `revised.md`, `old.md` from `original.md` | `review a.md --original old.md --type rewrite` exits 2 |

## Managed install

The pack ships for the managed Python runtime: `runtime = "python"`, `python = "3.12"` and `command = "plugin.py"`. `scripts/validation-plugins/stage.sh py-provider` builds the SDK wheel, copies it to `wheels/` and writes `pylock.toml` with its sha256, for `slopvac --offline plugins add py-provider --source ./py-provider` and `plugins sync`, which exit 0 offline once uv has a managed Python 3.12, as [the overview](../../README.md#install-a-python-pack) shows.

The test `managed::py_provider` installs the managed copy through the offline installer, which checks its lock and wheel hashes. It then adds, syncs and trusts the plugin through the CLI, and runs the steps of the first case in the managed environment. It checks each step against the expectations that the case lists for it. `plugins sync` builds the pack's environment from its lock and wheel, and `review` runs the plugin as `<env>/bin/python -I -B plugin.py` in that environment.

The host and conformance cases run the same `plugin.py` natively: the staged copy's `command` is `bin/probe`, which runs it with `python -I -B` in an SDK environment of the staging.

## Install and reset

`scripts/validation-plugins/stage.sh py-provider` stages both copies. Install one in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
