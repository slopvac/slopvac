# Validation plugins

These packs exercise every plugin surface of slopvac 3.0: the data-only `provides` slots and
the eight SDK hook kinds, each with one valid sentinel and, for most packs, one refusal (`none` in the index marks a pack without one). The Python set adds a
second, realistic plugin per hook kind for the docs site. The GA walk-through
copies them into its scratch projects, and the docs site lists them as SDK examples.

`index.toml` lists every pack with its type, language, hook kind, sentinel, refusal and cards.
`scripts/docs/validation_plugin_pages.py` renders the docs-site table from it. Each pack has a
fixture, `fixtures/<fixture>/cases.json`, with the exact expected result of each case. A case
names the packs to install, the config and the input files. Each of its steps names the
`slopvac` arguments, the exit code and the JSON fields of the output.
`{plugin}` in a code fixture stands for the pack id, so the Rust, TypeScript and Python packs of
one hook kind share one fixture and prove the same behaviour.

## Layout

| Directory | Holds |
|---|---|
| `data/<id>/` | A data pack: `slopvac-plugin.toml` and its files. |
| `rust/rs-<kind>/` | A Rust SDK plugin: manifest, `src/main.rs`, and the files it provides. |
| `ts/ts-<kind>/` | A TypeScript SDK plugin: manifest and `plugin.ts`. |
| `python/py-<kind>/` | A Python SDK plugin on the shared fixture of its hook kind: manifest and `plugin.py`. |
| `python/py-<name>/` | A realistic Python SDK plugin, with the fixture `fixtures/py-<name>/`. |
| `fixtures/<fixture>/` | The input documents, `cases.json` and, for an SDK plugin, `conformance-inputs.json`. |

## Stage a pack

A code pack needs its executable at `bin/probe`. `scripts/validation-plugins/stage.sh` copies a
pack to `target/validation-plugins/<id>` and builds the executable: `cargo build -p
slopvac-plugin --example vp_rs_<kind>` for a Rust pack, `bun build --compile plugin.ts` for a
TypeScript pack. A data pack is copied as it is. A Python pack is staged twice on one SDK wheel,
which `uv build --wheel packages/slopvac-plugin` builds:

- `<out>/managed/<id>` is the pack as it ships, for the managed Python runtime: its manifest
  with `runtime = "python"`, the wheel under `wheels/`, and a `pylock.toml` that pins the wheel
  by its sha256.
- `<out>/<id>` runs natively: its manifest's `command` is `bin/probe`, which runs the same
  `plugin.py` with `python -I -B` in an SDK environment of the staging.

```sh
scripts/validation-plugins/stage.sh rs-tagger         # one pack
scripts/validation-plugins/stage.sh --lang data       # data, rust, ts or python
scripts/validation-plugins/stage.sh --all --out /tmp/vp
```

## Install a pack and reset

Every case starts from a new project and new per-user directories. A trust record, a journal
entry or a config line from one case never reaches the next. In fish, with `$V` the staging
directory:

```fish
set -gx HOME (mktemp -d); set -gx XDG_CONFIG_HOME $HOME/config; set -gx XDG_DATA_HOME $HOME/data
set -gx XDG_STATE_HOME $HOME/state; set -gx XDG_CACHE_HOME $HOME/cache
set P (mktemp -d); cd $P; echo 'schema_version = 3' > slopvac.toml
cp -R $V/rs-tagger ./rs-tagger
slopvac --offline plugins add rs-tagger --source ./rs-tagger
slopvac --offline plugins trust rs-tagger
```

Then append the case's `config` to `slopvac.toml`, copy its `files` from the fixture, and run
its steps in order. The `head` key of a case or step replaces the top-level keys before the
`[[plugins]]` entries, `config` appends tables, and `lists` replaces the packs the config lists.
To reset, delete `$P` and `$HOME` and start again. Each pack is copied into the project first,
because `plugins add` takes a path source only inside the project (`docs/contract/plugins.md`,
section 8).

## What the tests check

`crates/slopvac/tests/validation_plugins.rs` runs every case of every pack through the built
`slopvac`, and every SDK plugin through the conformance suite (`slopvac-plugin-conformance`,
P1 to P24), which must give the statuses of the SDK examples of the same hook kind. Run it with
`cargo nextest run -p slopvac --test validation_plugins`; the nextest setup scripts stage the
packs first. `.github/workflows/validation-plugins.yml` runs the fast data, Rust and Python cases
on pull requests and every case nightly. The TypeScript cases run nightly only: a Bun-compiled plugin
sometimes exits 0 where conformance cases P11 and P13 want 1, the SDK's own tagger example too.

A fixture check reads only fields of the JSON output. Two commands print no JSON when they fail,
`slopvac review` and `slopvac setup`; for those a step checks the code in the first
`error[<code>]:` line of standard error. A `prime` step checks that the snippet's marker is in
the output or absent from it.

## The managed Python runtime

`managed::<id>` checks each Python pack as it ships, with `pylock.toml` and the SDK wheel. It
makes two separate checks:

1. **Artifact check (runs today).** The offline installer (`install_offline`) installs the staged
   copy and verifies the lock and every wheel hash. This proves the shipped artifact, not the CLI.
2. **CLI check (skipped today).** `plugins add`, `plugins sync` offline and `plugins trust`, then
   the steps of the first case of the pack's fixture through the managed runtime. This is the
   intended end-to-end behaviour of `docs/contract/plugins.md`.

The packs carry `managed_bug_code = "plugins-trust-inputs-failed"` in `index.toml` (bead
slopvac-8l4.9.216.23): the CLI builds no managed Python environments, so `plugins trust` exits 2
with that code. While the marker is present, `managed::<id>` runs only the artifact check and
skips the CLI check. Only the tagger wiring guard (`managed_wiring_gap`, one pack) runs the CLI
path, and it expects that refusal; it fails once the refusal stops, so the marker then comes out
of the index (#1649) and every `managed::<id>` runs the CLI check. Until then the `host::` and
`referee::` tests of a Python pack run its native copy.

## The raw wire fixture

`rs-provider-wire` is not an SDK plugin. The SDKs echo each item id themselves, so no SDK plugin
can send a wrong one. This fixture speaks the protocol by hand with the frame codec of
`slopvac-plugin` and answers for an item the host never sent. It breaks the protocol on purpose,
so it does not face the conformance suite.
