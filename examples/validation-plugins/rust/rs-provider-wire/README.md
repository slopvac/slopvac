# rs-provider-wire

A raw wire fixture for the `provider` hook, written without the SDK driver.

- Sentinel: none: a raw wire fixture, not an SDK plugin.
- Refusal: the same reply with the last of its two item ids changed: `review-provider-reply-invalid`, exit 2. The case `matched` replies with the ids as sent and succeeds.
- Walk-through cards: S7c.73.
- Fixture: [`fixtures/provider-wire`](../../fixtures/provider-wire/cases.json), cases `matched`, `refusal`. Each case lists its exact exit codes and the output it expects: standard output and the error code.

## Build, install and reset

`scripts/validation-plugins/stage.sh rs-provider-wire` builds `src/main.rs` into `bin/probe`.
Install it in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
