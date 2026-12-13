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
- P2: The host is macOS, so the BSD `script` command gives a pseudo-terminal for the steps that need a terminal on standard output. The fixtures come from this block:

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
J="$JROOT/work/j01"; mkdir -p "$J"; cd "$J"
printf '# Notes\n\nThe parser reads one file and prints a count.\n' > clean.md
printf '# Notes\n\nWe leverage a robust parser.\n' > slop.md
printf 'schema_version = 3\n\n[network]\noffline = true\n' > offline.toml
printf 'profile = "normal"\n' > legacy.toml
```

## Steps

### S1 — Turn offline mode on with a flag {#S1}

- **Do:** ask `doctor` for its JSON report with `--offline`, with `SLOPVAC_OFFLINE` unset. Then lint the clean file with the flag.

```sh
cd "$JROOT/work/j01"
env -u SLOPVAC_OFFLINE "$SLOPVAC" doctor --json | "$VENV/bin/python" -c 'import json,sys; d=json.load(sys.stdin)["offline"]; print("baseline", d["effective"], d["sources"])'
env -u SLOPVAC_OFFLINE "$SLOPVAC" --offline doctor --json | "$VENV/bin/python" -c 'import json,sys; d=json.load(sys.stdin)["offline"]; print("flag", d["effective"], d["sources"])'
rc=0; env -u SLOPVAC_OFFLINE "$SLOPVAC" lint --offline clean.md || rc=$?; echo "exit=$rc"
```

- **Expect:** the baseline line is `baseline False []`. The flag line is `flag True ['flag']`. The lint run prints `clean.md: PASS` and `exit=0`, so the flag works before and after the subcommand name.
- **Expect (negative):** the baseline run does not list `env` or `config` as a source.
- **Trace:** `docs/contract/policies.md` section 1.3, `docs/contract/doctor.md` section 2.2.

### S2 — Turn offline mode on with SLOPVAC_OFFLINE {#S2}

- **Do:** ask `doctor` for its JSON report with `SLOPVAC_OFFLINE=1` and no flag.

```sh
cd "$JROOT/work/j01"
env SLOPVAC_OFFLINE=1 "$SLOPVAC" doctor --json | "$VENV/bin/python" -c 'import json,sys; d=json.load(sys.stdin)["offline"]; print("env", d["effective"], d["sources"])'
env SLOPVAC_OFFLINE=1 "$SLOPVAC" doctor | grep -E '^(offline|update checks)'
```

- **Expect:** the JSON line is `env True ['env']`. The text report has the lines `update checks: off (offline)` and `offline: on (env)`.
- **Expect (negative):** the sources list holds no `flag`, because the run passed no flag.
- **Trace:** `docs/contract/policies.md` section 1.3, `docs/contract/doctor.md` sections 2.1 and 2.2.

### S3 — Keep offline mode sticky {#S3}

- **Do:** turn offline mode on in a config with `[network] offline = true`. Then try to turn it off with the environment. Then look for a flag that turns it off.

```sh
cd "$JROOT/work/j01"
env -u SLOPVAC_OFFLINE "$SLOPVAC" doctor --config offline.toml --json | "$VENV/bin/python" -c 'import json,sys; d=json.load(sys.stdin)["offline"]; print("config", d["effective"], d["sources"])'
env SLOPVAC_OFFLINE=0 "$SLOPVAC" doctor --config offline.toml --json | "$VENV/bin/python" -c 'import json,sys; d=json.load(sys.stdin)["offline"]; print("config+env0", d["effective"], d["sources"])'
rc=0; "$SLOPVAC" --online doctor > rc.out 2>&1 || rc=$?; cat rc.out | head -2; echo "exit=$rc"
```

- **Expect:** the first line is `config True ['config']`. The second line has `True` as its first value, and `config` is in the list, so the environment cannot undo the config. The third command prints an `error[usage]` line for `--online` and `exit=2`, because no flag turns offline mode off.
- **Expect (negative):** no output reports offline mode as off for a run that has the config setting.
- **Trace:** `docs/contract/policies.md` section 1.3 ("Offline is sticky"), `docs/contract/config.md` section 1.2.

### S4 — Refuse a command that needs the network {#S4}

- **Do:** run a plugin search in offline mode, once through the flag and once through the environment.

```sh
cd "$JROOT/work/j01"
rc=0; env -u SLOPVAC_OFFLINE "$SLOPVAC" --offline plugins search spelling 2>&1 || rc=$?; echo "exit(flag)=$rc"
rc=0; env SLOPVAC_OFFLINE=1 "$SLOPVAC" plugins search spelling 2>&1 || rc=$?; echo "exit(env)=$rc"
```

- **Expect:** each run prints `error[offline-network-needed]: offline: plugins search needs the network` and exits 2.
- **Expect (negative):** neither run prints a search result, and neither run waits on a connection.
- **Trace:** `docs/contract/policies.md` section 1.3.

### S5 — Choose color with --color on a pipe {#S5}

- **Do:** run a failing lint with `--format pretty` and each `--color` value, counting the output lines that hold an escape byte. Then run it with `--color always` and no format.

```sh
cd "$JROOT/work/j01"
esc=$(printf '\033')
for w in always never auto; do printf '%s: ' "$w"; "$SLOPVAC" lint slop.md --format pretty --color "$w" | grep -c "$esc" || true; done
printf 'no format, --color always: '; "$SLOPVAC" lint slop.md --color always | grep -c "$esc" || true
"$SLOPVAC" lint slop.md --color always | head -1
rc=0; "$SLOPVAC" lint slop.md --color sometimes > rc.out 2>&1 || rc=$?; cat rc.out | head -1; echo "exit=$rc"
```

- **Expect:** the `always` line ends with a number above 0, and the `never` and `auto` lines end with `0`, because standard output is a pipe. With `--color always` and no format, the count is `0` and the first line starts with `slop.md:` followed by a line and column, which is the `text` format. `--color sometimes` prints an `error[usage]` line and `exit=2`.
- **Expect (negative):** `--color always` does not switch the default format from `text` to `pretty` on a pipe.
- **Trace:** `docs/contract/policies.md` section 2.1 and section 2.2 (format choice).

### S6 — Color on a terminal by default {#S6}

- **Do:** run the failing lint under a pseudo-terminal, with `TERM` set, with and without `--color never`.

```sh
cd "$JROOT/work/j01"
esc=$(printf '\033')
printf 'terminal default: '; TERM=xterm-256color script -q /dev/null "$SLOPVAC" lint slop.md </dev/null | grep -c "$esc" || true
printf 'terminal --color auto: '; TERM=xterm-256color script -q /dev/null "$SLOPVAC" lint slop.md --color auto </dev/null | grep -c "$esc" || true
printf 'terminal --color never: '; TERM=xterm-256color script -q /dev/null "$SLOPVAC" lint slop.md --color never </dev/null | grep -c "$esc" || true
printf 'terminal TERM=dumb: '; TERM=dumb script -q /dev/null "$SLOPVAC" lint slop.md </dev/null | grep -c "$esc" || true
```

- **Expect:** the first two counts are above 0. The third and fourth counts are `0`.
- **Expect (negative):** `--color never` leaves no escape byte even on a terminal.
- **Trace:** `docs/contract/policies.md` section 2.1, rule 4 (stdout is a terminal and `TERM` is not `dumb`).

### S7 — Turn color off with --no-color {#S7}

- **Do:** compare `--no-color` with `--color never`, on a pipe and on a terminal. Then give both flags.

```sh
cd "$JROOT/work/j01"
esc=$(printf '\033')
"$SLOPVAC" lint slop.md --format pretty --no-color > nc.txt || true; "$SLOPVAC" lint slop.md --format pretty --color never > cn.txt || true; cmp nc.txt cn.txt && echo "same bytes"
printf 'terminal --no-color: '; TERM=xterm-256color script -q /dev/null "$SLOPVAC" lint slop.md --no-color </dev/null | grep -c "$esc" || true
printf 'both flags: '; "$SLOPVAC" lint slop.md --format pretty --color always --no-color | grep -c "$esc" || true
```

- **Expect:** `same bytes` prints, the terminal count is `0`, and the both-flags count is `0`.
- **Expect (negative):** `--no-color` does not change the findings, the score or the exit code.
- **Trace:** `docs/contract/policies.md` section 2.1 (`--no-color` stays as an alias for `--color never`), `docs/reference/cli.md`.

### S8 — Honor NO_COLOR {#S8}

- **Do:** set `NO_COLOR` on a terminal, set it to an empty value, and set it together with `--color always`.

```sh
cd "$JROOT/work/j01"
esc=$(printf '\033')
printf 'NO_COLOR=1 on a terminal: '; env NO_COLOR=1 TERM=xterm-256color script -q /dev/null "$SLOPVAC" lint slop.md </dev/null | grep -c "$esc" || true
printf 'NO_COLOR empty on a terminal: '; env NO_COLOR= TERM=xterm-256color script -q /dev/null "$SLOPVAC" lint slop.md </dev/null | grep -c "$esc" || true
printf 'NO_COLOR=1 with --color always: '; env NO_COLOR=1 "$SLOPVAC" lint slop.md --format pretty --color always | grep -c "$esc" || true
```

- **Expect:** the first count is `0`. The second count is above 0, because only a non-empty `NO_COLOR` counts. The third count is above 0, because `--color` wins over the variable.
- **Expect (negative):** `NO_COLOR=1` does not remove the findings or change the exit code.
- **Trace:** `docs/contract/policies.md` section 2.1, rules 1 and 2.

### S9 — Force color with CLICOLOR_FORCE and FORCE_COLOR {#S9}

- **Do:** force color on a pipe with each variable. Then set `NO_COLOR` beside `FORCE_COLOR`, and `--color never` beside `CLICOLOR_FORCE`.

```sh
cd "$JROOT/work/j01"
esc=$(printf '\033')
printf 'CLICOLOR_FORCE=1: '; env CLICOLOR_FORCE=1 "$SLOPVAC" lint slop.md --format pretty | grep -c "$esc" || true
printf 'FORCE_COLOR=1: '; env FORCE_COLOR=1 "$SLOPVAC" lint slop.md --format pretty | grep -c "$esc" || true
printf 'FORCE_COLOR=1 NO_COLOR=1: '; env FORCE_COLOR=1 NO_COLOR=1 "$SLOPVAC" lint slop.md --format pretty | grep -c "$esc" || true
printf 'CLICOLOR_FORCE=1 --color never: '; env CLICOLOR_FORCE=1 "$SLOPVAC" lint slop.md --format pretty --color never | grep -c "$esc" || true
```

- **Expect:** the first two counts are above 0. The last two counts are `0`, because `NO_COLOR` ranks above `FORCE_COLOR` and `--color` ranks above both.
- **Expect (negative):** forcing color on a pipe does not change the default format.
- **Trace:** `docs/contract/policies.md` section 2.1, rules 1 to 3.

### S10 — Keep machine formats free of escape bytes {#S10}

- **Do:** write the report in every format except `pretty` and `full`, with `--color always` and `CLICOLOR_FORCE=1`, and count the escape bytes.

```sh
cd "$JROOT/work/j01"
for f in text json github sarif rdjsonl codeclimate junit checkstyle markdown html; do printf '%s: ' "$f"; env CLICOLOR_FORCE=1 "$SLOPVAC" lint slop.md --format "$f" --color always | LC_ALL=C grep -c "$(printf '\033')" || true; done
```

- **Expect:** each of the ten lines ends with `0`.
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
cd "$JROOT/work/j01"
rc=0; "$SLOPVAC" lint missing.md > rc.out 2>&1 || rc=$?; cat rc.out | head -1; echo "missing file exit=$rc"
rc=0; "$SLOPVAC" lint clean.md --no-such-flag > rc.out 2>&1 || rc=$?; cat rc.out | head -1; echo "unknown flag exit=$rc"
rc=0; "$SLOPVAC" lint clean.md --json --github > rc.out 2>&1 || rc=$?; cat rc.out | head -1; echo "two shorthands exit=$rc"
rc=0; "$SLOPVAC" lint clean.md --config legacy.toml > rc.out 2>&1 || rc=$?; cat rc.out | head -1; echo "legacy config exit=$rc"
```

