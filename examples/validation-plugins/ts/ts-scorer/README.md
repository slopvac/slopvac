# ts-scorer

The `scorer` validation plugin on the TypeScript SDK.

- Sentinel: score 142.5: `below-min` at min 143 (exit 1), passes at min 100 (exit 0).
- Refusal: score -1: `internal-error` in `unchecked`, score status `failed`, exit 2.
- Walk-through cards: S7a.05, S7c.71, S7c.73, S7d.408.
- Fixture: [`fixtures/scorer`](../../fixtures/scorer/cases.json), cases `sentinel`, `above-100`, `refusal`. Each case lists its exact exit codes and JSON fields.

## Build, install and reset

`scripts/validation-plugins/stage.sh ts-scorer` builds `plugin.ts` into `bin/probe`. It needs `node`, `npm` and `bun`. Outside CI, it prints a notice and stages nothing without them, so check that `target/validation-plugins/ts-scorer/bin/probe` exists.
Install it in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
