---
id: J11
title: Report a slopvac problem
version: 1
status: draft
last_reviewed: 2026-12-13
actors: [cli-user, agent]
surfaces: [report]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/reference/cli.md, docs/contract/policies.md, .github/ISSUE_TEMPLATE, CHANGELOG.md]
---

## Goal

A user or an agent previews an issue report for a slopvac problem and records whether agents may report problems. Done means the preview holds the fields of the issue form for its category, private text in a sample is replaced before it shows, nothing is posted, the body file holds the previewed body, and `report consent show` prints the recorded answer.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$VENV` and `$SLOPVAC` from that recipe.
- P2: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh` in the checkout under test. The steps source it. It defines `sv_run LABEL OUT CMD...`, which runs `CMD` with standard output and standard error in the file `OUT`, prints `LABEL exit=N` (`exit=N` for an empty label) and never stops the `set -e` session. A step filters `OUT` after it, so a pipe never hides the exit status of the CLI. The issue forms are the files under `.github/ISSUE_TEMPLATE` in the same checkout, and the steps find them from `JLIB`.
- P3: Steps S1 to S9 run in order in one project directory, `$JROOT/work/j11/p`. This block creates it, with a sample text that holds a secret token and a path in the user's home directory:

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
J="$JROOT/work/j11"; rm -rf "$J"; mkdir -p "$J/p"; cd "$J/p"; git init -q
printf 'schema_version = 3\n' > slopvac.toml
printf 'Sample with token ghp_abcdefghijklmnopqrstuvwxyz0123456789AB and path %s/secret/file.md\n' "$HOME" > sample.txt
BUG="--field agent=pi --field model=test-model --field harness=manual --field latest=Yes --field duplicates=true --field environment=macOS --field command=lint --field what-happened=It_crashed --field expected=No_crash"
FP="--field agent=pi --field model=test-model --field harness=manual --field latest=Yes --field duplicates=true --field environment=macOS --field command=lint --field rule-id=core:x.y --field context=ctx --field finding=f --field why=because"
export GH_RECORD="$JROOT/gh.record"
cat > "$JROOT/bin/gh" <<'EOF'
#!/bin/sh
: "${GH_RECORD:?}"
printf '%s\n' "$*" >> "$GH_RECORD"
exit 97
EOF
chmod +x "$JROOT/bin/gh"
```

- P4: No step files an issue or opens a browser: `report --gh --yes`, `--open` and `--unattended` are `blocked` (S9). The fields `BUG` and `FP` from P3 are set again by each step that uses them. P3 puts a stub `gh` first on `PATH`: it records its arguments in `$GH_RECORD` (P3 exports it as `$JROOT/gh.record`, and the stub stops when it is unset) and exits 97, so no `gh` command can reach GitHub. Every step that passes `--gh` first runs `test "$(command -v gh)" = "$JROOT/bin/gh"`, and the run stops when the check fails. `--gh` runs in no other form.

- P5: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 — Read the consent before it is set {#S1}

- **Do:** print the consent in a new environment, and look for the reporting record.

```sh
. "$JLIB"
cd "$JROOT/work/j11/p"
sv_run "" o.txt "$SLOPVAC" report consent show; cat o.txt
test -e "$XDG_STATE_HOME/slopvac/reporting.json" && echo "RECORD EXISTS" || echo "no record"
```

- **Expect:** the run exits 0 and prints `Issue reporting consent: unset.` The last line is `no record`.
- **Expect (negative):** `consent show` writes no record and asks nothing.
- **Trace:** `docs/reference/cli.md` (`slopvac report consent show`: print the recorded answer and when it was recorded), `docs/contract/policies.md` section 1.5 (the record in the state directory).

### S2 — Record and read the consent {#S2}

- **Do:** turn the consent on and read it, then off and read it. Read the record file.

```sh
. "$JLIB"
cd "$JROOT/work/j11/p"
sv_run "on" o.txt "$SLOPVAC" report consent on; cat o.txt
sv_run "show-on" o.txt "$SLOPVAC" report consent show; cat o.txt
"$VENV/bin/python" -c 'import json,os; d=json.load(open(os.environ["XDG_STATE_HOME"]+"/slopvac/reporting.json")); print(d["consent"], type(d["recorded"]).__name__, d["unattended"])'
sv_run "off" o.txt "$SLOPVAC" report consent off; cat o.txt
sv_run "show-off" o.txt "$SLOPVAC" report consent show; cat o.txt
"$VENV/bin/python" -c 'import json,os; d=json.load(open(os.environ["XDG_STATE_HOME"]+"/slopvac/reporting.json")); print(d["consent"])'
test -e .slopvac && echo "PROJECT DIR CREATED" || echo "no .slopvac"
```

- **Expect:** each of the four runs exits 0. `on` prints `Issue reporting consent is now on.`, and `show-on` prints `Issue reporting consent: on, recorded at` followed by a time. The first Python line is `on int []`. `off` prints `Issue reporting consent is now off.`, `show-off` prints `Issue reporting consent: off, recorded at` and a time, and the next line is `off`. The last line is `no .slopvac`.
- **Expect (negative):** the consent is a per-user record in the state directory: no `.slopvac` directory appears in the project.
- **Trace:** `docs/reference/cli.md` (`slopvac report consent on`, `off` and `show`), `docs/contract/policies.md` section 1.5.

### S3 — Refuse the consent change in CI {#S3}

- **Do:** turn the consent on with the variable `CI` set, then read it.

```sh
. "$JLIB"
cd "$JROOT/work/j11/p"
sv_run "ci-on" o.txt env CI=1 "$SLOPVAC" report consent on; head -1 o.txt
sv_run "ci-off" o.txt env GITHUB_ACTIONS=true "$SLOPVAC" report consent off; head -1 o.txt
sv_run "show" o.txt "$SLOPVAC" report consent show; cat o.txt | cut -c1-28
test -e .slopvac && echo "PROJECT DIR CREATED" || echo "no .slopvac"
```

- **Expect:** `ci-on exit=2` and `ci-off exit=2`, each with `error[report-ci-refused]`. `show exit=0` and the line still starts with `Issue reporting consent: off`, the answer that S2 recorded.
- **Expect (negative):** a refused call changes no record.
- **Trace:** `docs/contract/policies.md` section 3.5 (`report-ci-refused`: `report consent on` or `off` ran in CI).

### S4 — Ask for the fields of each category {#S4}

- **Do:** run each of the eight categories with a title and no fields. Compare the missing fields with the required fields of the issue form of the category.

```sh
. "$JLIB"
cd "$JROOT/work/j11/p"
REPO=${JLIB%/docs/journeys/lib/sv.sh}
for c in bug false-positive missed-slop mis-tagged wrong-fix new-rule rule-improvement tool-improvement; do
  sv_run "$c" o.txt "$SLOPVAC" report "$c" --title t
  sed -n 's/^error\[report-incomplete\]: required fields are missing: \(.*\)\. Pass each.*/\1/p' o.txt | tr -d ' ' | tr ',' '\n' | sort > got.ids
  awk '/^ *id: /{id=$2} /required: true/{print id}' "$REPO/.github/ISSUE_TEMPLATE/$c.yml" | grep -v '^version$' | sort > want.ids
  [ "$sv_rc" = 2 ] && cmp got.ids want.ids > /dev/null && echo "$c: required fields match the form" || echo "$c: FIELDS DIFFER"
