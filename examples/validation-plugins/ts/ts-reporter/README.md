# ts-reporter

The `reporter` validation plugin on the TypeScript SDK.

- Sentinel: `probe` renders `{"passed":<bool>,"producer":"VP"}`, exit 0 or 1.
- Refusal: `probe` on a document whose path holds `vp-refuse` fails with `document-invalid`: exit 2, empty standard output and no `--out` file.
- Escaping: `bytes` renders ESC and a line-start `::`: escaped on stdout, raw with `--out`, whose receipt is `report: <path>`.
- Walk-through cards: S7b.01, S7b.02, S7c.71, S7c.73, S7d.402, S7d.407.
- Fixture: [`fixtures/reporter`](../../fixtures/reporter/cases.json), cases `sentinel`, `escaping`, `refusal`. Each case lists its exact exit codes and JSON fields.

Expected to fail: lint refuses the plugin with plugin-too-large. Its load caps the installed tree of a code plugin at 32 MiB. Policies.md section 1.9 caps only the manifest of a code plugin. A Bun-compiled executable is about 150 MB. The test checks that each case's first `lint` step exits 2 with `plugin-too-large`.

## Build, install and reset

`scripts/validation-plugins/stage.sh ts-reporter` builds `plugin.ts` into `bin/probe`.
Install it in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
