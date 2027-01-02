# rs-provider

The `provider` validation plugin on the Rust SDK.

- Sentinel: Completion `VP-REVIEW` under the requested model, `review` exit 0.
- Refusal: model `vp-malformed` gets an empty model name: `internal-error`, exit 2.
- Walk-through cards: S7c.71, S7c.73, S7d.410.
- Fixture: [`fixtures/provider`](../../fixtures/provider/cases.json), cases `sentinel`, `refusal`. Each case lists its exact exit codes and the output it expects.

## Build, install and reset

`scripts/validation-plugins/stage.sh rs-provider` builds `src/main.rs` into `bin/probe`.
Install it in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
