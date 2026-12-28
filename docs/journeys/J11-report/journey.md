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

A user or an agent previews an issue report for a slopvac problem and records whether agents may report problems. Done means the preview holds the fields of the issue form for its category, and private text in a sample is replaced before it shows. Nothing is posted, the body file holds the previewed body, and `report consent show` prints the recorded answer.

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

- P4: Only S9 files an issue, with the real `gh` and the approval of the maintainers. No other step files an issue or opens a browser. S12 to S14 run a fixture `gh` that they write themselves. S10 runs `--open` against the stub opener of the recipe, and S11 runs `--gh --yes` and `--unattended` only to their refusals before `gh` starts, all under `"$DENY"`. The fields `BUG` and `FP` from P3 are set again by each step that uses them. P3 puts a stub `gh` first on `PATH`: it records its arguments in `$GH_RECORD` (P3 exports it as `$JROOT/gh.record`, and the stub stops when it is unset) and exits 97, so no `gh` command can reach GitHub. Every step that passes `--gh` first runs `test "$(command -v gh)" = "$JROOT/bin/gh"`, and the run stops when the check fails. `--gh` runs in no other form.

- P5: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 -- Read the consent before it is set {#S1}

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

### S2 -- Record and read the consent {#S2}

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

### S3 -- Refuse the consent change in CI {#S3}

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

### S4 -- Require the fields of each category {#S4}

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

### S5 -- Preview a report {#S5}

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

- **Expect:** `exit=0`. The first Python line is `True`: the preview holds one `###` section per field of `bug.yml`, in the form's order, with the form's labels. The URL line is `github.com /slopvac/slopvac/issues/new bug.yml [bug]: Crash on empty file True It_crashed No_crash`: the title carries the form's prefix `[bug]:` followed by a space, and `version` is the binary version. The last line is `True True []`: the body names the binary version, the form has optional fields that the step did not give, and none of them is a parameter of the decoded URL.
- **Expect (negative):** the preview posts nothing and calls `gh` never. The step does not pin the text that fills an empty section of the body.
- **Trace:** `docs/reference/cli.md` (`slopvac report`), `docs/contract/policies.md` lines 121-122 (without `--gh` the command is offline-safe and prints a prefilled issue-form URL), `.github/ISSUE_TEMPLATE/bug.yml` (the title prefix, the sections and the labels).

### S6 -- Scrub a document sample {#S6}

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

- **Expect:** the run exits 0. The count of the raw token is `0` and the count of the home directory is `0`. The last line is `core:x.y True 1`. The decoded `input` parameter is the sample with the placeholders `<token>` and `<path>`, and the form field `rule-id` carries the value that the step gave. The preview body holds the scrubbed line once.
- **Expect (negative):** neither the token nor the home directory appears in the preview, in the prefilled URL or in a warning. The step pins no warning text and no warning count.
- **Trace:** `docs/reference/cli.md` (`slopvac report`: the preview removes paths, user and host names and secrets as far as it can tell, and warns about text that may still hold a credential; `--include-text`), `docs/contract/policies.md` line 117 (the scrub), `crates/slopvac/src/report/scrub.rs`.

### S7 -- Write the body file and print the command {#S7}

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

- **Expect:** before the runs, `stub exit=97` and `stub-unset exit=` with a status other than 97. The stub appended `selftest` to `$GH_RECORD` under `$JROOT` and refused to run with the variable unset, and the step then removed the record. `first exit=0`, and the output ends with the command `gh issue create -R github.com/slopvac/slopvac --title '[bug]: Crash' --body-file body.md`, each word quoted for a POSIX shell. The old text is gone: the count of lines that start with `old` is `0`. The file starts with `### Reporter`, the first field of `bug.yml`. `second exit=0`, with a body that differs in one field, and the command ends with `--title '[bug]: Crash two' --body-file body.md`. The next line is `body differs from the first`, which prints only when both runs exited 0 and the bytes of the file changed. The count of `It_crashed` in the file is `0` and the count of `It_hung` is `1`. The count of files with `body` in their name is `2`: `body.md` and the copy `body1.md` of the step, so the replace leaves no temporary file. The last line is `gh not called`.
- **Expect (negative):** `--gh` without `--yes` runs no `gh` command and posts nothing: the stub records no call.
- **Trace:** `docs/reference/cli.md` (`slopvac report`: `--body-file` writes the previewed body to a file, and the write replaces the file in one step; `--gh` prints the exact `gh issue create` command for the body file), `docs/contract/policies.md` lines 118-119.

### S8 -- Refuse invalid reports {#S8}

- **Do:** run reports with no title, a control character in the title, a document sample for a category that has none, and a sample file that does not exist. Also run reports with an invalid option value, an unknown field, a body file that is a directory, the body file `-`, and `--gh` with no body file.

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

### S9 -- File a report to a live repository {#S9}

- **Do:** this step does not run in a forecast run. `report --gh --yes` with the real `gh` and a logged-in account files an issue in `slopvac/slopvac`, and a validation run files no live issue. S12 and S13 run the same command against a recording `gh` fixture.
- **Needs:** the real `gh`, logged in, and the approval of the maintainers for one live issue per release. A run without them records the reason kind `environment`.
- **Expect:** the validator files once per release with a throwaway title: `report --gh --yes` exits 0, the new issue carries the labels and the fields of its form, and the validator closes it by hand.
- **Trace:** `docs/reference/cli.md` (`--yes`, `--unattended`, `--open`), `docs/contract/policies.md` section 1.5 (`--gh --yes`, the search for a duplicate, `report-consent-missing`, `report-rate-limited`, `report-private-data`).

### S10 -- Open the prefilled form {#S10}

- **Do:** preview a bug report with `--open` in offline mode, then with `SLOPVAC_OFFLINE` and the update guard unset, under `"$DENY"`. Each run names its own record for the stub opener in `OPEN_RECORD`. The opener starts detached, so the step waits up to 5 seconds for the online record, then checks that the offline record is still absent.

```sh
. "$JLIB"
cd "$JROOT/work/j11/p"
BUG="--field agent=pi --field model=test-model --field harness=manual --field latest=Yes --field duplicates=true --field environment=macOS --field command=lint --field what-happened=It_crashed --field expected=No_crash"
OFF="$JROOT/open-offline.record"; ON="$JROOT/open-online.record"; rm -f "$OFF" "$ON"
sv_run "offline" o.txt env OPEN_RECORD="$OFF" "$DENY" "$SLOPVAC" report bug --title "Open me" $BUG --open
sv_run "online" o.txt env -u SLOPVAC_OFFLINE -u SLOPVAC_NO_UPDATE_CHECK OPEN_RECORD="$ON" "$DENY" "$SLOPVAC" report bug --title "Open me" $BUG --open
i=0; while [ ! -s "$ON" ] && [ "$i" -lt 50 ]; do sleep 0.1; i=$((i+1)); done
wc -l < "$ON" | tr -d ' '
[ "$(cat "$ON")" = "$(grep -o 'https://[^ ]*' o.txt | head -1)" ] && echo "opened the printed URL"
test -e "$OFF" && echo "OPENED OFFLINE" || echo "not opened"
rm -f "$OFF" "$ON"
```

- **Expect:** `offline exit=0`. `online exit=0`, the online record holds `1` line, and `opened the printed URL`. Then `not opened`: offline mode prints the URL and opens nothing. An exit of 125 means the sandbox failed: the run records the step with the reason kind `environment` (RUN-TEMPLATE.md).
- **Expect (negative):** `--open` posts nothing and starts no browser: the opener on `PATH` is the stub of the recipe.
- **Trace:** `docs/contract/policies.md` line 121 (`--open` starts the browser, except in offline mode or while the configuration does not resolve; then the URL is only printed), `crates/slopvac/src/report/mod.rs:466-470`.

### S11 -- Refuse to file before gh runs {#S11}

- **Do:** with the consent off from S2, run `--gh --yes` offline and online, and `--gh --unattended`, each under `"$DENY"` and each with `PATH` set to the stub directory alone. The step copies the stub `gh` of P3 into a directory that other users can write (mode 0777), because `$JROOT/bin` is owned by the user and counts as trusted. The launch keeps the host `PATH`, so a real `gh` on the host could be found after the stub; the isolated `PATH` leaves no other directory to search. `"$DENY"` runs first with the host `PATH`, and `env` sets the isolated one for the binary alone.

```sh
. "$JLIB"
cd "$JROOT/work/j11/p"
test "$(command -v gh)" = "$JROOT/bin/gh"
ISO="$JROOT/untrusted11"; rm -rf "$ISO"; mkdir "$ISO"; chmod 777 "$ISO"; cp "$JROOT/bin/gh" "$ISO/gh"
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

### S12 -- File with a recording gh: argv and the attended path {#S12}

- **Do:** put a fixture `gh` in a directory of its own. It records each call and answers by a mode file: `auth status` succeeds or fails, `issue list` answers an empty list, a list that holds a duplicate or a failure, and `issue create` prints a URL. Run `report --gh --yes` with `PATH` set to that directory alone, in each mode. The runs leave the offline guard and the update guard unset and run under `"$DENY"`, so the network is denied by the sandbox and not by a guard of the candidate. `"$DENY"` keeps the owners of the directories above the fixture, so the trusted-directory check accepts the fixture directory.

```sh
. "$JLIB"
cd "$JROOT/work/j11/p"
GD="$JROOT/ghfix"; rm -rf "$GD"; mkdir "$GD"
printf '#!/bin/sh\nd="%s"\nprintf "%%s\\t" "$@" >> "$d/record"; printf "\\n" >> "$d/record"\nIFS= read -r mode < "$d/mode"\ncase "$1 $2" in\n  "auth status") test "$mode" = authfail && exit 1; exit 0 ;;\n  "issue list") test "$mode" = searchfail && exit 1\n    if test "$mode" = dup; then IFS= read -r t < "$d/title"; printf "[{\\"number\\":7,\\"title\\":\\"%%s\\",\\"url\\":\\"https://github.com/slopvac/slopvac/issues/7\\"}]\\n" "$t"; else printf "[]\\n"; fi; exit 0 ;;\n  "issue create") printf "https://github.com/slopvac/slopvac/issues/99\\n"; exit 0 ;;\nesac\nexit 64\n' "$GD" > "$GD/gh"; chmod 755 "$GD/gh"
BUG="--field agent=pi --field model=test-model --field harness=manual --field latest=Yes --field duplicates=true --field environment=macOS --field command=lint --field what-happened=It_crashed --field expected=No_crash"
UN() { "$DENY" env -u SLOPVAC_OFFLINE -u SLOPVAC_NO_UPDATE_CHECK -u DO_NOT_TRACK -u CI PATH="$GD" "$@"; }
calls() { sed 's/\t$//; s/\t/ /g' "$GD/record"; : > "$GD/record"; }
code() { grep -o '^error\[[a-z0-9-]*\]' o.txt | head -1; }
REC="$XDG_STATE_HOME/slopvac/reporting.json"
mkdir -p "$(dirname "$REC")"; printf '{"schema":1,"consent":"off","recorded":1,"unattended":[]}\n' > "$REC"; chmod 600 "$REC"
before=$(shasum -a 256 "$REC")
printf 'ok\n' > "$GD/mode"; : > "$GD/record"
sv_run "yes" o.txt UN "$SLOPVAC" report bug --title "Crash on empty file" $BUG --body-file y.md --gh --yes; grep '^Created:' o.txt; calls
printf 'authfail\n' > "$GD/mode"
sv_run "not logged in" o.txt UN "$SLOPVAC" report bug --title "Crash on empty file" $BUG --body-file y.md --gh --yes; code; calls
printf 'ok\n' > "$GD/mode"
sv_run "do not track" o.txt UN DO_NOT_TRACK=1 "$SLOPVAC" report bug --title "Crash on empty file" $BUG --body-file y.md --gh --yes; calls | cut -d' ' -f1,2
[ "$before" = "$(shasum -a 256 "$REC")" ] && echo "consent record unchanged"
```

- **Expect:** `yes exit=0`, the line `Created: https://github.com/slopvac/slopvac/issues/99`, and exactly two calls: `auth status --hostname github.com` and `issue create -R github.com/slopvac/slopvac --title [bug]: Crash on empty file --body-file y.md`. `not logged in exit=2` with `error[report-gh-not-logged-in]` and the one call `auth status --hostname github.com`: nothing is created. `do not track exit=0` and the calls `auth status` and `issue create`: `DO_NOT_TRACK` does not stop an attended filing. The last line is `consent record unchanged`.
- **Expect (negative):** the attended run reads and writes neither the consent nor the `unattended` list, and the search for a duplicate is not part of it: no call is `issue list`.
- **Trace:** `docs/contract/policies.md` section 1.5 (`--gh --yes` runs `gh auth status --hostname github.com`, then `gh issue create`; an attended run is not affected by `DO_NOT_TRACK`), `crates/slopvac/src/report/gh.rs:284-296` (`create_args`) and `:455-465` (`check`).

### S13 -- File unattended: the search and the gates {#S13}

- **Do:** with the fixture of S12, record consent `on`, and run `report --gh --unattended` in each mode. Then, with a fresh record each time, run it with the consent off, in CI, with `DO_NOT_TRACK=0` and with `guidance.report = "off"`. Also run it with a field that the scrub leaves a possible credential in, and a second time after one run succeeded.

```sh
. "$JLIB"
cd "$JROOT/work/j11/p"
GD="$JROOT/ghfix"; rm -rf "$GD"; mkdir "$GD"
printf '#!/bin/sh\nd="%s"\nprintf "%%s\\t" "$@" >> "$d/record"; printf "\\n" >> "$d/record"\nIFS= read -r mode < "$d/mode"\ncase "$1 $2" in\n  "auth status") test "$mode" = authfail && exit 1; exit 0 ;;\n  "issue list") test "$mode" = searchfail && exit 1\n    if test "$mode" = dup; then IFS= read -r t < "$d/title"; printf "[{\\"number\\":7,\\"title\\":\\"%%s\\",\\"url\\":\\"https://github.com/slopvac/slopvac/issues/7\\"}]\\n" "$t"; else printf "[]\\n"; fi; exit 0 ;;\n  "issue create") printf "https://github.com/slopvac/slopvac/issues/99\\n"; exit 0 ;;\nesac\nexit 64\n' "$GD" > "$GD/gh"; chmod 755 "$GD/gh"
BUG="--field agent=pi --field model=test-model --field harness=manual --field latest=Yes --field duplicates=true --field environment=macOS --field command=lint --field what-happened=It_crashed --field expected=No_crash"
BUG2="${BUG/--field what-happened=It_crashed/}"
UN() { "$DENY" env -u SLOPVAC_OFFLINE -u SLOPVAC_NO_UPDATE_CHECK -u DO_NOT_TRACK -u CI PATH="$GD" "$@"; }
calls() { sed 's/\t$//; s/\t/ /g' "$GD/record" | cut -d' ' -f1,2 | tr '\n' ',' ; echo; : > "$GD/record"; }
code() { grep -o '^error\[[a-z0-9-]*\]' o.txt | head -1; }
REC="$XDG_STATE_HOME/slopvac/reporting.json"
fresh() { rm -f "$REC" "$REC.lock"; "$SLOPVAC" report consent "$1" > /dev/null; : > "$GD/record"; }
slots() { "$VENV/bin/python" -c 'import json,sys; print(len(json.load(open(sys.argv[1]))["unattended"]))' "$REC"; }
CFG=slopvac.toml; cp "$CFG" cfg.keep
printf 'ok\n' > "$GD/mode"
fresh off; sv_run "consent off" o.txt UN "$SLOPVAC" report bug --title U1 $BUG --body-file u.md --gh --unattended; code; calls
fresh on; sv_run "ok" o.txt UN "$SLOPVAC" report bug --title U2 $BUG --body-file u.md --gh --unattended; calls; slots
for n in 3 4; do sv_run "ok $n" o.txt UN "$SLOPVAC" report bug --title "U$n" $BUG --body-file u.md --gh --unattended; done; calls > /dev/null; slots
sv_run "rate" o.txt UN "$SLOPVAC" report bug --title U5 $BUG --body-file u.md --gh --unattended; code; calls; slots
fresh on; printf 'dup\n' > "$GD/mode"; printf '[bug]: U4\n' > "$GD/title"
sv_run "duplicate" o.txt UN "$SLOPVAC" report bug --title U4 $BUG --body-file u.md --gh --unattended; code; calls; slots
printf 'searchfail\n' > "$GD/mode"; fresh on
sv_run "search fails" o.txt UN "$SLOPVAC" report bug --title U5 $BUG --body-file u.md --gh --unattended; code; calls; slots
printf 'ok\n' > "$GD/mode"
fresh on; sv_run "ci" o.txt UN CI=1 "$SLOPVAC" report bug --title U6 $BUG --body-file u.md --gh --unattended; code; calls
fresh on; sv_run "do not track" o.txt UN DO_NOT_TRACK=0 "$SLOPVAC" report bug --title U7 $BUG --body-file u.md --gh --unattended; code; calls
fresh on; printf 'schema_version = 3\n\n[guidance]\nreport = "off"\n' > "$CFG"
sv_run "project off" o.txt UN "$SLOPVAC" report bug --title U8 $BUG --body-file u.md --gh --unattended; code; calls; cp cfg.keep "$CFG"
fresh on; sv_run "private data" o.txt UN "$SLOPVAC" report bug --title U9 $BUG2 --field what-happened=abc123def456ghi789jkl012mno345pqr678 --body-file u.md --gh --unattended; code; calls; slots
grep -c 'abc123def456' o.txt || true
"$SLOPVAC" report consent off > /dev/null
```

- **Expect:** `consent off exit=2` with `error[report-consent-missing]` and no call. `ok exit=0`, the calls `auth status,issue list,issue create,`, and `1` slot: the unattended path searches for a duplicate before it creates, and takes one slot of the rate limit. `ok 3 exit=0` and `ok 4 exit=0`, then `3` slots, and `rate exit=2` with `error[report-rate-limited]`, no call and still `3` slots: at most three unattended filings fit in 24 hours, and the fourth files nothing. `duplicate exit=2` with `error[report-duplicate]`, the calls `auth status,issue list,` and `0` slots: an open issue with the same title stops the filing before a slot is taken. `search fails exit=2` with `error[report-search-failed]`, the calls `auth status,issue list,` and `0` slots: a failed search charges no slot and files nothing. `ci exit=2` with `error[report-ci-refused]`, `do not track exit=2` with `error[report-do-not-track]` (the value `0` counts), and `project off exit=2` with `error[report-project-off]`, each with no call. `private data exit=2` with `error[report-private-data]`, no call, `0` slots, and the count `0` for the raw run of letters and digits in the output.
- **Expect (negative):** a refused gate starts no `gh`. The refusals of the consent, CI and `DO_NOT_TRACK` read nothing but the build, the state and the environment, so the broken project config of a gate check does not hide them.
- **Trace:** `docs/contract/policies.md` section 1.5 (the order of the checks of `--unattended`, the channel, the search, the private-data gate and the rate limit), `crates/slopvac/src/report/unattended.rs:63-84`, `crates/slopvac/src/report/gh.rs:259-282` (`search_args`).

### S14 -- Show that the isolated PATH is needed {#S14}

- **Do:** put a stub `gh` that records its call in a directory that other users can write (mode 0777), then a real recording `gh` in a trusted directory after it on `PATH`. Run the old form of S11, with the host `PATH` kept and the stub first, and then the form of S11 with `PATH` set to the stub directory alone. The old form tests only the sentinel of the stub.

```sh
. "$JLIB"
cd "$JROOT/work/j11/p"
UD="$JROOT/untrusted"; TD="$JROOT/trusted"; rm -rf "$UD" "$TD"; mkdir "$UD" "$TD"; chmod 777 "$UD"
printf '#!/bin/sh\nprintf "%%s\\n" "$*" >> "%s/stub.record"\nexit 97\n' "$UD" > "$UD/gh"; chmod 755 "$UD/gh"
printf '#!/bin/sh\nprintf "%%s\\n" "$*" >> "%s/real.record"\nexit 0\n' "$TD" > "$TD/gh"; chmod 755 "$TD/gh"
BUG="--field agent=pi --field model=test-model --field harness=manual --field latest=Yes --field duplicates=true --field environment=macOS --field command=lint --field what-happened=It_crashed --field expected=No_crash"
code() { grep -o '^error\[[a-z0-9-]*\]' o.txt | head -1; }
ON() { "$DENY" env -u SLOPVAC_OFFLINE -u SLOPVAC_NO_UPDATE_CHECK -u DO_NOT_TRACK -u CI "$@"; }
test "$(PATH="$UD:$TD" command -v gh)" = "$UD/gh"
sv_run "old form" o.txt ON PATH="$UD:$TD:$PATH" "$SLOPVAC" report bug --title t $BUG --body-file y.md --gh --yes; code
test -e "$UD/stub.record" && echo "old sentinel: stub called" || echo "old sentinel: gh not called"
test -e "$TD/real.record" && echo "REAL GH CALLED" || echo "real gh not called"
rm -f "$TD/real.record"
sv_run "isolated" o.txt ON PATH="$UD" "$SLOPVAC" report bug --title t $BUG --body-file y.md --gh --yes; code
test -e "$UD/stub.record" && echo "stub called" || echo "stub not called"
test -e "$TD/real.record" && echo "REAL GH CALLED" || echo "real gh not called"
```

- **Expect:** the check line passes silently. `old form exit=0`, no error code, the line `old sentinel: gh not called` and the line `REAL GH CALLED`. Slopvac skips the stub, which lies in an untrusted directory, and starts the real `gh` that follows it. The sentinel of the stub stays absent, so a step that tests only that sentinel reports no call. `isolated exit=2` with `error[report-gh-missing]`, then `stub not called` and `real gh not called`: with `PATH` set to the stub directory alone, no trusted directory holds a `gh`.
- **Expect (negative):** the isolated run starts no `gh` of any kind.
- **Trace:** `crates/slopvac-fs/src/trusted_path.rs:97-106` (an untrusted directory is skipped and the search continues), `docs/contract/policies.md` line 120 (the lookup of `gh`).

## Success criteria

- SC1: S2 records the answer on and then off: 2 of 2 `consent show` runs print the answer that was recorded, and S3 changes 0 of 2 records in CI.
- SC2: S4 gives 8 of 8 categories whose missing fields equal the required fields of their issue form.
- SC3: S6 leaves 0 raw tokens and 0 raw home paths in the preview.
- SC4: S5 to S11 post nothing: the stub `gh` records no call (`$JROOT/gh.record` does not exist), and the stub opener records exactly 1 URL, from the online run of S10. S12 to S14 post nothing either: they start a recording fixture `gh` that never reaches GitHub.
- SC5: S7 leaves `body.md` and the copy `body1.md` and no other file with `body` in its name, and S8 leaves 0 files from its refused calls.
- SC6: S12 records exactly the 2 calls of an attended filing, and S13 records 3 calls for an unattended filing and 0 calls for each of its 5 gate refusals. S14 starts the real fixture `gh` in the old form and 0 `gh` in the isolated form.

## Known gaps

- G1: `report --gh --yes` with the real `gh` is never run (S9). S12 and S13 cover the calls, the duplicate search, the gates and the rate limit against a fixture `gh`. `report-gh-failed` (a `gh issue create` that fails or runs over 60 seconds) is not covered. Unconfirmed.
- G6: Resolved: S12 to S14 run under `"$DENY"` on Linux and macOS (bead `slopvac-8l4.23.201`). The earlier Linux wrapper mapped every root-owned directory to `nobody`, so the trusted-directory check refused each one and `gh` was never found.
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
