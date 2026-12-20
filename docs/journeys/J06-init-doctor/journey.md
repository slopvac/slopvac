---
id: J06
title: Set up a project and check its health
version: 1
status: draft
last_reviewed: 2026-12-13
actors: [cli-user]
surfaces: [init, doctor]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/contract/doctor.md, docs/reference/cli.md, README.md, docs/contract/policies.md#13-offline-mode-and-opt-outs]
---

## Goal

A user creates a starter config and steering with `slopvac init`, then checks the install with `slopvac doctor`. Done means `init` writes the documented files and nothing else, and `doctor` reports the state of the binary, the config and the plugins in text and JSON.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$VENV` and `$SLOPVAC` from that recipe.
- P2: `git` is on `PATH`. Steps make the project directories under `$JROOT/work/j06` (`p1`, `p2`) that later steps reuse, so this block only creates the parent:

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
J="$JROOT/work/j06"; rm -rf "$J" "$XDG_CACHE_HOME/slopvac"; mkdir -p "$J"; cd "$J"
```

- P3: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh` in the checkout under test. The steps source it. It defines `sv_run LABEL OUT CMD...`, which runs `CMD` with standard output and standard error in the file `OUT`, prints `LABEL exit=N` (`exit=N` for an empty label) and never stops the `set -e` session. A step filters `OUT` after it, so a pipe never hides the exit status of the CLI.

- P4: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 — Run init with no options {#S1}

- **Do:** run `init` in an empty Git project, list the files, validate the config and lint a clean file with it.

```sh
. "$JLIB"
cd "$JROOT/work/j06"; rm -rf p1; mkdir p1; cd p1; git init -q
rc=0; "$SLOPVAC" init || rc=$?; echo "exit=$rc"
find . -path ./.git -prune -o -type f -print | sort
grep -E '^(schema_version|profile) ' slopvac.toml
grep -c 'slopvac:begin' AGENTS.md; grep -c 'slopvac prime' AGENTS.md || true
sv_run "" "$JROOT/sv.out" "$SLOPVAC" validate; cat "$JROOT/sv.out" | tail -1
printf 'The parser reads one file.\n' > a.md; sv_run "lint" "$JROOT/sv.out" "$SLOPVAC" lint a.md; tail -1 "$JROOT/sv.out"
```

- **Expect:** the exit code is 0 and the output names `slopvac.toml`, the harness `agents` and `next: slopvac prime`. The file list is exactly `./.agents/skills/slopvac-prose/SKILL.md`, `./AGENTS.md` and `./slopvac.toml`. The config has `schema_version = 3` and `profile = "normal"`. `AGENTS.md` holds one managed block that tells the agent to run `slopvac prime`. `validate` reports `0 problem(s)`, and the lint summary ends with `PASS`. The `validate` and `lint` runs print `exit=0`.
- **Expect (negative):** `init` writes no file outside those three, and it writes nothing outside the project directory, such as in `$HOME`.
- **Trace:** `README.md` (`init` creates `slopvac.toml` with the `normal` profile; without `--harness` it writes generic `AGENTS.md` steering), `docs/reference/cli.md`.

### S2 — Run init again and keep what exists {#S2}

- **Do:** add a hand-written line to the config and write other text around the managed block in `AGENTS.md`. Run `init` again and compare.

```sh
cd "$JROOT/work/j06"; rm -rf p2; mkdir p2; cd p2; git init -q
printf 'Team rules go here.\n' > AGENTS.md
"$SLOPVAC" init > /dev/null
echo '# my edit' >> slopvac.toml; cp slopvac.toml before.toml; cp AGENTS.md before-agents.md; shasum -a 256 .agents/skills/slopvac-prose/SKILL.md > skill.sum
rc=0; "$SLOPVAC" init || rc=$?; echo "exit=$rc"
cmp slopvac.toml before.toml && echo "config kept"; cmp AGENTS.md before-agents.md && echo "steering unchanged"; shasum -a 256 -c skill.sum
head -1 AGENTS.md; grep -c 'slopvac:begin' AGENTS.md || true
```

- **Expect:** the second run prints `slopvac.toml exists; keeping it.`, marks the steering files as `unchanged`, and exits 0. `config kept`, `steering unchanged` and the skill checksum `OK` print. The first line of `AGENTS.md` is still `Team rules go here.`, and the block count is 1.
- **Expect (negative):** the second run does not add a second managed block and does not remove the hand-written line.
- **Trace:** `README.md` (`init` keeps an existing config unless you pass `--force`).

### S3 — Overwrite the config with --force {#S3}

- **Do:** run `init --force` in the project of S2.

```sh
cd "$JROOT/work/j06/p2"
rc=0; "$SLOPVAC" init --force || rc=$?; echo "exit=$rc"
grep -c 'my edit' slopvac.toml || true
grep -E '^schema_version' slopvac.toml
grep -c 'slopvac:begin' AGENTS.md; head -1 AGENTS.md || true
```

- **Expect:** the run prints `wrote slopvac.toml` and exits 0. The count of `my edit` is `0`, `schema_version = 3` is present, the block count is 1 and the first line of `AGENTS.md` is `Team rules go here.`.
- **Expect (negative):** `--force` does not delete the text around the steering block.
- **Trace:** `docs/reference/cli.md` (`--force`: overwrite an existing config file).

### S4 — Write the config to another path {#S4}

- **Do:** run `init --path` with a path in a directory that does not exist.

```sh
. "$JLIB"
cd "$JROOT/work/j06"; rm -rf p4; mkdir p4; cd p4; git init -q
rc=0; "$SLOPVAC" init --path conf/custom.toml || rc=$?; echo "exit=$rc"
test -f conf/custom.toml && echo "custom config written"; test -e slopvac.toml && echo "ROOT CONFIG PRESENT" || echo "no root config"
sv_run "" "$JROOT/sv.out" "$SLOPVAC" validate --config conf/custom.toml; cat "$JROOT/sv.out" | tail -1
find . -path ./.git -prune -o -type f -print | sort
```

- **Expect:** the run prints `wrote conf/custom.toml` and exits 0. `custom config written` and `no root config` print. `validate` reports `0 problem(s)`. The `validate` run prints `exit=0`.
- **Expect (negative):** no file named `slopvac.toml` exists at the project root.
- **Trace:** `docs/reference/cli.md` (`--path`: config file to write, default `slopvac.toml`). The documents do not say where the steering files go for a `--path` below the root. The file list is evidence only (G1).

### S5 — Write the config only {#S5}

- **Do:** run `init --skip-agents`, then combine it with `--harness` and with `--no-skills`.

```sh
. "$JLIB"
cd "$JROOT/work/j06"; rm -rf p5; mkdir p5; cd p5; git init -q
rc=0; "$SLOPVAC" init --skip-agents || rc=$?; echo "exit=$rc"
find . -path ./.git -prune -o -type f -print | sort
sv_run "harness" "$JROOT/rc.out" "$SLOPVAC" init --skip-agents --harness claude; cat "$JROOT/rc.out" | head -1
sv_run "no-skills" "$JROOT/rc.out" "$SLOPVAC" init --skip-agents --no-skills; cat "$JROOT/rc.out" | head -1
```

- **Expect:** the first run exits 0 and the file list is `./slopvac.toml` only. The two combined calls each print an `error[usage]` line and exit 2.
- **Expect (negative):** the combined calls write no steering file.
- **Trace:** `README.md` (`--skip-agents` writes only the config and rejects `--harness` and `--no-skills`), `docs/reference/cli.md`.

### S6 — Choose harnesses {#S6}

- **Do:** run `init` for two harnesses, then for a harness that does not exist, and compare the files with `setup --list`.

```sh
. "$JLIB"
cd "$JROOT/work/j06"; rm -rf p6; mkdir p6; cd p6; git init -q
rc=0; "$SLOPVAC" init --harness claude --harness omp || rc=$?; echo "exit=$rc"
find . -path ./.git -prune -o -type f -print | sort
sv_run "" "$JROOT/sv.out" "$SLOPVAC" setup --list; cat "$JROOT/sv.out" | grep -E '^(claude|omp|agents) '
grep -c 'slopvac:begin' CLAUDE.md .omp/AGENTS.md || true
sv_run "unknown" "$JROOT/rc.out" "$SLOPVAC" init --harness nope; cat "$JROOT/rc.out" | head -1
```

- **Expect:** the first run prints `harnesses: claude, omp` and exits 0. The file list holds `./CLAUDE.md`, `./.claude/skills/slopvac-prose/SKILL.md`, `./.omp/AGENTS.md`, `./.omp/skills/slopvac-prose/SKILL.md` and `./slopvac.toml`, which are the steering and skill paths that `setup --list` gives for `claude` and `omp`. Each steering file has one block. `AGENTS.md` does not exist. The unknown harness prints `error[usage]` and exits 2. The `setup --list` run prints `exit=0`.
- **Expect (negative):** naming a harness replaces the default, so the run writes no `./AGENTS.md` and no `.agents` directory.
- **Trace:** `README.md` ("Naming a harness replaces that default, so add `--harness agents` to keep it"), `docs/reference/cli.md`, `slopvac setup --list`.

### S7 — Skip the skill files {#S7}

- **Do:** run `init --no-skills` for one harness.

```sh
cd "$JROOT/work/j06"; rm -rf p7; mkdir p7; cd p7; git init -q
rc=0; "$SLOPVAC" init --harness kiro --no-skills || rc=$?; echo "exit=$rc"
find . -path ./.git -prune -o -type f -print | sort
grep -c 'slopvac:begin' .kiro/steering/slopvac.md || true
```

- **Expect:** the run exits 0. The file list is `./.kiro/steering/slopvac.md` and `./slopvac.toml`, and the steering file has 1 block.
- **Expect (negative):** no `slopvac-prose` directory exists anywhere in the project.
- **Trace:** `README.md` (`--no-skills` writes steering without skills), `docs/reference/cli.md`.

### S8 — Read the doctor report as text {#S8}

- **Do:** run `doctor` in the project of S1 with the environment of the profile, so that offline mode and `SLOPVAC_NO_UPDATE_CHECK=1` both stay on.

```sh
cd "$JROOT/work/j06/p1"
rc=0; "$SLOPVAC" doctor > d.txt || rc=$?; echo "exit=$rc"
cat d.txt
grep -c "$JROOT" d.txt || true
```

- **Expect:** the exit code is 0. The first line starts with `slopvac 3.0.0-rc.` and holds the install method in parentheses and the platform. The report has the lines `update checks: off (offline)`, `offline: on (env)`, `config project: slopvac.toml ok`, `plugins: .slopvac/plugins.lock absent`, `trust: absent (0 plugin approvals, 0 pinned keys)`, and one line each for the cache, data and state directories that begins `cache dir: <external>/slopvac`, `data dir:` and `state dir:`. The last line is `ok`. The final count is `0`.
- **Expect (negative):** the report contains no absolute path, and it writes nothing to disk.
- **Trace:** `docs/contract/doctor.md` sections 2 and 3.

### S9 — Read the doctor report as JSON {#S9}

- **Do:** write the report with `--format json` and `--json`, compare the bytes, and read the keys. Then give both options and an unknown format.

```sh
. "$JLIB"
cd "$JROOT/work/j06/p1"
sv_run "format json" j1.json "$SLOPVAC" doctor --format json
sv_run "json" j2.json "$SLOPVAC" doctor --json
cmp j1.json j2.json && echo "same bytes"
"$VENV/bin/python" - <<'EOF'
import json
d = json.load(open("j1.json"))
print(d["schema_version"], d["ok"], list(d))
print(d["config"]["ok"], d["config"]["sources"][0]["layer"], d["config"]["sources"][0]["status"], d["plugins"]["lockfile"]["status"], d["trust"]["status"])
EOF
sv_run "both" "$JROOT/rc.out" "$SLOPVAC" doctor --json --format json; cat "$JROOT/rc.out" | head -1
sv_run "xml" "$JROOT/rc.out" "$SLOPVAC" doctor --format xml; cat "$JROOT/rc.out" | head -1
sv_run "binary" "$JROOT/rc.out" "$SLOPVAC" doctor --binary vale; cat "$JROOT/rc.out" | head -1
```

- **Expect:** `format json exit=0` and `json exit=0` print, and `same bytes` prints. The first Python line is `3 True ['schema_version', 'ok', 'slopvac', 'platform', 'update', 'offline', 'config', 'plugins', 'trust', 'directories']`. The second line is `True project ok absent absent`. The three bad calls each print an `error[usage]` line and exit 2.
- **Expect (negative):** the JSON file holds no text outside the document.
- **Trace:** `docs/contract/doctor.md` sections 1 and 2 (`--json` cannot combine with `--format`; `--binary` is a usage error).

### S10 — Report a config that does not load {#S10}

- **Do:** run `doctor --config` with a valid file, a missing file, a file with an unknown key, a 2.x file and a file that extends a missing file.

```sh
. "$JLIB"
cd "$JROOT/work/j06"; rm -rf p10; mkdir p10; cd p10
printf 'schema_version = 3\n' > ok.toml
printf 'schema_version = 3\nzzz = 1\n' > bad.toml
printf 'profile = "normal"\n' > old.toml
printf 'schema_version = 3\nextends = ["nope.toml"]\n' > ext.toml
for f in ok nope bad old ext; do sv_run "$f:" "$JROOT/rc.out" "$SLOPVAC" doctor --config $f.toml; grep -E '^config |^problems|^ok$' "$JROOT/rc.out" | tr '\n' '|'; echo; done
sv_run "" "$JROOT/sv.out" "$SLOPVAC" doctor --config old.toml --json; cat "$JROOT/sv.out" | "$VENV/bin/python" -c 'import json,sys; d=json.load(sys.stdin); print(d["ok"], d["config"]["ok"], [s["status"] for s in d["config"]["sources"]])'
```

- **Expect:** Each run prints `<name>: exit=N` and then its filtered lines. `ok` prints `ok: exit=0` and `config explicit: ok.toml ok|ok|`. `nope` prints `config explicit: nope.toml missing: file not found`, `problems found` and `exit=2`. `bad` prints `invalid: unknown key (line 2)` and `exit=2`. `old` prints `legacy: 2.x configuration` followed by the advice to run `slopvac migrate` and `exit=2`. `ext` prints a line for `ext.toml` with status `ok`, a line for `nope.toml` with status `missing`, and `exit=2`. The JSON line is `False False ['legacy']`.
- **Expect (negative):** a failing config does not stop the report: each run prints the other sections too, and no run exits 1.
- **Trace:** `docs/contract/doctor.md` sections 1 (exit 0 or 2) and 2.3 (status table and fixed messages).

### S11 — Report why update checks are off {#S11}

- **Do:** ask for the JSON `update` section with the environment of the profile, then add one more signal at a time: the `--offline` flag, `CI=1`, and a config that sets `update_check = false`. Every run keeps both profile safeguards, `SLOPVAC_OFFLINE=1` and `SLOPVAC_NO_UPDATE_CHECK=1`. Offline mode ranks first among the reasons, so each run reports it.

```sh
. "$JLIB"
cd "$JROOT/work/j06"; rm -rf p11; mkdir p11; cd p11
u() { "$VENV/bin/python" -c 'import json,sys; d=json.load(sys.stdin)["update"]; print(d["checks"], d["disabled_by"], d["state"])' < "$JROOT/sv.out"; }
sv_run "profile" "$JROOT/sv.out" "$SLOPVAC" doctor --json; u
sv_run "flag" "$JROOT/sv.out" "$SLOPVAC" --offline doctor --json; u
sv_run "CI" "$JROOT/sv.out" env CI=1 "$SLOPVAC" doctor --json; u
printf 'schema_version = 3\n\n[network]\nupdate_check = false\n' > slopvac.toml
sv_run "config" "$JROOT/sv.out" "$SLOPVAC" doctor --json; u
sv_run "all" "$JROOT/sv.out" env CI=1 "$SLOPVAC" --offline doctor --json; u
```

- **Expect:** each run prints `<label> exit=0`, and then `disabled offline unknown`. The state is `unknown` because no cached answer exists.
- **Expect (negative):** no run reports a newer release or sets `ok` to false because of the update state, and no run drops a profile safeguard.
- **Trace:** `docs/contract/doctor.md` section 2.1 (order: `offline`, `ci`, `env`, `config`), `docs/contract/policies.md` section 1.3. The reasons `ci`, `env` and `config` run in step S13.

### S12 — Report a damaged lockfile without echoing it {#S12}

- **Do:** write an invalid `.slopvac/plugins.lock` that holds a marker word, then run `doctor` in text and JSON.

```sh
. "$JLIB"
cd "$JROOT/work/j06"; rm -rf p12; mkdir p12; cd p12; git init -q
"$SLOPVAC" init --skip-agents > /dev/null
mkdir -p .slopvac; printf 'garbage SECRETMARKER = [[[\n' > .slopvac/plugins.lock
rc=0; "$SLOPVAC" doctor > d.txt || rc=$?; echo "exit=$rc"
grep -E '^plugins|^problems' d.txt
sv_run "" "$JROOT/sv.out" "$SLOPVAC" doctor --json; cat "$JROOT/sv.out" | "$VENV/bin/python" -c 'import json,sys; d=json.load(sys.stdin); print(d["ok"], d["plugins"]["lockfile"])'
grep -c SECRETMARKER d.txt || true
sv_run "" "$JROOT/sv.out" "$SLOPVAC" doctor --json; cat "$JROOT/sv.out" | grep -c SECRETMARKER || true
```

- **Expect:** the run exits 2 and prints `plugins: .slopvac/plugins.lock invalid: not a valid lockfile` and `problems found`. The JSON line is `False {'file': '.slopvac/plugins.lock', 'status': 'invalid', 'error': 'not a valid lockfile'}`. Both marker counts are `0`. The JSON run prints `exit=2`, and the marker count run prints `exit=2`.
- **Expect (negative):** no output repeats the text of the lockfile.
- **Trace:** `docs/contract/doctor.md` section 2.4 (the `invalid` error holds a location only and "repeats nothing the file said"; `ok` is false when the lockfile is `invalid`).

### S13 — Report the other reasons update checks are off, with egress denied {#S13}

- **Do:** ask for the JSON `update` section under `"$DENY"`, with `SLOPVAC_OFFLINE` unset, one signal at a time: `CI=1`, `SLOPVAC_NO_UPDATE_CHECK=1`, `DO_NOT_TRACK=1` and a config that sets `update_check = false`. The first run has no signal and is the reference. The config of every run except the last one has no `[network]` table.

```sh
. "$JLIB"
cd "$JROOT/work/j06"; rm -rf p13; mkdir p13; cd p13
u() { "$VENV/bin/python" -c 'import json,sys; d=json.load(sys.stdin)["update"]; print(d["checks"], d["disabled_by"], d["state"])' < "$JROOT/sv.out"; }
printf 'schema_version = 3\n' > slopvac.toml
sv_run "none" "$JROOT/sv.out" env -u SLOPVAC_OFFLINE -u SLOPVAC_NO_UPDATE_CHECK "$DENY" "$SLOPVAC" doctor --json; u
sv_run "ci" "$JROOT/sv.out" env -u SLOPVAC_OFFLINE -u SLOPVAC_NO_UPDATE_CHECK CI=1 "$DENY" "$SLOPVAC" doctor --json; u
sv_run "env" "$JROOT/sv.out" env -u SLOPVAC_OFFLINE SLOPVAC_NO_UPDATE_CHECK=1 "$DENY" "$SLOPVAC" doctor --json; u
sv_run "track" "$JROOT/sv.out" env -u SLOPVAC_OFFLINE -u SLOPVAC_NO_UPDATE_CHECK DO_NOT_TRACK=1 "$DENY" "$SLOPVAC" doctor --json; u
printf 'schema_version = 3\n\n[network]\nupdate_check = false\n' > slopvac.toml
sv_run "config" "$JROOT/sv.out" env -u SLOPVAC_OFFLINE -u SLOPVAC_NO_UPDATE_CHECK "$DENY" "$SLOPVAC" doctor --json; u
```

- **Expect:** each run prints `<label> exit=0`. The report lines are `enabled None unknown` for `none`, `disabled ci unknown` for `ci`, `disabled env unknown` for `env` and `track`, and `disabled config unknown` for `config`. The state is `unknown` because no cached answer exists.
- **Expect (negative):** no run reports `offline` as the reason, and no run reports a newer release. An exit of 125 means the sandbox failed, and the step is `blocked` with triage `environment`.
- **Trace:** `docs/contract/doctor.md` section 2.1 (order: `offline`, `ci`, `env`, `config`; `env` covers `NO_UPDATE_NOTIFIER`, `SLOPVAC_NO_UPDATE_CHECK` and `DO_NOT_TRACK`), `docs/contract/policies.md` section 1.3.

## Success criteria

- SC1: Steps S1 to S7 write exactly the files that each Expect lists, with 0 files outside them, and S2 changes 0 bytes of an existing config or of text outside a managed block.
- SC2: Steps S5, S6 and S9 refuse 5 invalid calls with exit 2 and write nothing.
- SC3: Steps S8 to S12 give exit 0 for a healthy project and exit 2 for each of the 5 unhealthy cases, and exit 1 never occurs.
- SC4: No doctor output holds an absolute path or a repeated file text (S8, S12).
- SC5: Step S13 gives `enabled None unknown` for a project with no signal and one of `ci`, `env` or `config` as the reason for each of the other four runs, with egress denied.

## Known gaps

- G1: The documents do not say where `init --path conf/custom.toml` writes its steering files. S4 asserts only the config. Unconfirmed.
- G2: `doctor` states for plugins and trust (`recorded`, `changed`, `tampered`, `awaiting trust`, pinned keys) need synced plugins and belong to J08. Unconfirmed.
- G3: `update.state` values `available` and `current` need a cached release answer. No step writes that cache. Unconfirmed.
- G4: `init` house-style detection (`.vale.ini`, `STYLE.md`, `CONTRIBUTING.md`, policies section 1.9) is not exercised. Unconfirmed.
- G5: Resolved: the reasons `ci`, `env` and `config` of `update.disabled_by` run as step S13 under `"$DENY"`, which keeps a started update check from reaching the network.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
