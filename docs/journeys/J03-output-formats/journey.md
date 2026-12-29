---
id: J03
title: Choose a report format
version: 4
status: draft
last_reviewed: 2026-12-13
actors: [cli-user, ci-maintainer]
surfaces: [output-formats]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/contract/lint-report.md, docs/contract/policies.md#22-text-that-does-not-depend-on-sight, docs/contract/policies.md#23-accessible-html-report, docs/reference/cli.md]
---

## Goal

A user or a CI job asks `slopvac lint` for a report in each format. Done means each format writes a report that its consumer accepts, each shorthand flag gives the same bytes as its `--format` value, and the default format follows the rule in `slopvac lint --help`.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$VENV` and `$SLOPVAC` from that recipe.
- P2: The host is macOS, or Linux with util-linux `script`. Step S13 runs through `lib/pty.sh` (`sh "$SV_PTY" CMD...`) to get a pseudo-terminal; its exit status is that of `CMD` when `CMD` exits normally. The fixtures come from this block. `a.md` and `r&d.md` hold findings, and `b.md` is clean. The name `r&d.md` carries a character that XML and HTML must escape.

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
JREP="$(dirname "$JLIB")/jreport.py"
J="$JROOT/work/j03"; rm -rf "$J"; mkdir -p "$J"; cd "$J"
printf '# Guide\n\nWe leverage a robust parser. The cafe has a colour theme.\n' > a.md
printf '# Clean\n\nThe parser reads one file and prints a count.\n' > b.md
printf '# R and D\n\nThe seamless step is "robust" & <fast>.\n' > 'r&d.md'
```

