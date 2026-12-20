---
id: J01
title: Global flags and exit codes
version: 1
status: draft
last_reviewed: 2026-12-13
actors: [cli-user]
surfaces: [cli-global, exit-codes]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/contract/policies.md#13-offline-mode-and-opt-outs, docs/contract/policies.md#21-plain-and-no-color-output, docs/reference/cli.md]
---

## Goal

A user runs any slopvac command with the global flags and the environment variables that every command reads. Done means each flag and variable changes color and network use as `slopvac --help` states. Each run ends with the documented exit code: 0 pass, 1 a gate failed, 2 the run was incomplete or the invocation was invalid.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$VENV` and `$SLOPVAC` from that recipe.
- P2: The host is macOS, or Linux with util-linux `script` (BusyBox `script` rejects `-e`). The steps that need a terminal on standard output run through `lib/pty.sh` (`sh "$SV_PTY" CMD...`), which picks the BSD or util-linux form of `script` and keeps the exit status of `CMD` when it exits normally (BSD `script` reports a signal-killed child as 1). The fixtures come from this block:

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
J="$JROOT/work/j01"; mkdir -p "$J"; cd "$J"
printf '# Notes\n\nThe parser reads one file and prints a count.\n' > clean.md
printf '# Notes\n\nWe leverage a robust parser.\n' > slop.md
printf 'schema_version = 3\n\n[network]\noffline = true\n' > offline.toml
printf 'profile = "normal"\n' > legacy.toml
```

