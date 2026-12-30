# data-full

A data pack.

- Sentinel: every provides slot but blocklists: a finding, a genre, a style, a tagger context and a prime note name the pack, and the declared term raises a `core:terms.casing` finding.
- Refusal: `configs`: `extends = ["data-full:vp"]` is refused with `config-extends-missing`, exit 2 (config.md section 1.1).
- Walk-through cards: S6.02, S6.03.
- Fixture: [`fixtures/data-full`](../../fixtures/data-full/cases.json), cases `every-slot`, `config-extends`. Each case lists its exact exit codes and JSON fields.

## Build, install and reset

It holds no code: `scripts/validation-plugins/stage.sh data-full` copies it as it is.
Install it in a new project and reset between cases as [the overview](../../README.md#install-a-pack-and-reset) shows.