- **Expect:** each line before an `exit=` marker starts with `error[`: `error[input-unreadable]` for the missing file, `error[usage]` for the unknown flag and for the two shorthands, and `error[config-legacy-version]` for the legacy config. Each exit marker reads `exit=2`.
- **Expect (negative):** none of the four runs exits 1.
- **Trace:** `slopvac --help` ("2 the run was incomplete or the invocation was invalid"), `docs/contract/config.md` section 5, `docs/contract/policies.md` section 2.2 (a second shorthand is a usage error).

### S14 — Let an incomplete run outrank a pass {#S14}

- **Do:** lint the clean file together with a file that does not exist.

```sh
cd "$JROOT/work/j01"
rc=0; "$SLOPVAC" lint clean.md missing.md || rc=$?; echo "exit=$rc"
```

- **Expect:** the output reports `clean.md: PASS`, prints `error[input-unreadable]` for `missing.md`, and ends with `exit=2`.
- **Expect (negative):** the run does not exit 0, although the one file it read passed.
- **Trace:** `docs/contract/lint-report.md` ("summary.passed ... true only when the run is complete").

## Success criteria

- SC1: Steps S1 to S4 show `True` for offline mode with a flag, with the environment and with the config, and `False` with none of them. `--online` exits 2, and the network command exits 2 with `offline-network-needed` in the offline cases.
- SC2: Steps S5 to S9 give 0 escape bytes for every run on a pipe or with `--color never`, `--no-color` or a non-empty `NO_COLOR`, and a count above 0 for each run that forces color.
- SC3: Step S10 gives 0 escape bytes for all ten machine formats.
- SC4: Steps S11 to S14 end with exit code 0 once, 1 once and 2 for the five incomplete or invalid runs, and no step ends with another code.

## Known gaps

- G1: No step observes network traffic. Steps S1 to S4 check the offline state that `doctor` reports and the refusal of one command, which stands in for "never use the network". Unconfirmed.
- G2: The steps run on macOS only, because they use the BSD `script` command. Unconfirmed: the maintainer has not said whether the campaign needs a Linux pass.
- G3: `TERM=dumb` is covered for escape bytes only (S6). The ASCII table borders of policies section 2.1 are not checked. Unconfirmed.
- G4: The documents state no value for `SLOPVAC_OFFLINE` other than `1`, so no step checks `0`, `false` or an empty value as the only source. Unconfirmed.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
