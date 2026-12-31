---
id: J02
title: Lint files, directories and standard input
version: 7
status: draft
last_reviewed: 2026-12-13
actors: [cli-user]
surfaces: [lint]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/reference/cli.md, docs/contract/lint-report.md, docs/contract/config.md, docs/contract/policies.md]
---

## Goal

A user lints prose and source comments with `slopvac lint` or with bare paths. Done means the JSON report lists the expected findings for each fixture, and each option changes the selection, the gate or the output as its help text states. `--fix` changes only what it should, and the exit code matches the gate result.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$VENV` and `$SLOPVAC` from that recipe.
- P2: `git` is on `PATH`. The fixtures come from this block:

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
JREP="$(dirname "$JLIB")/jreport.py"
J="$JROOT/work/j02"; rm -rf "$J"; mkdir -p "$J/docs" "$J/src"; cd "$J"
git init -q
printf '# Guide\n\nWe leverage a robust parser. The cafe has a colour theme.\n' > docs/a.md
printf '# Clean\n\nThe parser reads one file and prints a count.\n' > docs/b.md
printf 'The parser reads one file.\n' > docs/c.txt
printf 'def f(x):\n    # This seamless helper leverages a robust loop to delve into x.\n    return x\n' > src/m.py
printf 'The behavior of the center is gray.\n' > us.md
printf 'We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine.\n' > w.md
printf 'We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this fine.\n' > w59.md
printf 'The cafe has a utilize theme in order to show an em dash \342\200\224 here.\n' > f.md
git add -A; git -c user.email=a@b.c -c user.name=journey commit -qm base
```