- P3: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh` in the checkout under test. The steps source it. It defines `SV_PTY`, the path of `lib/pty.sh`, and `sv_run LABEL OUT CMD...`, which runs `CMD` with standard output and standard error in the file `OUT`, prints `LABEL exit=N` (`exit=N` for an empty label) and never stops the `set -e` session. A step filters `OUT` after it, so a pipe never hides the exit status of the CLI.

- P4: `JREP` is `lib/jreport.py` next to `sv.sh`, which the block of P2 sets. `"$VENV/bin/python" "$JREP" get FILE KEY...` prints the JSON value at each dotted key of a report, and `codes FILE` prints the message id of each `error[...]`, `warning[...]` or `notice[...]` line. No step reads message text. The human formats `text`, `pretty` and `full` have no schema, so the steps that check them count lines of the documented row shape (`path:line:column severity rule`) and compare the count with the JSON report.
- P5: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 -- Print findings as text {#S1}

- **Do:** lint the three files with `--format text`. Count the finding lines, and compare the count with the JSON summary.

```sh
. "$JLIB"
cd "$JROOT/work/j03"
rc=0; "$SLOPVAC" lint a.md b.md 'r&d.md' --format text > t.txt || rc=$?; echo "exit=$rc"
grep -cE '^[^ ]+:[0-9]+:[0-9]+ (error|warning|suggestion) [a-z0-9-]+:[a-z0-9-]+\.[a-z0-9-]+ ' t.txt || true
rc=0; "$SLOPVAC" lint a.md b.md 'r&d.md' --format json > t.json || rc=$?; echo "exit=$rc"
"$VENV/bin/python" "$JREP" get t.json summary.findings summary.documents
grep -cE '^b\.md:[0-9]+:[0-9]+ ' t.txt || true
```

- **Expect:** both status lines print `exit=1`. The row count of `t.txt` equals `summary.findings` of the JSON report (4 for these fixtures), and the JSON report counts `3` documents. The row count for `b.md` is `0`.
- **Expect (negative):** `t.txt` holds no escape byte and no padding between the fields.
- **Trace:** `docs/contract/lint-report.md` ("Human formats", `text`).

### S2 -- Print findings as pretty {#S2}

- **Do:** lint with `--format pretty` on a pipe.

```sh
cd "$JROOT/work/j03"
rc=0; "$SLOPVAC" lint a.md b.md --format pretty > p.txt || rc=$?; echo "exit=$rc"
grep -cE '^(FAIL|PASS)  a\.md: ' p.txt || true; grep -cE '^(FAIL|PASS)  b\.md: ' p.txt || true
grep -cE '^ *[0-9]+:[0-9]+ +(error|warning|suggestion) ' p.txt || true
"$SLOPVAC" lint a.md b.md --json > p.json || true; "$VENV/bin/python" "$JREP" get p.json summary.findings
```

- **Expect:** the exit code is 1. Each document has one header line that starts with `FAIL` or `PASS`, two spaces and its path, so both header counts are `1`. A summary block for the whole run comes first. The row count, where each row starts with the line and column, equals `summary.findings` of the JSON report (3).
- **Expect (negative):** `p.txt` holds no escape byte, because standard output is a pipe.
- **Trace:** `docs/contract/policies.md` section 2.2 (`pretty`), `docs/contract/lint-report.md`.

### S3 -- Print findings as full {#S3}

- **Do:** lint with `--format full` and read the quoted source.

```sh
cd "$JROOT/work/j03"
rc=0; "$SLOPVAC" lint a.md --format full > f.txt || rc=$?; echo "exit=$rc"
grep -c -- '--> a.md:3:' f.txt || true
grep -c 'We leverage a robust parser' f.txt || true
grep -cE '^ *\| *\^+' f.txt || true
```

- **Expect:** the exit code is 1. The output has at least one `--> a.md:3:` location line. The quoted source line `We leverage a robust parser.` appears at least once. At least one caret line follows a quoted line.
- **Expect (negative):** the output has no escape byte on a pipe.
- **Trace:** `docs/contract/policies.md` section 2.2 (`full`), `docs/contract/lint-report.md`.

### S4 -- Write JSON {#S4}

- **Do:** write JSON with `--format json` and with `--json`, and compare the bytes. Parse the report.

```sh
. "$JLIB"
cd "$JROOT/work/j03"
sv_run "format" j1.json "$SLOPVAC" lint a.md b.md --format json
sv_run "shorthand" j2.json "$SLOPVAC" lint a.md b.md --json
cmp j1.json j2.json && echo "same bytes"
"$VENV/bin/python" - <<'EOF'
import json
d = json.load(open("j1.json"))
s = d["summary"]
print(d["schema_version"], s["documents"], s["passed"], s["findings"] == sum(len(x["findings"]) for x in d["documents"]))
print([(x["path"], x["gate"]["passed"]) for x in d["documents"]])
f = d["documents"][0]["findings"][0]
print(sorted(k for k in ("rule_id", "severity", "line", "column", "message", "help_url") if k in f))
for u in sorted((x["rule_id"], x["help_url"]) for doc in d["documents"] for x in doc["findings"]): print(*u)
EOF
```

- **Expect:** `format exit=1` and `shorthand exit=1` print, and `same bytes` prints. The first Python line is `3 2 False True`. The second line is `[('a.md', False), ('b.md', True)]`. The third line is `['column', 'help_url', 'line', 'message', 'rule_id', 'severity']`. The findings of these fixtures all come from rules of the built-in plugin `core`, so each carries the `help_url` of its rule page, and the three lines after it are `core:prose-craft.first-person-plural https://slopvac.dev/v3/rules/prose-craft/first-person-plural/` and `core:prose-inflation.slop-lexicon https://slopvac.dev/v3/rules/prose-inflation/slop-lexicon/` twice.
- **Expect (negative):** the output holds no text before or after the JSON document, so it parses as one value.
- **Trace:** `docs/contract/lint-report.md` ("Read a report"), `docs/reference/cli.md` (`--json`).

### S5 -- Write GitHub annotations {#S5}

- **Do:** write annotations with `--format github` and `--github`, and compare the bytes.

