---
id: J06
title: Set up a project and check its health
version: 3
status: draft
last_reviewed: 2026-12-13
actors: [cli-user]
surfaces: [init, doctor, setup]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/contract/doctor.md, docs/reference/cli.md, README.md, docs/contract/policies.md#13-offline-mode-and-opt-outs, docs/contract/config.md]
---

## Goal

A user creates a starter config and steering with `slopvac init`, then checks the install with `slopvac doctor`. Done means `init` writes the documented files and nothing else, and the files match the harness paths that `setup --list --format json` reports. `doctor --json` reports the state of the binary, the config, the plugins, the `[hooks]` routes and the update checks, with exit 0 for a healthy project and exit 2 otherwise.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$VENV` and `$SLOPVAC` from that recipe.
- P2: `git` is on `PATH`. Steps make the project directories under `$JROOT/work/j06` (`p1`, `p2`) that later steps reuse, so this block creates the parent and those steps create the rest:

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
JREP="$(dirname "$JLIB")/jreport.py"
J="$JROOT/work/j06"; rm -rf "$J" "$XDG_CACHE_HOME/slopvac"; mkdir -p "$J"; cd "$J"
```

- P3: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh` in the checkout under test. The steps source it. It defines `sv_run LABEL OUT CMD...`, which runs `CMD` with standard output and standard error in the file `OUT`, prints `LABEL exit=N` (`exit=N` for an empty label) and never stops the `set -e` session. A step filters `OUT` after it, so a pipe never hides the exit status of the CLI.
- P4: `JREP` is `lib/jreport.py` next to `sv.sh`, which the block of P2 sets. `"$VENV/bin/python" "$JREP" get FILE KEY...` prints the JSON value at each dotted key, `lint FILE` prints the summary line (`S passed=...`) of a `lint --format json` report, and `codes FILE` prints the message id of each `error[...]`, `warning[...]` or `notice[...]` line. `init` has no JSON format, so the steps read what it writes: the file list, the bytes of each file and the count of `slopvac:begin` markers of the managed block. No step reads message text.
- P5: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 -- Run init with no options {#S1}

- **Do:** run `init` in an empty Git project, list the files, validate the config and lint a clean file with it.

```sh
. "$JLIB"
cd "$JROOT/work/j06"; rm -rf p1; mkdir p1; cd p1; git init -q
sv_run "init" "$JROOT/rc.out" "$SLOPVAC" init
find . -path ./.git -prune -o -type f -print | sort
grep -E '^(schema_version|profile) ' slopvac.toml
grep -c 'slopvac:begin' AGENTS.md; grep -c 'slopvac prime' AGENTS.md || true
sv_run "validate" "$JROOT/sv.out" "$SLOPVAC" validate
printf 'The parser reads one file.\n' > a.md; rc=0; "$SLOPVAC" lint a.md --json > "$JROOT/l.json" || rc=$?; echo "lint exit=$rc"; "$VENV/bin/python" "$JREP" lint "$JROOT/l.json" | grep '^S' | cut -d' ' -f1,2
find "$HOME" -type f | wc -l | tr -d ' '
```

- **Expect:** `init exit=0` prints. The file list is exactly `./.agents/skills/slopvac-prose/SKILL.md`, `./AGENTS.md` and `./slopvac.toml`. The config has `schema_version = 3` and no active `profile` line. `AGENTS.md` holds one managed block, and the block names `slopvac prime` at least once. `validate exit=0` and `lint exit=0` print, with `S passed=true`. The file count under `$HOME` is `0`.
- **Expect (negative):** `init` writes no file outside those three, and it writes nothing outside the project directory, such as in `$HOME`.
- **Trace:** `docs/guides/quick-start.md` (`init` creates `slopvac.toml` with `profile` unset, so each file's genre picks its profile), `README.md` (without `--harness` it writes generic `AGENTS.md` steering), `docs/reference/cli.md`.

### S2 -- Run init again and keep what exists {#S2}

- **Do:** add a hand-written line to the config and write other text around the managed block in `AGENTS.md`. Run `init` again and compare.

```sh
cd "$JROOT/work/j06"; rm -rf p2; mkdir p2; cd p2; git init -q
printf 'Team rules go here.\n' > AGENTS.md
"$SLOPVAC" init > /dev/null
echo '# my edit' >> slopvac.toml; cp slopvac.toml before.toml; cp AGENTS.md before-agents.md; cp .agents/skills/slopvac-prose/SKILL.md before-skill.md
rc=0; "$SLOPVAC" init > /dev/null || rc=$?; echo "exit=$rc"
cmp slopvac.toml before.toml && echo "config kept"; cmp AGENTS.md before-agents.md && echo "steering unchanged"; cmp .agents/skills/slopvac-prose/SKILL.md before-skill.md && echo "skill unchanged"
head -1 AGENTS.md; grep -c 'slopvac:begin' AGENTS.md || true
```

- **Expect:** `exit=0`, `config kept`, `steering unchanged` and `skill unchanged` print. The first line of `AGENTS.md` is still `Team rules go here.`, and the block count is `1`.
- **Expect (negative):** the second run does not add a second managed block and does not remove the hand-written line.
- **Trace:** `README.md` (`init` keeps an existing config unless you pass `--force`).

### S3 -- Overwrite the config with --force {#S3}

- **Do:** run `init --force` in the project of S2.

```sh
cd "$JROOT/work/j06/p2"
rc=0; "$SLOPVAC" init --force > /dev/null || rc=$?; echo "exit=$rc"
grep -c 'my edit' slopvac.toml || true
grep -E '^schema_version' slopvac.toml
grep -c 'slopvac:begin' AGENTS.md; head -1 AGENTS.md || true
```

- **Expect:** the run prints `exit=0`. The count of `my edit` is `0`, `schema_version = 3` is present, the block count is `1` and the first line of `AGENTS.md` is `Team rules go here.`.
- **Expect (negative):** `--force` does not delete the text around the steering block.
- **Trace:** `docs/reference/cli.md` (`--force`: overwrite an existing config file).

### S4 -- Write the config to another path {#S4}

- **Do:** run `init --path` with a path in a directory that does not exist.

```sh
. "$JLIB"
cd "$JROOT/work/j06"; rm -rf p4; mkdir p4; cd p4; git init -q
rc=0; "$SLOPVAC" init --path conf/custom.toml > /dev/null || rc=$?; echo "exit=$rc"
test -f conf/custom.toml && echo "custom config written"; test -e slopvac.toml && echo "ROOT CONFIG PRESENT" || echo "no root config"
sv_run "validate" "$JROOT/sv.out" "$SLOPVAC" validate --config conf/custom.toml
find . -path ./.git -prune -o -type f -print | sort
```

- **Expect:** the run prints `exit=0`. `custom config written` and `no root config` print. `validate exit=0` prints.
- **Expect (negative):** no file named `slopvac.toml` exists at the project root.
- **Trace:** `docs/reference/cli.md` (`--path`: config file to write, default `slopvac.toml`). The documents do not say where the steering files go for a `--path` below the root. The file list is evidence only (G1).

### S5 -- Write the config only {#S5}

- **Do:** run `init --skip-agents`, then combine it with `--harness` and with `--no-skills`.

```sh
. "$JLIB"
cd "$JROOT/work/j06"; rm -rf p5; mkdir p5; cd p5; git init -q
rc=0; "$SLOPVAC" init --skip-agents > /dev/null || rc=$?; echo "exit=$rc"
find . -path ./.git -prune -o -type f -print | sort
sv_run "harness" "$JROOT/rc.out" "$SLOPVAC" init --skip-agents --harness claude; "$VENV/bin/python" "$JREP" codes "$JROOT/rc.out"
sv_run "no-skills" "$JROOT/rc.out" "$SLOPVAC" init --skip-agents --no-skills; "$VENV/bin/python" "$JREP" codes "$JROOT/rc.out"
find . -path ./.git -prune -o -type f -print | wc -l | tr -d ' '
```

- **Expect:** the first run prints `exit=0`, and the file list is `./slopvac.toml` only. The two combined calls print `harness exit=2` and `no-skills exit=2`, each with the code `usage`. The final file count is `1`.
- **Expect (negative):** the combined calls write no steering file.
- **Trace:** `README.md` (`--skip-agents` writes only the config and rejects `--harness` and `--no-skills`), `docs/reference/cli.md`.

### S6 -- Choose harnesses {#S6}

- **Do:** run `init` for two harnesses, then for a harness that does not exist.

```sh
. "$JLIB"
cd "$JROOT/work/j06"; rm -rf p6; mkdir p6; cd p6; git init -q
rc=0; "$SLOPVAC" init --harness claude --harness omp > /dev/null || rc=$?; echo "exit=$rc"
find . -path ./.git -prune -o -type f -print | sort
grep -c 'slopvac:begin' CLAUDE.md .omp/AGENTS.md || true
sv_run "unknown" "$JROOT/rc.out" "$SLOPVAC" init --harness nope; "$VENV/bin/python" "$JREP" codes "$JROOT/rc.out"
```

- **Expect:** the first run prints `exit=0`. The file list is `./.claude/skills/slopvac-prose/SKILL.md`, `./.omp/AGENTS.md`, `./.omp/skills/slopvac-prose/SKILL.md`, `./CLAUDE.md` and `./slopvac.toml`. Each steering file has one block. The unknown harness prints `unknown exit=2` and the code `usage`.
- **Expect (negative):** naming a harness replaces the default, so the run writes no `./AGENTS.md` and no `.agents` directory.
- **Trace:** `README.md` ("Naming a harness replaces that default, so add `--harness agents` to keep it"), `docs/reference/cli.md`.

### S7 -- Skip the skill files {#S7}

- **Do:** run `init --no-skills` for one harness.

```sh
cd "$JROOT/work/j06"; rm -rf p7; mkdir p7; cd p7; git init -q
rc=0; "$SLOPVAC" init --harness kiro --no-skills > /dev/null || rc=$?; echo "exit=$rc"
find . -path ./.git -prune -o -type f -print | sort
grep -c 'slopvac:begin' .kiro/steering/slopvac.md || true
```

- **Expect:** the run prints `exit=0`. The file list is `./.kiro/steering/slopvac.md` and `./slopvac.toml`, and the steering file has `1` block.
- **Expect (negative):** no `slopvac-prose` directory exists anywhere in the project.
- **Trace:** `README.md` (`--no-skills` writes steering without skills), `docs/reference/cli.md`.

### S8 -- Read the doctor report as text {#S8}

- **Do:** run `doctor` in the project of S1 with the environment of the profile, so that offline mode and `SLOPVAC_NO_UPDATE_CHECK=1` both stay on. Look for absolute paths and for written files.

```sh
cd "$JROOT/work/j06/p1"
find . -path ./.git -prune -o -type f -print | sort > "$JROOT/before.lst"
rc=0; "$SLOPVAC" doctor > "$JROOT/d.txt" || rc=$?; echo "exit=$rc"
grep -c "$JROOT" "$JROOT/d.txt" || true; grep -c "$HOME" "$JROOT/d.txt" || true
find . -path ./.git -prune -o -type f -print | sort | cmp - "$JROOT/before.lst" && echo "no file written"
```

- **Expect:** the run prints `exit=0`. Both path counts are `0`, and `no file written` prints.
- **Expect (negative):** the report contains no absolute path, and `doctor` writes nothing to the project.
- **Trace:** `docs/contract/doctor.md` sections 2 and 3.

### S9 -- Read the doctor report as JSON {#S9}

- **Do:** write the report with `--format json` and `--json`, compare the bytes, and read the keys. Then give both options, an unknown format and the removed `--binary` option.

```sh
. "$JLIB"
cd "$JROOT/work/j06/p1"
sv_run "format json" "$JROOT/j1.json" "$SLOPVAC" doctor --format json
sv_run "json" "$JROOT/j2.json" "$SLOPVAC" doctor --json
cmp "$JROOT/j1.json" "$JROOT/j2.json" && echo "same bytes"
"$VENV/bin/python" -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d["schema_version"], d["ok"], list(d))' "$JROOT/j1.json"
"$VENV/bin/python" "$JREP" get "$JROOT/j1.json" config.ok config.sources.0.layer config.sources.0.status plugins.lockfile.status trust.status
sv_run "both" "$JROOT/rc.out" "$SLOPVAC" doctor --json --format json; "$VENV/bin/python" "$JREP" codes "$JROOT/rc.out"
sv_run "xml" "$JROOT/rc.out" "$SLOPVAC" doctor --format xml; "$VENV/bin/python" "$JREP" codes "$JROOT/rc.out"
sv_run "binary" "$JROOT/rc.out" "$SLOPVAC" doctor --binary vale; "$VENV/bin/python" "$JREP" codes "$JROOT/rc.out"
```

- **Expect:** `format json exit=0` and `json exit=0` print, and `same bytes` prints. The first Python line is `3 True ['schema_version', 'ok', 'slopvac', 'platform', 'update', 'offline', 'config', 'plugins', 'trust', 'revocations', 'directories', 'warnings']`: `revocations` reports the cached revocation list, and `warnings` holds `revocation-list-missing`, because no list is cached. The values are `true`, `"project"`, `"ok"`, `"absent"` and `"absent"`. `both exit=2` and `xml exit=2` print with the code `usage`. `binary exit=2` prints with the code `removed-option`, because `--binary` left with Vale.
- **Expect (negative):** the JSON file holds no text outside the document, and a project with no `[hooks]` table has no `routes` key.
- **Trace:** `docs/contract/doctor.md` sections 1 and 2 (`--json` cannot combine with `--format`), `docs/migrate-2-to-3.md` (`doctor --binary` is removed).

### S10 -- Report a config that does not load {#S10}

- **Do:** run `doctor --config --json` with a valid file, a missing file, a file with an unknown key, a 2.x file and a file that extends a missing file.

```sh
cd "$JROOT/work/j06"; rm -rf p10; mkdir p10; cd p10
printf 'schema_version = 3\n' > ok.toml
printf 'schema_version = 3\nzzz = 1\n' > bad.toml
printf 'profile = "normal"\n' > old.toml
printf 'schema_version = 3\nextends = ["nope.toml"]\n' > ext.toml
for f in ok nope bad old ext; do rc=0; "$SLOPVAC" doctor --config $f.toml --json > d.json || rc=$?; echo "$f: exit=$rc $("$VENV/bin/python" -c 'import json; d=json.load(open("d.json")); print(d["ok"], d["config"]["ok"], [(s["layer"], s["file"], s["status"]) for s in d["config"]["sources"]], sorted(k for k in ("plugins", "trust", "directories") if k in d))')"; done
```

- **Expect:** the lines read `ok: exit=0 True True [('explicit', 'ok.toml', 'ok')]`, `nope: exit=2 False False [('explicit', 'nope.toml', 'missing')]`, `bad: exit=2 False False [('explicit', 'bad.toml', 'invalid')]`, `old: exit=2 False False [('explicit', 'old.toml', 'legacy')]` and `ext: exit=2 False False [('explicit', 'ext.toml', 'ok'), ('extends', 'nope.toml', 'missing')]`. Each line ends with `['directories', 'plugins', 'trust']`.
- **Expect (negative):** a failing config does not stop the report: each report still holds the other sections, and no run exits 1.
- **Trace:** `docs/contract/doctor.md` sections 1 (exit 0 or 2) and 2.3 (status table).

### S11 -- Report why update checks are off {#S11}

- **Do:** ask for the JSON `update` section with the environment of the profile, then add one more signal at a time: the `--offline` flag, `CI=1`, and a config that sets `update_check = false`. Every run keeps both profile safeguards, `SLOPVAC_OFFLINE=1` and `SLOPVAC_NO_UPDATE_CHECK=1`. Offline mode ranks first among the reasons, so each run reports it.

```sh
. "$JLIB"
cd "$JROOT/work/j06"; rm -rf p11; mkdir p11; cd p11
u() { "$VENV/bin/python" "$JREP" get "$JROOT/sv.out" update.checks update.disabled_by update.state | tr '\n' ' '; echo; }
sv_run "profile" "$JROOT/sv.out" "$SLOPVAC" doctor --json; u
sv_run "flag" "$JROOT/sv.out" "$SLOPVAC" --offline doctor --json; u
sv_run "CI" "$JROOT/sv.out" env CI=1 "$SLOPVAC" doctor --json; u
printf 'schema_version = 3\n\n[network]\nupdate_check = false\n' > slopvac.toml
sv_run "config" "$JROOT/sv.out" "$SLOPVAC" doctor --json; u
sv_run "all" "$JROOT/sv.out" env CI=1 "$SLOPVAC" --offline doctor --json; u
```

- **Expect:** each run prints `<label> exit=0`, and then `"disabled" "offline" "unknown"`. The state is `unknown` because no cached answer exists.
- **Expect (negative):** no run reports a newer release or sets `ok` to false because of the update state, and no run drops a profile safeguard.
- **Trace:** `docs/contract/doctor.md` section 2.1 (order: `offline`, `ci`, `env`, `config`), `docs/contract/policies.md` section 1.3. The reasons `ci`, `env` and `config` run in step S13.

### S12 -- Report a damaged lockfile without echoing it {#S12}

- **Do:** write an invalid `.slopvac/plugins.lock` that holds a marker word, then run `doctor` in text and JSON.

```sh
cd "$JROOT/work/j06"; rm -rf p12; mkdir p12; cd p12; git init -q
"$SLOPVAC" init --skip-agents > /dev/null
mkdir -p .slopvac; printf 'garbage SECRETMARKER = [[[\n' > .slopvac/plugins.lock
rc=0; "$SLOPVAC" doctor > d.txt 2>&1 || rc=$?; echo "text exit=$rc"
rc=0; "$SLOPVAC" doctor --json > d.json || rc=$?; echo "json exit=$rc"
"$VENV/bin/python" "$JREP" get d.json ok plugins.lockfile.file plugins.lockfile.status
grep -c SECRETMARKER d.txt d.json || true
```

- **Expect:** `text exit=2` and `json exit=2` print. The values are `false`, `".slopvac/plugins.lock"` and `"invalid"`. Both marker counts are `0`.
- **Expect (negative):** no output repeats the text of the lockfile.
- **Trace:** `docs/contract/doctor.md` section 2.4 (the `invalid` error holds a location only and "repeats nothing the file said"; `ok` is false when the lockfile is `invalid`).

### S13 -- Report the other reasons update checks are off, with egress denied {#S13}

- **Do:** ask for the JSON `update` section under `"$DENY"`, with `SLOPVAC_OFFLINE` unset, one signal at a time: `CI=1`, `SLOPVAC_NO_UPDATE_CHECK=1`, `DO_NOT_TRACK=1` and a config that sets `update_check = false`. The first run has no signal and is the reference. The config of every run except the last one has no `[network]` table.

```sh
. "$JLIB"
cd "$JROOT/work/j06"; rm -rf p13; mkdir p13; cd p13
u() { "$VENV/bin/python" "$JREP" get "$JROOT/sv.out" update.checks update.disabled_by update.state | tr '\n' ' '; echo; }
printf 'schema_version = 3\n' > slopvac.toml
sv_run "none" "$JROOT/sv.out" env -u SLOPVAC_OFFLINE -u SLOPVAC_NO_UPDATE_CHECK "$DENY" "$SLOPVAC" doctor --json; u
sv_run "ci" "$JROOT/sv.out" env -u SLOPVAC_OFFLINE -u SLOPVAC_NO_UPDATE_CHECK CI=1 "$DENY" "$SLOPVAC" doctor --json; u
sv_run "env" "$JROOT/sv.out" env -u SLOPVAC_OFFLINE SLOPVAC_NO_UPDATE_CHECK=1 "$DENY" "$SLOPVAC" doctor --json; u
sv_run "track" "$JROOT/sv.out" env -u SLOPVAC_OFFLINE -u SLOPVAC_NO_UPDATE_CHECK DO_NOT_TRACK=1 "$DENY" "$SLOPVAC" doctor --json; u
printf 'schema_version = 3\n\n[network]\nupdate_check = false\n' > slopvac.toml
sv_run "config" "$JROOT/sv.out" env -u SLOPVAC_OFFLINE -u SLOPVAC_NO_UPDATE_CHECK "$DENY" "$SLOPVAC" doctor --json; u
```

- **Expect:** each run prints `<label> exit=0`. The report lines are `"enabled" null "unknown"` for `none`, `"disabled" "ci" "unknown"` for `ci`, `"disabled" "env" "unknown"` for `env` and `track`, and `"disabled" "config" "unknown"` for `config`. The state is `unknown` because no cached answer exists.
- **Expect (negative):** no run reports `offline` as the reason, and no run reports a newer release. An exit of 125 means the sandbox failed: the run records the step with the reason kind `environment` (RUN-TEMPLATE.md).
- **Trace:** `docs/contract/doctor.md` section 2.1 (order: `offline`, `ci`, `env`, `config`; `env` covers `NO_UPDATE_NOTIFIER`, `SLOPVAC_NO_UPDATE_CHECK` and `DO_NOT_TRACK`), `docs/contract/policies.md` section 1.3.

### S14 -- Match init with the harness list of setup {#S14}

- **Do:** read `setup --list --format json`, and compare the files that it gives for `agents`, `claude`, `omp` and `kiro` with the files that `init` wrote in S1, S6 and S7.

```sh
cd "$JROOT/work/j06"
rc=0; "$SLOPVAC" setup --list --format json > "$JROOT/list.json" || rc=$?; echo "list exit=$rc"
"$VENV/bin/python" "$JREP" get "$JROOT/list.json" schema_version mode
for h in agents:p1 claude:p6 omp:p6 kiro:p7; do "$VENV/bin/python" -c 'import json,os,sys; n,p=sys.argv[1].split(":"); h=[x for x in json.load(open(sys.argv[2]))["harnesses"] if x["name"] == n][0]; print(n, h["source"], [os.path.isfile(os.path.join(p, f)) for f in h["files"] if "/agents/slopvac-reviewer" not in f])' "$h" "$JROOT/list.json" 2> /dev/null || echo "$h invalid-json"; done
```

- **Expect:** `list exit=0` prints, then `3` and `"list"`. The four lines read `agents built-in [True, True]`, `claude built-in [True, True]`, `omp built-in [True, True]` and `kiro built-in [True, False]`. The steering file and the skill file of each harness are where `init` put them, and the `kiro` project of S7 has no skill because of `--no-skills`. The reviewer agent file that `setup --list` gives for `claude` is left out, because `init` writes no reviewer agent.
- **Expect (negative):** `setup --list` writes no file and needs no network.
- **Trace:** `docs/reference/cli.md` (`setup --format`: `text`, or `json` for a machine report, schema_version 3), `README.md` (`init` sets up the same steering as `setup`). PR #1618 added the JSON report.

### S15 -- Report [hooks] routes {#S15}

- **Do:** list a tagger route in `[hooks]` that no listed plugin declares, and run `doctor --json`.

```sh
cd "$JROOT/work/j06"; rm -rf p15; mkdir p15; cd p15
printf 'schema_version = 3\n\n[hooks]\ntaggers = ["acme:tags"]\n' > slopvac.toml
rc=0; "$SLOPVAC" doctor --json > d.json || rc=$?; echo "exit=$rc"
"$VENV/bin/python" "$JREP" get d.json ok config.ok routes.0.kind routes.0.hook routes.0.status
```

- **Expect:** the run prints `exit=2`. The values are `false`, `true`, `"tagger"`, `"acme:tags"` and `"unclaimed"`: the config loads, and the route that nothing claims makes the report fail.
- **Expect (negative):** `doctor` starts no plugin process to check the route.
- **Trace:** `docs/contract/doctor.md` section 2.4 (the status of a route before any spawn), `docs/contract/config.md` section 1.3.4.

## Success criteria

- SC1: Steps S1 to S7 write exactly the files that each Expect lists, with 0 files outside them, and S2 changes 0 bytes of an existing config or of text outside a managed block.
- SC2: Steps S5, S6 and S9 refuse 6 invalid calls with exit 2 and write nothing.
- SC3: Steps S8 to S12 and S15 give exit 0 for a healthy project and exit 2 for each of the 6 unhealthy cases, and exit 1 never occurs.
- SC4: No doctor output holds an absolute path or a repeated file text (S8, S12).
- SC5: Step S13 gives `"enabled"` with no reason for a project with no signal and one of `ci`, `env` or `config` as the reason for each of the other four runs, with egress denied.
- SC6: Step S14 finds all 4 harnesses of `setup --list --format json` where `init` wrote them.

## Known gaps

- G1: The documents do not say where `init --path conf/custom.toml` writes its steering files. S4 asserts only the config; a candidate run records the file list as evidence. Unconfirmed.
- G2: `doctor` states for plugins and trust (`recorded`, `changed`, `tampered`, `awaiting trust`, pinned keys), and the route states other than `unclaimed`, need synced plugins and belong to J08. Unconfirmed.
- G3: `update.state` values `available` and `current` need a cached release answer. No step writes that cache. Unconfirmed.
- G4: `init` house-style detection (`.vale.ini`, `STYLE.md`, `CONTRIBUTING.md`, policies section 1.9) is not exercised. Unconfirmed.
- G5: Resolved: the reasons `ci`, `env` and `config` of `update.disabled_by` run as step S13 under `"$DENY"`, which keeps a started update check from reaching the network.
- G6: `setup` with a plugin recipe (`--apply`, `--diff`, `--allow-path`) needs an installed recipe plugin and belongs to J10. S14 covers the harness list only. Unconfirmed.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->

- **Δ2** 2026-12-22 · +S14, +S15 · behavior-change `setup --list --format json` reports each
  harness and its files. `doctor --json` lists each `[hooks]` route with its status in `routes`
  and fails the report for a route that nothing claims. Evidence: PR #1618 (`90ee551f`), PR
  #1608 (`f721a090`), `docs/contract/doctor.md` section 2.4 · by: journey author (intent-gated)
- **Δ3** 2026-12-28 · S9 · behavior-change
  The doctor JSON report adds `revocations` and `warnings`; with no cached revocation list, `warnings` holds `revocation-list-missing`.
  Evidence: commit `53859f3a2`, `docs/contract/doctor.md` sections 2.7 and 2.8 · by: journey sweep 2
