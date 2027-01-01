# ts-reporter

The `reporter` validation plugin on the TypeScript SDK.

- Sentinel: `probe` renders `{"passed":<bool>,"producer":"VP"}`, exit 0 or 1.
- Refusal: `probe` on a document whose path holds `vp-refuse` fails with `document-invalid`: exit 2, empty standard output and no `--out` file.
- Escaping: `bytes` renders ESC and a line-start `::`: escaped on stdout, raw with `--out`, whose receipt is `report: <path>`.
- Walk-through cards: S7b.01, S7b.02, S7c.71, S7c.73, S7d.402, S7d.407.
- Fixture: [`fixtures/reporter`](../../fixtures/reporter/cases.json), cases `sentinel`, `escaping`, `refusal`. Each case lists its exact exit codes and the output it expects: standard output, the error code, written files and absent paths.

## Build, install and reset

`scripts/validation-plugins/stage.sh ts-reporter` builds `plugin.ts` into `bin/probe`. It needs `node`, `npm` and `bun`. Outside CI, it prints a notice and stages nothing without them, so check that `target/validation-plugins/ts-reporter/bin/probe` exists.
Install it in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