```sh
. "$JLIB"
cd "$JROOT/work/j03"
sv_run "format" g1.txt "$SLOPVAC" lint a.md b.md --format github
sv_run "shorthand" g2.txt "$SLOPVAC" lint a.md b.md --github
cmp g1.txt g2.txt && echo "same bytes"
grep -cE '^::(error|warning|notice) file=a\.md,line=[0-9]+,col=[0-9]+,title=[^:]+::' g1.txt || true
sv_run "" sv.out "$SLOPVAC" lint a.md b.md --format json; cat sv.out | "$VENV/bin/python" -c 'import json,sys; print(json.load(sys.stdin)["summary"]["findings"])'
grep -c '^::' g1.txt || true
```

- **Expect:** every helper line prints `exit=1` and `same bytes` prints. The two final counts are equal, and the count of `a.md` annotations is above 0. Each title carries the rule id with the colon escaped as `%3A`.
- **Expect (negative):** no annotation names `b.md`, which is clean.
- **Trace:** `docs/contract/lint-report.md` ("Root notices in other formats").

### S6 -- Write SARIF {#S6}

- **Do:** write SARIF with `--format sarif` and `--sarif`, compare the bytes, and parse the log.

```sh
. "$JLIB"
cd "$JROOT/work/j03"
sv_run "format" s1.json "$SLOPVAC" lint a.md b.md --format sarif
sv_run "shorthand" s2.json "$SLOPVAC" lint a.md b.md --sarif
cmp s1.json s2.json && echo "same bytes"
"$VENV/bin/python" - <<'EOF'
import json
d = json.load(open("s1.json"))
run = d["runs"][0]
n = len(run["results"])
r = run["results"][0]
print(d["version"], run["tool"]["driver"]["name"], n)
print(r["ruleId"].startswith("core:"), r["locations"][0]["physicalLocation"]["artifactLocation"]["uri"], r["locations"][0]["physicalLocation"]["region"]["startLine"] >= 1)
EOF
```

- **Expect:** `format exit=1` and `shorthand exit=1` print, and `same bytes` prints. The first line starts with `2.1.0 slopvac` and ends with the finding count, which is above 0. The second line is `True a.md True`.
- **Expect (negative):** no result names `b.md`.
- **Trace:** `docs/contract/lint-report.md` ("SARIF"), `docs/reference/cli.md` (`--sarif`).

### S7 -- Write reviewdog diagnostics {#S7}

- **Do:** write `rdjsonl` with `--format rdjsonl` and `--rdjsonl`, compare the bytes, and parse each line.

```sh
. "$JLIB"
cd "$JROOT/work/j03"
sv_run "format" r1.jsonl "$SLOPVAC" lint a.md b.md --format rdjsonl
sv_run "shorthand" r2.jsonl "$SLOPVAC" lint a.md b.md --rdjsonl
cmp r1.jsonl r2.jsonl && echo "same bytes"
"$VENV/bin/python" - <<'EOF'
import json
rows = [json.loads(l) for l in open("r1.jsonl") if l.strip()]
print(len(rows), {r["location"]["path"] for r in rows}, {r["severity"] for r in rows} <= {"ERROR", "WARNING", "INFO"})
print(all("message" in r and r["code"]["value"].startswith("core:") for r in rows))
EOF
```

- **Expect:** `format exit=1` and `shorthand exit=1` print, and `same bytes` prints. The first line is `<n> {'a.md'} True` with `<n>` above 0. The second line is `True`.
- **Expect (negative):** no line is blank or holds more than one JSON value, and no row names `b.md`.
- **Trace:** `docs/contract/lint-report.md` ("Root notices in other formats", `rdjsonl` row), `docs/reference/cli.md` (`--rdjsonl`).

### S8 -- Write Code Climate issues {#S8}

- **Do:** write `codeclimate` with `--format codeclimate` and `--codeclimate`, compare the bytes, and parse the array.

