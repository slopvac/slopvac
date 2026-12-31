# Validation plugins

These packs exercise the plugin surfaces of slopvac 3.0: the data-only `provides` slots and
the eight SDK hook kinds. Each pack has one valid sentinel, except the negative controls, whose sentinel
in the index is `none` or `control: none`. Most also have one refusal (`none` marks a pack without
one). The Python set adds a
second, realistic plugin per hook kind for the docs site. The GA walk-through
copies them into its scratch projects, and the docs site lists them as SDK examples.

`index.toml` lists the packs with their type, language, hook kind, sentinel, refusal and cards.
`scripts/docs/validation_plugin_pages.py` renders the docs-site table from it.

Each pack has a fixture, `fixtures/<fixture>/cases.json`, with the exact expected result of each
case. A case
names the packs to install, the config and the input files. Each of its steps names the
`slopvac` arguments and the exit code, and selects its own checks. A step can check JSON fields
of the output, or the raw standard output of a reporter; the list of checks follows the walkthrough.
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

The TypeScript packs need `node`, `npm` and `bun`, the Python packs need `uv`, and the Rust packs
need `cargo`. Outside CI, a missing tool makes the script skip those packs: it prints a `skipping`
line and stages the other packs. So check that each pack you asked for has `<out>/<id>/bin/probe`
(without `--out`, `<out>` is `$VP_STAGED`, else `target/validation-plugins`), and each Python pack also
`<out>/managed/<id>`.

## Install a pack and reset

A case starts from a new project and new per-user directories. A trust record, a journal
entry or a config line from one case never reaches the next. In fish, export `V` as the absolute
path of the staging directory, here the `/tmp/vp` of the example above. Then start a second shell that
holds its own per-user directories under a scratch root:

```fish
set -x V /tmp/vp
set -x SCRATCH (mktemp -d)
mkdir $SCRATCH/home
env -u SLOPVAC_CACHE_DIR -u SLOPVAC_TRUST HOME=$SCRATCH/home \
    XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data \
    XDG_STATE_HOME=$SCRATCH/state XDG_CACHE_HOME=$SCRATCH/cache fish
```

`SLOPVAC_CACHE_DIR` and `SLOPVAC_TRUST` would otherwise carry over from your shell. Then, in that
shell:

```fish
set P (mktemp -d -p $SCRATCH); cd $P; echo 'schema_version = 3' > slopvac.toml
cp -R $V/rs-tagger ./rs-tagger
slopvac --offline plugins add rs-tagger --source ./rs-tagger
slopvac --offline plugins trust rs-tagger
```

Then append the case's `config` to `slopvac.toml`, copy its `files` from the fixture, and run
its steps in order. The `head` key of a case or step replaces the top-level keys before the
`[[plugins]]` entries, `config` appends tables, and `lists` replaces the packs the config lists.
To reset, leave the second shell with `exit` and delete only `$SCRATCH`. Each pack is copied into
the project first, because `plugins add` takes a path source only inside the project
(`docs/contract/plugins.md`, section 8).

### Install a Python pack

A Python pack ships as `<out>/managed/<id>`, which names `python = "3.12"`. slopvac builds its
environment with a Python 3.12 that uv manages, and `plugins sync --offline`
builds it without network access.
Install that interpreter once, before you start the second shell, and tell the shell where it is,
because its new `HOME` has none:

```fish
uv python install 3.12
set -x UV_PYTHON_INSTALL_DIR (uv python dir)
```

In the second shell, copy the managed pack and sync it:

```fish
set P (mktemp -d -p $SCRATCH); cd $P; echo 'schema_version = 3' > slopvac.toml
cp -R $V/managed/py-tagger ./py-tagger
slopvac --offline plugins add py-tagger --source ./py-tagger
slopvac --offline plugins sync
slopvac --offline plugins trust py-tagger
```

## What the tests check

`crates/slopvac/tests/it/validation_plugins.rs` runs the cases of the packs through the built
`slopvac`, and the SDK plugins through the conformance suite (`slopvac-plugin-conformance`,
P1 to P24), which must give the statuses of the SDK examples of the same hook kind. A pack's
`referee_skip` in `index.toml` names the cases it leaves out. Run it with
`cargo nextest run -p slopvac --test it -E 'test(/^validation_plugins::/)'`; the nextest setup scripts stage the
packs first. `.github/workflows/validation-plugins.yml` runs the fast data, Rust and Python cases
on pull requests and every case nightly. The TypeScript cases run nightly only: a Bun-compiled plugin
sometimes exits 0 where conformance cases P11 and P13 want 1, the SDK's own tagger example too.

A step checks what its case names: the exit code, standard output (exact, containing or lacking a
string), text on standard error, the code in its first `error[<code>]:` line, fields of the JSON on
standard output, written files, absent paths and the number of plugin starts. A failed `slopvac
review` or `slopvac setup` can print no JSON, so the step reads the `error[<code>]` line. `setup`
can also exit 2 and still print a JSON plan, as the first step of `py-ci-recipe` does, so that step
checks both.

## The managed Python runtime

`managed::<id>` checks each Python pack as it ships, with `pylock.toml` and the SDK wheel. It
makes two checks:

1. **Artifact check.** The offline installer (`install_offline`) installs the staged copy and
   verifies the lock and the wheel hashes. This proves the shipped artifact.
2. **CLI check.** `plugins add`, `plugins sync` offline and `plugins trust`, then the steps of the
   first case of the pack's fixture through the managed runtime. The case's `slopvac`
   command runs the plugin in its managed environment, and each step checks the exit code and the fields of the JSON report. The
   check covers the end-to-end behaviour of `docs/contract/plugins.md`.

The test points uv at the interpreters of the host (`UV_PYTHON_INSTALL_DIR`, else `uv python dir`),
because its sandboxed home holds none and an offline uv cannot fetch one. On pull requests the
managed check runs for one pack, `py_tagger`, in two tests: the case itself and a corrupt-lock or
corrupt-wheel refusal. The other packs run nightly. The `host::` and
`referee::` tests of a Python pack run its native copy.

## The raw wire fixture

`rs-provider-wire` is not an SDK plugin. The SDKs echo each item id themselves, so no SDK plugin
can send a wrong one. This fixture speaks the protocol by hand with the frame codec of
`slopvac-plugin` and answers for an item the host never sent. It breaks the protocol on purpose,
so it does not face the conformance suite.
