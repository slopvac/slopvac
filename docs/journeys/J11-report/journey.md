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
- P3: Steps S1 to S11 run in order in one project directory, `$JROOT/work/j11/p`. This block creates it, with a sample text that holds a secret token and a path in the user's home directory:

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

- P4: No step files an issue or opens a browser: S9, which would file with a trusted `gh`, is `blocked`. S10 runs `--open` against the stub opener of the recipe, and S11 runs `--gh --yes` and `--unattended` only to their refusals before `gh` starts, all under `"$DENY"`. The fields `BUG` and `FP` from P3 are set again by each step that uses them. P3 puts a stub `gh` first on `PATH`: it records its arguments in `$GH_RECORD` (P3 exports it as `$JROOT/gh.record`, and the stub stops when it is unset) and exits 97, so no `gh` command can reach GitHub. Every step that passes `--gh` first runs `test "$(command -v gh)" = "$JROOT/bin/gh"`, and the run stops when the check fails. `--gh` runs in no other form.

- P5: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 — Read the consent before it is set {#S1}

- **Do:** print the consent in a new environment, and look for the reporting record.

```sh
. "$JLIB"
cd "$JROOT/work/j11/p"
sv_run "" o.txt "$SLOPVAC" report consent show; grep -c -w 'unset' o.txt
test -e "$XDG_STATE_HOME/slopvac/reporting.json" && echo "RECORD EXISTS" || echo "no record"
```

- **Expect:** `exit=0`, and the output names the state `unset` (count `1`). The last line is `no record`.
- **Expect (negative):** `consent show` writes no record and asks nothing.
- **Trace:** `docs/reference/cli.md` (`slopvac report consent show`: print the recorded answer and when it was recorded), `docs/contract/policies.md` section 1.5 (line 135: the record `reporting.json` in the state directory).

### S2 — Record and read the consent {#S2}

- **Do:** turn the consent on and read it, then off and read it. Read the record file after each change.

```sh
. "$JLIB"
cd "$JROOT/work/j11/p"
REC="$XDG_STATE_HOME/slopvac/reporting.json"
rec() { "$VENV/bin/python" -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d["consent"], type(d["recorded"]).__name__, d["unattended"]); open("recorded","w").write(str(d["recorded"]))' "$REC"; }
sv_run "on" o.txt "$SLOPVAC" report consent on; rec
sv_run "show-on" o.txt "$SLOPVAC" report consent show; grep -c -w 'on' o.txt; grep -c -F "$(cat recorded)" o.txt
sv_run "off" o.txt "$SLOPVAC" report consent off; rec
sv_run "show-off" o.txt "$SLOPVAC" report consent show; grep -c -w 'off' o.txt; grep -c -F "$(cat recorded)" o.txt
test -e .slopvac && echo "PROJECT DIR CREATED" || echo "no .slopvac"
```

- **Expect:** each of the four runs exits 0. After `on` the record line is `on int []`, and `show-on` names the state `on` and the recorded time of the record (counts `1` and `1`). After `off` the record line is `off int []`, and `show-off` names `off` and the new recorded time (counts `1` and `1`). The last line is `no .slopvac`.
- **Expect (negative):** the consent is a per-user record in the state directory: no `.slopvac` directory appears in the project.
- **Trace:** `docs/reference/cli.md` (`slopvac report consent on`, `off` and `show`), `docs/contract/policies.md` section 1.5.

### S3 — Refuse the consent change in CI {#S3}

- **Do:** turn the consent on with the variable `CI` set, and off with `GITHUB_ACTIONS` set, then read the record.

```sh
. "$JLIB"
cd "$JROOT/work/j11/p"
REC="$XDG_STATE_HOME/slopvac/reporting.json"
before=$(shasum -a 256 "$REC")
sv_run "ci-on" o.txt env CI=1 "$SLOPVAC" report consent on; grep -o '^error\[[a-z0-9-]*\]' o.txt
sv_run "ci-off" o.txt env GITHUB_ACTIONS=true "$SLOPVAC" report consent off; grep -o '^error\[[a-z0-9-]*\]' o.txt
[ "$before" = "$(shasum -a 256 "$REC")" ] && echo "record unchanged"
"$VENV/bin/python" -c 'import json,sys; print(json.load(open(sys.argv[1]))["consent"])' "$REC"
test -e .slopvac && echo "PROJECT DIR CREATED" || echo "no .slopvac"
```

- **Expect:** `ci-on exit=2` and `ci-off exit=2`, each with `error[report-ci-refused]`. `record unchanged`, and the consent is still `off`, the answer that S2 recorded. The last line is `no .slopvac`.
- **Expect (negative):** a refused call changes no record.
- **Trace:** `docs/contract/policies.md` line 94 (in CI, `report consent on`, `report consent off` and `report --gh --unattended` exit 2 with `report-ci-refused` and leave the state directory untouched).

### S4 — Require the fields of each category {#S4}

- **Do:** install PyYAML into a scratch environment, read each of the eight issue forms as structured data, and list its required fields. Preview a report with every required field, then once for each required field with that field left out. The script gets the binary as an argument, because the launch recipe assigns `SLOPVAC` and does not export it.

```sh
. "$JLIB"
cd "$JROOT/work/j11/p"
REPO=${JLIB%/docs/journeys/lib/sv.sh}
uv venv --no-config --python 3.12 "$JROOT/formenv" > /dev/null 2>&1
uv pip install --no-config --no-cache --default-index https://pypi.org/simple \
  --only-binary :all: --python "$JROOT/formenv/bin/python" pyyaml > /dev/null 2>&1
"$JROOT/formenv/bin/python" - "$REPO/.github/ISSUE_TEMPLATE" "$SLOPVAC" <<'EOF'
import os, re, subprocess, sys
import yaml
forms, slopvac = sys.argv[1], sys.argv[2]
def fields(path):
    with open(path, encoding="utf-8") as handle:
        body = yaml.safe_load(handle)["body"]
    out = []
    for item in body:
        if item["type"] == "markdown":
            continue
        options = item.get("attributes", {}).get("options") or []
        required = bool(item.get("validations", {}).get("required")) or any(
            isinstance(o, dict) and o.get("required") for o in options
        )
        if required and item["id"] != "version":
            out.append({"type": item["type"], "id": item["id"], "first": options[0] if item["type"] == "dropdown" else None})
    return out
def run(cat, given):
    args = [slopvac, "report", cat, "--title", "t"]
    for f in given:
        value = {"dropdown": f["first"], "checkboxes": "true"}.get(f["type"], "x")
        args += ["--include-text", "sample.txt"] if f["id"] == "input" else ["--field", f"{f['id']}={value}"]
    p = subprocess.run(args, capture_output=True, text=True, check=False)
    code = re.match(r"error\[([a-z0-9-]+)\]", p.stderr + p.stdout)
    return p.returncode, code.group(1) if code else None
for cat in "bug false-positive missed-slop mis-tagged wrong-fix new-rule rule-improvement tool-improvement".split():
    req = fields(os.path.join(forms, cat + ".yml"))
    full = run(cat, req)
    drops = sorted({run(cat, [g for g in req if g is not f]) for f in req})
    print(cat, len(req) > 0, full, drops)
EOF
ls "$REPO/.github/ISSUE_TEMPLATE" | grep -c '\.yml$'
```

- **Expect:** eight lines, one per category, each of the form `<category> True (0, None) [(2, 'report-incomplete')]`: the preview with every required field exits 0, and each run that leaves out one required field exits 2 with `report-incomplete`. `version` is left out of the list, because slopvac fills it in, and the document text field `input` comes from `--include-text` only. The last count is `9`: the eight forms and `config.yml`. A `KeyError`, an `ImportError` or a missing line means the step failed.
- **Expect (negative):** an incomplete report prints no preview and posts nothing.
- **Trace:** `docs/contract/policies.md` line 116 (the field ids are the form ids; a missing required field exits 2 with `report-incomplete`; document text comes only from `--include-text`), `.github/ISSUE_TEMPLATE` (the forms, generated from `crates/slopvac/src/report/fields.rs`).

### S5 — Preview a report {#S5}

- **Do:** preview a bug report with all required fields. Compare its sections with the form and decode the prefilled URL. This step reuses the PyYAML environment of S4.

```sh
. "$JLIB"
cd "$JROOT/work/j11/p"
REPO=${JLIB%/docs/journeys/lib/sv.sh}
BUG="--field agent=pi --field model=test-model --field harness=manual --field latest=Yes --field duplicates=true --field environment=macOS --field command=lint --field what-happened=It_crashed --field expected=No_crash"
sv_run "" o.txt "$SLOPVAC" report bug --title "Crash on empty file" $BUG
"$JROOT/formenv/bin/python" - "$REPO/.github/ISSUE_TEMPLATE/bug.yml" "$("$SLOPVAC" --version | cut -d' ' -f2)" <<'EOF'
import re, sys, urllib.parse
import yaml
form = yaml.safe_load(open(sys.argv[1], encoding="utf-8"))
fields = [i for i in form["body"] if i["type"] != "markdown"]
labels = [i["attributes"]["label"] for i in fields]
given = {"agent", "model", "harness", "latest", "duplicates", "environment", "command", "what-happened", "expected"}
optional = [i["id"] for i in fields if i["id"] not in given | {"reporter", "version"}]
out = open("o.txt").read()
print(re.findall(r"^### (.*)$", out, re.M) == labels)
url = urllib.parse.urlsplit(re.search(r"https://\S+", out).group(0))
q = dict(urllib.parse.parse_qsl(url.query, keep_blank_values=True))
print(url.netloc, url.path, q["template"], q["title"], q["version"] == sys.argv[2], q["what-happened"], q["expected"])
print(sys.argv[2] in out, len(optional) > 0, [k for k in optional if k in q])
EOF
```

- **Expect:** `exit=0`. The first Python line is `True`: the preview holds one `###` section per field of `bug.yml`, in the form's order, with the form's labels. The URL line is `github.com /slopvac/slopvac/issues/new bug.yml [bug]: Crash on empty file True It_crashed No_crash`: the title carries the form's prefix `[bug]: `, and `version` is the binary version. The last line is `True True []`: the body names the binary version, the form has optional fields that the step did not give, and none of them is a parameter of the decoded URL.
- **Expect (negative):** the preview posts nothing and calls `gh` never. The step does not pin the text that fills an empty section of the body.
- **Trace:** `docs/reference/cli.md` (`slopvac report`), `docs/contract/policies.md` lines 121-122 (without `--gh` the command is offline-safe and prints a prefilled issue-form URL), `.github/ISSUE_TEMPLATE/bug.yml` (the title prefix, the sections and the labels).

### S6 — Scrub a document sample {#S6}

- **Do:** preview a false-positive report with a sample that holds a token and a home path. Decode the `input` parameter of the prefilled URL, and search the whole output for the raw values.

```sh
. "$JLIB"
cd "$JROOT/work/j11/p"
FP="--field agent=pi --field model=test-model --field harness=manual --field latest=Yes --field duplicates=true --field environment=macOS --field command=lint --field rule-id=core:x.y --field context=ctx --field finding=f --field why=because"
sv_run "" o.txt "$SLOPVAC" report false-positive --title "FP" $FP --include-text sample.txt
grep -c 'ghp_abcdefghij' o.txt || true
grep -c -F "$HOME" o.txt || true
"$VENV/bin/python" - <<'EOF'
import re, urllib.parse
out = open("o.txt").read()
url = re.search(r"https://\S+", out).group(0)
q = dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(url).query))
want = "Sample with token <token> and path <path>/secret/file.md"
print(q["rule-id"], q["input"].strip() == want, out.count(want))
EOF
```

- **Expect:** the run exits 0. The count of the raw token is `0` and the count of the home directory is `0`. The last line is `core:x.y True 1`: the decoded `input` parameter is the sample with the placeholders `<token>` and `<path>`, the form field `rule-id` carries the value that the step gave, and the preview body holds the scrubbed line once.
- **Expect (negative):** neither the token nor the home directory appears in the preview, in the prefilled URL or in a warning. The step pins no warning text and no warning count.
- **Trace:** `docs/reference/cli.md` (`slopvac report`: the preview removes paths, user and host names and secrets as far as it can tell, and warns about text that may still hold a credential; `--include-text`), `docs/contract/policies.md` line 117 (the scrub), `crates/slopvac/src/report/scrub.rs`.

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
sv_run "first" o.txt "$SLOPVAC" report bug --title "Crash" $BUG --body-file body.md --gh; first_rc=$sv_rc; tail -1 o.txt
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

- **Expect:** before the runs, `stub exit=97` and `stub-unset exit=` with a status other than 97: the stub appended `selftest` to `$GH_RECORD` under `$JROOT` and refused to run with the variable unset, and the step then removed the record. `first exit=0`, and the output ends with the command `gh issue create -R github.com/slopvac/slopvac --title '[bug]: Crash' --body-file body.md`, each word quoted for a POSIX shell. The old text is gone: the count of lines that start with `old` is `0`. The file starts with `### Reporter`, the first field of `bug.yml`. `second exit=0`, with a body that differs in one field, and the command ends with `--title '[bug]: Crash two' --body-file body.md`. The next line is `body differs from the first`, which prints only when both runs exited 0 and the bytes of the file changed. The count of `It_crashed` in the file is `0` and the count of `It_hung` is `1`. The count of files with `body` in their name is `2`: `body.md` and the copy `body1.md` of the step, so the replace leaves no temporary file. The last line is `gh not called`.
- **Expect (negative):** `--gh` without `--yes` runs no `gh` command and posts nothing: the stub records no call.
- **Trace:** `docs/reference/cli.md` (`slopvac report`: `--body-file` writes the previewed body to a file, and the write replaces the file in one step; `--gh` prints the exact `gh issue create` command for the body file), `docs/contract/policies.md` lines 118-119.

### S8 — Refuse invalid reports {#S8}

- **Do:** run reports with no title, a control character in the title, a document sample for a category that has none, a sample file that does not exist, an invalid option value, an unknown field, a body file that is a directory, the body file `-`, and `--gh` with no body file.

```sh
. "$JLIB"
cd "$JROOT/work/j11/p"
test "$(command -v gh)" = "$JROOT/bin/gh"
BUG="--field agent=pi --field model=test-model --field harness=manual --field latest=Yes --field duplicates=true --field environment=macOS --field command=lint --field what-happened=It_crashed --field expected=No_crash"
FP="--field agent=pi --field model=test-model --field harness=manual --field latest=Yes --field duplicates=true --field environment=macOS --field command=lint --field rule-id=core:x.y --field context=ctx --field finding=f --field why=because"
mkdir -p adir
code() { grep -o '^error\[[a-z0-9-]*\]' o.txt | head -1; }
sv_run "notitle" o.txt "$SLOPVAC" report bug $BUG; code
sv_run "control" o.txt "$SLOPVAC" report bug --title "bad$(printf '\001')title" $BUG; code
sv_run "nosample" o.txt "$SLOPVAC" report bug --title t $BUG --include-text sample.txt; code
sv_run "nofile" o.txt "$SLOPVAC" report false-positive --title t $FP --include-text nofile.txt; code
sv_run "badvalue" o.txt "$SLOPVAC" report bug --title t $BUG --field latest=Maybe; code
sv_run "unknown" o.txt "$SLOPVAC" report bug --title t $BUG --field nosuch=1; code
sv_run "dir" o.txt "$SLOPVAC" report bug --title t $BUG --body-file adir; code
sv_run "dash" o.txt "$SLOPVAC" report bug --title t $BUG --body-file - --gh; code
sv_run "nobody" o.txt "$SLOPVAC" report bug --title t $BUG --gh; code
sv_run "category" o.txt "$SLOPVAC" report nosuch --title t; code
test -e ./- && echo "DASH FILE WRITTEN" || echo "no dash file"
test -e "$GH_RECORD" && echo "GH CALLED" || echo "gh not called"
```

- **Expect:** each run exits 2. `notitle`, `nobody` and `category` print `error[usage]`. `control`, `nosample`, `badvalue` and `unknown` print `error[report-invalid]`: `bug` has no document text field, and `nosuch` is not a field of its form. `nofile` prints `error[report-sample-unreadable]`. `dir` and `dash` print `error[report-body-file]`: `gh` reads `-` as standard input (`docs/contract/policies.md` line 118). The next line is `no dash file`.
- **Expect (negative):** no refused call writes a body file, and the last line is `gh not called`: the stub `gh` ran none of the refused `--gh` calls.
- **Trace:** `docs/contract/policies.md` section 3.5 (the codes `report-invalid`, `report-sample-unreadable` and `report-body-file`), `docs/reference/cli.md` (`slopvac report`).

### S9 — File a report {#S9}

- **Do:** this step does not run. `report --gh --yes` with a trusted `gh` files a live issue.
- **Expect:** none. The step is `blocked` with triage `environment`: the campaign files no issue. The search for a duplicate and the calls of a trusted `gh` stay a Known gap (G1). S10 runs `--open` against the stub opener, and S11 runs the refusals of `--yes` and `--unattended` that stop before `gh`.
- **Trace:** `docs/reference/cli.md` (`--yes`, `--unattended`, `--open`), `docs/contract/policies.md` section 3.5 (`report-consent-missing`, `report-rate-limited`, `report-private-data`).

### S10 — Open the prefilled form {#S10}

- **Do:** preview a bug report with `--open` in offline mode, then with `SLOPVAC_OFFLINE` and the update guard unset, under `"$DENY"`. Read the record of the stub opener after each run.

```sh
. "$JLIB"
cd "$JROOT/work/j11/p"
BUG="--field agent=pi --field model=test-model --field harness=manual --field latest=Yes --field duplicates=true --field environment=macOS --field command=lint --field what-happened=It_crashed --field expected=No_crash"
rm -f "$OPEN_RECORD"
sv_run "offline" o.txt "$DENY" "$SLOPVAC" report bug --title "Open me" $BUG --open
test -e "$OPEN_RECORD" && echo "OPENED OFFLINE" || echo "not opened"
sv_run "online" o.txt env -u SLOPVAC_OFFLINE -u SLOPVAC_NO_UPDATE_CHECK "$DENY" "$SLOPVAC" report bug --title "Open me" $BUG --open
wc -l < "$OPEN_RECORD" | tr -d ' '
[ "$(cat "$OPEN_RECORD")" = "$(grep -o 'https://[^ ]*' o.txt | head -1)" ] && echo "opened the printed URL"
rm -f "$OPEN_RECORD"
```

- **Expect:** `offline exit=0` and `not opened`: offline mode prints the URL and opens nothing. `online exit=0`, the record holds `1` line, and `opened the printed URL`. An exit of 125 means the sandbox failed, and the step is `blocked` with triage `environment`.
- **Expect (negative):** `--open` posts nothing and starts no browser: the opener on `PATH` is the stub of the recipe.
- **Trace:** `docs/contract/policies.md` line 121 (`--open` starts the browser, except in offline mode or while the configuration does not resolve; then the URL is only printed), `crates/slopvac/src/report/mod.rs:466-470`.

### S11 — Refuse to file before gh runs {#S11}

- **Do:** with the consent off from S2, run `--gh --yes` offline and online, and `--gh --unattended`, each under `"$DENY"` and each with `PATH` set to the stub directory alone. The stub `gh` of P3 sits in `$JROOT/bin`, which is under a directory that other users can write. The launch keeps the host `PATH`, so a real `gh` on the host could be found after the stub; the isolated `PATH` leaves no other directory to search. `"$DENY"` runs first with the host `PATH`, and `env` sets the isolated one for the binary alone.

```sh
. "$JLIB"
cd "$JROOT/work/j11/p"
test "$(command -v gh)" = "$JROOT/bin/gh"
ISO="$JROOT/bin"
test "$(env PATH="$ISO" /bin/sh -c 'printf %s "$PATH"')" = "$ISO"
test "$(env PATH="$ISO" /bin/sh -c 'command -v gh')" = "$ISO/gh"
BUG="--field agent=pi --field model=test-model --field harness=manual --field latest=Yes --field duplicates=true --field environment=macOS --field command=lint --field what-happened=It_crashed --field expected=No_crash"
code() { grep -o '^error\[[a-z0-9-]*\]' o.txt | head -1; }
rm -f "$GH_RECORD"
sv_run "yes offline" o.txt "$DENY" env PATH="$ISO" "$SLOPVAC" report bug --title t $BUG --body-file y.md --gh --yes; code
sv_run "yes online" o.txt env -u SLOPVAC_OFFLINE -u SLOPVAC_NO_UPDATE_CHECK "$DENY" env PATH="$ISO" "$SLOPVAC" report bug --title t $BUG --body-file y.md --gh --yes; code
sv_run "unattended" o.txt "$DENY" env PATH="$ISO" "$SLOPVAC" report bug --title t $BUG --body-file y.md --gh --unattended; code
test -e "$GH_RECORD" && echo "GH CALLED" || echo "gh not called"
```

- **Expect:** `yes offline exit=2` with `error[offline-network-needed]`. `yes online exit=2` with `error[report-gh-missing]`: slopvac runs only a `gh` from a trusted directory of `PATH`, skips the stub, and finds no other `gh` on the isolated `PATH`. `unattended exit=2` with `error[report-consent-missing]`, because the consent is off. The last line is `gh not called`.
- **Expect (negative):** no run starts `gh`, files an issue or changes the consent record.
- **Trace:** `docs/contract/policies.md` line 120 (`--gh --yes` looks up `gh` in trusted directories of `PATH` only, the rule of threat model N6; with none, `report-gh-missing`), line 73 (`offline-network-needed`), `crates/slopvac/src/report/unattended.rs:63-84`.

## Success criteria

- SC1: S2 records the answer on and then off: 2 of 2 `consent show` runs print the answer that was recorded, and S3 changes 0 of 2 records in CI.
- SC2: S4 gives 8 of 8 categories whose missing fields equal the required fields of their issue form.
- SC3: S6 leaves 0 raw tokens and 0 raw home paths in the preview.
- SC4: S5 to S11 post nothing: the stub `gh` records no call (`$JROOT/gh.record` does not exist), and the stub opener records exactly 1 URL, from the online run of S10.
- SC5: S7 leaves `body.md` and the copy `body1.md` and no other file with `body` in its name, and S8 leaves 0 files from its refused calls.

## Known gaps

- G1: `report --gh --yes` with a trusted `gh` is never run (S9). S11 covers `offline-network-needed`, `report-gh-missing` and `report-consent-missing`. The other consent gates of `--unattended` (`report-project-off`, `report-do-not-track`, `report-rate-limited`, `report-private-data`), the search for a duplicate (`report-duplicate`, `report-search-failed`) and the checks of a trusted `gh` (`report-gh-not-logged-in`, `report-gh-failed`) need a filing path. Unconfirmed.
- G2: The scrub is best effort. S6 covers one token and one home path. Other secret forms, host names and user names are not covered. Unconfirmed.
- G3: The prefilled form URL is checked by its host, path, template, title, version and two fields (S5). Its length limits are open. Unconfirmed.
- G4: `report` with a broken config (`docs/contract/config.md`: a config fact is marked as unavailable) is not covered. Unconfirmed.
- G5: A damaged record (`report-state-failed`) is not covered. Unconfirmed.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
