# Slopvac 3.0 contract

This directory holds the specs for the 3.0 contract. The schemas live in `schemas/v3/`.
The schemas in schemas/v3 are generated from the Rust types by slopvac-schemas. CI regenerates them and fails on any difference. The conformance corpus is hand-written. The Python schema check accepts all `valid/` instances and rejects all `invalid/` instances, and `invalid/cases.toml` names the JSON Pointer of each defect. The Rust readers agree except for the intentional exceptions that their corpus tests name.

## Layout

- `schemas/v3/<artifact>.schema.json` uses kebab-case names. The artifacts are:
  `common`, `lint-report`, `rule`, `category`, `config`, `frontmatter`,
  `plugin-manifest`, `style`, `genre`, `tagger`, `blocklist`, `terms`, `plugins-lock`,
  `plugins-output`, `plugin-index`, `doctor-report`, `explain-config`, `rules-output`,
  `claims`, `review-plan`, `setup-output`, `migrate-output`, `plugin-protocol`, `version`,
  and the two code lists `error-codes` and `plugin-protocol-codes`. `ARTIFACTS` in
  `crates/slopvac-schemas/src/artifacts.rs` is the full inventory.
- `schemas/v3/conformance/<artifact>/valid/` and `invalid/` hold instances in native
  TOML, YAML or JSON.
- `invalid/cases.toml` maps each invalid file to a JSON pointer where it must fail.
- `schemas/v3/conformance/plugin-index/reader-only/` and `schema-only/` are intentional exceptions. In `reader-only/` the schema accepts and the Rust reader refuses at the pointer in its `cases.toml`, because JSON Schema cannot enforce entry order or the uniqueness of the namespace and id pair. In `schema-only/` the schema refuses and the reader accepts. Only the Python harness reads it.
- `schemas/v3/conformance/plugin-protocol/invalid/response-null-id-success.json` is an intentional exception. The schema refuses it. The Rust host treats a reply with a null id as a response that matches no pending request (plugin-protocol.md section 6.1). The cap on unsolicited messages in threat-model.md section 5.5 applies to it. `SCHEMA_INVALID_HOST_IGNORES` in `crates/slopvac-plugins/src/protocol_corpus.rs` lists it.
- `docs/contract/<topic>.md` holds one spec per bead. A spec states semantics and links
  `$defs` by pointer. Field descriptions live in the schema `description`, not in tables.

## Specs

- [config.md](config.md) specifies `slopvac.toml`, its layers and front matter.
- [rules.md](rules.md) specifies rules, categories and the rule files.
- [positions.md](positions.md) specifies where a finding or a fix sits in a file.
- [lint-report.md](lint-report.md) specifies the `lint --format json` report beyond its schema.
- [plugin-protocol.md](plugin-protocol.md) specifies the protocol between the host and a code plugin.
- [threat-model.md](threat-model.md) sets the threat model for plugins, trust, OCI and signing keys.
- [doctor.md](doctor.md) specifies the `doctor` command and its JSON report.
- [plugin-index.md](plugin-index.md) specifies the plugin index and `plugins search`.
- [policies.md](policies.md) sets the network, accessibility and API lifecycle policies.
- [cli.md](cli.md) records how the commands write file paths in JSON output and how they escape them.
- [plugins.md](plugins.md) specifies data plugins and code plugins, the `slopvac plugins` commands, namespaces, signing keys, styles, genres, taggers, terms and the lockfile.
- [profiles.md](profiles.md) maps 2.x profiles and tiers onto the 3.0 model.
- [compat/](compat/) holds the 2.x to 3.0 compatibility matrix, [matrix.md](compat/matrix.md) and [matrix.json](compat/matrix.json), and its dispositions.

## Conventions

- Schemas use the JSON Schema 2020-12 dialect.
- <a id="whole-numbers"></a>Whole numbers: integer fields of slopvac's contract data accept a number written with a fraction or an exponent, such as `2.0` or `2e0`, as JSON Schema does. These fields include versions (`schema_version`, `slopvac_api`), lint-report positions and counts, spans and segment ranges, and notice payloads (limits, line numbers). slopvac reads such a number as a 64-bit float, and it counts as whole when that float is whole (`3.0000000000000001` rounds to `3.0`), within the field's bounds and at most 2^53 - 1 (9007199254740991). An integer written without a fraction or exponent is read exactly, up to the field's bounds. Two places are strict: a rule's `cases[].want` and the plugin protocol ([plugin-protocol.md](plugin-protocol.md#22-message-size-and-depth)) take plain JSON integers only and refuse `1.0`.
- JSON paths: `lint --format json` and `plugins list --format json` write a path as the command holds it. On the wire the shared JSON writer escapes the C0 and C1 controls and the bidirectional characters, as [lint-report.md](lint-report.md#read-a-report) lists. A reader that decodes the document gets those characters back, so a program that shows a decoded path treats it as untrusted text. See [cli.md](cli.md).
- `$id` is `https://slopvac.dev/schemas/v3/<file>`, from `schema_base` in `docs/site.toml`. It changes only by a contract change with a migration note ([policies.md](policies.md), section 3.2).
- Every root instance of a versioned artifact carries `schema_version` set to 3. Lint JSON
  jumps from 1 to 3. Minor changes are additive only. Four schemas have no `schema_version`:
  `plugin-protocol` (a JSON-RPC frame; `initialize` fixes the protocol version),
  `frontmatter` (the `slopvac` key of a document's front matter), and the code lists
  `error-codes` and `plugin-protocol-codes`. `common` has no root. `slopvac_api` in plugin manifests is a separate version.
- Shared shapes live in `common.schema.json`.
- A schema without a root shape, such as `common`, takes instances named
  `<Def>--<name>.<ext>`. The harness validates them against `#/$defs/<Def>`.

## Add an artifact

1. Define the root type in Rust, with its field docs, in the crate that reads or writes it.
2. Add an `Artifact` entry for it to `ARTIFACTS` in `crates/slopvac-schemas/src/artifacts.rs`,
   after the files it imports.
3. Run `python3 scripts/generated.py --write --only schemas`. The generator writes the schema
   file and deletes any schema file in `schemas/v3` that no entry generates, so a hand-written
   schema does not survive.
4. List the file in [`directions.toml`](../../schemas/v3/directions.toml) as `input`, `output` or
   `both`, so `scripts/contract/schema_compat.py` knows how its enums may grow.
5. Add its conformance files under `schemas/v3/conformance/<artifact>/`. The harness in
   `tests/contract/test_schemas.py` discovers them, so the harness needs no code change.
6. Run `task contract`.

## Prose

Spec files here are deliverable prose. Lint each with
`cargo run -q -p slopvac --target-dir target/prose -- lint <file> --format json`. Exit 0 passes.
The root `slopvac.toml` lists the first-party `terms` plugin, so a state directory that has not
trusted it exits 2 with `plugin-untrusted`. Trust it once as
[CONTRIBUTING.md](../../CONTRIBUTING.md) says, or supply the CI grant for one run:
`SLOPVAC_TRUST=$(python3 scripts/ci/terms_trust.py --print-validated) cargo run -q -p slopvac --target-dir target/prose -- lint <file> --format json`.