```sh
. "$JLIB"
cd "$JROOT/work/j03"
sv_run "format" c1.json "$SLOPVAC" lint a.md b.md --format codeclimate
sv_run "shorthand" c2.json "$SLOPVAC" lint a.md b.md --codeclimate
cmp c1.json c2.json && echo "same bytes"
"$VENV/bin/python" - <<'EOF'
import json
a = json.load(open("c1.json"))
print(type(a).__name__, len(a), {i["location"]["path"] for i in a})
print(all(i["check_name"].startswith("core:") and i["fingerprint"] and i["location"]["lines"]["begin"] >= 1 for i in a))
EOF
```

- **Expect:** `format exit=1` and `shorthand exit=1` print, and `same bytes` prints. The first line is `list <n> {'a.md'}` with `<n>` above 0. The second line is `True`.
- **Expect (negative):** the file holds one JSON array and no other text, and no issue names `b.md`.
- **Trace:** `docs/contract/lint-report.md` ("Root notices in other formats", `codeclimate` row, "Fingerprints").

### S9 -- Write JUnit XML {#S9}

- **Do:** write `junit` for the three files with `--format junit` and `--junit`, compare the bytes, and parse the XML.

```sh
. "$JLIB"
cd "$JROOT/work/j03"
sv_run "format" u1.xml "$SLOPVAC" lint a.md b.md 'r&d.md' --format junit
sv_run "shorthand" u2.xml "$SLOPVAC" lint a.md b.md 'r&d.md' --junit
cmp u1.xml u2.xml && echo "same bytes"
"$VENV/bin/python" - <<'EOF'
import xml.etree.ElementTree as ET
root = ET.parse("u1.xml").getroot()
print(root.tag, [(s.get("name"), s.get("failures")) for s in root.iter("testsuite")])
print(len(list(root.iter("testcase"))))
EOF
grep -c 'r&amp;d.md' u1.xml || true
```

- **Expect:** `format exit=1` and `shorthand exit=1` print, and `same bytes` prints. The parse succeeds. The root tag is `testsuites`. The suites are `a.md`, `b.md` and `r&d.md`, and `b.md` has `failures` equal to `0` while the other two have `failures` above 0. The test case count is above 0, and the last command prints a count above 0.
- **Expect (negative):** the file holds no raw `&` before a name character, because the path is escaped.
- **Trace:** `docs/contract/lint-report.md` ("Root notices in other formats", `junit` row), `docs/reference/cli.md` (`--junit`).

### S10 -- Write Checkstyle XML {#S10}

- **Do:** write `checkstyle` for the three files with `--format checkstyle` and `--checkstyle`, compare the bytes, and parse the XML.

```sh
. "$JLIB"
cd "$JROOT/work/j03"
sv_run "format" k1.xml "$SLOPVAC" lint a.md b.md 'r&d.md' --format checkstyle
sv_run "shorthand" k2.xml "$SLOPVAC" lint a.md b.md 'r&d.md' --checkstyle
cmp k1.xml k2.xml && echo "same bytes"
"$VENV/bin/python" - <<'EOF'
import xml.etree.ElementTree as ET
root = ET.parse("k1.xml").getroot()
print(root.tag, root.get("version"), [(f.get("name"), len(list(f.iter("error")))) for f in root.iter("file")])
e = next(root.iter("error"))
print(sorted(e.attrib))
EOF
```

- **Expect:** `format exit=1` and `shorthand exit=1` print, and `same bytes` prints. The root tag is `checkstyle`. Each input has one `file` element, in argument order: `a.md` and `r&d.md` with an error count above 0, and `b.md` with `0`. The attribute list of an `error` holds `column`, `line`, `message`, `severity` and `source`.
- **Expect (negative):** the `b.md` element holds no `error`, and the parse does not fail on the `&` in `r&d.md`.
- **Trace:** `docs/contract/lint-report.md` ("Root notices in other formats", `checkstyle` row), `docs/reference/cli.md` (`--checkstyle`).

### S11 -- Write Markdown {#S11}

