# ts-fixer

The `fixer` validation plugin on the TypeScript SDK.

- Sentinel: `robust` becomes `vpfixed` inside its finding, exit 0.
- Refusal: edit at bytes 0 to 1, outside the finding: root notice `internal-error`, file unchanged, exit 2.
- Walk-through cards: S7b.09, S7c.71, S7c.73, S7d.409.
- Fixture: [`fixtures/fixer`](../../fixtures/fixer/cases.json), cases `sentinel`, `refusal`. Each case lists its exact exit codes and JSON fields.

## Build, install and reset

`scripts/validation-plugins/stage.sh ts-fixer` builds `plugin.ts` into `bin/probe`. It needs `node`, `npm` and `bun`. Outside CI, it prints a notice and stages nothing without them, so check that `target/validation-plugins/ts-fixer/bin/probe` exists.
Install it in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
