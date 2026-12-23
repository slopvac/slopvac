# rs-fixer

The `fixer` validation plugin on the Rust SDK.

- Sentinel: `robust` becomes `vpfixed` inside its finding, exit 0.
- Refusal: edit at bytes 0 to 1, outside the finding: root notice `internal-error`, file unchanged, exit 2.
- Walk-through cards: S7b.04, S7b.09, S7c.71, S7c.73, S7d.409.
- Fixture: [`fixtures/fixer`](../../fixtures/fixer/cases.json), cases `sentinel`, `refusal`. Each case lists its exact exit codes and JSON fields.

## Build, install and reset

`scripts/validation-plugins/stage.sh rs-fixer` builds `src/main.rs` into `bin/probe`.
Install it in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
