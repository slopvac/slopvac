# data-blocklist

A data pack.

- Sentinel: `plugins list` names `blocklists/vp.yml`.
- Refusal: lint applies no plugin blocklist: `plugin-content-not-applied`, exit 2.
- Walk-through cards: S6.06.
- Fixture: [`fixtures/data-blocklist`](../../fixtures/data-blocklist/cases.json), cases `not-applied`. Each case lists its exact exit codes and JSON fields.

## Build, install and reset

It holds no code: `scripts/validation-plugins/stage.sh data-blocklist` copies it as it is.
Install it in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