done
ls "$REPO/.github/ISSUE_TEMPLATE" | grep -c '\.yml$'
```

- **Expect:** each category prints `<category> exit=2` and `<category>: required fields match the form`, which prints only when the run exited 2 and the lists are equal: the error `report-incomplete` lists the required fields of the form, except `version`, which slopvac fills in. The last count is `9`: the eight forms and `config.yml`.
- **Expect (negative):** an incomplete report prints no preview and posts nothing.
- **Trace:** `docs/reference/cli.md` (`slopvac report`: `<CATEGORY>` picks the issue form; `--field` is a form field), `.github/ISSUE_TEMPLATE` (the forms).

### S5 — Preview a report {#S5}

- **Do:** preview a bug report with all required fields.

```sh
. "$JLIB"
cd "$JROOT/work/j11/p"
BUG="--field agent=pi --field model=test-model --field harness=manual --field latest=Yes --field duplicates=true --field environment=macOS --field command=lint --field what-happened=It_crashed --field expected=No_crash"
sv_run "" o.txt "$SLOPVAC" report bug --title "Crash on empty file" $BUG; cat o.txt
```

- **Expect:** the run exits 0 and prints, in order, `Target: slopvac/slopvac`, `Title: [bug]: Crash on empty file`, the sections `### Reporter`, `### Agent`, `### Model`, `### Harness and version`, `### slopvac version` with `3.0.0-rc.N`, `### Reproduces on the latest release`, `### Duplicate search`, `### Environment`, `### Command`, `### What happened`, `### Expected behavior`, `### Output` and `### Configuration`, the values that were given, and `_No response_` for the two optional sections. The last lines say `Nothing was posted`, give a `Prefilled issue form:` URL on `github.com/slopvac/slopvac/issues/new` with `template=bug.yml`, and name the labels `bug, needs-triage`.
- **Expect (negative):** the preview posts nothing and calls `gh` never.
- **Trace:** `docs/reference/cli.md` (`slopvac report`), `.github/ISSUE_TEMPLATE/bug.yml` (the title prefix `[bug]:`, the sections and the labels).

### S6 — Scrub a document sample {#S6}

