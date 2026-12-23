# py-po-extractor

Lints the translations of a gettext `.po` catalog: the text of each non-empty `msgstr` line is a `prose` segment. The `msgid` lines and the comments are not linted. A Python SDK example for the docs site.

- Sentinel: the `msgstr` of a `.po` catalog is a `prose` segment: `leverage` in it is `core:prose-inflation.slop-lexicon`, `robust` in the `msgid` and the comment is not linted, exit 1.
- Refusal: none.
- Walk-through cards: S7d.406.
- Fixture: [`fixtures/py-po-extractor`](../../fixtures/py-po-extractor/cases.json). Each case lists its exact exit codes and JSON fields.

## Cases

| Case | Input | Steps: `slopvac` arguments and exit code |
|---|---|---|
| `msgstr` | `nl.po` from `nl.po` | `lint --format json --min-score 0 nl.po` exits 1 |

## Managed install

The pack ships for the managed Python runtime: `runtime = "python"`, `python = "3.12"` and `command = "plugin.py"`. `scripts/validation-plugins/stage.sh py-po-extractor` builds the SDK wheel, copies it to `wheels/` and writes `pylock.toml` with its sha256, for `slopvac --offline plugins add py-po-extractor --source ./py-po-extractor` and `plugins sync`, which exit 0 offline.

Expected to fail: bead slopvac-8l4.9.216.23: plugins trust refuses the managed pack with plugins-trust-inputs-failed and the reason `the managed Python environments are not available`. The CLI never gives plugins add, sync and trust the managed Python environments (crates/slopvac/src/run.rs never calls Runner::with_python), so sync builds no environment. The test `managed::py_po_extractor` installs the managed copy through the offline installer, which checks its lock and wheel hashes. `managed::py_tagger_wiring_gap` checks that `plugins trust` exits 2 with `plugins-trust-inputs-failed` and that reason.

The host and conformance cases run the same `plugin.py` natively: the staged copy's `command` is `bin/probe`, which runs it with `python -I -B` in an SDK environment of the staging.

## Install and reset

`scripts/validation-plugins/stage.sh py-po-extractor` stages both copies. Install one in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