- **Do:** write `markdown` with `--format markdown` and `--markdown`, compare the bytes, and count the table rows.

```sh
. "$JLIB"
cd "$JROOT/work/j03"
sv_run "format" m1.md "$SLOPVAC" lint a.md b.md --format markdown
sv_run "shorthand" m2.md "$SLOPVAC" lint a.md b.md --markdown
cmp m1.md m2.md && echo "same bytes"
sed -n '1p;3p' m1.md
grep -cE '^\| [0-9]+:[0-9]+ \| (error|warning|suggestion) \|' m1.md || true
sv_run "" sv.out "$SLOPVAC" lint a.md b.md --format json; cat sv.out | "$VENV/bin/python" -c 'import json,sys; print(json.load(sys.stdin)["summary"]["findings"])'
```

- **Expect:** `format exit=1` and `shorthand exit=1` print, the JSON count call prints `exit=1`, and `same bytes` prints. The first line is the level-1 heading `# slopvac report`, and the third line starts with the bold verdict `**FAIL**`. The row count equals the JSON finding count.
- **Expect (negative):** the document has no escape byte and no HTML tag from the findings.
- **Trace:** `docs/contract/lint-report.md` ("Root notices in other formats", `markdown, html` row), `docs/reference/cli.md` (`--markdown`).

### S12 -- Write HTML {#S12}

- **Do:** write `html` with `--format html` and `--html`, compare the bytes, and check the structure that policies section 2.3 requires.

```sh
. "$JLIB"
cd "$JROOT/work/j03"
sv_run "format" h1.html "$SLOPVAC" lint a.md b.md 'r&d.md' --format html
sv_run "shorthand" h2.html "$SLOPVAC" lint a.md b.md 'r&d.md' --html
cmp h1.html h2.html && echo "same bytes"
head -c 15 h1.html; echo
grep -c '<html lang="en">' h1.html || true
grep -o '<h1' h1.html | wc -l
target=$(grep -o '<a class="skip" href="#[^"]*"' h1.html | sed 's/.*href="#//; s/"$//'); echo "skip target=${target:-none}"
grep -c "id=\"${target:-none}\"" h1.html || true
grep -c '<main' h1.html || true
grep -ciE '<script|src="http|href="http|@import|url\(http' h1.html || true
grep -c 'r&amp;d.md' h1.html || true
```

- **Expect:** `format exit=1` and `shorthand exit=1` print, and `same bytes` prints. The file starts with `<!doctype html>`. The counts for `lang="en"`, the single `<h1`, `<main` and the escaped path are each at least 1, and the `<h1` count is exactly 1. The skip link is checked by its target, not its wording: `skip target=findings` prints, and the next count, of elements with `id="findings"`, is exactly 1, so the link points at an element that exists. The count of scripts and remote resources is 0.
- **Expect (negative):** the page has no JavaScript and no remote font, script or image.
- **Trace:** `docs/contract/policies.md` section 2.3, `docs/reference/cli.md` (`--html`).

### S13 -- Follow the default format rule {#S13}

- **Do:** run `lint` with no format on a pipe, with `--out`, with `--open`, and on a terminal. Then give a shorthand beside `--format`, two shorthands, and `--open` with a shorthand other than `--html`.

