---
id: J02
title: Lint files, directories and standard input
version: 1
status: draft
last_reviewed: 2026-12-13
actors: [cli-user]
surfaces: [lint]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/reference/cli.md, docs/contract/lint-report.md, docs/contract/config.md, docs/contract/policies.md]
---

## Goal

A user lints prose and source comments with `slopvac lint` or with bare paths. Done means the report lists the expected findings for each fixture, each option changes the selection, the gate or the output as its help text states, and the exit code matches the gate result.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$VENV` and `$SLOPVAC` from that recipe.
- P2: `git` is on `PATH`. The fixtures come from this block:

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
J="$JROOT/work/j02"; rm -rf "$J"; mkdir -p "$J/docs" "$J/src"; cd "$J"
git init -q
printf '# Guide\n\nWe leverage a robust parser. The cafe has a colour theme.\n' > docs/a.md
printf '# Clean\n\nThe parser reads one file and prints a count.\n' > docs/b.md
printf 'The parser reads one file.\n' > docs/c.txt
printf 'def f(x):\n    # This seamless helper leverages a robust loop to delve into x.\n    return x\n' > src/m.py
printf 'The behavior of the center is gray.\n' > us.md
printf 'We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine.\n' > w.md
printf 'We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this is fine. We think this fine.\n' > w59.md
printf 'The cafe has a colour theme and an em dash \342\200\224 here.\n' > f.md
git add -A; git -c user.email=a@b.c -c user.name=journey commit -qm base
```

