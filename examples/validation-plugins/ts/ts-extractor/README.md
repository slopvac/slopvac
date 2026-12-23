# ts-extractor

The `extractor` validation plugin on the TypeScript SDK.

- Sentinel: one `vp-segment` segment of a `.vp` file gates `<id>:vp.gated`: 1 finding, exit 0.
- Refusal: segment span one byte past the text: `internal-error` in `unchecked`, exit 2.
- Walk-through cards: S7a.04, S7a.05, S7c.71, S7c.73, S7d.406.
- Fixture: [`fixtures/extractor`](../../fixtures/extractor/cases.json), cases `sentinel`, `refusal`. Each case lists its exact exit codes and JSON fields.

Expected to fail: lint refuses the plugin with plugin-too-large. Its load caps the installed tree of a code plugin at 32 MiB. Policies.md section 1.9 caps only the manifest of a code plugin. A Bun-compiled executable is about 150 MB. The test checks that each case's first `lint` step exits 2 with `plugin-too-large`.

## Build, install and reset

`scripts/validation-plugins/stage.sh ts-extractor` builds `plugin.ts` into `bin/probe`.
Install it in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