```sh
. "$JLIB"
cd "$JROOT/work/j03"
rm -f "$JROOT/open.record"
sv_run "default" d0.txt "$SLOPVAC" lint a.md
sv_run "format text" d1.txt "$SLOPVAC" lint a.md --format text
cmp d0.txt d1.txt && echo "pipe default is text"
sv_run "out" sv.out "$SLOPVAC" lint a.md --out o1.out; head -c 15 o1.out; echo " <- --out default"
sv_run "json out" sv.out "$SLOPVAC" lint a.md --json --out o2.out; head -c 1 o2.out; echo " <- --json --out"
sv_run "open" sv.out "$SLOPVAC" lint a.md --open; cat sv.out | sed 's/^report: .*/report: <file>/'
wc -l < "$JROOT/open.record" | tr -d ' '
head -c 15 "$(tail -1 "$JROOT/open.record")"; echo " <- --open default"
case "$(tail -1 "$JROOT/open.record")" in "$(cd "$TMPDIR" && pwd -P)"/*) echo "report in TMPDIR";; *) echo "REPORT OUTSIDE TMPDIR";; esac
sv_run "terminal" sv.out env NO_COLOR=1 TERM=xterm-256color sh "$SV_PTY" "$SLOPVAC" lint a.md </dev/null; tr -d '\004\010\r' < sv.out | grep -cE '^(FAIL|PASS)  a\.md: ' || true; tr -d '\004\010\r' < sv.out | grep -cE '^a\.md:[0-9]+:[0-9]+ ' || true
sv_run "terminal text" sv.out env NO_COLOR=1 TERM=xterm-256color sh "$SV_PTY" "$SLOPVAC" lint a.md --format text </dev/null; tr -d '\004\010\r' < sv.out | grep -cE '^a\.md:[0-9]+:[0-9]+ (error|warning|suggestion) ' || true
sv_run "shorthand+format" rc.out "$SLOPVAC" lint a.md --json --format text; "$VENV/bin/python" "$JREP" codes rc.out
sv_run "two shorthands" rc.out "$SLOPVAC" lint a.md --json --sarif; "$VENV/bin/python" "$JREP" codes rc.out
sv_run "open+sarif" rc.out "$SLOPVAC" lint a.md --open --sarif; "$VENV/bin/python" "$JREP" codes rc.out
wc -l < "$JROOT/open.record" | tr -d ' '
sv_run "--full" rc.out "$SLOPVAC" lint a.md --full; "$VENV/bin/python" "$JREP" codes rc.out
```

- **Expect:** `default exit=1` and `format text exit=1` print, and `pipe default is text` prints. The `--out` and `--json --out` runs print `out exit=1` and `json out exit=1`. The `--open` run prints `open exit=1`, the opener record holds 1 line, which is a path under `$TMPDIR` (`report in TMPDIR` prints), and the record still holds 1 line after the invalid `--open --sarif` call. Both terminal runs print `exit=1`. The `--out` file starts with `<!doctype html>`. The `--json --out` file starts with `{`. The `--open` run writes an HTML file, and its first bytes are `<!doctype html>`. The terminal run with no format, with `NO_COLOR=1` so that no escape bytes split a line, prints `1` `pretty` header line for `a.md` and `0` rows of the `text` form. The terminal run with `--format text` prints 3 rows of the `text` form, one per finding of `a.md`. The four invalid calls each print the code `usage` and exit 2, so `--full` is not a shorthand.
- **Expect (negative):** the run with `--out` and no format writes no `text` lines to the file, and the terminal run does not print the `text` form. Step S5 of J01 covers `--color always` on a pipe.
- **Trace:** `slopvac lint --help` (`--format`), `docs/contract/policies.md` section 2.2 (format order), `docs/contract/lint-report.md` ("Human formats").

### S14 -- Write an empty report for a clean file {#S14}

- **Do:** lint only the clean file in every machine format, and check the exit code and the empty result.

```sh
cd "$JROOT/work/j03"
for f in text json github sarif rdjsonl codeclimate junit checkstyle markdown html; do rc=0; "$SLOPVAC" lint b.md --format "$f" > e.$f || rc=$?; echo "$f exit=$rc bytes=$(wc -c < e.$f | tr -d ' ')"; done
"$VENV/bin/python" - <<'EOF'
import json
import xml.etree.ElementTree as ET
d = json.load(open("e.json")); print(d["summary"]["findings"], d["summary"]["passed"])
print(len(json.load(open("e.sarif"))["runs"][0]["results"]), json.load(open("e.codeclimate")))
print(ET.parse("e.junit").getroot().tag, ET.parse("e.checkstyle").getroot().tag)
EOF
grep -c . e.github e.rdjsonl || true
```

