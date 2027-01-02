# Validation plugins

These packs exercise the plugin surfaces of slopvac 3.0: the data-only `provides` slots and
the eight SDK hook kinds. Each pack has one valid sentinel, except the negative controls, whose sentinel
in the index is `none` or `control: none`. Most also have one refusal (`none` marks a pack without
one). The Python set adds a
second, realistic plugin per hook kind for the docs site. The GA walk-through
copies them into its scratch projects, and the docs site lists them as SDK examples.

[`index.toml`](index.toml) lists the packs with their type, language, hook kind, sentinel, refusal and cards.
`scripts/docs/validation_plugin_pages.py` renders the
[published catalog](https://slopvac.dev/v3/guides/validation-plugins/) from it.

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

Every code pack needs a Rust toolchain with `cargo`: the Rust packs build with it, the TypeScript
SDK builds its native addon with it, and `uv build` builds the Python SDK wheel with maturin. The
TypeScript packs also need `node`, `npm` and `bun`, and the Python packs need `uv`. A missing
`cargo` stops the script with an error. Outside CI, a missing `node`, `npm`, `bun` or `uv` makes
the script skip only the packs that need it: it prints a `skipping` line and stages the other packs.
In CI each missing tool fails the script.

Without `--out`, `<out>` is `$VP_STAGED`, else `target/validation-plugins`. A skipped pack keeps
the output that an earlier run left in `<out>`. So pass a new directory to `--out`, read the
`skipping` lines, and check that each pack you asked for is in `<out>`. Each kind of pack leaves its
own file:

- a data pack: `<out>/<id>/slopvac-plugin.toml`, with no `bin/` directory;
- a Rust or TypeScript pack: `<out>/<id>/bin/probe`;
- a Python pack: `<out>/<id>/bin/probe` and `<out>/managed/<id>/pylock.toml`.

## Install a pack and reset

A case starts from a new project and new per-user directories. A trust record, a journal
entry or a config line from one case never reaches the next. In fish, export `V` as the absolute
path of the staging directory, such as `/tmp/vp` from `stage.sh --all --out /tmp/vp`. Then start a second shell that
holds its own per-user directories under a scratch root:

```fish
set -x V /tmp/vp
set -x SCRATCH (mktemp -d)
mkdir $SCRATCH/home
env -u SLOPVAC_CACHE_DIR -u SLOPVAC_TRUST -u SLOPVAC_OFFLINE -u SLOPVAC_LOG \
    -u CI -u GITHUB_ACTIONS -u FORCE_COLOR -u CLICOLOR_FORCE \
    SLOPVAC_NO_UPDATE_CHECK=1 NO_COLOR=1 HOME=$SCRATCH/home \
    XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data \
    XDG_STATE_HOME=$SCRATCH/state XDG_CACHE_HOME=$SCRATCH/cache fish
```

The `-u` flags and the two settings match the environment of the test runner: without them, your shell's `SLOPVAC_CACHE_DIR`, `SLOPVAC_TRUST`, `SLOPVAC_OFFLINE` or `SLOPVAC_LOG` would carry over. The runner also points `UV_PYTHON_INSTALL_DIR` at the interpreters that `uv python dir` prints, so set it too when a Python pack cannot download one. Then, in that
shell, make a project and install the packs. A case names the packs to install and trust in `packs`.
These commands install one pack. For a case with more packs, copy and add each of them in order, then
trust each:

```fish
set P (mktemp -d -p $SCRATCH); cd $P; echo 'schema_version = 3' > slopvac.toml
cp -R $V/rs-tagger ./rs-tagger
slopvac --offline plugins add rs-tagger --source ./rs-tagger
slopvac --offline plugins trust rs-tagger
```

Then prepare the case and run its steps in order. The runner,
`World::new` and `run_step` in `crates/slopvac/tests/it/validation_plugins.rs`, is the reference:

1. When the case sets `spawn_log` to true, replace `args = []` in each copied manifest with
   `args = ["<log file>"]` before `plugins add`. A pack that reads that argument, such as a binary
   extractor pack, appends one line to the file each time it starts, and a `spawns` check counts
   the lines.
2. After the installs, write `slopvac.toml` anew, before the first step: `schema_version = 3`, then
   the case's `head`, then one `[[plugins]]` entry for each listed pack, then the case's `config`.
   The listed packs are those in the case's `lists`, or in `packs` when the case has no `lists`, so
   a pack can be installed and not listed. Each entry has this form:

   ```toml
   [[plugins]]
   id = "<id>"
   source = "./<id>"
   version = "^1.0.0"
   ```

3. Copy each entry of `files`: the key is the path in the project, and the value is the file in
   `fixtures/<fixture>/` to copy there.
4. Before each step, apply its `head`, `lists` and `config` to `slopvac.toml`. `head` replaces the
   top-level keys that the case's `head` or an earlier step set, `lists` replaces the listed
   entries, and `config` appends tables at the end. A change stays for the later steps.
5. Run `slopvac` with the step's `run` arguments, and with each variable of the step's `env` set
   for that command only.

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

A step checks what its case names. It can check the exit code and standard output: exact, or
containing or lacking a string. It can check text on standard error, and the code in the first
`error[<code>]:` line there. It can check fields of the JSON on standard output, written files,
absent paths and the number of plugin starts. A failed `slopvac
review` or `slopvac setup` can print no JSON, so the step reads the `error[<code>]` line. `setup`
can also exit 2 and still print a JSON plan, as the first step of `py-ci-recipe` does, so that step
checks both.

## The managed Python runtime

`managed::<id>` checks each Python pack as it ships, with `pylock.toml` and the SDK wheel. It
makes two checks:

1. **Artifact check.** The offline installer (`install_offline`) installs the staged copy and
   verifies the lock and the wheel hashes. The check proves the shipped artifact.
2. **CLI check.** `plugins add`, `plugins sync` offline and `plugins trust`, then the steps of the
   first case of the pack's fixture through the managed runtime. The case's `slopvac`
   command runs the plugin in its managed environment, and each step checks the expectations that
   the case lists for it. The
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