- P3: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh` in the checkout under test. The steps source it. It defines `sv_run LABEL OUT CMD...`, which runs `CMD` with standard output and standard error in the file `OUT`, prints `LABEL exit=N` (`exit=N` for an empty label) and never stops the `set -e` session. A step filters `OUT` after it, so a pipe never hides the exit status of the CLI.
- P4: `JREP` is `lib/jreport.py` next to `sv.sh`, which the block of P2 sets. `"$VENV/bin/python" "$JREP" lint FILE` prints one line per summary (`S passed=... documents=... findings=...`), document (`D path passed=... score=...`), finding (`F path line rule`), unchecked entry (`U path code`) and root notice (`N code path`) of a `lint --format json` report. `explain FILE` prints the inputs (`I path root=...`) and settings of an `--explain-config --format json` report. `get FILE KEY...` prints the JSON value at each dotted key, and `codes FILE` prints the message id of each `error[...]`, `warning[...]` or `notice[...]` line. No step reads message text.
- P6: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 -- Lint files and directories {#S1}

- **Do:** lint one file, two files and a directory, as JSON.

```sh
cd "$JROOT/work/j02"
for t in "docs/a.md" "docs/a.md docs/b.md" "docs"; do rc=0; "$SLOPVAC" lint $t --json > r.json || rc=$?; echo "$t: exit=$rc"; jrc=0; "$VENV/bin/python" "$JREP" lint r.json > r.txt || jrc=$?; echo "report=$jrc"; grep -E '^(S|D) ' r.txt | cut -d' ' -f1-3; echo "findings in clean documents: $(grep -cE '^F docs/(b\.md|c\.txt) ' r.txt || true)"; done
```

- **Expect:** each run prints `exit=1`. The one-file run gives `S passed=false documents=1` and `D docs/a.md passed=false`. The two-file run adds `D docs/b.md passed=true`. The directory run gives `documents=3` and the documents `docs/a.md` (fail), `docs/b.md` (pass) and `docs/c.txt` (pass).
- **Expect (negative):** each run prints `report=0` first, and the count line `findings in clean documents: 0`. The count counts every `F` line of `docs/b.md` and `docs/c.txt`, whatever the rule, so a finding that does not fail the gate still turns the count above 0. The helper exits 1 on a missing or malformed report, so an unreadable report prints `report=1` and never a clean count.
- **Trace:** `docs/reference/cli.md` (`<TARGETS>`: files or directories to lint).

### S2 -- Lint bare paths {#S2}

- **Do:** run `slopvac PATH` and `slopvac lint PATH` on the same file and compare the bytes and the exit codes.

```sh
. "$JLIB"
cd "$JROOT/work/j02"
sv_run "bare" bare.txt "$SLOPVAC" docs/a.md
sv_run "lint" sub.txt "$SLOPVAC" lint docs/a.md
cmp bare.txt sub.txt && echo "same bytes"
```

- **Expect:** `bare exit=1` and `lint exit=1` print, and `same bytes` prints.
- **Expect (negative):** the bare form does not print the help text, which the byte comparison shows.
- **Trace:** `slopvac --help` ("`slopvac PATH...` lints, as does `slopvac lint PATH...`").

### S3 -- Lint standard input {#S3}

- **Do:** pipe prose into `--stdin`. Then pipe a Python file with `--language python` and `--mode code-comments`. Then name a language that the prose mode does not accept.

```sh
. "$JLIB"
cd "$JROOT/work/j02"
printf 'We leverage a robust parser.\n' > stdin.txt
rc=0; "$SLOPVAC" lint --stdin --json < stdin.txt > r.json || rc=$?; echo "prose stdin exit=$rc"; "$VENV/bin/python" "$JREP" lint r.json | grep '^F' | cut -d' ' -f2,3 | sort -u
rc=0; "$SLOPVAC" lint --stdin --language python --mode code-comments --json < src/m.py > r.json || rc=$?; echo "python stdin exit=$rc"; "$VENV/bin/python" "$JREP" lint r.json | grep '^F' | cut -d' ' -f2,3 | sort -u
sv_run "python in prose mode" rc.out "$SLOPVAC" lint --stdin --language python < src/m.py; "$VENV/bin/python" "$JREP" codes rc.out
```

- **Expect:** the prose run prints `prose stdin exit=1` and the single pair `<stdin> 1`. The Python run prints `python stdin exit=1` and the single pair `<stdin> 2`, which is the comment line. The third run prints `python in prose mode exit=2` and the code `usage`.
- **Expect (negative):** the Python run reports no finding on line 1 or line 3.
- **Trace:** `docs/reference/cli.md` (`--stdin`: lint one document from standard input; `--language`: name the parser for standard input).

### S4 -- Choose the prose mode {#S4}

- **Do:** lint a Markdown file with `--mode prose` and without it, and lint the Python file with `--mode prose`.

```sh
. "$JLIB"
cd "$JROOT/work/j02"
sv_run "markdown" p1.txt "$SLOPVAC" lint docs/a.md --mode prose
sv_run "default" p0.txt "$SLOPVAC" lint docs/a.md
cmp p0.txt p1.txt && echo "same as the default"
sv_run "python" rc.out "$SLOPVAC" lint src/m.py --mode prose; "$VENV/bin/python" "$JREP" codes rc.out
```

- **Expect:** `markdown exit=1` and `default exit=1` print, and `same as the default` prints. The Python run prints `python exit=2` and the code `input-unsupported`.
- **Expect (negative):** the Python file is not read as prose, so the run reports no finding for it.
- **Trace:** `docs/reference/cli.md` (`--mode`: input surface), `docs/contract/config.md` (the `mode` key).

### S5 -- Lint source comments {#S5}

- **Do:** lint the Python file with `--mode code-comments`, as JSON.

```sh
cd "$JROOT/work/j02"
rc=0; "$SLOPVAC" lint src/m.py --mode code-comments --json > r.json || rc=$?; echo "exit=$rc"
"$VENV/bin/python" "$JREP" lint r.json | grep -E '^(F|U) ' | sort -u
```

- **Expect:** the run prints `exit=1`. Every `F` line names `src/m.py 2`, and one of them names `core:prose-inflation.slop-lexicon`. The list holds `U src/m.py comment-rules-not-run`, the entry that says which rules do not run on comments.
- **Expect (negative):** no `F` line names line 1 or line 3, which hold code and no comment.
- **Trace:** `docs/reference/cli.md` (`--mode`), `docs/contract/lint-report.md` (unchecked entries).

### S6 -- Select categories and rules {#S6}

- **Do:** run with one category, with one rule, and with two categories.

```sh
cd "$JROOT/work/j02"
for sel in "--category prose-inflation" "--category core:prose-craft.first-person-plural" "--category prose-inflation --category prose-craft"; do rc=0; "$SLOPVAC" lint docs/a.md $sel --json > r.json || rc=$?; echo "$sel: exit=$rc"; "$VENV/bin/python" "$JREP" lint r.json | grep '^F' | cut -d' ' -f4 | sort -u; done
```

- **Expect:** the first and third runs print `exit=1`, and the second prints `exit=0`: its one finding is a warning. The first list holds only `core:prose-inflation.slop-lexicon`. The second list holds only `core:prose-craft.first-person-plural`. The third list holds both of those ids and no other.
- **Expect (negative):** the first list holds no `core:prose-craft.first-person-plural` and the second no `core:prose-inflation.slop-lexicon`, because neither is selected there.
- **Trace:** `docs/reference/cli.md` (`--category`: run only these categories or rules, repeatable).

### S7 -- Disable categories and rules {#S7}

- **Do:** disable one category and one rule, and read the report and the exit code.

```sh
cd "$JROOT/work/j02"
rc=0; "$SLOPVAC" lint docs/a.md --disable prose-inflation --disable core:prose-inflation.slop-lexicon --json > r.json || rc=$?; echo "exit=$rc"
"$VENV/bin/python" "$JREP" lint r.json
```

- **Expect:** the run prints `exit=0`. The report holds one `F docs/a.md 3 core:prose-craft.first-person-plural` line and no other `F` line, and the document line is `D docs/a.md passed=true score=90.0`.
- **Expect (negative):** the disabled rules give no `F` line and add nothing to the summary counts: the summary reads `findings=1 errors=0 warnings=1`.
- **Trace:** `docs/reference/cli.md` (`--disable`), `docs/contract/config.md` section 4.

### S8 -- Fail below a minimum score {#S8}

- **Do:** lint with `prose-inflation` and `orwell` disabled, which leaves a score of 90.0, and two minimum scores on either side of it.

```sh
cd "$JROOT/work/j02"
D="--disable prose-inflation --disable orwell"
for m in 95 85; do rc=0; "$SLOPVAC" lint docs/a.md $D --min-score $m --json > r.json || rc=$?; echo "min $m: exit=$rc"; "$VENV/bin/python" "$JREP" lint r.json | grep '^D'; "$VENV/bin/python" "$JREP" get r.json documents.0.gate.reasons | "$VENV/bin/python" -c 'import json,sys; print(len(json.load(sys.stdin)))'; done
```

- **Expect:** the first run prints `min 95: exit=1`, `D docs/a.md passed=false score=90.0 ...` and a reason count of `1`. The second run prints `min 85: exit=0`, `D docs/a.md passed=true score=90.0 ...` and a reason count of `0`.
- **Expect (negative):** the second run has no gate reason.
- **Trace:** `docs/reference/cli.md` (`--min-score`: fail below this 0-100 score).

### S9 -- Fail above a density limit {#S9}

- **Do:** lint two files that carry the same warning (`We think`). `w.md` has 60 words, the density floor. `w59.md` has 59 words, one under it. Set the score gate to 0 so that only the density gate can fail. Run `w.md` with a low limit and with a high one, and run `w59.md` with the low limit.

```sh
cd "$JROOT/work/j02"
for c in "w.md 1" "w.md 1000" "w59.md 1"; do set -- $c; rc=0; "$SLOPVAC" lint "$1" --min-score 0 --max-per-100-words "$2" --json > r.json || rc=$?; echo "$1 limit $2: exit=$rc"; "$VENV/bin/python" "$JREP" lint r.json | grep '^D' | cut -d' ' -f1-3; "$VENV/bin/python" "$JREP" get r.json summary.warnings documents.0.per_100_words; done
```

- **Expect:** each run reports 12 warnings. `w.md limit 1` prints `exit=1` and `D w.md passed=false`. `w.md limit 1000` prints `exit=0` and `D w.md passed=true`. Both `w.md` runs report a `per_100_words` of `20.0`, 12 findings in 60 words. The gate compares its own severity-weighted density with the limit, and that value is not a field of the report. `w59.md limit 1` prints `exit=0`, `D w59.md passed=true` and a `per_100_words` of `0.0`, because a document under 60 words has no density.
- **Expect (negative):** the second and third runs do not fail the gate.
- **Trace:** `docs/reference/cli.md` (`--max-per-100-words`: fail above this severity-weighted density), `docs/contract/config.md` section 1.2 (`max_total_per_100_words`), `docs/contract/profiles.md` section 2, `docs/contract/lint-report.md` (documents under 60 words have no density).

### S10 -- Name a locale {#S10}

- **Do:** lint the file with US spellings under each accepted locale and under an unknown one. The option stays valid and has no effect (rule 134 left).

```sh
. "$JLIB"
cd "$JROOT/work/j02"
for l in en-US en-GB und; do rc=0; "$SLOPVAC" lint us.md --locale "$l" --json > r.json || rc=$?; echo "$l: exit=$rc spelling=$("$VENV/bin/python" "$JREP" lint r.json | grep -c 'spelling' || true)"; done
sv_run "xx" rc.out "$SLOPVAC" lint us.md --locale xx; "$VENV/bin/python" "$JREP" codes rc.out
```

- **Expect:** the lines read `en-US: exit=0 spelling=0`, `en-GB: exit=0 spelling=0` and `und: exit=0 spelling=0`. `--locale xx` prints `xx exit=2` and the code `usage`.
- **Expect (negative):** no run reports a spelling finding.
- **Trace:** `docs/reference/cli.md` (`--locale`), `docs/contract/config.md` section 1.2.

### S11 -- Scope findings to lines added since a revision {#S11}

- **Do:** commit a new line with a finding, then lint the directory with `--diff-base HEAD~1`.

```sh
cd "$JROOT/work/j02"
printf '\nThis seamless step is new.\n' >> docs/a.md
git add -A; git -c user.email=a@b.c -c user.name=journey commit -qm second
rc=0; "$SLOPVAC" lint docs --diff-base HEAD~1 --json > r.json || rc=$?; echo "exit=$rc"
"$VENV/bin/python" "$JREP" lint r.json | grep '^F' | cut -d' ' -f2,3 | sort -u
```

- **Expect:** the run prints `exit=1`, and the only pair is `docs/a.md 5`, the added line.
- **Expect (negative):** no finding names line 3 of `docs/a.md`, which the base commit already held, and no finding names `docs/b.md`.
- **Trace:** `docs/reference/cli.md` (`--diff-base`: scope findings to lines added in REV...HEAD), `docs/contract/compat/dispositions.toml` (`behavior:diff-base-changed-lines`, disposition preserve).

### S12 -- Scope findings to the working tree {#S12}

- **Do:** make an unstaged edit, a staged edit and an untracked file, then lint with `--diff-working-tree`.

```sh
cd "$JROOT/work/j02"
printf '\nThe unstaged line is robust.\n' >> docs/a.md
printf '\nThe staged line is seamless.\n' >> docs/b.md; git add docs/b.md
printf 'An untracked file that leverages a robust parser.\n' > docs/new.md
rc=0; "$SLOPVAC" lint docs --diff-working-tree --json > r.json || rc=$?; echo "exit=$rc"
"$VENV/bin/python" "$JREP" lint r.json | grep '^F' | cut -d' ' -f2,3 | sort -u
```

- **Expect:** the run prints `exit=1`, and the pairs are `docs/a.md 7` (the unstaged line), `docs/b.md 5` (the staged line) and `docs/new.md 1`.
- **Expect (negative):** no finding names a line of `docs/a.md` that is not in the diff, such as line 3, which holds `leverage`.
- **Trace:** `docs/reference/cli.md` (`--diff-working-tree`: staged, unstaged and untracked changes), `docs/contract/compat/dispositions.toml` (`behavior:diff-working-tree-staged`, `-unstaged` and `-untracked`).

### S13 -- Apply safe replacements {#S13}

- **Do:** copy the file with the two wordy phrases and the em dash, run `--fix` on the copy, and compare the copy with the original. Then run `--fix` on a clean file.

```sh
cd "$JROOT/work/j02"
cp f.md fix.md
rc=0; "$SLOPVAC" lint fix.md --fix --json > r.json || rc=$?; echo "fix exit=$rc"
"$VENV/bin/python" "$JREP" lint r.json | grep '^F' | cut -d' ' -f4 | sort -u
sed 's/in order to/to/; s/utilize/use/' f.md | cmp - fix.md && echo "only the two phrases changed"
ls fix.md* | wc -l | tr -d ' '
printf '# Clean\n\nThe parser reads one file and prints a count.\n' > clean-fix.md; cp clean-fix.md clean-fix.orig
rc=0; "$SLOPVAC" lint clean-fix.md --fix > /dev/null || rc=$?; echo "clean fix exit=$rc"; cmp clean-fix.md clean-fix.orig && echo "clean file unchanged"
```

- **Expect:** `fix exit=1`, because the em dash findings remain. The rule list holds `core:prose-format.no-unicode-dash` and `core:ai-tells-formatting.em-dash-density`, and neither `core:orwell.compound-preposition` nor `core:prose-craft.wordiness`. The fix replaced `in order to` with `to` and `utilize` with `use`, so both findings are gone. `only the two phrases changed` prints, and the file count is `1`. The clean file prints `clean fix exit=0` and `clean file unchanged`.
- **Expect (negative):** the fix keeps the other words of the file and writes no backup file next to it.
- **Trace:** `docs/reference/cli.md` (`--fix`: apply safe replacements), PR #1862 (the `utilize` fix).

### S14 -- Show categories with no findings {#S14}

- **Do:** write a new clean file that no earlier step touches, and lint it with and without `--verbose` in `text` and in `pretty`. Record the four exit codes, and look for a category that has no finding.

```sh
. "$JLIB"
cd "$JROOT/work/j02"
printf '# Clean\n\nThe parser reads one file and prints a count.\n' > clean-verbose.md
sv_run "text" v0.txt "$SLOPVAC" lint clean-verbose.md
sv_run "text verbose" v1.txt "$SLOPVAC" lint clean-verbose.md --verbose
sv_run "pretty" vp0.txt "$SLOPVAC" lint clean-verbose.md --format pretty
sv_run "pretty verbose" vp1.txt "$SLOPVAC" lint clean-verbose.md --format pretty --verbose
cmp -s v0.txt v1.txt && echo "text: same bytes" || echo "text: different bytes"
cmp -s vp0.txt vp1.txt && echo "pretty: same bytes" || echo "pretty: different bytes"
grep -c 'ai-residue' v0.txt vp0.txt v1.txt vp1.txt || true
```

- **Expect:** all four runs print `exit=0`. `text: different bytes` and `pretty: different bytes` print. The category id `ai-residue`, which has no finding, appears 0 times in `v0.txt` and `vp0.txt` and at least once in `v1.txt` and `vp1.txt`.
- **Expect (negative):** the verbose runs keep the exit code of the runs without the flag.
- **Trace:** `docs/reference/cli.md` (`--verbose`: show categories with no findings).

### S15 -- Explain the resolved config {#S15}

- **Do:** print the resolved settings as text and as JSON, then combine the flag with an option and a format that it does not support.

```sh
. "$JLIB"
cd "$JROOT/work/j02"
sv_run "text" rc.out "$SLOPVAC" lint docs/a.md --explain-config
rc=0; "$SLOPVAC" lint docs/a.md docs/b.md --explain-config --format json > e.json || rc=$?; echo "json exit=$rc"
"$VENV/bin/python" "$JREP" get e.json schema_version inputs.0.path inputs.1.path inputs.0.config_root inputs.0.profile
"$VENV/bin/python" "$JREP" get e.json summary documents
sv_run "option" rc.out "$SLOPVAC" lint docs/a.md --explain-config --min-score 5; "$VENV/bin/python" "$JREP" codes rc.out
sv_run "format" rc.out "$SLOPVAC" lint docs/a.md --explain-config --format sarif; "$VENV/bin/python" "$JREP" codes rc.out
```

- **Expect:** `text exit=0` and `json exit=0` print. The JSON values are `3`, `"docs/a.md"`, `"docs/b.md"` (argument order), `"."` and `"normal"`. The JSON report has no `summary` and no `documents` key, so both print `<absent>`. The option run prints `option exit=2` and the code `explain-config-option-unsupported`. The format run prints `format exit=2` and the code `explain-config-format-unsupported`.
- **Expect (negative):** `--explain-config` lints nothing, so the runs exit 0 although `docs/a.md` fails its gate.
- **Trace:** `docs/contract/config.md` section 1.4.1.

### S16 -- Write the report to a file {#S16}

- **Do:** write the report with `--out`, with no format, and then with `--json`.

```sh
cd "$JROOT/work/j02"
rc=0; "$SLOPVAC" lint docs/a.md --out r.html > o1.txt || rc=$?; echo "html exit=$rc"
head -c 15 r.html; echo
rc=0; "$SLOPVAC" lint docs/a.md --json --out r.json > o2.txt || rc=$?; echo "json exit=$rc"
"$VENV/bin/python" "$JREP" get r.json schema_version summary.passed
wc -l < o1.txt | tr -d ' '; wc -l < o2.txt | tr -d ' '
```

- **Expect:** both runs exit 1, because the gate fails. `r.html` starts with `<!doctype html>`. The JSON file gives `3` and `false`. Standard output of each run holds 1 line, which names the output file.
- **Expect (negative):** standard output holds no finding lines, because the report went to the file.
- **Trace:** `docs/reference/cli.md` (`--out`, `--format`), `docs/contract/policies.md` section 2.2 (`html` when `--out` names no format, so `--json --out r.json` writes JSON).

### S17 -- Open the HTML report {#S17}

- **Do:** run `--open`. The recipe puts a stub opener first on `PATH` and in `BROWSER`, so that no browser starts, and the stub appends the report path to `$JROOT/open.record`. Then combine `--open` with `--json`.

```sh
. "$JLIB"
cd "$JROOT/work/j02"
rm -f "$JROOT/open.record"
sv_run "open" rc.out "$SLOPVAC" lint docs/a.md --open
wc -l < "$JROOT/open.record" | tr -d ' '
head -c 15 "$(tail -1 "$JROOT/open.record")"; echo
case "$(tail -1 "$JROOT/open.record")" in "$(cd "$TMPDIR" && pwd -P)"/*) echo "report in TMPDIR";; *) echo "REPORT OUTSIDE TMPDIR";; esac
sv_run "json" rc.out "$SLOPVAC" lint docs/a.md --open --json; "$VENV/bin/python" "$JREP" codes rc.out
wc -l < "$JROOT/open.record" | tr -d ' '
```

- **Expect:** the first run prints `open exit=1`. The record holds 1 line, the path of an HTML report, and that file starts with `<!doctype html>`. `report in TMPDIR` prints, because `TMPDIR` is in scratch. The second run prints `json exit=2` and the code `usage`, and the record still holds 1 line.
- **Expect (negative):** the second run opens nothing: the record gains no line.
- **Trace:** `docs/reference/cli.md` (`--open`), `docs/contract/policies.md` section 2.2 (`--open` takes `--html` and refuses every other shorthand).

### S18 -- Preview a fix with --dry-run {#S18}

- **Do:** copy the file with the wordy phrases, run `--fix --dry-run` on the copy, and check that the file did not change.

```sh
cd "$JROOT/work/j02"
cp f.md dry.md
rc=0; "$SLOPVAC" lint dry.md --fix --dry-run > dry.out || rc=$?; echo "dry-run exit=$rc"
cmp f.md dry.md && echo "file unchanged"
grep -cxF -- "-$(cat f.md)" dry.out || true
grep -cxF -- "+$(sed 's/in order to/to/; s/utilize/use/' f.md)" dry.out || true
```

- **Expect:** the run prints `dry-run exit=1`, because the dash findings remain. `file unchanged` prints. Standard output holds a unified diff with one `-` line that holds `utilize` and `in order to`, and one `+` line that holds `use` and `to` in their place. Both counts are `1`: the diff removes the whole old line and adds exactly that line with `use` for `utilize` and `to` for `in order to`, and no other change.
- **Expect (negative):** `--dry-run` writes nothing: the copy keeps every byte, and no file appears next to it.
- **Trace:** `docs/reference/cli.md` (`--dry-run`: with `--fix`, print the diff of each fix and write nothing), `docs/contract/config.md` section 1.3.4.

### S19 -- Refuse --dry-run without a text report {#S19}

- **Do:** give `--dry-run` without `--fix`, with `--out`, and with `--json`.

```sh
. "$JLIB"
cd "$JROOT/work/j02"
cp f.md dry2.md
sv_run "no fix" rc.out "$SLOPVAC" lint dry2.md --dry-run; "$VENV/bin/python" "$JREP" codes rc.out
sv_run "out" rc.out "$SLOPVAC" lint dry2.md --fix --dry-run --out dry.html; "$VENV/bin/python" "$JREP" codes rc.out
sv_run "json" rc.out "$SLOPVAC" lint dry2.md --fix --dry-run --json; "$VENV/bin/python" "$JREP" codes rc.out
cmp f.md dry2.md && echo "file unchanged"; test -e dry.html && echo "REPORT WRITTEN" || echo "no report"
```

- **Expect:** the three runs print `no fix exit=2` with the code `dry-run-needs-fix`, `out exit=2` with `dry-run-out-unsupported`, and `json exit=2` with `dry-run-format-unsupported`. `file unchanged` and `no report` print.
- **Expect (negative):** no refused call writes the linted file or a report.
- **Trace:** `docs/reference/cli.md` (`--dry-run`: takes a text-shaped format and refuses `--out` and `--open`), `docs/contract/config.md` section 1.3.4 (`dry-run-out-unsupported`, exit 2 before the lint).

### S20 -- Show terms entries of --explain-config by class {#S20}

- **Do:** write a config whose `terms.files` holds a URL with user-info and a port, a file inside the root, a path outside the root and a name with a `?`, and whose `terms.blocklists` holds a URL with an empty authority. Explain it as JSON and as text, and look for the secret parts of the entries.

```sh
. "$JLIB"
cd "$JROOT/work/j02"; rm -rf s20; mkdir -p s20/lists; cd s20; git init -q
printf 'The parser reads one file.\n' > a.md
printf 'schema_version = 3\n\n[terms]\nfiles = ["https://user:hunter2@example.test:8443/a/list.toml", "lists/acme list.toml", "../outside/secret-token.toml", "my notes?draft.toml"]\nblocklists = ["https:///private/list.toml"]\n' > slopvac.toml
rc=0; "$SLOPVAC" lint a.md --explain-config --format json > e.json 2> e.err || rc=$?; echo "json exit=$rc"
"$VENV/bin/python" "$JREP" get e.json inputs.0.config_root
"$VENV/bin/python" "$JREP" explain e.json | grep -E ' terms\.(files|blocklists) '
sv_run "text" e.txt "$SLOPVAC" lint a.md --explain-config; grep -E '^terms\.(files|blocklists) ' e.txt
for f in e.json e.err e.txt; do n=$(grep -c -E 'hunter2|8443|secret-token|private' "$f") || [ $? -eq 1 ]; echo "$f matches=$n"; done
```

- **Expect:** `json exit=0` and `text exit=0` print. The `terms.files` value is `["https://example.test/...","lists/acme list.toml","<external>","<redacted>"]` from `project slopvac.toml:4:1`, in both forms: the URL keeps its scheme and host and takes the fixed suffix `/...`, the name inside the root shows as its alias, the path outside the root shows as `<external>` and the name with `?` shows as `<redacted>`. The `terms.blocklists` value is `["<redacted>"]`, because the empty authority makes the URL ambiguous. The last three lines print `e.json matches=0`, `e.err matches=0` and `e.txt matches=0`: a match count of 0 is the zero-match status 1 of `grep -c`, which the loop accepts, while a read error (status 2) stops the `set -e` session.
- **Expect (negative):** no output holds the password, the port, the file name outside the root or the path of the URL.
- **Trace:** `docs/contract/config.md` section 1.4.1 (the four classes of a `terms.files` or `terms.blocklists` entry), PR #1669.

### S21 -- Check claim wording by genre {#S21}

- **Do:** lint one page under three genres: the default `consumer` genre, `informal` and `reference`. The page holds a `nothing` guarantee, a restrictive `only` before a verb, `no longer` before a verb in a `that` clause and two uses of "every". Then lint a page whose phrasings the four rules let pass.

```sh
cd "$JROOT/work/j02"; rm -rf claims; mkdir claims; cd claims
B='# Notes\n\nThe installer writes nothing.\n\nThe plan command only prints the plan.\n\nThe loader keeps a cache that no longer flushes to disk.\n\nThe server checks every request and every reply.\n'
printf "$B" > default.md
for g in informal reference; do printf -- "---\nslopvac:\n  v: 3\n  genre: $g\n---\n$B" > $g.md; done
printf '# Notes\n\nThe installer writes nothing except the lock file.\n\nThe plan command is the only reader of the plan.\n\nThe test confirms that the loop no longer spins.\n\nThe server checks the queue every 5 minutes, not every second.\n' > quiet.md
for f in default informal reference quiet; do rc=0; "$SLOPVAC" lint $f.md --json > r.json || rc=$?; echo "$f: exit=$rc"; "$VENV/bin/python" -c 'import json,sys
ids = {"core:ai-tells-structure.negative-guarantee-nothing", "core:ai-tells-structure.only-verb-restriction", "core:docs-discipline.no-longer-change", "core:ai-tells-structure.blanket-universal-density"}
docs = json.load(open("r.json"))["documents"]
assert [d["path"] for d in docs] == sys.argv[1:], "wrong documents: %r" % [d["path"] for d in docs]
print("checked", docs[0]["path"])
for rule, severity in sorted((x["rule_id"], x["severity"]) for x in docs[0]["findings"] if x["rule_id"] in ids):
    print(rule, severity)' "$f.md"; done
```

- **Expect:** `default: exit=1`, then `checked default.md`, `core:ai-tells-structure.blanket-universal-density suggestion`, `core:ai-tells-structure.negative-guarantee-nothing warning`, `core:ai-tells-structure.only-verb-restriction warning` and `core:docs-discipline.no-longer-change error`. `informal: exit=0`, because the `informal` gate sets no error limit, then `checked informal.md`, `core:ai-tells-structure.negative-guarantee-nothing suggestion`, `core:ai-tells-structure.only-verb-restriction suggestion` and `core:docs-discipline.no-longer-change error`, with no `blanket-universal-density` line. `reference: exit=1`, then `checked reference.md`, `core:ai-tells-structure.blanket-universal-density warning`, `core:ai-tells-structure.negative-guarantee-nothing warning`, `core:ai-tells-structure.only-verb-restriction warning` and `core:docs-discipline.no-longer-change error`. `quiet: exit=0` prints, then `checked quiet.md` and no rule line. A report that does not parse, or that does not list the linted file, stops the step.
- **Expect (negative):** an exceptive `nothing except`, "the only reader", a `no longer` after `confirms that` and the time phrases "every 5 minutes" and "not every" give no finding from the four rules.
- **Trace:** `docs/reference/rules.md` (`core:ai-tells-structure.negative-guarantee-nothing`, `core:ai-tells-structure.only-verb-restriction`, `core:ai-tells-structure.blanket-universal-density`, `core:docs-discipline.no-longer-change`), `crates/slopvac-context/src/builtin/genres/informal.yaml` and `reference.yaml`, PR #1905, PR #1907, PR #1908, PR #1909.

## Success criteria

- SC1: The 21 steps give the exit code that each Expect names, and 0, 1 and 2 each appear at least once.
- SC2: Steps S1 to S5 list `F` lines only at the files and lines that each Expect names, and no step lists a finding in `docs/b.md` or `docs/c.txt` before S12 edits `docs/b.md`.
- SC3: Steps S6 to S10 change the selection or the gate as stated: each rule list and gate result named in an Expect is present, and no other rule id appears.
- SC4: Steps S11 and S12 scope the report to the changed lines: S11 gives 1 file and 1 line, S12 gives 3 files and 3 lines.
- SC5: Steps S13 to S19 change only `fix.md`, write files only at the paths that the steps name, and leave `dry.md`, `dry2.md` and the clean file byte for byte unchanged.
- SC6: Step S20 shows each of the 5 `terms.files` and `terms.blocklists` entries as the label of its class, and 0 of the 4 secret strings of the config reach the JSON, its standard error or the text.
- SC7: Step S21 reports 4 rules at their `consumer` levels, 3 under `informal` and 4 under `reference`, and 0 of them on the quiet page.

## Known gaps

- G1: The `--open` steps use the stub opener of the recipe. It proves that slopvac passes the report path to the opener. It does not prove that a real browser shows the page. Unconfirmed.
- G2: The document cap of policies section 1.9 is checked in J05, so this journey does not repeat it. Unconfirmed.
- G3: The steps do not check how a symlink, a FIFO or a binary file as a target behaves. Binary and office inputs belong to J13. Unconfirmed.
- G4: `--fix` and `--dry-run` with a plugin fixer hook (`[[hooks.fixers]]`) need an installed and trusted code plugin, which belongs to J08. S18 covers the built-in fixes only. Unconfirmed.
- G5: S14 and S18 read human output, because `--verbose` and the dry-run diff have no JSON form: S14 counts a category id, and S18 counts diff lines. Unconfirmed.

## Delta log

- **Δ7** 2026-12-31 · +S21 · behavior-change
  The core reports a `nothing` guarantee and a restrictive `only` before a verb as warnings. It reports `no longer` before a verb in a short `which` or `that` clause as `no-longer-change`, with exceptions for runtime state, and a page dense with "every" as a suggestion. These rules match wording and do not check the evidence for a claim. The `informal` and `reference` genres change these levels.
  Evidence: PR #1905, PR #1907, PR #1908, PR #1909 · by: rc.17 sweep (intent-gated)
- **Δ6** 2026-12-29 · S13, S18 · behavior-change
  `--fix` replaces `utilize` with `use` again (PR #1862), together with `in order to`. S13 reads the fixed file and S18 reads both replacements in the diff.
  Evidence: PR #1862 (`b9d7fad54`), run of S13 and S18 on the rc.15 candidate · by: rc.15 cut fixes
- **Δ5** 2026-12-29 · P2, S13, S18 · behavior-change
  `--fix` withholds the `utilize` replacement, because its short form depends on the sentence. The fixture adds `in order to`, which keeps its fix, so S13 and S18 still see one fix applied, and `utilize` stays with its finding.
  Evidence: PR #1831 (`a40fbf306`), journeys pre-pass rc.15 · by: journeys pre-pass fixes (intent-gated)
- **Δ4** 2026-12-29 · S6 · behavior-change
  `core:orwell.unsupported-evaluative` merged into `core:prose-inflation.slop-lexicon`. S6 selects the rule `core:prose-craft.first-person-plural` and the category `prose-craft` instead, and that rule alone passes the gate.
  Evidence: PR #1763, `docs/reference/rules.md` · by: rc.13 cut sweep (intent-gated)
- **Δ3** 2026-12-24 · +S20 · behavior-change
  `--explain-config` shows each `terms.files` and `terms.blocklists` entry as the label of one of four classes, so a configured URL secret never reaches the output.
  Evidence: PR #1669, `docs/contract/config.md` section 1.4.1 · by: journey-scribe (intent-gated)
- **Δ2** 2026-12-22 · +S18, +S19 · behavior-change
  `lint --fix --dry-run` prints the diff of each fix and leaves the linted files as they were. It refuses a missing `--fix`, a report destination and a format that is not text-shaped, each with exit 2.
  Evidence: PR #1621 (`609e14ae`), `docs/reference/cli.md` (`--dry-run`), `docs/contract/config.md` section 1.3.4 · by: journey author (intent-gated)