- **Expect:** every format exits 0. The JSON line is `0 True`. The next line is `0 []`. The XML line is `testsuites checkstyle`. The `github` and `rdjsonl` files hold 0 lines.
- **Expect (negative):** no format prints a `FAIL` verdict or a finding row for the clean file.
- **Trace:** `docs/contract/lint-report.md` ("summary.passed ... exactly when `lint` exits 0").

### S15 -- Select a plugin reporter only through [hooks] {#S15}

- **Do:** ask for the reporter format `plugin:<plugin>:<hook>` with no `[hooks]` table, and give a selector with no hook name. Then list a reporter in `[hooks] reporters` that no installed plugin declares, and select it and another hook.

```sh
. "$JLIB"
cd "$JROOT/work/j03"
sv_run "not listed" rc.out "$SLOPVAC" lint a.md --format plugin:acme:report; "$VENV/bin/python" "$JREP" codes rc.out | sort -u
sv_run "no hook" rc.out "$SLOPVAC" lint a.md --format plugin:acme; "$VENV/bin/python" "$JREP" codes rc.out | sort -u
mkdir -p rep; cp a.md rep/; cd rep
printf 'schema_version = 3\n\n[hooks]\nreporters = ["acme:report"]\n' > slopvac.toml
sv_run "listed, unclaimed" rc.out "$SLOPVAC" lint a.md --format plugin:acme:report --out r.out; "$VENV/bin/python" "$JREP" codes rc.out | sort -u
sv_run "other hook" rc.out "$SLOPVAC" lint a.md --format plugin:acme:other; "$VENV/bin/python" "$JREP" codes rc.out | sort -u
test -e r.out && echo "REPORT WRITTEN" || echo "no report"
```

- **Expect:** `not listed exit=2` prints with the code `hook-not-allowed`. `no hook exit=2` prints with `usage`. `listed, unclaimed exit=2` prints with `config-hook-unclaimed`, because no plugin that the config lists declares the reporter. `other hook exit=2` prints with `hook-not-allowed`, because `reporters` does not list `acme:other`. `no report` prints.
- **Expect (negative):** no call starts a plugin or writes a report, and none exits 0 or 1.
- **Trace:** `docs/contract/config.md` section 1.3.4 (`reporters` lists the reporter hooks that `--format plugin:<plugin>:<hook>` may select; a selector that names an unlisted hook exits 2 with `hook-not-allowed`; every hook is checked before the lint), `docs/reference/cli.md` (`--format`).

### S16 -- Escape plugin text in JSON and SARIF {#S16}

- **Do:** add and trust a data plugin whose rule message holds a right-to-left override (U+202E) and a C1 control (U+0085). Lint a file that the rule matches as `json` and as `sarif`, and count the raw characters and their `\u` escapes in each file.

```sh
cd "$JROOT/work/j03"; rm -rf san; mkdir -p san/sanit/categories; cd san; git init -q
printf 'schema_version = 3\n' > slopvac.toml; printf 'The zorble is here.\n' > a.md
printf 'schema_version = 3\nid = "sanit"\nversion = "1.0.0"\nslopvac_api = 1\nkind = "data"\ndescription = "Journey plugin whose message holds a bidi and a C1 control."\nlicense = "Apache-2.0"\n\n[provides]\ncategories = ["categories/s.json"]\n' > sanit/slopvac-plugin.toml
"$VENV/bin/python" -c 'import json; json.dump({"schema_version": 3, "id": "s", "title": "Sanitizer", "description": "One rule.", "rules": [{"id": "hit", "name": "Hit", "message": "Found {match}\u202e reversed\u0085 next.", "severity": "warning", "match": {"kind": "tokens", "tokens": ["zorble"]}, "citation": {"source": "journey"}}]}, open("sanit/categories/s.json", "w"))'
"$SLOPVAC" plugins add sanit --source ./sanit > /dev/null 2>&1; echo "add exit=$?"
"$SLOPVAC" plugins trust sanit > /dev/null 2>&1; echo "trust exit=$?"
for f in json sarif; do
  rc=0; "$SLOPVAC" lint a.md --format $f --min-score 0 > o.$f 2> /dev/null || rc=$?; echo "$f exit=$rc"
  "$VENV/bin/python" -c 'import sys; b = open("o." + sys.argv[1], "rb").read(); print(sys.argv[1], b.count("\u202e".encode()), b.count("\u0085".encode()), b.count(b"\\u202e") > 0, b.count(b"\\u0085") > 0)' $f
done
"$VENV/bin/python" -c 'import json; d = json.load(open("o.sarif")); print(any("\u202e" in r["message"]["text"] for r in d["runs"][0]["results"]))'
```

