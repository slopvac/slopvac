# py-plain-words

Fixes the `core:prose-inflation.slop-lexicon` findings that have a plain word, such as `leverage` to `use`. A finding with no plain word gets no edit, and each edit covers its finding's span. A Python SDK example for the docs site.

- Sentinel: `They leverage the cache.` becomes `They use the cache.`; `robust` has no plain word and stays, exit 1.
- Refusal: none.
- Walk-through cards: S7d.409, S7b.04.
- Fixture: [`fixtures/py-plain-words`](../../fixtures/py-plain-words/cases.json). Each case lists its exact exit codes and JSON fields.

## Cases

| Case | Input | Steps: `slopvac` arguments and exit code |
|---|---|---|
| `plain` | `a.md` from `a.md` | `lint --fix --format json --min-score 0 a.md` exits 1 |

## Managed install

The pack ships for the managed Python runtime: `runtime = "python"`, `python = "3.12"` and `command = "plugin.py"`. `scripts/validation-plugins/stage.sh py-plain-words` builds the SDK wheel, copies it to `wheels/` and writes `pylock.toml` with its sha256, for `slopvac --offline plugins add py-plain-words --source ./py-plain-words` and `plugins sync`, which exit 0 offline.

Expected to fail: bead slopvac-8l4.9.216.23: plugins trust refuses the managed pack with plugins-trust-inputs-failed and the reason `the managed Python environments are not available`. The CLI never gives plugins add, sync and trust the managed Python environments (crates/slopvac/src/run.rs never calls Runner::with_python), so sync builds no environment. The test `managed::py_plain_words` installs the managed copy through the offline installer, which checks its lock and wheel hashes. `managed::py_tagger_wiring_gap` checks that `plugins trust` exits 2 with `plugins-trust-inputs-failed` and that reason.

The host and conformance cases run the same `plugin.py` natively: the staged copy's `command` is `bin/probe`, which runs it with `python -I -B` in an SDK environment of the staging.

## Install and reset

`scripts/validation-plugins/stage.sh py-plain-words` stages both copies. Install one in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
