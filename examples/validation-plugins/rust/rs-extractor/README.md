# rs-extractor

The `extractor` validation plugin on the Rust SDK.

- Sentinel: one `vp-segment` segment of a `.vp` file gates `<id>:vp.gated`: 1 finding, exit 0.
- Refusal: segment span one byte past the text: `internal-error` in `unchecked`, exit 2.
- Walk-through cards: S7a.04, S7a.05, S7c.71, S7c.73, S7d.406.
- Fixture: [`fixtures/extractor`](../../fixtures/extractor/cases.json), cases `sentinel`, `refusal`. Each case lists its exact exit codes and JSON fields.

## Build, install and reset

`scripts/validation-plugins/stage.sh rs-extractor` builds `src/main.rs` into `bin/probe`.
Install it in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
