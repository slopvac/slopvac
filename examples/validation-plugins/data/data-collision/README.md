# data-collision

A data pack.

- Sentinel: control: none, the pack is refused.
- Refusal: rule id collides with a built-in rule: `plugin-rule-id-collision`, exit 2.
- Walk-through cards: S6.02.
- Fixture: [`fixtures/data-controls`](../../fixtures/data-controls/cases.json), cases `malformed-style`, `collision`. Each case lists its exact exit codes and JSON fields.

## Build, install and reset

It holds no code: `scripts/validation-plugins/stage.sh data-collision` copies it as it is.
Install it in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
