---
config: user-journeys/1
reporter: local
reporter_labels: []
fix_loop: report-only
fix_loop_max_iterations: 3
runs_keep: 20
---

# User journeys

These journeys record the scenario validation of slopvac 3.0. [Design 0003, part 2](../design/0003-release-validation.md#2-scenario-validation) defines the campaign. Each journey states what a user does with a published wheel and what the user must observe.

- `FORMAT.md` is the format for the files in this directory.
- `INDEX.md` is the routing table. `journeys.py` generates it. Do not edit it by hand. To regenerate it from this directory, run `python3 journeys.py index .`.
- `TRACKER.md` holds the findings, because the reporter is `local`.
- `RUN-TEMPLATE.md` is the template of a run record.
- This file is the project configuration. The front matter holds the settings. The sections below give validators the commands and the sources for this repository.

The fix loop is `report-only`. A validator records findings and does not change product code. The lead files each `suspected-regression` or `product-question` finding as a bead, and the fix goes into the next slice. The helper prunes runs to `runs_keep` only at a consolidation checkpoint.

## Interface profiles

Scenarios run against a published wheel from PyPI, never against a local build. By default the recipe installs the latest stable release. To test an exact version, such as a candidate, set `SLOPVAC_VERSION` to its PyPI spelling before the recipe runs: `SLOPVAC_VERSION=3.0.0rcNN`. `pip index versions slopvac --pre` lists the published versions, the latest candidate included, newest first. The journeys call the installed version the candidate.

The journeys describe slopvac 3.0. While the latest stable release on PyPI is 2.x, the default installs 2.x, so set `SLOPVAC_VERSION` to a candidate.

### Run parameters

A journey states the behaviour of slopvac 3.0 as it ships: the contract in `docs/contract/`, the user docs and the 3.0 scope. A step that a candidate cannot pass yet keeps its 3.0 expectation, and a `<!-- 3.0: ... -->` comment after it names the bead or pull request that brings the behaviour. The journey never marks a step `blocked`: the run record does.

- `SLOPVAC_VERSION` is optional before the recipe runs. It names the version to install, in its PyPI spelling. After the install the recipe sets it to the installed version, and the run record repeats it as `candidate`.
- The recipe also exports `SLOPVAC_SEMVER`, the spelling that `--version` prints (`3.0.0-rc.NN` for `3.0.0rcNN`), and `SLOPVAC_TAG`, the release tag (`rc/v<semver>` for a candidate, `v<semver>` for a stable release).
- A step that the candidate lacks, or that the host cannot run, is `blocked` in the run record, with a `## S<n> -- BLOCKED` section and one `Reason:` line of the kind `candidate`, `environment` or `prior-failure`. A `candidate` reason cites the bead or pull request.
- Each run record starts from `RUN-TEMPLATE.md`. `python3 lib/jreport.py run <record> <journey.md>` checks it and fails closed. It exits 1 and prints `invalid-run` when a key is missing or a step of the journey has no result. It does the same when `result` disagrees with the step results, or a blocked step has no reason.
- Journeys read further parameters with a default: `VP` and `SDK_PY` (J18), `J08_INDEX_PLUGIN` and `J08_OLD_VERSION` (J08), and `CONTAINER` (J19). Each journey's Preconditions say what they hold.

### `cli-rc-wheel`

- kind: `cli`
- exclusive: false

Launch: run the recipe below in one `sh` session. It stops at the first failed command. It moves `HOME`, the `XDG_*` directories and `TMPDIR` into a scratch directory before its first `uv` call, so uv uses no cache or user-level configuration directory of the operator. `--no-config` skips `uv.toml` and `pyproject.toml` discovery. It then installs slopvac with `uv tool install`, the install command of the repository `README.md`, from PyPI and no other index, and builds nothing from source.

```sh
set -eu
case ${REPO:?set REPO to the slopvac checkout that holds docs/journeys} in /*) ;; *) REPO=./$REPO ;; esac
REPO="$(CDPATH= cd -P -- "$REPO" && pwd -P)"
JLIB="$REPO/docs/journeys/lib/sv.sh"
JFIX="$REPO/docs/journeys/lib/jfixtures.py"
JDIR="$REPO/docs/journeys/J09-lsp"
for f in "$JLIB" "$JFIX" "$JDIR/lsp_client.py"; do
  test -f "$f" || { echo "missing: $f" >&2; exit 1; }
done
JROOT="$(mktemp -d "${TMPDIR:-/tmp}/journey.XXXXXX")"
VENV="$JROOT/tool/slopvac"
SLOPVAC="$VENV/bin/slopvac"
for name in $(env | sed -n 's/^\(UV_[A-Z0-9_]*\)=.*/\1/p'); do unset "$name"; done
export HOME="$JROOT/home"
export XDG_CONFIG_HOME="$JROOT/xdg/config"
export XDG_CACHE_HOME="$JROOT/xdg/cache"
export XDG_DATA_HOME="$JROOT/xdg/data"
export XDG_STATE_HOME="$JROOT/xdg/state"
export SLOPVAC_EVALS_CACHE="$JROOT/evals-cache"
unset SLOPVAC_CACHE_DIR SLOPVAC_TRUST CI
export SLOPVAC_OFFLINE=1
export SLOPVAC_NO_UPDATE_CHECK=1
export TMPDIR="$JROOT/tmp"
mkdir -p "$HOME" "$XDG_CONFIG_HOME" "$XDG_CACHE_HOME" "$XDG_DATA_HOME" "$XDG_STATE_HOME" "$TMPDIR" "$JROOT/bin" "$JROOT/work"
export UV_TOOL_DIR="$JROOT/tool" UV_TOOL_BIN_DIR="$JROOT/tool-bin"
uv tool install --no-config --no-cache --no-build --python 3.12 --default-index https://pypi.org/simple "slopvac${SLOPVAC_VERSION:+==$SLOPVAC_VERSION}"
unset UV_TOOL_DIR UV_TOOL_BIN_DIR
SLOPVAC_VERSION="$("$VENV/bin/python" -c 'import importlib.metadata as m; print(m.version("slopvac"))')"
SLOPVAC_SEMVER="$(printf '%s\n' "$SLOPVAC_VERSION" | sed 's/rc/-rc./')"
case $SLOPVAC_SEMVER in *-rc.*) SLOPVAC_TAG="rc/v$SLOPVAC_SEMVER" ;; *) SLOPVAC_TAG="v$SLOPVAC_SEMVER" ;; esac
export SLOPVAC_VERSION SLOPVAC_SEMVER SLOPVAC_TAG
export PATH="$VENV/bin:$PATH"
test "$(command -v slopvac)" = "$SLOPVAC"
export OPEN_RECORD="$JROOT/open.record"
cat > "$JROOT/bin/open" <<'EOF'
#!/bin/sh
printf '%s\n' "$1" >> "$OPEN_RECORD"
exit 0
EOF
chmod +x "$JROOT/bin/open"
cp "$JROOT/bin/open" "$JROOT/bin/xdg-open"
export PATH="$JROOT/bin:$PATH"
export BROWSER="$JROOT/bin/open"
cat > "$JROOT/bin/deny" <<'EOF'
#!/bin/sh
MARK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/deny.XXXXXX")" || exit 125
trap 'rm -rf "$MARK_DIR"' EXIT
MARK="$MARK_DIR/ran"
INNER=': > "$0"; exec "$@"'
case "$(uname -s)" in
  Darwin) sandbox-exec -p '(version 1)(allow default)(deny network*)' sh -c "$INNER" "$MARK" "$@" ;;
  Linux)
    if [ "$(id -u)" = 0 ]; then
      unshare --net sh -c "$INNER" "$MARK" "$@"
    else
      SETENV=$(env | sed -n 's/^\([A-Za-z][A-Za-z0-9_]*\)=.*/--setenv=\1/p' | sort -u)
      # shellcheck disable=SC2086 # SETENV holds one option per word, none with a space.
      systemd-run --user --pipe --wait --quiet --collect --same-dir \
        -p RestrictAddressFamilies=AF_UNIX -p KillMode=process $SETENV -- sh -c "$INNER" "$MARK" "$@"
    fi ;;
  *) echo "deny: no egress denial for this host" >&2; exit 125 ;;
esac
STATUS=$?
if [ ! -e "$MARK" ]; then echo "deny: sandbox setup failed" >&2; exit 125; fi
exit "$STATUS"
EOF
chmod +x "$JROOT/bin/deny"
export DENY="$JROOT/bin/deny"
cat > "$JROOT/bin/probe.py" <<'EOF'
import socket, subprocess, sys
CHILD = (
    "import os, socket, sys\nprint('ran', os.stat('/').st_uid)\n"
    "try:\n socket.create_connection(('127.0.0.1', int(sys.argv[1])), 2).close()\n"
    "except OSError:\n print('refused')\n"
    "else:\n print('connected')\n"
)
def run(prefix, port):
    done = subprocess.run(prefix + [sys.executable, "-c", CHILD, str(port)],
                          capture_output=True, text=True, check=False)
    return done.stdout.split()
with socket.socket() as server:
    server.bind(("127.0.0.1", 0))
    server.listen(8)
    port = server.getsockname()[1]
    open_result = run([], port)
    denied_result = run(sys.argv[1:], port)
ok = (len(open_result) == 3 and len(denied_result) == 3
      and open_result[0] == denied_result[0] == "ran"
      and open_result[1] == denied_result[1]
      and open_result[2:] == ["connected"] and denied_result[2:] == ["refused"])
sys.exit(0 if ok else 1)
EOF
if ! "$VENV/bin/python" "$JROOT/bin/probe.py" "$DENY"; then
  echo "egress denial not proven" >&2; exit 125
fi
cd "$JROOT/work"
"$SLOPVAC" --version
"$VENV/bin/python" -c 'import importlib.metadata as m; print(m.distribution("slopvac").read_text("WHEEL"))'
shasum -a 256 "$SLOPVAC"
```

- On Linux the denial wraps the command in a transient systemd unit. `KillMode=process` keeps the unit from killing a child that the command starts detached, such as the browser opener of `report bug --open` (J11 S10), when the command exits.
- What the launch redirects: `HOME`, `XDG_CONFIG_HOME`, `XDG_CACHE_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME` and `TMPDIR` point into `$JROOT`, and the loop strips the `UV_*` variables. What it still inherits, on purpose, because corporate networks need it: `SSL_CERT_FILE`, `SSL_CERT_DIR`, `REQUESTS_CA_BUNDLE`, and the proxy variables (`HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY` and their lower-case forms). `PIP_*` variables are inherited as well; uv does not read them. The launch does not strip them, so a validator who sets one of these records it as part of the environment.

- The validator sets `REPO` to the checkout under test before the recipe runs, and the recipe stops with `REPO: set REPO ...` when it is unset. The recipe derives `JLIB` (`docs/journeys/lib/sv.sh`), `JFIX` (`docs/journeys/lib/jfixtures.py`) and `JDIR` (`docs/journeys/J09-lsp`) from it as absolute paths, and stops when one of those files is missing. A journey's Preconditions name these variables and do not set them.
- The loop unsets the `UV_` variables, and `--no-config` makes uv ignore `uv.toml` and `pyproject.toml` settings. Together they keep a configured mirror or extra index out of the install. `--default-index` names PyPI as the only index. `--no-build` refuses to build an sdist, so uv never builds slopvac from source. `--no-cache` downloads the wheel again for each run.
- Direct steps call the binary as `"$SLOPVAC"`, the absolute path in the scratch tool environment `$VENV`. The virtual environment is first on `PATH` only so that tools which run a bare `slopvac` find the candidate. These tools are pre-commit and prek with `language: system` (`.pre-commit-hooks.yaml`), lefthook and hk as configured in `docs/hooks.md`, and editor clients. `test "$(command -v slopvac)" = "$SLOPVAC"` proves that lookup before any step runs. `set -eu` and that check guarantee that none of those tools runs another slopvac from `PATH`. Tools that install or select their own slopvac are outside that guarantee: the GitHub Action (`action.yml`, `binary` and `version` inputs), the MegaLinter descriptor (it pins `slopvac==3.0.0` in its image) and the Trunk plugin (`known_good_version: 3.0.0`). A step for one of them makes the tool run the exact version under test in its own environment and records that environment's `slopvac --version` as evidence. For the Action that means `binary: "$SLOPVAC"` on a self-hosted run or `version: <SLOPVAC_VERSION>`. When the tool cannot run the candidate, the run records the step as `blocked` with the reason kind `environment`, never `pass`. A failed install of the requested version ends the run as `blocked` with triage `environment`.
- The run evidence records three outputs of the recipe. `"$SLOPVAC" --version` prints `slopvac <SLOPVAC_SEMVER>`. `SLOPVAC_VERSION` is the PyPI spelling of the same version. The `WHEEL` metadata gives the `Tag` of the installed wheel, so its file name is `slopvac-<SLOPVAC_VERSION>-<Tag>.whl`. `shasum -a 256` gives the hash of the installed binary. If the requested version fails to install, the run is `blocked` with triage `environment`.
- slopvac finds its cache, configuration, plugin store and trust store through `XDG_CACHE_HOME`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME` and `XDG_STATE_HOME` (`crates/slopvac-fs/src/dirs.rs`). `SLOPVAC_CACHE_DIR` takes priority over `XDG_CACHE_HOME`, so the launch unsets it. The launch also unsets `SLOPVAC_TRUST`, the CI variable that names the code plugin hashes to trust.
- `unset CI` keeps the run from inheriting the variable. A set `CI` makes a correct candidate skip the opener (`crates/slopvac/src/output.rs:176`), so a step that expects the opener call would fail for a reason that is not a candidate defect.
- The recipe writes a stub opener, `open`, and a copy named `xdg-open`, into `$JROOT/bin`, puts that directory first on `PATH` and points `BROWSER` at the stub. The stub appends its first argument to the file that `OPEN_RECORD` names, `$JROOT/open.record`, and exits 0, so no `--open` call in any journey starts a browser. `TMPDIR` points at `$JROOT/tmp`, so a report that slopvac writes for `--open` stays in scratch. The directory `$JROOT/bin` has no `slopvac`, so the `command -v` check above still holds.
- The recipe writes `$JROOT/bin/deny` and exports it as `DENY`. It runs its command with IP network egress (TCP and UDP) denied. It does not deny host Unix sockets: a pathname Unix socket stays reachable under `--net`. The denial comes from `sandbox-exec` with `(deny network*)` on macOS, and on Linux `systemd-run --user` with `RestrictAddressFamilies=AF_UNIX` (a seccomp filter that makes `socket()` fail for IPv4, IPv6 and netlink) for an unprivileged user, or `unshare --net` when the host user is root. Neither creates a user namespace, so the command keeps its real user and directories keep their real owners. The systemd form forwards each exported variable by name with `--setenv`, keeps the working directory with `--same-dir` and passes standard input and output through `--pipe`. On any other host it exits 125. It also exits 125 when the sandbox cannot be set up, for example when the user has no `systemd --user` manager (no `XDG_RUNTIME_DIR`). The wrapper makes one sandbox invocation. Inside the sandbox, `sh -c` first creates a marker file and then runs the payload with `exec`. When the marker never appeared, the sandbox failed before it ran the payload, and the wrapper exits 125. Otherwise the wrapper exits with the payload's own status, so a payload that exits 1 gives 1. The launch then runs `probe.py`, which listens on a loopback port and starts a probe once without and once with `"$DENY"`. The probe prints `ran`, the owner uid of `/`, then `connected` or `refused`. The launch continues only when the unwrapped probe printed `ran <uid> connected` and the wrapped one printed `ran <same uid> refused`, so a sandbox that changes the owner of a directory stops the launch. Any other result, such as a probe that never ran, a pass-through wrapper or a Python startup error, stops the launch with exit 125. The denial starts after the install, because the install needs PyPI. A step that relies on it runs `"$DENY" "$SLOPVAC" ...`. Such a step does not depend on the candidate's own offline guard (`--offline`, `SLOPVAC_OFFLINE`) and its result can be confirmed. A step that runs the candidate without `"$DENY"` and relies only on that guard stays an unconfirmed Known gap. If the guard regressed, such a step would reach a live service.
- Under `"$DENY"` a directory keeps its real owner on every host. Before `unshare --map-root-user --net` was replaced (bead `slopvac-8l4.23.201` and finding JV-0014), the directories owned by the real root (`/`, `/local`, `/home`) showed as owned by `nobody` on Linux. The check that every directory above a path belongs to root or the current user then failed for each path, which broke the start of a code plugin (`plugin-spawn-failed`) and the lookup of `gh` by `report --gh` (`report-gh-missing`). Both now run under `"$DENY"`, so a step that starts a plugin or looks up `gh` confirms the offline guard. The host that runs the campaign may set `DO_NOT_TRACK`, which refuses `report --gh --unattended`: a step that needs it unset unsets it for its own run.
- `SLOPVAC_NO_UPDATE_CHECK=1` turns off the update notice (`crates/slopvac-update/src/notice.rs`), so a newer release on PyPI does not change the output of a run.
- A journey that needs the network says so in its Preconditions and runs `unset SLOPVAC_OFFLINE`. Every other journey sets `SLOPVAC_OFFLINE=1` and `SLOPVAC_NO_UPDATE_CHECK=1`, which are guards of the candidate itself. A step guarded only by one of them and not run under `"$DENY"` stays an unconfirmed Known gap. [Network journeys](#network-journeys) lists them.
- Fixtures: input files live under `$JROOT/work`. In a shared journey (see [Step state](#step-state)), fixtures come from the preconditions, from earlier steps or from the same step. In an independent journey, each step creates its own. A journey that needs a git repository runs `git init` there.
- Leakage guard: before S1, the validator runs `case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac`. A failed check stops the run as `blocked`. No step writes into the slopvac checkout.
- Commit: the run file's `commit` is the commit of the release tag, from `git rev-parse "$SLOPVAC_TAG^{commit}"` in a checkout with tags fetched.
- Reset: in the launch shell, run `rm -rf "$JROOT"` and `exit`. Then launch again in a new `sh` session started from the original environment. Each run starts from a new `$JROOT`. A relaunch inside the old launch shell fails, because its `TMPDIR` still points into the removed `$JROOT`. The reset happens between runs, not between steps: the steps of a run share the one session and `$JROOT/work`, and each journey states in a `Step state` precondition whether its steps rely on that ([Step state](#step-state)).

### `lsp-stdio`

- kind: `api`
- exclusive: false

Launch: run the `cli-rc-wheel` recipe, with its `set -eu`, its install flags and its evidence. Then start `"$SLOPVAC" lsp` as a child process with pipes on its standard input and output. The server speaks JSON-RPC 2.0, and each message has a `Content-Length` header.

The client is the committed script `docs/journeys/J09-lsp/lsp_client.py`. It uses only the standard library, adds no dependency and needs no copy into `$JROOT`. Validators run it with `"$VENV/bin/python"` after `export SLOPVAC`, and the run file records the commit of the checkout that holds it. Its header lists the actions and the exit codes. In order, it:

1. Reads the absolute binary path from the `SLOPVAC` environment variable, and starts the server with pipes on standard input, standard output and standard error. Three threads own the pipes: one writes, one reads messages and one drains standard error, so a full pipe never blocks the client or the server.
2. Writes each request as `Content-Length: <bytes>\r\n\r\n<json>`, and reads each reply by its headers and byte count.
3. Sends `initialize` with a `rootUri` under `$JROOT/work`, then the `initialized` notification.
4. Sends `textDocument/didOpen`, `textDocument/didChange`, `textDocument/didSave` or `textDocument/didClose` for a fixture file, as the step says, and collects each `textDocument/publishDiagnostics` notification.
5. Sends `textDocument/hover` or `textDocument/codeAction` when the step asks for them.
6. Sends `shutdown`, which counts as a success only for a reply with `"result": null`, then `exit`, and prints the exit code of the server process.

The client stops with exit 3 and kills the server when a reply takes longer than 30 seconds or the whole session takes longer than 120 seconds. It stops with exit 4 when `shutdown` fails, so a silent or busy server never hangs a step.

Reset: end the server process if it still runs, then reset as in `cli-rc-wheel`.

### `site-http`

- kind: `api`
- exclusive: false

Launch: run the `cli-rc-wheel` recipe, with its `set -eu` and its evidence. Keep `SLOPVAC_OFFLINE=1`: the candidate runs under `"$DENY"`, and only the fetches of the live site use the network. The fetches use `$VENV/bin/python` and its standard library (`urllib.request`), which follows HTTP redirects and reports the final URL. A step parses what it fetches and never runs it on the host: the candidate runs only with argv lists checked in to `$REPO`. The run records the date and the `Last-Modified` header of `https://slopvac.dev/`, because the site is deployed from `main` and can change between runs of one candidate.

The page scripts of the site, such as the search and the redirect pages, run only in an isolated browser: a container with no host mount, no credential and only the network. `CONTAINER` names the absolute path of `docker` or `podman`. Before the egress denial, the launch builds the image `slopvac-journey-browser:1` from a Dockerfile on standard input, so the build has no context directory:

```sh
printf 'FROM mcr.microsoft.com/playwright/python@sha256:42e251ec3238672c931be6c3565ff279690ae072c3e22058128d0412494f6866\nRUN python3 -m pip install --no-cache-dir --break-system-packages playwright==1.49.1\n' |
  "$CONTAINER" build -q -t slopvac-journey-browser:1 -
```

A step runs it with `--rm -i --pull never --network bridge --read-only --tmpfs /tmp --cap-drop ALL --security-opt no-new-privileges --user pwuser -e HOME=/tmp` and no `-v`, `--mount`, `--env-file` or other `-e`, and passes its script on standard input. The script first checks that it sees no credential-like variable and no host directory, and exits 125 when it does. Without `CONTAINER`, without the image, or on exit 125, the step is `blocked` with triage `environment`.

Reset: as in `cli-rc-wheel`.

### Network journeys

These scenarios need the network, so they run `unset SLOPVAC_OFFLINE`. The maintainer has not confirmed this list yet.

- J08: `plugins add`, `search`, `sync`, `outdated`, `update` and `publish` against a remote source or plugin index. S32 and S33 add, update and compare a first-party plugin of the signed default index, and S34 and S35 use the revocation list that S32 cached.
- J10: `review` without `--dry-run` against a hosted model (S14), which calls a model provider and may cost money. Lane S3 decides whether the campaign runs it at all. S19 runs the same command against a scripted local provider.
- J11: `report --gh --yes` with the real `gh` (S9), which files a live issue, and `report --open`, which opens the issue form in a browser. S4 and S5 also install PyYAML from PyPI into a scratch environment, to read the issue forms. S12 to S14 run a fixture `gh` that records its calls.
- J15: pre-commit and prek, which fetch the hook repository at its `rev`, and the GitHub Action, which runs on GitHub.
- J16: `uvx`, `uv tool install` and `pip install` from PyPI, the release archive downloads with their `.minisig` files, and `self update`.
- J18: S22 builds a managed Python environment, and uv may download the interpreter. P3 installs the Python SDK from PyPI, and the staging of P6 builds the Rust and TypeScript packs.
- J19: the fetches of the live site `https://slopvac.dev/`, its old address `https://slopvac.github.io/slopvac/`, and the README at GitHub, and the isolated browser of `site-http`. The candidate itself runs under `"$DENY"`.

## Surface map

These paths map a change to the journey `surfaces` that it can affect. A path that the table does not list needs the judgement of the validator.

| path glob | surfaces |
| --- | --- |
| `crates/slopvac/src/cli.rs` | `cli-global`, `exit-codes` |
| `crates/slopvac/src/exit.rs` | `exit-codes` |
| `crates/slopvac-engine/**` | `lint` |
| `crates/slopvac-report/**` | `output-formats` |
| `crates/slopvac-config/**` | `config` |
| `crates/slopvac-config/src/validate.rs`, `crates/slopvac/src/validate_checks.rs` | `validate` |
| `crates/slopvac/src/inspect.rs`, `crates/slopvac/src/inspect_output.rs`, `crates/slopvac/src/inspect/**`, `crates/slopvac/src/rule_catalog.rs`, `crates/slopvac/src/rule_catalog/**` | `explain`, `rules` |
| `crates/slopvac-context/**` | `genre` |
| `crates/slopvac/src/owners.rs`, `crates/slopvac/src/owners/**` | `terms`, `genre`, `validate`, `setup`, `review`, `claims` |
| `crates/slopvac/src/init/**` | `init` |
| `crates/slopvac/src/doctor/**` | `doctor` |
| `crates/slopvac-terms/**` | `terms` |
| `crates/slopvac-plugins/**`, `crates/slopvac-plugin-loader/**` | `plugins` |
| `crates/slopvac-lsp/**` | `lsp` |
| `crates/slopvac-agents/**` | `prime`, `setup`, `review`, `claims`, `onboard` |
| `crates/slopvac/src/onboard.rs` | `onboard` |
| `crates/slopvac/src/report_dispatch.rs`, `crates/slopvac/src/report/**` | `report` |
| `crates/slopvac-diagrams/**` | `diagrams` |
| `crates/slopvac-office/**`, `crates/slopvac-extract/**` | `binary-inputs` |
| `crates/slopvac-migrate/**` | `migrate` |
| `.pre-commit-hooks.yaml`, `action.yml`, `integrations/**` | `hooks`, `action`, `integrations` |
| `crates/slopvac-update/**` | `self-update`, `install` |
| `crates/slopvac/src/reference.rs`, `crates/slopvac/src/reference/**` | `reference` |
| `crates/slopvac/src/plugin_host.rs`, `crates/slopvac/src/setup_recipe.rs` | `plugins`, `lint`, `setup` |
| `docs/site.toml`, `docs/guides/**`, `site/**`, `scripts/docs/**` | `site` |

## Authoring lanes

Each journey starts as a stub: `status: draft` and no step headings. Its Steps section lists the scenarios that its lane still has to write. The lanes S2, S3 and S4 of the release-validation plan write the steps.

A validator counts the step headings of a journey before dispatch, and rejects a journey with zero steps without a run. A run whose `steps` field holds no step result is never a pass, whatever its `result` field says. `journeys.py lint` does not check either rule, so the validator and the campaign lead apply them.

| Lane | Journeys |
| --- | --- |
| S2 | J01 global flags and exit codes, J02 lint, J03 output formats, J04 explain, rules, genre and validate, J05 config, J06 init and doctor, J07 terms |
| S3 | J08 plugins, J09 language server, J10 agent flows, J11 report |
| S4 | J12 diagrams, J13 binary and office inputs, J14 migration from 2.x, J15 hooks and CI, J16 install and update, J17 reference |
| 3.0 hooks and site | J18 plugin hooks, J19 documentation site |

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
- The replacement path of `slopvac self update` is a Known gap. It runs only for a binary that a cargo-dist install receipt lists, no 3.0 channel writes one, and it installs stable releases only ([distribution, Signatures](../release/distribution.md#signatures)). J16 S9 writes a receipt by hand to reach it.

## Step state

A run is one session. The recipe resets between runs, never between steps. A journey declares one of two rules as a single Preconditions item, written `Step state: shared.` or `Step state: independent.`:

- `Step state: shared.` The steps run in one session, in step-list order, after the setup blocks of the preconditions. A step may read what the setup blocks and earlier steps created. A step run alone in a new session can fail or give a wrong result, which is not a product defect. To re-check one step, run the journey again from S1.
- `Step state: independent.` Each step creates, in its own block or in a fixture from `lib/`, everything it reads. Any step runs alone in a new session and matches its Expect.

Use `shared` unless every step builds its own inputs.
