# ts-provider

The `provider` validation plugin on the TypeScript SDK.

- Sentinel: Completion `VP-REVIEW` under the requested model, `review` exit 0.
- Refusal: model `vp-malformed` gets an empty model name: `internal-error`, exit 2.
- Walk-through cards: S7c.71, S7c.73, S7d.410.
- Fixture: [`fixtures/provider`](../../fixtures/provider/cases.json), cases `sentinel`, `refusal`. Each case lists its exact exit codes and the output it expects.

## Build, install and reset

`scripts/validation-plugins/stage.sh ts-provider` builds `plugin.ts` into `bin/probe`. It needs `node`, `npm` and `bun`. Outside CI, it prints a notice and stages nothing without them, so check that `target/validation-plugins/ts-provider/bin/probe` exists.
Install it in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
