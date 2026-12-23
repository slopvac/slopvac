# rs-provider-wire

A raw wire fixture for the `provider` hook, written without the SDK driver.

- Sentinel: none: a raw wire fixture, not an SDK plugin.
- Refusal: result entry for an item the host never sent: `review-provider-reply-invalid`, exit 2.
- Walk-through cards: S7c.73.
- Fixture: [`fixtures/provider-wire`](../../fixtures/provider-wire/cases.json), cases `refusal`. Each case lists its exact exit codes and JSON fields.

## Build, install and reset

`scripts/validation-plugins/stage.sh rs-provider-wire` builds `src/main.rs` into `bin/probe`.
Install it in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
