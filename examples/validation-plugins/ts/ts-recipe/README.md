# ts-recipe

The `recipe` validation plugin on the TypeScript SDK.

- Sentinel: plans `docs/VP.md` = `VP-body\n` for `zed`: plan, diff, apply, check, remove.
- Refusal: harness `vim` plans `../outside.md`: `internal-error`, nothing written, exit 2.
- Walk-through cards: S7c.71, S7c.73, S7d.403, S7d.411.
- Fixture: [`fixtures/recipe`](../../fixtures/recipe/cases.json), cases `sentinel`, `refusal`. Each case lists its exact exit codes and the output it expects.

## Build, install and reset

`scripts/validation-plugins/stage.sh ts-recipe` builds `plugin.ts` into `bin/probe`. It needs `node`, `npm` and `bun`. Outside CI, it prints a notice and stages nothing without them, so check that `target/validation-plugins/ts-recipe/bin/probe` exists.
Install it in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