- **Do:** preview a false-positive report with a sample that holds a token and a home path. Search the preview for the raw values.

```sh
. "$JLIB"
cd "$JROOT/work/j11/p"
FP="--field agent=pi --field model=test-model --field harness=manual --field latest=Yes --field duplicates=true --field environment=macOS --field command=lint --field rule-id=core:x.y --field context=ctx --field finding=f --field why=because"
sv_run "" o.txt "$SLOPVAC" report false-positive --title "FP" $FP --include-text sample.txt; grep -E '^(Title|warning)' o.txt
grep -c 'ghp_abcdefghij' o.txt || true
grep -c "$HOME" o.txt || true
grep -c 'Sample with token <token> and path <path>/secret/file.md' o.txt
```

- **Expect:** the run exits 0. The title line is `Title: [false positive]: FP`. One warning names a possible credential in the field `input` and one names a possible private path in the same field. Each asks the user to review the text before posting. The count of the raw token is `0`, the count of the home directory is `0`, and the count of the scrubbed sample line is `1`.
- **Expect (negative):** neither the token nor the home directory appears in the preview, in the prefilled URL or in the warning.
- **Trace:** `docs/reference/cli.md` (`slopvac report`: the preview removes paths, user and host names and secrets as far as it can tell, and warns about text that may still hold a credential; `--include-text`).

### S7 — Write the body file and print the command {#S7}

- **Do:** preview a bug report with `--body-file` and `--gh`. Replace the file by a second preview. Compare the file with the preview.

```sh
. "$JLIB"
cd "$JROOT/work/j11/p"
test "$(command -v gh)" = "$JROOT/bin/gh"
case "$GH_RECORD" in "$JROOT"/*) ;; *) exit 1 ;; esac
rm -f "$GH_RECORD"
sv_run "stub" o.txt gh selftest
test "$sv_rc" = 97
test "$(cat "$GH_RECORD")" = "selftest"
sv_run "stub-unset" o.txt env -u GH_RECORD gh selftest
test "$sv_rc" != 97
rm -f "$GH_RECORD"
BUG="--field agent=pi --field model=test-model --field harness=manual --field latest=Yes --field duplicates=true --field environment=macOS --field command=lint --field what-happened=It_crashed --field expected=No_crash"
BUG2="--field agent=pi --field model=test-model --field harness=manual --field latest=Yes --field duplicates=true --field environment=macOS --field command=lint --field what-happened=It_hung --field expected=No_crash"
printf 'old\n' > body.md
sv_run "first" o.txt "$SLOPVAC" report bug --title "Crash" $BUG --body-file body.md --gh; first_rc=$sv_rc; tail -3 o.txt
grep -c '^old' body.md || true
head -3 body.md
cp body.md body1.md
sv_run "second" o2.txt "$SLOPVAC" report bug --title "Crash two" $BUG2 --body-file body.md --gh; second_rc=$sv_rc; tail -1 o2.txt
if [ "$first_rc" = 0 ] && [ "$second_rc" = 0 ] && ! cmp -s body.md body1.md; then echo "body differs from the first"; else echo "BODY NOT REPLACED OR A RUN FAILED"; fi
grep -c 'It_crashed' body.md || true
grep -c 'It_hung' body.md
ls -A | grep -c 'body' || true
test -e "$GH_RECORD" && echo "GH CALLED" || echo "gh not called"
```

- **Expect:** before the runs, `stub exit=97` and `stub-unset exit=` with a status other than 97: the stub appended `selftest` to `$GH_RECORD` under `$JROOT` and refused to run with the variable unset, and the step then removed the record. `first exit=0`. The output ends with `Wrote the body to the file you named.`, the line `GitHub CLI command:` and the command `gh issue create -R github.com/slopvac/slopvac --title '[bug]: Crash' --body-file body.md`. The old text is gone: the count of lines that start with `old` is `0`. The file starts with `### Reporter`. `second exit=0`, with a body that differs in one field, and the command ends with `--title '[bug]: Crash two' --body-file body.md`. The next line is `body differs from the first`, which prints only when both runs exited 0 and the bytes of the file changed. The count of `It_crashed` in the file is `0` and the count of `It_hung` is `1`. The count of files with `body` in their name is `2`: `body.md` and the copy `body1.md` of the step, so the replace leaves no temporary file. The last line is `gh not called`.
- **Expect (negative):** `--gh` without `--yes` runs no `gh` command and posts nothing: the stub records no call.
- **Trace:** `docs/reference/cli.md` (`slopvac report`: `--body-file` writes the previewed body to a file, and the write replaces the file in one step; `--gh` prints the exact `gh issue create` command for the body file).

### S8 — Refuse invalid reports {#S8}

- **Do:** run reports with no title, a control character in the title, a document sample for a category that has none, a sample file that does not exist, an invalid option value, an unknown field, a body file that is a directory, and `--gh` with no body file.

