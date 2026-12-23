# ts-binary-extractor

The `binary-extractor` validation plugin on the TypeScript SDK.

- Sentinel: synthetic DOCX through the mapped hook: finding with locator `VP-part-1`, exit 1.
- Refusal: unmapped: `binary-format-ambiguous`, untrusted: `plugin-untrusted`; neither starts the plugin, exit 2.
- Walk-through cards: S7c.71, S7c.72, S7d.412.
- Fixture: [`fixtures/binary-extractor`](../../fixtures/binary-extractor/cases.json), cases `sentinel`, `unmapped`, `untrusted`. Each case lists its exact exit codes and JSON fields.

Expected to fail: lint refuses the plugin with plugin-too-large. Its load caps the installed tree of a code plugin at 32 MiB. Policies.md section 1.9 caps only the manifest of a code plugin. A Bun-compiled executable is about 150 MB. The test checks that each case's first `lint` step exits 2 with `plugin-too-large`.

## Build, install and reset

`scripts/validation-plugins/stage.sh ts-binary-extractor` builds `plugin.ts` into `bin/probe`.
Install it in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
