# py-ci-recipe

A setup recipe for the harness `github-actions`. It plans `.github/workflows/slopvac.yml`, a workflow that installs the pinned `slopvac` CLI with `pipx run` and lints `docs` on each pull request. The option `paths` replaces `docs` with space-separated relative paths; each is checked against a safe character set and written as one quoted argument, and anything else is refused. A Python SDK example for the docs site.

- Sentinel: plans `.github/workflows/slopvac.yml`; `--apply --allow-path` writes it, exit 0.
- Refusal: without `--allow-path`: `recipe-path-needs-allow`, nothing written, exit 2.
- Walk-through cards: S7d.411, S7d.403.
- Fixture: [`fixtures/py-ci-recipe`](../../fixtures/py-ci-recipe/cases.json). Each case lists its exact exit codes and JSON fields.

## Cases

| Case | Input | Steps: `slopvac` arguments and exit code |
|---|---|---|
| `workflow` | none | `setup py-ci-recipe:github-actions --format json` exits 2; `setup py-ci-recipe:github-actions --format json --apply --allow-path .github/workflows/slopvac.yml` exits 0 |

## Managed install

The pack ships for the managed Python runtime: `runtime = "python"`, `python = "3.12"` and `command = "plugin.py"`. `scripts/validation-plugins/stage.sh py-ci-recipe` builds the SDK wheel, copies it to `wheels/` and writes `pylock.toml` with its sha256, for `slopvac --offline plugins add py-ci-recipe --source ./py-ci-recipe` and `plugins sync`, which exit 0 offline.

Expected to fail: bead slopvac-8l4.9.216.23: plugins trust refuses the managed pack with plugins-trust-inputs-failed and the reason `the managed Python environments are not available`. The CLI never gives plugins add, sync and trust the managed Python environments (crates/slopvac/src/run.rs never calls Runner::with_python), so sync builds no environment. The test `managed::py_ci_recipe` installs the managed copy through the offline installer, which checks its lock and wheel hashes. `managed::py_tagger_wiring_gap` checks that `plugins trust` exits 2 with `plugins-trust-inputs-failed` and that reason.

The host and conformance cases run the same `plugin.py` natively: the staged copy's `command` is `bin/probe`, which runs it with `python -I -B` in an SDK environment of the staging.

## Install and reset

`scripts/validation-plugins/stage.sh py-ci-recipe` stages both copies. Install one in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