- P3: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh` in the checkout under test. The steps source it. It defines `sv_run LABEL OUT CMD...`, which runs `CMD` with standard output and standard error in the file `OUT`, prints `LABEL exit=N` (`exit=N` for an empty label) and never stops the `set -e` session. A step filters `OUT` after it, so a pipe never hides the exit status of the CLI.

- P4: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 — Lint files and directories {#S1}

- **Do:** lint one file, two files and a directory.

```sh
. "$JLIB"
cd "$JROOT/work/j02"
sv_run "one file" rc.out "$SLOPVAC" lint docs/a.md; cat rc.out | tail -1
sv_run "two files" rc.out "$SLOPVAC" lint docs/a.md docs/b.md; cat rc.out | grep -E '^docs/[ab]\.md: (PASS|FAIL)'
sv_run "directory" rc.out "$SLOPVAC" lint docs; cat rc.out | grep -E '^docs/[abc]\.[a-z]+: (PASS|FAIL)'
```

- **Expect:** the one-file run ends with a summary that counts `1 documents` and `FAIL`, and exits 1. The two-file run prints `docs/a.md: FAIL` and `docs/b.md: PASS`, and exits 1. The directory run prints `docs/a.md: FAIL` and `docs/b.md: PASS`, and exits 1.
- **Expect (negative):** `docs/b.md` never carries a finding line in any of the three runs.
- **Trace:** `docs/reference/cli.md` (`<TARGETS>`: files or directories to lint).

### S2 — Lint bare paths {#S2}

- **Do:** run `slopvac PATH` and `slopvac lint PATH` on the same file and compare the bytes and the exit codes.

```sh
. "$JLIB"
cd "$JROOT/work/j02"
sv_run "bare" bare.txt "$SLOPVAC" docs/a.md
sv_run "lint" sub.txt "$SLOPVAC" lint docs/a.md
cmp bare.txt sub.txt && echo "same bytes"
```

- **Expect:** `bare exit=1` and `lint exit=1` print, and `same bytes` prints.
- **Expect (negative):** the bare form does not print the help text.
- **Trace:** `slopvac --help` ("`slopvac PATH...` lints, as does `slopvac lint PATH...`").

### S3 — Lint standard input {#S3}

- **Do:** pipe prose into `--stdin`. Then pipe a Python file with `--language python` and `--mode code-comments`. Then name a language that the prose mode does not accept.

```sh
. "$JLIB"
cd "$JROOT/work/j02"
printf 'We leverage a robust parser.\n' > stdin.txt
sv_run "prose stdin" rc.out "$SLOPVAC" lint --stdin < stdin.txt; cat rc.out | grep -E '^<stdin>:[0-9]+:[0-9]+ ' | cut -d' ' -f1-3
sv_run "python stdin" rc.out "$SLOPVAC" lint --stdin --language python --mode code-comments < src/m.py; cat rc.out | grep -E '^<stdin>:[0-9]+:[0-9]+ ' | cut -d' ' -f1-3
sv_run "python in prose mode" rc.out "$SLOPVAC" lint --stdin --language python < src/m.py; cat rc.out | head -1
```

- **Expect:** the prose run lists findings at `<stdin>:1:` and exits 1. The Python run lists findings at `<stdin>:2:` only, which is the comment line, and exits 1. The third run prints an `error[usage]` line that says `--language "python" is not valid for mode prose` and exits 2.
- **Expect (negative):** the Python run reports no finding on line 1 or line 3.
- **Trace:** `docs/reference/cli.md` (`--stdin`: lint one document from standard input; `--language`: name the parser for standard input).

### S4 — Choose the prose mode {#S4}

- **Do:** lint a Markdown file with `--mode prose`, and lint the Python file with `--mode prose`.

```sh
. "$JLIB"
cd "$JROOT/work/j02"
sv_run "markdown" p1.txt "$SLOPVAC" lint docs/a.md --mode prose
sv_run "default" p0.txt "$SLOPVAC" lint docs/a.md
cmp p0.txt p1.txt && echo "same as the default"
sv_run "python" rc.out "$SLOPVAC" lint src/m.py --mode prose; cat rc.out | head -1
```

- **Expect:** `markdown exit=1` and `default exit=1` print, and the bytes of the two runs are equal (`same as the default`). The Python run prints `error[input-unsupported]` with the path `src/m.py` and exits 2.
- **Expect (negative):** the Python file is not read as prose, so no finding names it.
- **Trace:** `docs/reference/cli.md` (`--mode`: input surface), `docs/contract/config.md` (the `mode` key).

### S5 — Lint source comments {#S5}

- **Do:** lint the Python file with `--mode code-comments`.

```sh
. "$JLIB"
cd "$JROOT/work/j02"
sv_run "" rc.out "$SLOPVAC" lint src/m.py --mode code-comments; cat rc.out | grep -E '^src/m\.py:[0-9]+:[0-9]+ ' | cut -d' ' -f1-3
sv_run "" sv.out "$SLOPVAC" lint src/m.py --mode code-comments; cat sv.out | grep -c 'comment-rules-not-run' || true
```

- **Expect:** every finding line starts with `src/m.py:2:`, there are findings for `core:prose-inflation.slop-lexicon`, and the run exits 1. The second command prints `1`, which is the line that says which rules do not run on comments.
- **Expect (negative):** no finding names line 1 or line 3, which hold code and no comment.
- **Trace:** `docs/reference/cli.md` (`--mode`), `docs/contract/lint-report.md` (unchecked entries).

### S6 — Select categories and rules {#S6}

- **Do:** run with one category, with one rule, and with two categories.

```sh
. "$JLIB"
cd "$JROOT/work/j02"
sv_run "" sv.out "$SLOPVAC" lint docs/a.md --category prose-inflation; cat sv.out | grep -E '^docs/a\.md:[0-9]+' | awk '{print $3}' | sort -u
echo ---
sv_run "" sv.out "$SLOPVAC" lint docs/a.md --category core:orwell.unsupported-evaluative; cat sv.out | grep -E '^docs/a\.md:[0-9]+' | awk '{print $3}' | sort -u
echo ---
sv_run "" sv.out "$SLOPVAC" lint docs/a.md --category prose-inflation --category orwell; cat sv.out | grep -E '^docs/a\.md:[0-9]+' | awk '{print $3}' | sort -u
```

- **Expect:** each of the three runs prints `exit=1`. The first list holds only `core:prose-inflation.slop-lexicon`. The second list holds only `core:orwell.unsupported-evaluative`. The third list holds both of those ids and no other.
- **Expect (negative):** no list holds `core:spelling.locale-variant` or `core:prose-craft.first-person-plural`, because neither is selected.
- **Trace:** `docs/reference/cli.md` (`--category`: run only these categories or rules, repeatable).

### S7 — Disable categories and rules {#S7}

- **Do:** disable one category and one rule, and read the report and the exit code.

```sh
cd "$JROOT/work/j02"
rc=0; "$SLOPVAC" lint docs/a.md --disable prose-inflation --disable core:orwell.unsupported-evaluative || rc=$?; echo "exit=$rc"
```

- **Expect:** the report lists no finding for `prose-inflation` and none for `core:orwell.unsupported-evaluative`. It still lists `core:prose-craft.first-person-plural`. It lists no `core:spelling.locale-variant` finding, because the spelling rule ships off. The file line is `docs/a.md: PASS` and the exit code is 0.
- **Expect (negative):** the disabled rules do not appear as findings, as errors in the gate lines or in the summary counts.
- **Trace:** `docs/reference/cli.md` (`--disable`), `docs/contract/config.md` section 4.

### S8 — Fail below a minimum score {#S8}

- **Do:** lint with the same two categories disabled and two minimum scores. The score of the file is 80.0 with that selection.

```sh
. "$JLIB"
cd "$JROOT/work/j02"
D="--disable prose-inflation --disable orwell"
sv_run "min 85" rc.out "$SLOPVAC" lint docs/a.md $D --min-score 85; cat rc.out | grep -E 'score|FAIL|PASS' | head -3
sv_run "min 75" rc.out "$SLOPVAC" lint docs/a.md $D --min-score 75; cat rc.out | grep -E '^docs/a\.md: (PASS|FAIL)'
```

- **Expect:** the first run prints `docs/a.md: FAIL score 80.0` and a gate line `score 80.0, minimum 85.0`, and exits 1. The second run prints `docs/a.md: PASS score 80.0` and exits 0.
- **Expect (negative):** the second run prints no gate line.
- **Trace:** `docs/reference/cli.md` (`--min-score`: fail below this 0-100 score).

### S9 — Fail above a density limit {#S9}

- **Do:** lint two files that carry the same warning (`We think`). `w.md` has 60 words, the density floor. `w59.md` has 59 words, one under it. Set the score gate to 0 so that only the density gate can fail. Run `w.md` with a low limit and with a high one, and run `w59.md` with the low limit.

```sh
. "$JLIB"
cd "$JROOT/work/j02"
sv_run "w.md limit 1" rc.out "$SLOPVAC" lint w.md --min-score 0 --max-per-100-words 1; cat rc.out | tail -3
sv_run "w.md limit 1000" rc.out "$SLOPVAC" lint w.md --min-score 0 --max-per-100-words 1000; cat rc.out | tail -2
sv_run "w59.md limit 1" rc.out "$SLOPVAC" lint w59.md --min-score 0 --max-per-100-words 1; cat rc.out | tail -2
```

- **Expect:** `w.md` has 12 warnings in 60 words, a weighted density of 10 per 100 words. The first run prints `w.md: FAIL`, a gate line that names the density limit, and exits 1. The second run prints `w.md: PASS` and exits 0. The third run prints `w59.md: PASS` and exits 0, because a document under 60 words has no density.
- **Expect (negative):** the second and third runs print no gate line.
- **Trace:** `docs/reference/cli.md` (`--max-per-100-words`: fail above this severity-weighted density), `docs/contract/config.md` section 1.2 (`max_total_per_100_words`), `docs/contract/profiles.md` section 2, `docs/contract/lint-report.md` (documents under 60 words have no density).

### S10 — Pick the spelling locale {#S10}

- **Do:** turn the spelling rule on with a `spell.toml` that sets it to `warning`, because it ships off. Then lint the file with US spellings and the file with a British spelling under each locale.

```sh
. "$JLIB"
cd "$JROOT/work/j02"
printf 'schema_version = 3\n\n[rules]\n"core:spelling.locale-variant" = "warning"\n' > spell.toml
for l in en-US en-GB und; do sv_run "$l" sv.out "$SLOPVAC" lint us.md docs/a.md --config spell.toml --locale "$l" --category spelling; grep -E 'spelling' sv.out | sed -E 's/^[^ ]+ [a-z]+ [^ ]+ //' | tr '\n' '|'; echo; done
sv_run "xx" rc.out "$SLOPVAC" lint us.md --locale xx; cat rc.out | head -1
```

- **Expect:** each locale run prints `<locale> exit=0`, and `--locale xx` prints `xx exit=2`. The `en-US` line holds `Use the en-US spelling "color".`, for the British `colour` in `docs/a.md`. The `en-GB` line holds `Use the en-GB spelling "behaviour".`, `"centre"` and `"grey"` messages, and none for `colour`. The `und` line is empty. `--locale xx` prints an `error[usage]` line and `xx exit=2`.
- **Expect (negative):** the `und` line holds no spelling finding at all.
- **Trace:** `docs/reference/cli.md` (`--locale`: en-US, en-GB, or und to disable), `docs/contract/config.md` section 1.2.

### S11 — Scope findings to lines added since a revision {#S11}

- **Do:** commit a new line with a finding, then lint the directory with `--diff-base HEAD~1`.

```sh
. "$JLIB"
cd "$JROOT/work/j02"
printf '\nThis seamless step is new.\n' >> docs/a.md
git add -A; git -c user.email=a@b.c -c user.name=journey commit -qm second
sv_run "" rc.out "$SLOPVAC" lint docs --diff-base HEAD~1; cat rc.out | grep -E '^(docs|error)' | cut -d' ' -f1-3
```

- **Expect:** the report lists findings at `docs/a.md:5:` only, which is the added line, and exits 1.
- **Expect (negative):** no finding names line 3 of `docs/a.md`, which the base commit already held, and no finding names `docs/b.md`.
- **Trace:** `docs/reference/cli.md` (`--diff-base`: scope findings to lines added in REV...HEAD), `docs/contract/compat/dispositions.toml` (`behavior:diff-base-changed-lines`, disposition preserve).

### S12 — Scope findings to the working tree {#S12}

- **Do:** make an unstaged edit, a staged edit and an untracked file, then lint with `--diff-working-tree`.

```sh
. "$JLIB"
cd "$JROOT/work/j02"
printf '\nThe unstaged line is robust.\n' >> docs/a.md
printf '\nThe staged line is seamless.\n' >> docs/b.md; git add docs/b.md
printf 'An untracked file that leverages a robust parser.\n' > docs/new.md
sv_run "" rc.out "$SLOPVAC" lint docs --diff-working-tree; cat rc.out | grep -E '^(docs|error)' | cut -d' ' -f1-3
```

- **Expect:** the report lists findings in `docs/a.md` on the unstaged line, in `docs/b.md` on the staged line and in `docs/new.md` on line 1, and exits 1.
- **Expect (negative):** no finding names a line of `docs/a.md` that is not in the diff, such as line 3, which holds `leverage`.
- **Trace:** `docs/reference/cli.md` (`--diff-working-tree`: staged, unstaged and untracked changes), `docs/contract/compat/dispositions.toml` (`behavior:diff-working-tree-staged`, `-unstaged` and `-untracked`).

### S13 — Apply safe replacements {#S13}

- **Do:** copy the file with the British spelling and the em dash, run `--fix` on the copy with `spell.toml` (the spelling rule ships off), and compare it with the original.

```sh
. "$JLIB"
cd "$JROOT/work/j02"
cp f.md fix.md
printf 'schema_version = 3\n\n[rules]\n"core:spelling.locale-variant" = "warning"\n' > spell.toml
sv_run "" rc.out "$SLOPVAC" lint fix.md --config spell.toml --fix; cat rc.out | grep -E '^fix\.md'
rc=0; diff f.md fix.md || rc=$?; echo "diff exit=$rc"
printf '# Clean\n\nThe parser reads one file and prints a count.\n' > clean-fix.md; cp clean-fix.md clean-fix.orig
rc=0; "$SLOPVAC" lint clean-fix.md --fix > /dev/null || rc=$?; echo "clean fix exit=$rc"; cmp clean-fix.md clean-fix.orig && echo "clean file unchanged"
```

- **Expect:** `diff` shows one changed line, in which `colour` became `color`. The report that follows lists no spelling finding for `fix.md`. The exit code reflects the findings that remain. The clean fixture, which this step creates, exits 0 and is unchanged.
- **Expect (negative):** the file keeps its other words, and the fix writes no backup file next to it.
- **Trace:** `docs/reference/cli.md` (`--fix`: apply safe replacements).

### S14 — Show categories with no findings {#S14}

- **Do:** write a new clean file that no earlier step touches, lint it with and without `--verbose` in `text` and in `pretty`, record the four exit codes, and compare the outputs by content.

```sh
. "$JLIB"
cd "$JROOT/work/j02"
printf '# Clean\n\nThe parser reads one file and prints a count.\n' > clean-verbose.md
sv_run "text" v0.txt "$SLOPVAC" lint clean-verbose.md
sv_run "text verbose" v1.txt "$SLOPVAC" lint clean-verbose.md --verbose
sv_run "pretty" vp0.txt "$SLOPVAC" lint clean-verbose.md --format pretty
sv_run "pretty verbose" vp1.txt "$SLOPVAC" lint clean-verbose.md --format pretty --verbose
cmp v0.txt v1.txt && echo "text: same bytes" || echo "text: different bytes"
cmp vp0.txt vp1.txt && echo "pretty: same bytes" || echo "pretty: different bytes"
grep -cE '^clean-verbose\.md:[0-9]+:[0-9]+ ' v0.txt v1.txt || true
grep -cE '^ *[0-9]+:[0-9]+ +(error|warning|suggestion)' vp0.txt vp1.txt || true
grep -c 'ai-residue' v1.txt vp1.txt || true
```

- **Expect:** all four runs print `exit=0`. No file holds a finding row, so every `grep -cE` count is `0`. The `--verbose` output differs from the output without the flag: `text: different bytes` and `pretty: different bytes` print. The verbose files name categories that have no finding, such as `ai-residue`, so both `ai-residue` counts are above 0.
- **Expect (negative):** the verbose run adds no finding row, and its exit code is the same as the run without the flag.
- **Trace:** `docs/reference/cli.md` (`--verbose`: show categories with no findings).

### S15 — Explain the resolved config {#S15}

- **Do:** print the resolved settings as text and as JSON, then combine the flag with options that it does not support.

```sh
. "$JLIB"
cd "$JROOT/work/j02"
sv_run "text" rc.out "$SLOPVAC" lint docs/a.md --explain-config; cat rc.out | sed -n '1,2p;/^profile.name/p'
sv_run "" sv.out "$SLOPVAC" lint docs/a.md docs/b.md --explain-config --format json; cat sv.out | "$VENV/bin/python" -c 'import json,sys; d=json.load(sys.stdin); print(d["schema_version"], [i["path"] for i in d["inputs"]], d["inputs"][0]["config_root"], d["inputs"][0]["profile"])'
sv_run "option" rc.out "$SLOPVAC" lint docs/a.md --explain-config --min-score 5; cat rc.out | head -1
sv_run "format" rc.out "$SLOPVAC" lint docs/a.md --explain-config --format sarif; cat rc.out | head -1
```

- **Expect:** the text run prints the heading `docs/a.md`, then `config root: .`, then a `profile.name = "normal"` line with its origin in brackets, and `text exit=0`. The JSON line starts with `3`, lists `['docs/a.md', 'docs/b.md']` in argument order, and gives `.` as the config root. The option run prints `error[explain-config-option-unsupported]` and `option exit=2`. The format run prints `error[explain-config-format-unsupported]` and `format exit=2`.
- **Expect (negative):** neither run prints a finding, a PASS or FAIL line or a summary, because `--explain-config` lints nothing.
- **Trace:** `docs/contract/config.md` section 1.4.1.

### S16 — Write the report to a file {#S16}

- **Do:** write the report with `--out`, with no format, and then with `--json`.

```sh
cd "$JROOT/work/j02"
rc=0; "$SLOPVAC" lint docs/a.md --out r.html || rc=$?; echo "html exit=$rc"
head -c 15 r.html; echo
rc=0; "$SLOPVAC" lint docs/a.md --json --out r.json || rc=$?; echo "json exit=$rc"
"$VENV/bin/python" -c 'import json; d=json.load(open("r.json")); print(d["schema_version"], d["summary"]["passed"])'
```

- **Expect:** each run prints one line that names its output file and exits 1, because the gate fails. `r.html` starts with `<!doctype html>`. The JSON file parses, with schema version 3 and `passed` false.
- **Expect (negative):** standard output holds no finding lines, because the report went to the file.
- **Trace:** `docs/reference/cli.md` (`--out`, `--format`), `docs/contract/policies.md` section 2.2 (`html` when `--out` names no format, so `--json --out r.json` writes JSON).

### S17 — Open the HTML report {#S17}

- **Do:** run `--open`. The recipe puts a stub opener first on `PATH` and in `BROWSER`, so that no browser starts, and the stub appends the report path to `$JROOT/open.record`. Then combine `--open` with `--json`.

```sh
. "$JLIB"
cd "$JROOT/work/j02"
rm -f "$JROOT/open.record"
sv_run "open" rc.out "$SLOPVAC" lint docs/a.md --open; cat rc.out | sed 's/^report: .*/report: <file>/'
wc -l < "$JROOT/open.record" | tr -d ' '
head -c 15 "$(tail -1 "$JROOT/open.record")"; echo
case "$(tail -1 "$JROOT/open.record")" in "$(cd "$TMPDIR" && pwd -P)"/*) echo "report in TMPDIR";; *) echo "REPORT OUTSIDE TMPDIR";; esac
sv_run "json" rc.out "$SLOPVAC" lint docs/a.md --open --json; cat rc.out | head -1
wc -l < "$JROOT/open.record" | tr -d ' '
```

- **Expect:** the first run prints `open exit=1`. The record holds 1 line, the path of an HTML report, and that file starts with `<!doctype html>`. `report in TMPDIR` prints, because `TMPDIR` is in scratch. The second run prints `json exit=2` and an `error[usage]: --open shows an HTML report` line, and the record still holds 1 line.
- **Expect (negative):** the second run opens nothing: the record gains no line.
- **Trace:** `docs/reference/cli.md` (`--open`), `docs/contract/policies.md` section 2.2 (`--open` takes `--html` and refuses every other shorthand).

## Success criteria

- SC1: The 17 steps give the exit code that each Expect names, and 0, 1 and 2 each appear at least once.
- SC2: Steps S1 to S5 list findings only at the files and lines that each Expect names, and no step lists a finding in `docs/b.md` or `docs/c.txt`.
- SC3: Steps S6 to S10 change the selection or the gate as stated. Each list or gate line named in an Expect is present, and no other rule id appears.
- SC4: Steps S11 and S12 scope the report to the changed lines, and the report of S11 holds 1 file and 1 line.
- SC5: Steps S13 to S17 leave the clean file unchanged and write files only at the paths that the steps name.

## Known gaps

- G1: The `--open` steps use the stub opener of the recipe. It proves that slopvac passes the report path to the opener. It does not prove that a real browser shows the page. Unconfirmed.
- G2: The document cap of policies section 1.9 is checked in J05, so this journey does not repeat it. Unconfirmed.
- G3: The steps do not check how a symlink, a FIFO or a binary file as a target behaves. Binary and office inputs belong to J13. Unconfirmed.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
