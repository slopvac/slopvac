# rs-tagger

The `tagger` validation plugin on the Rust SDK.

- Sentinel: whole-document tag `vp-tag` gates `<id>:vp.gated`: 1 finding, exit 0.
- Refusal: tag span one byte past the text: `internal-error` in `unchecked`, exit 2.
- Walk-through cards: S7a.05, S7c.71, S7c.73, S7d.405.
- Fixture: [`fixtures/tagger`](../../fixtures/tagger/cases.json), cases `sentinel`, `refusal`. Each case lists its exact exit codes and JSON fields.

## Build, install and reset

`scripts/validation-plugins/stage.sh rs-tagger` builds `src/main.rs` into `bin/probe`.
Install it in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
