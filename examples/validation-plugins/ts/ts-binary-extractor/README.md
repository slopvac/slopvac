# ts-binary-extractor

The `binary-extractor` validation plugin on the TypeScript SDK.

- Sentinel: synthetic DOCX through the mapped hook: finding with locator `VP-part-1`, exit 1.
- Refusal: unmapped: `binary-format-ambiguous`, untrusted: `plugin-untrusted`; neither starts the plugin, exit 2.
- Walk-through cards: S7c.71, S7c.72, S7d.412.
- Fixture: [`fixtures/binary-extractor`](../../fixtures/binary-extractor/cases.json), cases `sentinel`, `unmapped`, `untrusted`. Each case lists its exact exit codes and JSON fields.

## Build, install and reset

`scripts/validation-plugins/stage.sh ts-binary-extractor` builds `plugin.ts` into `bin/probe`. It needs `node`, `npm` and `bun`. Outside CI, it prints a notice and stages nothing without them, so check that `target/validation-plugins/ts-binary-extractor/bin/probe` exists.
Install it in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
