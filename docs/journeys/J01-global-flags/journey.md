---
id: J01
title: Global flags and exit codes
version: 2
status: draft
last_reviewed: 2026-12-13
actors: [cli-user]
surfaces: [cli-global, exit-codes]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/contract/policies.md#13-offline-mode-and-opt-outs, docs/contract/policies.md#21-plain-and-no-color-output, docs/contract/doctor.md, docs/reference/cli.md]
---

## Goal

A user runs any slopvac command with the global flags and the environment variables that every command reads. Done means each flag and variable changes color and network use as `slopvac --help` states, and every subcommand accepts the global flags. Each run also ends with the documented exit code: 0 pass, 1 a gate failed, 2 the run was incomplete or the invocation was invalid.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$VENV` and `$SLOPVAC` from that recipe.
- P2: The host is macOS, or Linux with util-linux `script` (BusyBox `script` rejects `-e`). The steps that need a terminal on standard output run through `lib/pty.sh` (`sh "$SV_PTY" CMD...`), which picks the BSD or util-linux form of `script` and keeps the exit status of `CMD` when it exits normally (BSD `script` reports a signal-killed child as 1). The fixtures come from this block:

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
JREP="$(dirname "$JLIB")/jreport.py"
J="$JROOT/work/j01"; mkdir -p "$J"; cd "$J"
printf '# Notes\n\nThe parser reads one file and prints a count.\n' > clean.md
printf '# Notes\n\nWe leverage a robust parser.\n' > slop.md
printf 'schema_version = 3\n\n[network]\noffline = true\n' > offline.toml
printf 'profile = "normal"\n' > legacy.toml
```