- P3: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh` in the checkout under test. The steps source it. It defines `SV_PTY`, the path of `lib/pty.sh`, and `sv_run LABEL OUT CMD...`, which runs `CMD` with standard output and standard error in the file `OUT`, prints `LABEL exit=N` (`exit=N` for an empty label) and never stops the `set -e` session. A step filters `OUT` after it, so a pipe never hides the exit status of the CLI.

- P4: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 — Turn offline mode on with a flag {#S1}

- **Do:** ask `doctor` for its JSON report with `--offline`, with `SLOPVAC_OFFLINE` unset. Then lint the clean file with the flag. Both calls keep two guards: the flag and `SLOPVAC_NO_UPDATE_CHECK=1`.

```sh
. "$JLIB"
cd "$JROOT/work/j01"
sv_run "" sv.out env -u SLOPVAC_OFFLINE "$SLOPVAC" --offline doctor --json; cat sv.out | "$VENV/bin/python" -c 'import json,sys; d=json.load(sys.stdin)["offline"]; print("flag", d["effective"], d["sources"])'
rc=0; env -u SLOPVAC_OFFLINE "$SLOPVAC" lint --offline clean.md || rc=$?; echo "exit=$rc"
```

- **Expect:** the helper line before the JSON line reads `exit=0`. The flag line is `flag True ['flag']`. The lint run prints `clean.md: PASS` and `exit=0`, so the flag works before and after the subcommand name.
- **Expect (negative):** the flag run does not list `env` or `config` as a source.
- **Trace:** `docs/contract/policies.md` section 1.3, `docs/contract/doctor.md` section 2.2.

### S2 — Turn offline mode on with SLOPVAC_OFFLINE {#S2}

- **Do:** ask `doctor` for its JSON report with `SLOPVAC_OFFLINE=1` and no flag.

```sh
. "$JLIB"
cd "$JROOT/work/j01"
sv_run "" sv.out env SLOPVAC_OFFLINE=1 "$SLOPVAC" doctor --json; cat sv.out | "$VENV/bin/python" -c 'import json,sys; d=json.load(sys.stdin)["offline"]; print("env", d["effective"], d["sources"])'
sv_run "" sv.out env SLOPVAC_OFFLINE=1 "$SLOPVAC" doctor; cat sv.out | grep -E '^(offline|update checks)'
```

- **Expect:** both helper lines read `exit=0`. The JSON line is `env True ['env']`. The text report has the lines `update checks: off (offline)` and `offline: on (env)`.
- **Expect (negative):** the sources list holds no `flag`, because the run passed no flag.
- **Trace:** `docs/contract/policies.md` section 1.3, `docs/contract/doctor.md` sections 2.1 and 2.2.

### S3 — Keep offline mode sticky {#S3}

- **Do:** turn offline mode on in a config with `[network] offline = true`. Then try to turn it off with the environment. Then look for a flag that turns it off.

```sh
. "$JLIB"
cd "$JROOT/work/j01"
sv_run "" sv.out env -u SLOPVAC_OFFLINE "$SLOPVAC" doctor --config offline.toml --json; cat sv.out | "$VENV/bin/python" -c 'import json,sys; d=json.load(sys.stdin)["offline"]; print("config", d["effective"], d["sources"])'
sv_run "" sv.out env SLOPVAC_OFFLINE=0 "$SLOPVAC" doctor --config offline.toml --json; cat sv.out | "$VENV/bin/python" -c 'import json,sys; d=json.load(sys.stdin)["offline"]; print("config+env0", d["effective"], d["sources"])'
sv_run "" rc.out "$SLOPVAC" --online doctor; cat rc.out | head -2
```

- **Expect:** the first two helper lines read `exit=0`. The first JSON line is `config True ['config']`. The second has `True` as its first value, and `config` is in the list, so the environment cannot undo the config. The third command prints `exit=2` and an `error[usage]` line for `--online`, because no flag turns offline mode off.
- **Expect (negative):** no output reports offline mode as off for a run that has the config setting.
- **Trace:** `docs/contract/policies.md` section 1.3 ("Offline is sticky"), `docs/contract/config.md` section 1.2.

### S5 — Choose color with --color on a pipe {#S5}

- **Do:** run a failing lint with `--format pretty` and each `--color` value, counting the output lines that hold an escape byte. Then run it with `--color always` and no format.

```sh
. "$JLIB"
cd "$JROOT/work/j01"
esc=$(printf '\033')
for w in always never auto; do sv_run "$w:" sv.out "$SLOPVAC" lint slop.md --format pretty --color "$w"; grep -c "$esc" sv.out || true; done
sv_run "no format, --color always:" sv.out "$SLOPVAC" lint slop.md --color always; cat sv.out | grep -c "$esc" || true
sv_run "" sv.out "$SLOPVAC" lint slop.md --color always; cat sv.out | head -1
sv_run "" rc.out "$SLOPVAC" lint slop.md --color sometimes; cat rc.out | head -1
```

- **Expect:** each of the three `--color` lines reads `exit=1`, because the file fails its gate, and the count line that follows is above 0 for `always` and `0` for `never` and `auto`, because standard output is a pipe. With `--color always` and no format, the status is `exit=1`, the count is `0`, and the first output line starts with `slop.md:` followed by a line and column, which is the `text` format. `--color sometimes` prints `exit=2` and an `error[usage]` line.
- **Expect (negative):** `--color always` does not switch the default format from `text` to `pretty` on a pipe.
- **Trace:** `docs/contract/policies.md` section 2.1 and section 2.2 (format choice).

### S6 — Color on a terminal by default {#S6}

- **Do:** run the failing lint under a pseudo-terminal, with `TERM` set, with and without `--color never`.

```sh
. "$JLIB"
cd "$JROOT/work/j01"
esc=$(printf '\033')
sv_run "terminal default:" sv.out env TERM=xterm-256color sh "$SV_PTY" "$SLOPVAC" lint slop.md </dev/null; cat sv.out | grep -c "$esc" || true
sv_run "terminal --color auto:" sv.out env TERM=xterm-256color sh "$SV_PTY" "$SLOPVAC" lint slop.md --color auto </dev/null; cat sv.out | grep -c "$esc" || true
sv_run "terminal --color never:" sv.out env TERM=xterm-256color sh "$SV_PTY" "$SLOPVAC" lint slop.md --color never </dev/null; cat sv.out | grep -c "$esc" || true
sv_run "terminal TERM=dumb:" sv.out env TERM=dumb sh "$SV_PTY" "$SLOPVAC" lint slop.md </dev/null; cat sv.out | grep -c "$esc" || true
```

- **Expect:** each of the four runs prints `exit=1`. The count after the first two is above 0. The count after the third and the fourth is `0`.
- **Expect (negative):** `--color never` leaves no escape byte even on a terminal.
- **Trace:** `docs/contract/policies.md` section 2.1, rule 4 (stdout is a terminal and `TERM` is not `dumb`).

### S7 — Turn color off with --no-color {#S7}

- **Do:** compare `--no-color` with `--color never`, on a pipe and on a terminal. Then give both flags.

```sh
. "$JLIB"
cd "$JROOT/work/j01"
esc=$(printf '\033')
sv_run "--no-color" nc.txt "$SLOPVAC" lint slop.md --format pretty --no-color
sv_run "--color never" cn.txt "$SLOPVAC" lint slop.md --format pretty --color never
cmp nc.txt cn.txt && echo "same bytes"
sv_run "terminal --no-color:" sv.out env TERM=xterm-256color sh "$SV_PTY" "$SLOPVAC" lint slop.md --no-color </dev/null; cat sv.out | grep -c "$esc" || true
sv_run "both flags:" sv.out "$SLOPVAC" lint slop.md --format pretty --color always --no-color; cat sv.out | grep -c "$esc" || true
```

- **Expect:** `--no-color exit=1` and `--color never exit=1` print, and then `same bytes`. The terminal run and the both-flags run print `exit=1` and a count of `0`.
- **Expect (negative):** `--no-color` does not change the findings, the score or the exit code.
- **Trace:** `docs/contract/policies.md` section 2.1 (`--no-color` stays as an alias for `--color never`), `docs/reference/cli.md`.

### S8 — Honor NO_COLOR {#S8}

- **Do:** set `NO_COLOR` on a terminal, set it to an empty value, and set it together with `--color always`.

```sh
. "$JLIB"
cd "$JROOT/work/j01"
esc=$(printf '\033')
sv_run "NO_COLOR=1 on a terminal:" sv.out env NO_COLOR=1 TERM=xterm-256color sh "$SV_PTY" "$SLOPVAC" lint slop.md </dev/null; cat sv.out | grep -c "$esc" || true
sv_run "NO_COLOR empty on a terminal:" sv.out env NO_COLOR= TERM=xterm-256color sh "$SV_PTY" "$SLOPVAC" lint slop.md </dev/null; cat sv.out | grep -c "$esc" || true
sv_run "NO_COLOR=1 with --color always:" sv.out env NO_COLOR=1 "$SLOPVAC" lint slop.md --format pretty --color always; cat sv.out | grep -c "$esc" || true
```

- **Expect:** each run prints `exit=1`. The count after the first is `0`. The count after the second is above 0, because only a non-empty `NO_COLOR` counts. The count after the third is above 0, because `--color` wins over the variable.
- **Expect (negative):** `NO_COLOR=1` does not remove the findings or change the exit code.
- **Trace:** `docs/contract/policies.md` section 2.1, rules 1 and 2.

### S9 — Force color with CLICOLOR_FORCE and FORCE_COLOR {#S9}

- **Do:** force color on a pipe with each variable. Then set `NO_COLOR` beside `FORCE_COLOR`, and `--color never` beside `CLICOLOR_FORCE`.

```sh
. "$JLIB"
cd "$JROOT/work/j01"
esc=$(printf '\033')
sv_run "CLICOLOR_FORCE=1:" sv.out env CLICOLOR_FORCE=1 "$SLOPVAC" lint slop.md --format pretty; cat sv.out | grep -c "$esc" || true
sv_run "FORCE_COLOR=1:" sv.out env FORCE_COLOR=1 "$SLOPVAC" lint slop.md --format pretty; cat sv.out | grep -c "$esc" || true
sv_run "FORCE_COLOR=1 NO_COLOR=1:" sv.out env FORCE_COLOR=1 NO_COLOR=1 "$SLOPVAC" lint slop.md --format pretty; cat sv.out | grep -c "$esc" || true
sv_run "CLICOLOR_FORCE=1 --color never:" sv.out env CLICOLOR_FORCE=1 "$SLOPVAC" lint slop.md --format pretty --color never; cat sv.out | grep -c "$esc" || true
```

- **Expect:** each run prints `exit=1`. The counts after the first two are above 0. The counts after the last two are `0`, because `NO_COLOR` ranks above `FORCE_COLOR` and `--color` ranks above both.
- **Expect (negative):** forcing color on a pipe does not change the default format.
- **Trace:** `docs/contract/policies.md` section 2.1, rules 1 to 3.

### S10 — Keep machine formats free of escape bytes {#S10}

- **Do:** write the report in every format except `pretty` and `full`, with `--color always` and `CLICOLOR_FORCE=1`, and count the escape bytes.

```sh
. "$JLIB"
cd "$JROOT/work/j01"
for f in text json github sarif rdjsonl codeclimate junit checkstyle markdown html; do sv_run "$f:" sv.out env CLICOLOR_FORCE=1 "$SLOPVAC" lint slop.md --format "$f" --color always; LC_ALL=C grep -c "$(printf '\033')" sv.out || true; done
```

- **Expect:** each of the ten formats prints `exit=1`, and the count line that follows ends with `0`.
- **Expect (negative):** no format other than `pretty` and `full` carries a terminal escape sequence, whatever the color setting.
- **Trace:** `docs/contract/policies.md` section 2.1 ("Color styles only the `pretty` and `full` formats").

### S11 — Exit 0 on a pass {#S11}

- **Do:** lint the clean file, print the help and print the version.

```sh
cd "$JROOT/work/j01"
rc=0; "$SLOPVAC" lint clean.md || rc=$?; echo "exit=$rc"
rc=0; "$SLOPVAC" --help > /dev/null || rc=$?; echo "help exit=$rc"
rc=0; "$SLOPVAC" --version || rc=$?; echo "version exit=$rc"
```

- **Expect:** the lint run prints `clean.md: PASS score 100.0` and `exit=0`. The help run prints `help exit=0`. The version run prints `slopvac 3.0.0-rc.` followed by the candidate's number, and `version exit=0`.
- **Expect (negative):** the passing run prints no `error[` line.
- **Trace:** `slopvac --help` ("Exit codes: 0 pass"), `docs/contract/lint-report.md` ("0 passes").

### S12 — Exit 1 when a gate fails {#S12}

- **Do:** lint the file with the vendor-speak and the unsupported claim.

```sh
cd "$JROOT/work/j01"
rc=0; "$SLOPVAC" lint slop.md || rc=$?; echo "exit=$rc"
```

- **Expect:** the run lists findings for `core:prose-inflation.slop-lexicon` and `core:orwell.unsupported-evaluative`, prints `slop.md: FAIL`, a gate line that names the error limit, and `exit=1`.
- **Expect (negative):** the run prints no `error[` line, because a failed gate is not an incomplete run.
- **Trace:** `slopvac --help` ("1 a gate failed"), `docs/contract/lint-report.md`.

### S13 — Exit 2 for an incomplete run or an invalid call {#S13}

- **Do:** lint a file that does not exist, pass an unknown flag, pass two format shorthands, and lint with a config that has no `schema_version`.

```sh
. "$JLIB"
cd "$JROOT/work/j01"
sv_run "missing file" rc.out "$SLOPVAC" lint missing.md; cat rc.out | head -1
sv_run "unknown flag" rc.out "$SLOPVAC" lint clean.md --no-such-flag; cat rc.out | head -1
sv_run "two shorthands" rc.out "$SLOPVAC" lint clean.md --json --github; cat rc.out | head -1
sv_run "legacy config" rc.out "$SLOPVAC" lint clean.md --config legacy.toml; cat rc.out | head -1
```

- **Expect:** each run prints its `<label> exit=2` line, and the first output line after it starts with `error[`: `error[input-unreadable]` for the missing file, `error[usage]` for the unknown flag and for the two shorthands, and `error[config-legacy-version]` for the legacy config.
- **Expect (negative):** none of the four runs exits 1.
- **Trace:** `slopvac --help` ("2 the run was incomplete or the invocation was invalid"), `docs/contract/config.md` section 5, `docs/contract/policies.md` section 2.2 (a second shorthand is a usage error).

### S14 — Let an incomplete run outrank a pass {#S14}

- **Do:** lint the clean file together with a file that does not exist.

```sh
cd "$JROOT/work/j01"
rc=0; "$SLOPVAC" lint clean.md missing.md || rc=$?; echo "exit=$rc"
```

- **Expect:** the output reports `clean.md: PASS`, names the code `input-unreadable` for `missing.md`, and ends with `exit=2`. The step asserts the code and the exit status only: the documents say that the code is a document-level `unchecked` entry that makes the run exit 2 (`docs/contract/policies.md`, section 3.5), and they give no output prefix for it.
- **Expect (negative):** the run does not exit 0, although the one file it read passed.
- **Trace:** `docs/contract/lint-report.md` ("summary.passed ... true only when the run is complete").

### S15 — Refuse a plugin search offline, with egress denied {#S15}

- **Do:** run `plugins search` under `"$DENY"`, once with `--offline` and once with `SLOPVAC_OFFLINE=1`, with the other source of offline mode unset. The wrapper takes the network down, so a regressed offline guard cannot reach the live plugin registry.

```sh
. "$JLIB"
cd "$JROOT/work/j01"
sv_run "flag" sv.out env -u SLOPVAC_OFFLINE "$DENY" "$SLOPVAC" --offline plugins search terms; head -1 sv.out
sv_run "env" sv.out "$DENY" env SLOPVAC_OFFLINE=1 "$SLOPVAC" plugins search terms; head -1 sv.out
```

- **Expect:** each run prints `<label> exit=2`, and the first output line after it is `error[offline-network-needed]: offline: plugins search needs the network`. The label `flag` or `env` names the source. An exit of 125 means the sandbox failed, and the step is `blocked` with triage `environment`.
- **Expect (negative):** neither run exits 0 or prints a search result. Without the offline guard, the same command under `"$DENY"` ends with another code, so the step fails when the guard regresses.
- **Trace:** `docs/contract/policies.md` section 1.3 (a command that needs the network exits 2 with `offline-network-needed`, and `plugins search` opens no connection), `docs/contract/plugin-index.md` section 9.

### S16 — Run doctor online, with egress denied {#S16}

- **Do:** ask `doctor` for its JSON report with every offline source and the update guard removed, under `"$DENY"`. This is the online baseline: offline mode is off and the update check is enabled, and no run can reach live release metadata.

```sh
. "$JLIB"
cd "$JROOT/work/j01"
sv_run "" sv.out env -u SLOPVAC_OFFLINE -u SLOPVAC_NO_UPDATE_CHECK "$DENY" "$SLOPVAC" doctor --json; cat sv.out | "$VENV/bin/python" -c 'import json,sys; d=json.load(sys.stdin); print("baseline", d["offline"]["effective"], d["offline"]["sources"], d["update"]["checks"])'
```

- **Expect:** the helper line reads `exit=0`, and the report line is `baseline False [] enabled`.
- **Expect (negative):** the run reports no source of offline mode and does not set `ok` to false because the network is down.
- **Trace:** `docs/contract/policies.md` section 1.3, `docs/contract/doctor.md` sections 2.1 and 2.2.

## Success criteria

- SC1: Steps S1 to S3 show `True` for offline mode with a flag, with the environment and with the config. `--online` exits 2.
- SC2: Steps S5 to S9 give 0 escape bytes for every run on a pipe or with `--color never`, `--no-color` or a non-empty `NO_COLOR`, and a count above 0 for each run that forces color.
- SC3: Step S10 gives 0 escape bytes for all ten machine formats.
- SC4: Steps S11 to S14 end with exit code 0 once, 1 once and 2 for the five incomplete or invalid runs, and no step ends with another code.
- SC5: Step S15 exits 2 with `offline-network-needed` for both sources of offline mode, and step S16 reports offline mode as off, both with egress denied.

## Known gaps

- G1: No step observes network traffic. Steps S1 to S3 check the offline state that `doctor` reports, which stands in for "never use the network". Unconfirmed.
- G2: Resolved (R0J-001): the terminal steps use `lib/pty.sh`, so they run on macOS and on Linux with util-linux `script`.
- G3: `TERM=dumb` is covered for escape bytes only (S6). The ASCII table borders of policies section 2.1 are not checked. Unconfirmed.
- G4: The documents state no value for `SLOPVAC_OFFLINE` other than `1`, so no step checks `0`, `false` or an empty value as the only source. Unconfirmed.
- G5: Resolved: the refusal of `plugins search` offline, which the retired step S4 checked, runs as step S15 under `"$DENY"`. The id S4 stays retired and is not reused.
- G6: Resolved: the online baseline of `doctor` runs as step S16 under `"$DENY"`. It asserts `baseline False [] enabled`, the expectation that S1 dropped.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