```sh
. "$JLIB"
cd "$JROOT/work/j11/p"
test "$(command -v gh)" = "$JROOT/bin/gh"
BUG="--field agent=pi --field model=test-model --field harness=manual --field latest=Yes --field duplicates=true --field environment=macOS --field command=lint --field what-happened=It_crashed --field expected=No_crash"
FP="--field agent=pi --field model=test-model --field harness=manual --field latest=Yes --field duplicates=true --field environment=macOS --field command=lint --field rule-id=core:x.y --field context=ctx --field finding=f --field why=because"
mkdir -p adir
sv_run "notitle" o.txt "$SLOPVAC" report bug $BUG; head -1 o.txt
sv_run "control" o.txt "$SLOPVAC" report bug --title "bad$(printf '\001')title" $BUG; head -1 o.txt
sv_run "nosample" o.txt "$SLOPVAC" report bug --title t $BUG --include-text sample.txt; head -1 o.txt
sv_run "nofile" o.txt "$SLOPVAC" report false-positive --title t $FP --include-text nofile.txt; head -1 o.txt
sv_run "badvalue" o.txt "$SLOPVAC" report bug --title t $BUG --field latest=Maybe; head -1 o.txt
sv_run "unknown" o.txt "$SLOPVAC" report bug --title t $BUG --field nosuch=1; head -1 o.txt
sv_run "dir" o.txt "$SLOPVAC" report bug --title t $BUG --body-file adir; grep '^error' o.txt
sv_run "nobody" o.txt "$SLOPVAC" report bug --title t $BUG --gh; head -1 o.txt
sv_run "category" o.txt "$SLOPVAC" report nosuch --title t; head -1 o.txt
test -e "$GH_RECORD" && echo "GH CALLED" || echo "gh not called"
```

- **Expect:** each run exits 2. `notitle`, `nobody` and `category` print `error[usage]`. `control` and `badvalue` print `error[report-invalid]`, and `nosample` prints `error[report-invalid]` with the text that the category has no document text field. `unknown` prints `error[report-invalid]` and lists the fields of the form. `nofile` prints `error[report-sample-unreadable]`. `dir` prints `error[report-body-file]`.
- **Expect (negative):** no refused call writes a body file, and the last line is `gh not called`: the stub `gh` ran none of the refused `--gh` calls.
- **Trace:** `docs/contract/policies.md` section 3.5 (the codes `report-invalid`, `report-sample-unreadable` and `report-body-file`), `docs/reference/cli.md` (`slopvac report`).

### S9 — File and open a report {#S9}

- **Do:** this step does not run. `report --gh --yes` files a live issue, `report --open` opens a browser and `report --unattended --gh` files without a preview.
- **Expect:** none. The step is `blocked` with triage `environment`: the campaign files no issue and opens no browser. The offline refusal of `--gh --yes` and the consent gates of `--unattended` stay a Known gap (G1), because their only protection is the candidate's own guard.
- **Trace:** `docs/reference/cli.md` (`--yes`, `--unattended`, `--open`), `docs/contract/policies.md` section 3.5 (`report-consent-missing`, `report-rate-limited`, `report-private-data`).

## Success criteria

- SC1: S2 records the answer on and then off: 2 of 2 `consent show` runs print the answer that was recorded, and S3 changes 0 of 2 records in CI.
- SC2: S4 gives 8 of 8 categories whose missing fields equal the required fields of their issue form.
- SC3: S6 leaves 0 raw tokens and 0 raw home paths in the preview.
- SC4: S5 to S8 post nothing: the stub `gh` records no call (`$JROOT/gh.record` does not exist), and the open record of the stub opener holds 0 lines.
- SC5: S7 leaves `body.md` and the copy `body1.md` and no other file with `body` in its name, and S8 leaves 0 files from its refused calls.

## Known gaps

- G1: `report --gh --yes`, `--open` and `--unattended` are never run (S9). The refusal of `--yes` in offline mode, the consent gates (`report-consent-missing`, `report-project-off`, `report-do-not-track`, `report-rate-limited`, `report-private-data`), the search for a duplicate (`report-duplicate`, `report-search-failed`) and the checks of `gh` (`report-gh-missing`, `report-gh-not-logged-in`, `report-gh-failed`) need a filing path. Unconfirmed.
- G2: The scrub is best effort. S6 covers one token and one home path. Other secret forms, host names and user names are not covered. Unconfirmed.
- G3: The prefilled form URL is checked by its target and template only. Its encoding of each field and its length limits are open. Unconfirmed.
- G4: `report` with a broken config (`docs/contract/config.md`: a config fact is marked as unavailable) is not covered. Unconfirmed.
- G5: A damaged record (`report-state-failed`) is not covered. Unconfirmed.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
