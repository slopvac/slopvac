# py-admonitions

Tags the GitHub alerts of a Markdown document, such as `> [!NOTE]`, as the context `admonition`. Its category `admonition` holds the rule `filler`, which flags filler words such as `obviously` only inside an alert. A Python SDK example for the docs site.

- Sentinel: the GitHub alert `> [!NOTE]` is tagged `admonition`, so `<id>:admonition.filler` flags `Obviously` in it and not the same word outside: 1 finding, exit 0.
- Refusal: not listed in `[hooks] taggers`: no `admonition` finding.
- Walk-through cards: S7d.405.
- Fixture: [`fixtures/py-admonitions`](../../fixtures/py-admonitions/cases.json). Each case lists its exact exit codes and JSON fields.

## Cases

| Case | Input | Steps: `slopvac` arguments and exit code |
|---|---|---|
| `alert` | `a.md` from `alert.md` | `lint --format json --min-score 0 a.md` exits 0 |
| `unlisted` | `a.md` from `alert.md` | `lint --format json --min-score 0 a.md` exits 0 |

## Managed install

The pack ships for the managed Python runtime: `runtime = "python"`, `python = "3.12"` and `command = "plugin.py"`. `scripts/validation-plugins/stage.sh py-admonitions` builds the SDK wheel, copies it to `wheels/` and writes `pylock.toml` with its sha256, for `slopvac --offline plugins add py-admonitions --source ./py-admonitions` and `plugins sync`, which exit 0 offline.

Expected to fail: bead slopvac-8l4.9.216.23: plugins trust refuses the managed pack with plugins-trust-inputs-failed and the reason `the managed Python environments are not available`. The CLI never gives plugins add, sync and trust the managed Python environments (crates/slopvac/src/run.rs never calls Runner::with_python), so sync builds no environment. The test `managed::py_admonitions` installs the managed copy through the offline installer, which checks its lock and wheel hashes. `managed::py_tagger_wiring_gap` checks that `plugins trust` exits 2 with `plugins-trust-inputs-failed` and that reason.

The host and conformance cases run the same `plugin.py` natively: the staged copy's `command` is `bin/probe`, which runs it with `python -I -B` in an SDK environment of the staging.

## Install and reset

`scripts/validation-plugins/stage.sh py-admonitions` stages both copies. Install one in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