- **Expect:** `add exit=0`, `trust exit=0`, `json exit=0` and `sarif exit=0`. Then `json 0 0 True True` and `sarif 0 0 True True`: neither file holds the raw override or the raw C1 byte pair, and each holds both lowercase `\u` escapes. The last line is `True`: a JSON parser reads the override back from the SARIF message.
- **Expect (negative):** neither the JSON report nor the SARIF report writes a raw bidirectional override or C1 control from plugin text.
- **Trace:** `docs/contract/lint-report.md` ("JSON escapes": `lint --format json` and `sarif` spell C1 controls and bidirectional characters as `\uXXXX`), PR #1687.

## Success criteria

- SC1: Steps S4 to S12 show `same bytes` for all 9 shorthand and format pairs, and each machine format parses as its consumer reads it.
- SC2: The finding count is the same in `text` (S1), `json` (S4), `github` (S5) and `markdown` (S11) for the same inputs, with no difference.
- SC3: Step S13 gives `text` on a pipe, `html` with `--out` or `--open`, `pretty` on a terminal, and 4 usage errors with exit 2.
- SC4: Step S14 gives exit 0 and an empty result for all 10 machine formats of the clean file.
- SC5: Step S15 refuses all 4 plugin reporter calls with exit 2 before any report is written.
- SC6: Step S16 gives 0 raw override characters and 0 raw C1 bytes in 2 of 2 files (`json`, `sarif`), and both escapes in each.

## Known gaps

- G1: No step validates the JSON, SARIF or Code Climate output against the published schema, because the wheel ships no schema files. Steps S4, S6 and S8 check the documented keys only. Unconfirmed.
- G2: The HTML contrast, keyboard and screen-reader requirements of policies section 2.3 are not checked. S12 checks structure only. Unconfirmed.
- G3: The `full` format falls back to a `pretty` row in some cases (wide lines, odd characters). S3 checks only the plain case. Unconfirmed.
- G4: A plugin reporter that runs and writes a report needs an installed and trusted code plugin, which belongs to J08. S15 covers the refusals only. Unconfirmed.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
- **Δ4** 2026-12-29 · S1, S2, S4, S13 · behavior-change
  `core:orwell.unsupported-evaluative` merged into `core:prose-inflation.slop-lexicon`, so the fixtures give one finding fewer and no `orwell` help URL.
  Evidence: PR #1763, `docs/reference/rules.md` · by: rc.13 cut sweep (intent-gated)

- **Δ3** 2026-12-24 · +S16 · behavior-change
  SARIF output escapes C1 controls and bidirectional characters in plugin text, as the JSON report does.
  Evidence: PR #1687, `docs/contract/lint-report.md` · by: journey-scribe (intent-gated)
- **Δ2** 2026-12-22 · +S15 · behavior-change
  `lint --format` accepts `plugin:<plugin>:<hook>` for a reporter hook that `[hooks] reporters` lists, and refuses any other plugin selector with exit 2 before the lint.
  Evidence: PR #1616 (`5a98b13f`), `docs/contract/config.md` section 1.3.4 · by: journey author (intent-gated)
