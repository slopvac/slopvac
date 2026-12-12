---
config: user-journeys/1
reporter: local
reporter_labels: []
fix_loop: report-only
fix_loop_max_iterations: 3
runs_keep: 20
---

# User journeys

These journeys record the scenario validation of the slopvac 3.0 release candidates. [Design 0003, part 2](../design/0003-release-validation.md#2-scenario-validation) defines the campaign. Each journey states what a user does with the published candidate wheel and what the user must observe.

- `FORMAT.md` is the format for every file in this directory.
- `INDEX.md` is the routing table. `journeys.py` generates it. Do not edit it by hand. To regenerate it from this directory, run `python3 journeys.py index .`.
- `TRACKER.md` holds the findings, because the reporter is `local`.
- This file is the project configuration. The front matter holds the settings. The sections below give validators the commands and the sources for this repository.

The fix loop is `report-only`. A validator records findings and does not change product code. The lead files each `suspected-regression` or `product-question` finding as a bead, and the fix goes into the next slice. The helper prunes runs to `runs_keep` only at a consolidation checkpoint.

## Interface profiles

Every scenario runs against the published candidate wheel `slopvac==3.0.0rcN`, never against a local build. The candidate version is a parameter of the run. Set it once, for example `SLOPVAC_RC=3.0.0rc5`, and use the same value in every step.

### `cli-rc-wheel`

- kind: `cli`
- exclusive: false

Launch: create a scratch directory, install the candidate into a virtual environment there, then isolate every directory that slopvac reads or writes. Run the install before you move `HOME`, so that uv keeps its usual cache.

```sh
export SLOPVAC_RC=3.0.0rcN
JROOT="$(mktemp -d)"
uv venv --python 3.12 "$JROOT/venv"
uv pip install --python "$JROOT/venv/bin/python" "slopvac==$SLOPVAC_RC"
export PATH="$JROOT/venv/bin:$PATH"
export HOME="$JROOT/home"
export XDG_CONFIG_HOME="$JROOT/xdg/config"
export XDG_CACHE_HOME="$JROOT/xdg/cache"
export XDG_DATA_HOME="$JROOT/xdg/data"
export XDG_STATE_HOME="$JROOT/xdg/state"
export SLOPVAC_EVALS_CACHE="$JROOT/evals-cache"
unset SLOPVAC_CACHE_DIR SLOPVAC_TRUST
export SLOPVAC_OFFLINE=1
mkdir -p "$HOME" "$XDG_CONFIG_HOME" "$XDG_CACHE_HOME" "$XDG_DATA_HOME" "$XDG_STATE_HOME" "$JROOT/work"
cd "$JROOT/work"
slopvac --version
```

- `slopvac --version` prints `slopvac 3.0.0-rc.N`. The wheel version `3.0.0rcN` is the PyPI spelling of the same version. If the output names another version, the run is `blocked` with triage `environment`.
- slopvac finds its cache, configuration, plugin store and trust store through `XDG_CACHE_HOME`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME` and `XDG_STATE_HOME` (`crates/slopvac-fs/src/dirs.rs`). `SLOPVAC_CACHE_DIR` takes priority over `XDG_CACHE_HOME`, so the launch unsets it. The launch also unsets `SLOPVAC_TRUST`, the CI variable that names the code plugin hashes to trust.
- A journey that needs the network says so in its Preconditions and runs `unset SLOPVAC_OFFLINE`. Every other journey keeps `SLOPVAC_OFFLINE=1`.
- Fixtures: each step creates its input files under `$JROOT/work`. A journey that needs a git repository runs `git init` there.
- Leakage guard: before S1, the validator runs `case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac`. A failed check stops the run as `blocked`. No step writes into the slopvac checkout.
- Commit: the run file's `commit` is the commit of the candidate tag, from `git rev-parse "rc/v3.0.0-rc.N^{commit}"` in a checkout with tags fetched.
- Reset: `rm -rf "$JROOT"`, then launch again. Each run starts from a new `$JROOT`.

### `lsp-stdio`

- kind: `api`
- exclusive: false

Launch: set up the environment of `cli-rc-wheel`, then start `slopvac lsp` as a child process with pipes on its standard input and output. The server speaks JSON-RPC 2.0, and each message has a `Content-Length` header.

The client is a short Python script that uses only the standard library: `subprocess`, `json` and `pathlib`. The validator writes it into `$JROOT` for the run and copies its text into the run file as evidence. It is not committed and adds no dependency. The script does these things in order:

1. Start `slopvac lsp` with `subprocess.Popen(["slopvac", "lsp"], stdin=PIPE, stdout=PIPE, stderr=PIPE)`.
2. Write each request as `Content-Length: <bytes>\r\n\r\n<json>`. Read each reply by reading the headers up to the blank line, then the given number of bytes.
3. Send `initialize` with a `rootUri` under `$JROOT/work`, then the `initialized` notification.
4. Send `textDocument/didOpen`, `textDocument/didChange`, `textDocument/didSave` or `textDocument/didClose` for a fixture file, as the step says. Collect each `textDocument/publishDiagnostics` notification.
5. Send `textDocument/hover` or `textDocument/codeAction` when the step asks for them.
6. Send `shutdown`, then `exit`. Record the exit code of the server process.

Reset: end the server process if it still runs, then reset as in `cli-rc-wheel`.

## Surface map

These paths map a change to the journey `surfaces` that it can affect. A path that the table does not list needs the judgement of the validator.

| path glob | surfaces |
| --- | --- |
| `crates/slopvac/src/cli.rs` | `cli-global`, `exit-codes` |
| `crates/slopvac/src/exit.rs` | `exit-codes` |
| `crates/slopvac-engine/**` | `lint` |
| `crates/slopvac-report/**` | `output-formats` |
| `crates/slopvac-config/**` | `config` |
| `crates/slopvac/src/doctor/**` | `doctor` |
| `crates/slopvac-terms/**` | `terms` |
| `crates/slopvac-plugins/**`, `crates/slopvac-plugin-loader/**` | `plugins` |
| `crates/slopvac-lsp/**` | `lsp` |
| `crates/slopvac-agents/**` | `prime`, `setup`, `review`, `claims`, `onboard` |
| `crates/slopvac/src/report_dispatch.rs` | `report` |
| `crates/slopvac-diagrams/**` | `diagrams` |
| `crates/slopvac-office/**`, `crates/slopvac-extract/**` | `binary-inputs` |
| `crates/slopvac-migrate/**` | `migrate` |
| `.pre-commit-hooks.yaml`, `action.yml`, `integrations/**` | `hooks`, `action`, `integrations` |
| `crates/slopvac-update/**` | `self-update`, `install` |
| `crates/slopvac/src/reference.rs` | `reference` |

## Authoring lanes

Each journey starts as a stub: `status: draft` and no step headings. Its Steps section lists the scenarios that its lane still has to write. A stub has no steps, so a validator has nothing to run. The lanes S2, S3 and S4 of the release-validation plan write the steps.

| Lane | Journeys |
| --- | --- |
| S2 | J01 global flags and exit codes, J02 lint, J03 output formats, J04 explain, rules, genre and validate, J05 config, J06 init and doctor, J07 terms |
| S3 | J08 plugins, J09 language server, J10 agent flows, J11 report |
| S4 | J12 diagrams, J13 binary and office inputs, J14 migration from 2.x, J15 hooks and CI, J16 install and update, J17 reference |

## Intent-evidence sources

An agent amends a journey only when one of these sources states that the behaviour changed on purpose:

- design records in `docs/design/`
- the behaviour contract in `docs/contract/`
- the user guides in `docs/guides/`
- the command reference `docs/reference/cli.md`
- the migration guide `docs/migrate-2-to-3.md`
- `CHANGELOG.md`, which release-please writes from the merged pull requests

## Notes

- `python3 docs/journeys/journeys.py lint docs/journeys` checks the structure only. A clean result does not show that a journey is ready.
- The installer path of `slopvac self update` is a Known gap on a candidate. Candidates ship no installers, and `slopvac self update` installs stable releases only ([distribution, Signatures](../release/distribution.md#signatures)). After the stable tag, `release-smoke.yml` tests the installer.