- P3: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh` in the checkout under test. The steps source it. It defines `SV_PTY`, the path of `lib/pty.sh`, and `sv_run LABEL OUT CMD...`, which runs `CMD` with standard output and standard error in the file `OUT`, prints `LABEL exit=N` (`exit=N` for an empty label) and never stops the `set -e` session. A step filters `OUT` after it, so a pipe never hides the exit status of the CLI.
- P4: `JREP` is `lib/jreport.py` next to `sv.sh`, which the block of P2 sets. `"$VENV/bin/python" "$JREP" lint FILE` prints one line per summary (`S`), document (`D`), finding (`F path line rule`), unchecked entry (`U`) and notice (`N code path`) of a `lint --format json` report. `get FILE KEY...` prints the JSON value at each dotted key. `codes FILE` prints the message id of each `error[...]`, `warning[...]` or `notice[...]` line. The message id is the stable code of `docs/reference/error-codes.lock`; no step reads the text after it.
- P5: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 -- Turn offline mode on with a flag {#S1}

- **Do:** ask `doctor` for its JSON report with `--offline`, with `SLOPVAC_OFFLINE` unset. Then lint the clean file with the flag after the subcommand name. Both calls keep two guards: the flag and `SLOPVAC_NO_UPDATE_CHECK=1`.

```sh
cd "$JROOT/work/j01"
rc=0; env -u SLOPVAC_OFFLINE "$SLOPVAC" --offline doctor --json > d.json || rc=$?; echo "exit=$rc"
"$VENV/bin/python" "$JREP" get d.json offline.effective offline.sources
rc=0; env -u SLOPVAC_OFFLINE "$SLOPVAC" lint --offline clean.md --json > l.json || rc=$?; echo "exit=$rc"
"$VENV/bin/python" "$JREP" lint l.json
```

- **Expect:** both status lines read `exit=0`. The doctor values are `true` and `["flag"]`. The lint summary is `S passed=true documents=1 findings=0 ...`, so the flag works before and after the subcommand name.
- **Expect (negative):** the sources list holds no `env` and no `config`.
- **Trace:** `docs/contract/policies.md` section 1.3, `docs/contract/doctor.md` section 2.2.

### S2 -- Turn offline mode on with SLOPVAC_OFFLINE {#S2}

- **Do:** ask `doctor` for its JSON report with `SLOPVAC_OFFLINE=1` and no flag, and read the offline and update sections.

```sh
cd "$JROOT/work/j01"
rc=0; env SLOPVAC_OFFLINE=1 "$SLOPVAC" doctor --json > d.json || rc=$?; echo "exit=$rc"
"$VENV/bin/python" "$JREP" get d.json offline.effective offline.sources update.checks update.disabled_by
```

- **Expect:** the status line reads `exit=0`. The values are `true`, `["env"]`, `"disabled"` and `"offline"`, because offline mode ranks first among the reasons that turn update checks off.
- **Expect (negative):** the sources list holds no `flag`, because the run passed no flag.
- **Trace:** `docs/contract/policies.md` section 1.3, `docs/contract/doctor.md` sections 2.1 and 2.2.

### S3 -- Keep offline mode sticky {#S3}

- **Do:** turn offline mode on in a config with `[network] offline = true`. Then try to turn it off with `SLOPVAC_OFFLINE=0`. Then look for a flag that turns it off.

```sh
. "$JLIB"
cd "$JROOT/work/j01"
rc=0; env -u SLOPVAC_OFFLINE "$SLOPVAC" doctor --config offline.toml --json > d1.json || rc=$?; echo "exit=$rc"
"$VENV/bin/python" "$JREP" get d1.json offline.effective offline.sources
rc=0; env SLOPVAC_OFFLINE=0 "$SLOPVAC" doctor --config offline.toml --json > d2.json || rc=$?; echo "exit=$rc"
"$VENV/bin/python" "$JREP" get d2.json offline.effective offline.sources
sv_run "online" rc.out "$SLOPVAC" --online doctor; "$VENV/bin/python" "$JREP" codes rc.out
```

- **Expect:** the first two status lines read `exit=0`. The first pair of values is `true` and `["config"]`. The second pair starts with `true`, and its list holds `"config"`, so the environment cannot undo the config. The third call prints `online exit=2` and the code `usage`, because no flag turns offline mode off.
- **Expect (negative):** no report gives `false` for `offline.effective` when the config sets offline mode.
- **Trace:** `docs/contract/policies.md` section 1.3 ("Offline is sticky"), `docs/contract/config.md` section 1.2.

### S5 -- Choose color with --color on a pipe {#S5}

- **Do:** run a failing lint with `--format pretty` and each `--color` value, counting the output lines that hold an escape byte. Then run it with `--color always` and no format, and compare it with `--format text`. Then give an unknown value.

```sh
. "$JLIB"
cd "$JROOT/work/j01"
esc=$(printf '\033')
for w in always never auto; do sv_run "$w:" sv.out "$SLOPVAC" lint slop.md --format pretty --color "$w"; grep -c "$esc" sv.out || true; done
sv_run "no format, --color always:" c0.txt "$SLOPVAC" lint slop.md --color always; grep -c "$esc" c0.txt || true
sv_run "text:" c1.txt "$SLOPVAC" lint slop.md --format text
cmp c0.txt c1.txt && echo "same bytes as text"
sv_run "sometimes" rc.out "$SLOPVAC" lint slop.md --color sometimes; "$VENV/bin/python" "$JREP" codes rc.out
```

- **Expect:** each of the three `--color` lines reads `exit=1`, because the file fails its gate. The count line that follows is above 0 for `always`, and `0` for `never` and `auto`, because standard output is a pipe. With `--color always` and no format, the status is `exit=1`, the count is `0`, and `same bytes as text` prints, so the format stays `text`. `--color sometimes` prints `sometimes exit=2` and the code `usage`.
- **Expect (negative):** `--color always` does not switch the default format from `text` to `pretty` on a pipe.
- **Trace:** `docs/contract/policies.md` section 2.1 and section 2.2 (format choice).

### S6 -- Color on a terminal by default {#S6}

- **Do:** run the failing lint under a pseudo-terminal, with `TERM` set, with and without `--color never`, and with `TERM=dumb`.

```sh
. "$JLIB"
cd "$JROOT/work/j01"
esc=$(printf '\033')
sv_run "terminal default:" sv.out env TERM=xterm-256color sh "$SV_PTY" "$SLOPVAC" lint slop.md </dev/null; grep -c "$esc" sv.out || true
sv_run "terminal --color auto:" sv.out env TERM=xterm-256color sh "$SV_PTY" "$SLOPVAC" lint slop.md --color auto </dev/null; grep -c "$esc" sv.out || true
sv_run "terminal --color never:" sv.out env TERM=xterm-256color sh "$SV_PTY" "$SLOPVAC" lint slop.md --color never </dev/null; grep -c "$esc" sv.out || true
sv_run "terminal TERM=dumb:" sv.out env TERM=dumb sh "$SV_PTY" "$SLOPVAC" lint slop.md </dev/null; grep -c "$esc" sv.out || true
```

- **Expect:** each of the four runs prints `exit=1`. The count after the first two is above 0. The count after the third and the fourth is `0`.
- **Expect (negative):** `--color never` leaves no escape byte even on a terminal.
- **Trace:** `docs/contract/policies.md` section 2.1, rule 4 (stdout is a terminal and `TERM` is not `dumb`).

### S7 -- Turn color off with --no-color {#S7}

- **Do:** compare `--no-color` with `--color never`, on a pipe and on a terminal. Then give both flags.

```sh
. "$JLIB"
cd "$JROOT/work/j01"
esc=$(printf '\033')
sv_run "--no-color" nc.txt "$SLOPVAC" lint slop.md --format pretty --no-color
sv_run "--color never" cn.txt "$SLOPVAC" lint slop.md --format pretty --color never
cmp nc.txt cn.txt && echo "same bytes"
sv_run "terminal --no-color:" sv.out env TERM=xterm-256color sh "$SV_PTY" "$SLOPVAC" lint slop.md --no-color </dev/null; grep -c "$esc" sv.out || true
sv_run "both flags:" sv.out "$SLOPVAC" lint slop.md --format pretty --color always --no-color; grep -c "$esc" sv.out || true
```

- **Expect:** `--no-color exit=1` and `--color never exit=1` print, and then `same bytes`. The terminal run and the both-flags run print `exit=1` and a count of `0`.
- **Expect (negative):** `--no-color` does not change the findings, the score or the exit code.
- **Trace:** `docs/contract/policies.md` section 2.1 (`--no-color` stays as an alias for `--color never`), `docs/reference/cli.md`.

### S8 -- Honor NO_COLOR {#S8}

- **Do:** set `NO_COLOR` on a terminal, set it to an empty value, and set it together with `--color always`.

```sh
. "$JLIB"
cd "$JROOT/work/j01"
esc=$(printf '\033')
sv_run "NO_COLOR=1 on a terminal:" sv.out env NO_COLOR=1 TERM=xterm-256color sh "$SV_PTY" "$SLOPVAC" lint slop.md </dev/null; grep -c "$esc" sv.out || true
sv_run "NO_COLOR empty on a terminal:" sv.out env NO_COLOR= TERM=xterm-256color sh "$SV_PTY" "$SLOPVAC" lint slop.md </dev/null; grep -c "$esc" sv.out || true
sv_run "NO_COLOR=1 with --color always:" sv.out env NO_COLOR=1 "$SLOPVAC" lint slop.md --format pretty --color always; grep -c "$esc" sv.out || true
```

- **Expect:** each run prints `exit=1`. The count after the first is `0`. The count after the second is above 0, because only a non-empty `NO_COLOR` counts. The count after the third is above 0, because `--color` wins over the variable.
- **Expect (negative):** `NO_COLOR=1` does not remove the findings or change the exit code.
- **Trace:** `docs/contract/policies.md` section 2.1, rules 1 and 2.

### S9 -- Force color with CLICOLOR_FORCE and FORCE_COLOR {#S9}

- **Do:** force color on a pipe with each variable. Then set `NO_COLOR` beside `FORCE_COLOR`, and `--color never` beside `CLICOLOR_FORCE`.

```sh
. "$JLIB"
cd "$JROOT/work/j01"
esc=$(printf '\033')
sv_run "CLICOLOR_FORCE=1:" sv.out env CLICOLOR_FORCE=1 "$SLOPVAC" lint slop.md --format pretty; grep -c "$esc" sv.out || true
sv_run "FORCE_COLOR=1:" sv.out env FORCE_COLOR=1 "$SLOPVAC" lint slop.md --format pretty; grep -c "$esc" sv.out || true
sv_run "FORCE_COLOR=1 NO_COLOR=1:" sv.out env FORCE_COLOR=1 NO_COLOR=1 "$SLOPVAC" lint slop.md --format pretty; grep -c "$esc" sv.out || true
sv_run "CLICOLOR_FORCE=1 --color never:" sv.out env CLICOLOR_FORCE=1 "$SLOPVAC" lint slop.md --format pretty --color never; grep -c "$esc" sv.out || true
```

- **Expect:** each run prints `exit=1`. The counts after the first two are above 0. The counts after the last two are `0`, because `NO_COLOR` ranks above `FORCE_COLOR` and `--color` ranks above both.
- **Expect (negative):** forcing color on a pipe does not change the default format.
- **Trace:** `docs/contract/policies.md` section 2.1, rules 1 to 3.

### S10 -- Keep machine formats free of escape bytes {#S10}

- **Do:** write the report in every built-in format except `pretty` and `full`, with `--color always` and `CLICOLOR_FORCE=1`, and count the escape bytes.

```sh
. "$JLIB"
cd "$JROOT/work/j01"
for f in text json github sarif rdjsonl codeclimate junit checkstyle markdown html; do sv_run "$f:" sv.out env CLICOLOR_FORCE=1 "$SLOPVAC" lint slop.md --format "$f" --color always; LC_ALL=C grep -c "$(printf '\033')" sv.out || true; done
```

- **Expect:** each of the ten formats prints `exit=1`, and the count line that follows is `0`.
- **Expect (negative):** no format other than `pretty` and `full` carries a terminal escape sequence, whatever the color setting.
- **Trace:** `docs/contract/policies.md` section 2.1 ("Color styles only the `pretty` and `full` formats").

### S11 -- Exit 0 on a pass {#S11}

- **Do:** lint the clean file as JSON, print the help and print the version. Compare the version with the one that `doctor` reports.

```sh
cd "$JROOT/work/j01"
rc=0; "$SLOPVAC" lint clean.md --json > l.json || rc=$?; echo "exit=$rc"
"$VENV/bin/python" "$JREP" lint l.json
rc=0; "$SLOPVAC" --help > /dev/null || rc=$?; echo "help exit=$rc"
rc=0; "$SLOPVAC" --version > v.txt || rc=$?; echo "version exit=$rc"
"$SLOPVAC" doctor --json > d.json
v=$("$VENV/bin/python" "$JREP" get d.json slopvac.version | tr -d '"'); [ "$(cat v.txt)" = "slopvac $v" ] && echo "version matches doctor: $v"
```

- **Expect:** the lint run prints `exit=0`, and the summary line starts with `S passed=true documents=1 findings=0`. The help run prints `help exit=0`. The version run prints `version exit=0`, and `version matches doctor: 3.0.0-rc.N` prints, where `N` is the candidate number of `SLOPVAC_RC`.
- **Expect (negative):** the passing run writes nothing to standard error that carries an `error[` code.
- **Trace:** `slopvac --help` ("Exit codes: 0 pass"), `docs/contract/lint-report.md` ("summary.passed ... exactly when `lint` exits 0"), `docs/contract/doctor.md` section 2.

### S12 -- Exit 1 when a gate fails {#S12}

- **Do:** lint the file with the vendor-speak and the unsupported claim, as JSON.

```sh
cd "$JROOT/work/j01"
rc=0; "$SLOPVAC" lint slop.md --json > l.json 2> l.err || rc=$?; echo "exit=$rc"
"$VENV/bin/python" "$JREP" lint l.json
"$VENV/bin/python" "$JREP" codes l.err | wc -l | tr -d ' '
```

- **Expect:** the status line reads `exit=1`. The report holds `F` lines for `core:prose-craft.first-person-plural` once and `core:prose-inflation.slop-lexicon` twice on line 3, the document line is `D slop.md passed=false ...`, and the summary starts with `S passed=false`. The code count is `0`.
- **Expect (negative):** the run prints no `error[` code, because a failed gate is not an incomplete run.
- **Trace:** `slopvac --help` ("1 a gate failed"), `docs/contract/lint-report.md`.

### S13 -- Exit 2 for an incomplete run or an invalid call {#S13}

- **Do:** lint a file that does not exist, pass an unknown flag, pass two format shorthands, and lint with a config that has no `schema_version`.

```sh
. "$JLIB"
cd "$JROOT/work/j01"
sv_run "missing file" rc.out "$SLOPVAC" lint missing.md; "$VENV/bin/python" "$JREP" codes rc.out | head -1
sv_run "unknown flag" rc.out "$SLOPVAC" lint clean.md --no-such-flag; "$VENV/bin/python" "$JREP" codes rc.out | head -1
sv_run "two shorthands" rc.out "$SLOPVAC" lint clean.md --json --github; "$VENV/bin/python" "$JREP" codes rc.out | head -1
sv_run "legacy config" rc.out "$SLOPVAC" lint clean.md --config legacy.toml; "$VENV/bin/python" "$JREP" codes rc.out | head -1
```

- **Expect:** each run prints its `<label> exit=2` line. The first code after it is `input-unreadable` for the missing file, `usage` for the unknown flag and for the two shorthands, and `config-legacy-version` for the legacy config.
- **Expect (negative):** none of the four runs exits 1.
- **Trace:** `slopvac --help` ("2 the run was incomplete or the invocation was invalid"), `docs/contract/config.md` section 5, `docs/contract/policies.md` section 2.2 (a second shorthand is a usage error).

### S14 -- Let an incomplete run outrank a pass {#S14}

- **Do:** lint the clean file together with a file that does not exist, as JSON.

```sh
cd "$JROOT/work/j01"
rc=0; "$SLOPVAC" lint clean.md missing.md --json > l.json 2> l.err || rc=$?; echo "exit=$rc"
"$VENV/bin/python" "$JREP" lint l.json
```

- **Expect:** the status line reads `exit=2`. The report holds `D clean.md passed=true`, a root notice `N input-unreadable missing.md`, and a summary that starts with `S passed=false documents=1`.
- **Expect (negative):** the run does not exit 0, and `summary.passed` is not `true`, although the one file it read passed.
- **Trace:** `docs/contract/lint-report.md` ("summary.passed ... true only when the run is complete"), `docs/contract/policies.md` section 3.5.

### S15 -- Refuse a plugin search offline, with egress denied {#S15}

- **Do:** run `plugins search` under `"$DENY"`, once with `--offline` and once with `SLOPVAC_OFFLINE=1`, with the other source of offline mode unset. The wrapper takes the network down, so a regressed offline guard cannot reach the live plugin registry.

```sh
. "$JLIB"
cd "$JROOT/work/j01"
sv_run "flag" sv.out env -u SLOPVAC_OFFLINE "$DENY" "$SLOPVAC" --offline plugins search terms; "$VENV/bin/python" "$JREP" codes sv.out | head -1
sv_run "env" sv.out "$DENY" env SLOPVAC_OFFLINE=1 "$SLOPVAC" plugins search terms; "$VENV/bin/python" "$JREP" codes sv.out | head -1
```

- **Expect:** each run prints `<label> exit=2`, and the first code after it is `offline-network-needed`. The label `flag` or `env` names the source. An exit of 125 means the sandbox failed: the run records the step with the reason kind `environment` (RUN-TEMPLATE.md).
- **Expect (negative):** neither run exits 0 or prints a search result. Without the offline guard, the same command under `"$DENY"` ends with another code, so the step fails when the guard regresses.
- **Trace:** `docs/contract/policies.md` section 1.3 (a command that needs the network exits 2 with `offline-network-needed`, and `plugins search` opens no connection), `docs/contract/plugin-index.md` section 9.

### S16 -- Run doctor online, with egress denied {#S16}

- **Do:** ask `doctor` for its JSON report with every offline source and the update guard removed, under `"$DENY"`. The run is the online baseline: offline mode is off and the update check is enabled, and no run can reach live release metadata.

```sh
cd "$JROOT/work/j01"
rc=0; env -u SLOPVAC_OFFLINE -u SLOPVAC_NO_UPDATE_CHECK "$DENY" "$SLOPVAC" doctor --json > d.json || rc=$?; echo "exit=$rc"
"$VENV/bin/python" "$JREP" get d.json ok offline.effective offline.sources update.checks
```

- **Expect:** the status line reads `exit=0`, and the values are `true`, `false`, `[]` and `"enabled"`. An exit of 125 means the sandbox failed: the run records the step with the reason kind `environment` (RUN-TEMPLATE.md).
- **Expect (negative):** the run reports no source of offline mode and does not set `ok` to false because the network is down.
- **Trace:** `docs/contract/policies.md` section 1.3, `docs/contract/doctor.md` sections 2.1 and 2.2.

### S17 -- Accept the global flags on every command {#S17}

- **Do:** test each global flag in each position on its own, with a control for each. Part 1 reads `offline.sources` from `doctor` with `SLOPVAC_OFFLINE` unset, so an inherited offline mode cannot hide a dropped `--offline`. Part 2 counts the escape bytes of a failing lint with `CLICOLOR_FORCE=1`, which forces color unless a flag turns it off. Part 3 runs each local command that this journey does not lint with, once per flag and position. Every run is under `"$DENY"`.

```sh
. "$JLIB"
cd "$JROOT/work/j01"
esc=$(printf '\033')
echo "part 1"
d() { rc=0; env -u SLOPVAC_OFFLINE "$DENY" "$SLOPVAC" "$@" > d.json || rc=$?; echo "$*: exit=$rc $("$VENV/bin/python" "$JREP" get d.json offline.effective offline.sources | tr '\n' ' ')"; }
d doctor --json
d --offline doctor --json
d doctor --json --offline
echo "part 2"
k() { rc=0; env CLICOLOR_FORCE=1 "$SLOPVAC" "$@" > k.out || rc=$?; echo "$*: exit=$rc escapes=$(grep -c "$esc" k.out || true)"; }
k lint slop.md --format pretty
for f in "--color never" "--no-color"; do
  k $f lint slop.md --format pretty
  k lint slop.md --format pretty $f
done
echo "part 3"
for c in "rules" "explain core:orwell.unsupported-evaluative" "validate" "genre clean.md" "doctor" "setup --list"; do
  for f in "--offline" "--color never" "--no-color"; do
    sv_run "$c, $f first:" sv.out env -u SLOPVAC_OFFLINE "$DENY" "$SLOPVAC" $f $c
    sv_run "$c, $f last:" sv.out env -u SLOPVAC_OFFLINE "$DENY" "$SLOPVAC" $c $f
  done
done
```

- **Expect:** part 1 prints `doctor --json: exit=0 false []` for the control and `exit=0 true ["flag"]` for each position of `--offline`. Part 2 prints `exit=1` with an escape count above 0 for the first run, the control, and `exit=1 escapes=0` for `--color never` and `--no-color`, each first and last. Part 3 prints `exit=0` for each of the thirty-six runs. An exit of 125 means the sandbox failed: the run records the step with the reason kind `environment` (RUN-TEMPLATE.md).
- **Expect (negative):** the control of part 1 does not report `flag`, so a source that no flag set cannot satisfy the position checks. The control of part 2 has escape bytes, so a count of 0 proves that the flag removed them. No run exits 2 with the code `usage`, so no command refuses a global flag in either position.
- **Trace:** `slopvac --help` (`--offline`, `--color` and `--no-color` are global options), `docs/contract/policies.md` sections 1.3 and 2.1, `docs/reference/cli.md`.

### S18 -- Combine the flag, the variable and the config, with egress denied {#S18}

- **Do:** under `"$DENY"`, read the offline state from `doctor --json` in a project that sets `[network] offline = true`, and in a project that does not, with each of the three sources alone and with all three together. Run `plugins search` with each source alone.

```sh
. "$JLIB"
J="$JROOT/work/j01"; cd "$J"; rm -rf cfgp plain; mkdir cfgp plain
printf 'schema_version = 3\n\n[network]\noffline = true\n' > cfgp/slopvac.toml; printf 'schema_version = 3\n' > plain/slopvac.toml
src() { "$VENV/bin/python" -c 'import json,sys; d=json.load(open(sys.argv[1]))["offline"]; print(sys.argv[2], d["effective"], d["sources"])' d.json "$1"; }
cd "$J/plain"
rc=0; env -u SLOPVAC_OFFLINE "$DENY" "$SLOPVAC" doctor --json > d.json 2>/dev/null || rc=$?; echo "none exit=$rc"; src none
rc=0; env -u SLOPVAC_OFFLINE "$DENY" "$SLOPVAC" --offline doctor --json > d.json 2>/dev/null || rc=$?; echo "flag exit=$rc"; src flag
rc=0; env SLOPVAC_OFFLINE=1 "$DENY" "$SLOPVAC" doctor --json > d.json 2>/dev/null || rc=$?; echo "env exit=$rc"; src env
cd "$J/cfgp"
rc=0; env -u SLOPVAC_OFFLINE "$DENY" "$SLOPVAC" doctor --json > d.json 2>/dev/null || rc=$?; echo "config exit=$rc"; src config
rc=0; env SLOPVAC_OFFLINE=1 "$DENY" "$SLOPVAC" --offline doctor --json > d.json 2>/dev/null || rc=$?; echo "all exit=$rc"; src all
for where in plain cfgp; do
  cd "$J/$where"
  sv_run "search $where" sv.out env -u SLOPVAC_OFFLINE "$DENY" "$SLOPVAC" --offline plugins search terms; grep -o '^error\[[a-z0-9-]*\]' sv.out | head -1
done
```

- **Expect:** each `doctor` run exits 0. The lines are `none False []`, `flag True ['flag']`, `env True ['env']`, `config True ['config']` and `all True ['flag', 'env', 'config']`: each source that is set appears in the list, and no source that is not set does. Both `plugins search` runs exit 2 with `error[offline-network-needed]`, whichever source turned offline mode on.
- **Expect (negative):** no run reaches the network, because `"$DENY"` closes it, and no source turns offline mode off (S3).
- **Trace:** `docs/contract/policies.md` section 1.3 (the flag, `SLOPVAC_OFFLINE` and `[network] offline` each turn offline mode on; nothing turns it off), `docs/contract/doctor.md` section 2.2 (the sources list).

### S19 -- Compare colored and uncolored output of a refusal {#S19}

- **Do:** run a refusal with `--color always`, `--color never` and `--no-color`, and compare standard error byte for byte. Then run `lint --format pretty` with `--color always` and `--color never` and compare standard output.

```sh
. "$JLIB"
cd "$JROOT/work/j01"; rm -rf cl; mkdir cl; cd cl; printf 'schema_version = 3\n' > slopvac.toml
printf '# Notes\n\nWe leverage a robust parser.\n' > slop.md
ESC=$(printf '\033')
for c in always never; do rc=0; env -u SLOPVAC_OFFLINE "$DENY" "$SLOPVAC" --offline --color $c plugins search terms > o.$c 2> e.$c || rc=$?; echo "$c exit=$rc"; done
rc=0; env -u SLOPVAC_OFFLINE "$DENY" "$SLOPVAC" --offline --no-color plugins search terms > o.nc 2> e.nc || rc=$?; echo "no-color exit=$rc"
cmp e.always e.never && cmp e.never e.nc && echo "stderr identical"
grep -c "$ESC" e.always || true
rc=0; "$SLOPVAC" lint --format pretty --color always slop.md > p.always 2> pe.always || rc=$?; echo "pretty always exit=$rc"
rc=0; "$SLOPVAC" lint --format pretty --color never slop.md > p.never 2> pe.never || rc=$?; echo "pretty never exit=$rc"
grep -c "$ESC" p.always p.never || true
sed "s/$ESC\[[0-9;]*m//g" p.always | grep -o 'core:[a-z.-]*' > ids.always; grep -o 'core:[a-z.-]*' p.never > ids.never
cmp ids.always ids.never && wc -l < ids.never | tr -d ' '; echo "same findings"
```

- **Expect:** `always exit=2`, `never exit=2` and `no-color exit=2`, then `stderr identical` and the count `0`: the refusal text carries no color on standard error, whatever the flag says. `pretty always exit=1` and `pretty never exit=1`. The counts are `p.always:` a number above `0` and `p.never:0`, and the rule ids of the two outputs are the same list of `3` ids, then `same findings`. The color changes the layout of the `pretty` form and not the findings it reports.
- **Expect (negative):** `--color never` and `--no-color` put no escape byte in standard output or standard error.
- **Trace:** `docs/reference/cli.md` (`--color`, `--no-color`), `docs/contract/policies.md` sections 2.1 and 2.2. The documents name standard output and the terminal; that standard error carries no color for a refusal is an observation of the candidate that the step records (G8).

## Success criteria

- SC1: Steps S1 to S3 report `offline.effective` as `true` with a flag, with the environment and with the config, and `--online` exits 2 with `usage`.
- SC2: Steps S5 to S9 give 0 escape bytes for every run on a pipe or with `--color never`, `--no-color` or a non-empty `NO_COLOR`, and a count above 0 for each run that forces color.
- SC3: Step S10 gives 0 escape bytes for all ten machine formats.
- SC4: Steps S11 to S14 end with exit code 0 once for lint, 1 once and 2 for the five incomplete or invalid runs, and `summary.passed` is `true` only for the exit 0 run.
- SC5: Step S15 exits 2 with `offline-network-needed` for both sources of offline mode, and step S16 reports offline mode as off, both with egress denied.
- SC6: Step S17 reports `offline.sources` as `["flag"]` for `--offline` in each position and `[]` for the control. It gives 0 escape bytes for `--color never` and `--no-color` in each position against a control above 0, and exit 0 for all 36 command runs.
- SC7: Step S18 lists each offline source that is set and none that is not, for 5 of 5 combinations, and both `plugins search` runs exit 2. Step S19 gives 3 of 3 identical standard error outputs and a `pretty` output that reports the same 3 rule ids with and without color.

## Known gaps

- G1: No step observes network traffic outside `"$DENY"`. Steps S1 to S3 check the offline state that `doctor` reports, which stands in for "never use the network". Unconfirmed.
- G2: Resolved (R0J-001): the terminal steps use `lib/pty.sh`, so they run on macOS and on Linux with util-linux `script`.
- G3: `TERM=dumb` is covered for escape bytes only (S6). The ASCII table borders of policies section 2.1 are not checked. Unconfirmed.
- G4: The documents state no value for `SLOPVAC_OFFLINE` other than `1`, so no step checks `0`, `false` or an empty value as the only source. Unconfirmed.
- G5: Resolved: the refusal of `plugins search` offline, which the retired step S4 checked, runs as step S15 under `"$DENY"`. The id S4 stays retired and is not reused.
- G6: Resolved: the online baseline of `doctor` runs as step S16 under `"$DENY"`.
- G7: Steps S5 to S10 count escape bytes in human output. Color has no structured form, so the count is the observation. Unconfirmed.
- G8: `docs/contract/policies.md` section 2.1 names color on standard output. Whether standard error may carry color on a terminal is not stated, and S19 records that a refusal on a pipe carries none. Unconfirmed.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
- **Δ2** 2026-12-29 · S12, S19 · behavior-change
  `core:orwell.unsupported-evaluative` merged into `core:prose-inflation.slop-lexicon`, so the shared fixture gives 3 findings, not 4.
  Evidence: PR #1763, `docs/reference/rules.md` · by: rc.13 cut sweep (intent-gated)
