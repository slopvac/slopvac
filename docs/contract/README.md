# Slopvac 3.0 contract

This directory holds the specs for the 3.0 contract. The schemas live in `schemas/v3/`.
The schemas in schemas/v3 are generated from the Rust types by slopvac-schemas. CI regenerates them and fails on any difference. The conformance corpus is hand-written, and both the Python and Rust implementations must accept and reject it exactly as cases.toml says.

## Layout

- `schemas/v3/<artifact>.schema.json` uses kebab-case names. The artifacts are:
  `common`, `lint-report`, `rule`, `category`, `config`, `frontmatter`,
  `plugin-manifest`, `style`, `genre`, `tagger`, `blocklist`, `terms`, `plugins-lock`,
  `plugins-output`, `plugin-index`, `doctor-report`, `explain-config`, `rules-output`,
  `claims`, `review-plan`, `plugin-protocol` and `version`.
- `schemas/v3/conformance/<artifact>/valid/` and `invalid/` hold instances in native
  TOML, YAML or JSON.
- `invalid/cases.toml` maps each invalid file to a JSON pointer where it must fail.
- `docs/contract/<topic>.md` holds one spec per bead. A spec states semantics and links
  `$defs` by pointer. Field descriptions live in the schema `description`, not in tables.

## Specs

- [doctor.md](doctor.md) specifies the `doctor` command and its JSON report.
- [plugin-index.md](plugin-index.md) specifies the plugin index and `plugins search`.
- [policies.md](policies.md) sets the network, accessibility and API lifecycle policies.
- [plugins.md](plugins.md) specifies data plugins and code plugins, the `slopvac plugins` commands, namespaces, signing keys, styles, genres, taggers, terms and the lockfile.
- [profiles.md](profiles.md) maps 2.x profiles and tiers onto the 3.0 model.
- [compat/](compat/) holds the 2.x to 3.0 compatibility matrix and its dispositions.

## Conventions

- Schemas use the JSON Schema 2020-12 dialect.
- <a id="whole-numbers"></a>Whole numbers: a JSON integer field takes a number written with a fraction or an exponent, such as `2.0` or `2e0`, as JSON Schema does. slopvac reads such a number as a 64-bit float, so it counts as whole when that float is whole, such as `3.0000000000000001`, which rounds to `3.0`. The whole float must lie within the field's bounds and must not exceed 2^53 - 1 (9007199254740991), because a larger float can stand for several integers. An integer written without a fraction or exponent is read exactly, up to the field's bounds. This holds for the integer fields that the reader of the contract data decodes this way: `schema_version`, `slopvac_api`, the positions and counts of a lint report, and a segment range. Every other integer field, such as `cases[].want` in a rule, takes a plain JSON integer and refuses `1.0`, and so does the plugin protocol ([plugin-protocol.md](plugin-protocol.md#22-message-size-and-depth)).
- `$id` is `https://slopvac.github.io/slopvac/schemas/v3/<file>`. It never changes.
- Every root instance carries `schema_version` set to 3. Lint JSON jumps from 1 to 3.
  Minor changes are additive only. `slopvac_api` in plugin manifests is a separate version.
- Shared shapes live in `common.schema.json`. A change to a shared def links the owner
  bead named in that def's `description`.
- A schema without a root shape, such as `common`, takes instances named
  `<Def>--<name>.<ext>`. The harness validates them against `#/$defs/<Def>`.

## Add an artifact

Add the schema file and its conformance files. The harness in
`tests/contract/test_schemas.py` discovers them, so the harness needs no code change. Run
`just contract`.

## Prose

Spec files here are deliverable prose. Lint each with
`uvx --from ./packages/slopvac-lint slopvac lint <file> --format json`. Exit 0 passes.
