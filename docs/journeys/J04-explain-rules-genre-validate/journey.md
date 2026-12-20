---
id: J04
title: Inspect rules, genres and config without linting
version: 1
status: draft
last_reviewed: 2026-12-13
actors: [cli-user]
surfaces: [explain, rules, genre, validate]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/reference/cli.md, docs/reference/rules.md, docs/contract/rules.md, docs/contract/config.md, docs/contract/policies.md#33-unknown-field-handling]
---

## Goal

A user looks up a rule, lists rules, checks the genre of a file and validates a config before a lint run. Done means each command prints the documented fields in each of its formats and exits as its help text states.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$VENV` and `$SLOPVAC` from that recipe.
- P2: The fixtures come from this block. `warn/` holds a config that lowers one rule to a warning. `strict/` holds a config that stops front matter from setting a genre. `docs/` holds one document for each genre source and each validation problem.

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
J="$JROOT/work/j04"; rm -rf "$J"; mkdir -p "$J/warn" "$J/strict" "$J/docs" "$J/good"; cd "$J"
printf 'schema_version = 3\n\n[rules]\n"core:prose-inflation.slop-lexicon" = "warning"\n' > warn/slopvac.toml
printf 'schema_version = 3\n\n[frontmatter]\nallow = ["locale"]\n' > strict/slopvac.toml
printf -- '---\nslopvac:\n  v: 3\n  genre: tutorial\n---\n# Strict\n\nText here.\n' > strict/doc.md
printf 'schema_version = 3\n' > good/slopvac.toml
printf '# Release notes\n\nThe parser now reads one file.\n' > docs/notes.md
printf '# Plain\n\nThe parser reads one file and prints a count.\n' > docs/plain.md
printf -- '---\nslopvac:\n  v: 3\n  genre: tutorial\n---\n# Tutorial\n\nText here.\n' > docs/fm-tutorial.md
printf -- '---\nslopvac:\n  v: 3\n  profile: relaxed\n---\n# Denied\n\nText here.\n' > docs/fm-denied.md
printf -- '---\nslopvac:\n  v: 3\n  bogus: 1\n---\n# Unknown key\n\nText here.\n' > docs/fm-unknown.md
printf -- '---\nslopvac:\n  v: 3\n  genre: nosuchgenre\n---\n# Bad genre\n\nText here.\n' > docs/fm-badgenre.md
printf '# Directive\n\n<!-- slopvac: bogus=1 -->\n\nText here.\n' > docs/dir-bad.md
printf '# Directive\n\n<!-- slopvac: locale=en-GB -->\n\nText here.\n' > docs/dir-ok.md
printf 'schema_version = 3\nbogus_key = 1\n' > bad.toml
```

- P3: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh` in the checkout under test. The steps source it. It defines `sv_run LABEL OUT CMD...`, which runs `CMD` with standard output and standard error in the file `OUT`, prints `LABEL exit=N` (`exit=N` for an empty label) and never stops the `set -e` session. A step filters `OUT` after it, so a pipe never hides the exit status of the CLI.

- P4: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 — Explain a rule as text {#S1}

- **Do:** explain a rule by its qualified ID.

```sh
cd "$JROOT/work/j04"
rc=0; "$SLOPVAC" explain core:prose-inflation.slop-lexicon > e.txt || rc=$?; echo "exit=$rc"
head -1 e.txt
grep -E '^(kind|Fix|Named exceptions|Examples|Page|Source)' e.txt | cut -c1-60
grep -E '^  - (quotation|proper-noun)$' e.txt
```

- **Expect:** the exit code is 0. The first line is `core:prose-inflation.slop-lexicon -- Replace a marketing adjective with a measurable claim`. The next lines show `kind: pattern`, the severity `error` and the scope `prose`. The output has a `Fix:` line, a `Named exceptions` heading with `quotation` and `proper-noun`, an `Examples` heading and a `Page:` line that holds a URL.
- **Expect (negative):** the output holds no escape byte and no lint finding.
- **Trace:** `docs/reference/rules.md` (entry of `core:prose-inflation.slop-lexicon`: kind, ships as, scope, fix, suppressible with), `docs/reference/cli.md`.

### S2 — Explain a rule as JSON and Markdown {#S2}

- **Do:** write the explanation with `--format json`, `--json`, `--format md` and `--md`. Compare the bytes of each pair and parse the JSON.

```sh
. "$JLIB"
cd "$JROOT/work/j04"
R=core:prose-inflation.slop-lexicon
sv_run "format json" x1.json "$SLOPVAC" explain $R --format json
sv_run "json" x2.json "$SLOPVAC" explain $R --json
cmp x1.json x2.json && echo "json same bytes"
sv_run "format md" x1.md "$SLOPVAC" explain $R --format md
sv_run "md" x2.md "$SLOPVAC" explain $R --md
cmp x1.md x2.md && echo "md same bytes"
"$VENV/bin/python" - <<'EOF'
import json
d = json.load(open("x1.json"))
print(d["schema_version"], d["id"], d["kind"], d["severity"], d["effective_severity"], d["scope"], d["category"])
print([e["name"] for e in d["exceptions"]], bool(d["fix"]), len(d["examples"]) >= 1)
EOF
grep -c '^### `core:prose-inflation.slop-lexicon`' x1.md || true
grep -E '^- (Kind|Severity|Scope|Fix)' x1.md | cut -c1-40
```

- **Expect:** all four helper lines print `exit=0` and both pairs print `same bytes`. The first Python line is `3 core:prose-inflation.slop-lexicon pattern error error prose prose-inflation`. The second line is `['quotation', 'proper-noun'] True True`. The Markdown heading count is 1, and the four field lines for kind, severity, scope and fix are present.
- **Expect (negative):** the JSON file holds one document and no other text.
- **Trace:** `docs/reference/rules.md`, `docs/contract/policies.md` section 3.2 (`schema_version`), `docs/reference/cli.md` (`--json`, `--md`).

### S3 — Explain a rule under a config {#S3}

- **Do:** explain the same rule in a directory that has a config that lowers it, with the nearest config and with `--config`.

```sh
. "$JLIB"
cd "$JROOT/work/j04/warn"
R=core:prose-inflation.slop-lexicon
for c in "" "--config ../good/slopvac.toml"; do sv_run "" sv.out "$SLOPVAC" explain $R --json $c; "$VENV/bin/python" -c 'import json,sys; d=json.load(sys.stdin); print(d["severity"], d["effective_severity"])' < sv.out; done
cd ..
sv_run "" sv.out "$SLOPVAC" explain $R --json; cat sv.out | "$VENV/bin/python" -c 'import json,sys; d=json.load(sys.stdin); print(d["severity"], d["effective_severity"])'
sv_run "" sv.out "$SLOPVAC" explain $R --json --config warn/slopvac.toml; cat sv.out | "$VENV/bin/python" -c 'import json,sys; d=json.load(sys.stdin); print(d["severity"], d["effective_severity"])'
```

- **Expect:** the four helper lines print `exit=0`, and the four result lines are `error warning`, `error error`, `error error` and `error warning`. The nearest config lowers the effective level, `--config` replaces that config, and the shipped level stays `error` throughout.
- **Expect (negative):** the explanation run writes no file.
- **Trace:** `docs/contract/config.md` section 2 (nearest config, `--config`), `docs/reference/cli.md` (`--config`).

### S4 — Refuse an unknown rule {#S4}

- **Do:** explain a rule that does not exist, a 2.x ID without a plugin prefix, a call with no rule and an unknown format.

```sh
. "$JLIB"
cd "$JROOT/work/j04"
sv_run "unknown" rc.out "$SLOPVAC" explain core:nosuch.rule; cat rc.out | head -2
sv_run "2.x id" rc.out "$SLOPVAC" explain prose-inflation.slop-lexicon; cat rc.out | head -2
sv_run "no rule" rc.out "$SLOPVAC" explain; cat rc.out | head -1
sv_run "format" rc.out "$SLOPVAC" explain core:prose-inflation.slop-lexicon --format xml; cat rc.out | head -1
```

- **Expect:** the first two runs print `error[unknown-rule]`, and the second names `slopvac migrate`. The last two runs print `error[usage]`. All four runs print `exit=2` (`unknown exit=2` and so on).
- **Expect (negative):** no run prints an explanation or exits 0 or 1.
- **Trace:** `docs/contract/config.md` section 4 (qualified IDs), `docs/migrate-2-to-3.md`.

### S5 — List all rules {#S5}

- **Do:** list every rule as text, then count the rows and the categories.

```sh
cd "$JROOT/work/j04"
rc=0; "$SLOPVAC" rules > r.txt || rc=$?; echo "exit=$rc"
tail -1 r.txt
grep -c '^core:' r.txt || true
awk '{print $1}' r.txt | grep '^core:' | cut -d. -f1 | sort -u | wc -l
awk '$1 ~ /^core:/ && NF < 5' r.txt | wc -l
```

- **Expect:** the exit code is 0. The last line is `243 rule(s) in 28 category(ies)`, which is the 171 checked rules and the 72 judgement rules of `docs/reference/rules.md`. The row count is 243 and the category count is 28. The last command prints `0`, because each row has an ID, a kind, a severity, a scope and a source.
- **Expect (negative):** the list holds no row for a plugin, because the project loads none.
- **Trace:** `docs/reference/rules.md` (opening paragraph: 171 checked rules, 28 categories, 72 judgement rules), `docs/reference/cli.md`.

### S6 — Filter rules by category {#S6}

- **Do:** list one category, then two categories, then a category and a kind.

```sh
. "$JLIB"
cd "$JROOT/work/j04"
sv_run "" sv.out "$SLOPVAC" rules --category prose-inflation; cat sv.out | tail -1
sv_run "" sv.out "$SLOPVAC" rules --category prose-inflation --category orwell; cat sv.out | tail -1
sv_run "" sv.out "$SLOPVAC" rules --category prose-inflation --category orwell; cat sv.out | grep -c '^core:orwell\.' || true
sv_run "" sv.out "$SLOPVAC" rules --category prose-inflation --kind pattern; cat sv.out | awk '$1 ~ /^core:/ {print $2}' | sort -u
```

- **Expect:** each of the four runs prints `exit=0`. The first result line is `12 rule(s) in 1 category(ies)`. The second line reports 2 categories and a rule count above 12. The third count is above 0. The last command prints `pattern` and no other kind.
- **Expect (negative):** the first list holds no row of another category.
- **Trace:** `docs/reference/cli.md` (`--category`: only this category, repeatable; `--kind`), `docs/reference/rules.md`.

### S7 — Filter rules by match kind {#S7}

- **Do:** list each match kind, add the counts and compare them with the total.

```sh
. "$JLIB"
cd "$JROOT/work/j04"
t=0
for k in tokens pattern substitution metric structure capitalization vocabulary judgement; do sv_run "$k" sv.out "$SLOPVAC" rules --kind "$k"; n=$(grep -c '^core:' sv.out || true); t=$((t + n)); echo "$k=$n"; done; echo "sum=$t"
sv_run "" sv.out "$SLOPVAC" rules --kind judgement; cat sv.out | awk '$1 ~ /^core:/ {print $2}' | sort -u
sv_run "" rc.out "$SLOPVAC" rules --kind nosuch; cat rc.out | head -1
```

- **Expect:** each kind prints `<kind> exit=0`, and the sum is 243. The judgement count is 72. The kind column of the judgement list holds only `judgement`. `--kind nosuch` prints an `error[usage]` line and `exit=2`.
- **Expect (negative):** no rule is counted under two kinds, which the sum shows.
- **Trace:** `docs/reference/rules.md` (72 judgement rules), `docs/reference/cli.md` (`--kind`).

### S8 — Filter rules by genre {#S8}

- **Do:** list the rules for three genres. Compare each list with the categories that the Markdown listing recommends for that genre. Then add `--include-excluded`.

```sh
. "$JLIB"
cd "$JROOT/work/j04"
"$SLOPVAC" rules --md > all.md
for g in consumer reference informal; do
  want=$(grep -E '^## .*recommended for: .*\b'"$g"'\b' all.md | sed -E 's/.*\(`([a-z0-9-]+)`\).*/\1/' | sort | tr '\n' ' ')
  sv_run "$g" sv.out "$SLOPVAC" rules --genre "$g"
  got=$(awk '$1 ~ /^core:/ {print $1}' sv.out | sed -E 's/^core:([^.]+)\..*/\1/' | sort -u | tr '\n' ' ')
  [ "$want" = "$got" ] && echo "$g categories match" || echo "$g MISMATCH"
  a=$(grep -c '^core:' sv.out || true); sv_run "$g --include-excluded" sv.out "$SLOPVAC" rules --genre "$g" --include-excluded; b=$(grep -c '^core:' sv.out || true); [ "$b" -ge "$a" ] && echo "$g include-excluded keeps all ($a <= $b)" || echo "$g include-excluded LOST rules ($a > $b)"
done
```

- **Expect:** each run prints `<genre> exit=0` and `<genre> --include-excluded exit=0`, and each genre prints `categories match`. The `--include-excluded` count of a genre is at least its plain count. The `reference` list is shorter than the `consumer` list.
- **Expect (negative):** a category that the Markdown listing does not recommend for the genre never appears in the list for that genre.
- **Trace:** `docs/contract/rules.md` ("`recommended_for` is only a filter of `slopvac rules --genre`", `applies_to.genres`), `docs/reference/cli.md`.

### S9 — List rules for every shipped genre {#S9}

- **Do:** read the 11 genres that `slopvac genre` scores, list the rules for each one, then list the rules for `security`. `security` is the twelfth shipped genre and has no detection signals, so `genre` never scores it.

```sh
. "$JLIB"
cd "$JROOT/work/j04"
sv_run "genre" sv.out "$SLOPVAC" genre docs/plain.md
genres=$(sed -n 's/^  scores: //p' sv.out | tr ',' '\n' | sed -E 's/^ *([a-z-]+) .*/\1/')
echo "$genres" | wc -l | tr -d ' '
for g in $genres; do sv_run "$g:" sv.out "$SLOPVAC" rules --genre "$g"; tail -1 sv.out; done
sv_run "security:" sv.out "$SLOPVAC" rules --genre security; tail -1 sv.out
```

- **Expect:** after `genre exit=0`, the count line is `11`. The `genre` run, each of the 11 scored genre runs and the `security` run print `exit=0`, and each of the 12 genres prints one line of the form `<N> rule(s) in <M> category(ies)` after its `<genre>: exit=0` line. `N` is above 0 for `how-to`, `tutorial`, `explanation`, `reference-page`, `agent-instructions` and `security`, which inherit recommendations from `consumer` or `reference`. `N` is 0 for `ui-copy`, which extends no genre and which no shipped category names (G5).
- **Expect (negative):** no genre prints an `error[` line.
- **Trace:** `docs/reference/cli.md` (`--genre`: only rules in categories recommended for this genre), `docs/contract/rules.md`. `docs/contract/rules.md` states that a genre inherits the recommendations of the genres it extends.

### S10 — Write the rule list as JSON and Markdown {#S10}

- **Do:** write the list with `--format json`, `--json`, `--format md` and `--md`, compare each pair, and parse the JSON. Then lower one rule in a config and list it again.

```sh
. "$JLIB"
cd "$JROOT/work/j04"
sv_run "format json" l1.json "$SLOPVAC" rules --format json
sv_run "json" l2.json "$SLOPVAC" rules --json
cmp l1.json l2.json && echo "json same bytes"
sv_run "format md" l1.md "$SLOPVAC" rules --format md
sv_run "md" l2.md "$SLOPVAC" rules --md
cmp l1.md l2.md && echo "md same bytes"
"$VENV/bin/python" -c 'import json; d=json.load(open("l1.json")); print(d["schema_version"], len(d["rules"]), len(d["categories"]), d["plugins"])'
sed -n 3p l1.md
sv_run "" sv.out "$SLOPVAC" rules --category prose-inflation; cat sv.out | grep 'slop-lexicon' | awk '{print $3}'
sv_run "" sv.out "$SLOPVAC" rules --category prose-inflation --config warn/slopvac.toml; cat sv.out | grep 'slop-lexicon' | awk '{print $3}'
```

- **Expect:** the four pair helper lines and the last two helper lines print `exit=0`, and both pairs print `same bytes`. The Python line is `3 243 28 ['core']`. Line 3 of the Markdown file says `This list has 243 rules, with the severities your config gives them.` The two last lines are `error` and `warning`.
- **Expect (negative):** the list run writes no file.
- **Trace:** `docs/reference/cli.md` (`--json`, `--md`, `--config`), `docs/contract/config.md` section 2 (`--config`).

### S11 — Print the genre of files {#S11}

- **Do:** print the genre of four files: a release-notes file, a plain file, a file with a front matter genre, and a file named by a `[[genres]]` block.

```sh
. "$JLIB"
cd "$JROOT/work/j04"
mkdir -p g && cd g
printf 'schema_version = 3\n\n[[genres]]\nfiles = ["guides/**"]\ngenre = "how-to"\n' > slopvac.toml
mkdir -p guides; printf '# Steps\n\nRun it.\n' > guides/run.md
cp ../docs/notes.md ../docs/plain.md ../docs/fm-tutorial.md .
sv_run "" rc.out "$SLOPVAC" genre notes.md plain.md fm-tutorial.md guides/run.md; cat rc.out | grep -E '^[a-z./-]+\.md: |^  (heading|default|front-matter|path-glob):'
sv_run "" sv.out "$SLOPVAC" genre notes.md; cat sv.out | grep -c '^  scores: ' || true
sv_run "missing" rc.out "$SLOPVAC" genre missing.md; cat rc.out | head -1
sv_run "no file" rc.out "$SLOPVAC" genre; cat rc.out | head -1
```

- **Expect:** the first run prints `notes.md: change-comms (detected)` with a `heading:` reason, `plain.md: consumer (default)` with a `default:` reason, `fm-tutorial.md: tutorial (explicit)` with a `front-matter:` reason, and `guides/run.md: how-to (explicit)` with a `path-glob:` reason. Its status line is `exit=0`. Each file has a `scores:` line. A missing file prints `error[genre-failed]` and exits 2. A call with no file prints `error[usage]` and exits 2.
- **Expect (negative):** the command prints no lint finding and no PASS or FAIL line.
- **Trace:** `docs/contract/config.md` section 3 (front matter `genre`), section 4 (`[[genres]]`), `docs/contract/lint-report.md` (genre `source`: `explicit`, `detected`, `default`), `docs/reference/cli.md`.

### S12 — Assign a genre from the command line {#S12}

- **Do:** assign a genre to a glob, assign an unknown genre, and give a malformed assignment. Check that no file changes.

```sh
. "$JLIB"
cd "$JROOT/work/j04"
before=$(cat docs/plain.md | shasum -a 256)
sv_run "" rc.out "$SLOPVAC" genre docs/plain.md --assign 'docs/**=tutorial'; cat rc.out | sed -n '1,2p'
sv_run "unknown genre" rc.out "$SLOPVAC" genre docs/plain.md --assign 'docs/**=nosuchgenre'; cat rc.out | head -1
sv_run "malformed" rc.out "$SLOPVAC" genre docs/plain.md --assign x; cat rc.out | head -1
[ "$before" = "$(cat docs/plain.md | shasum -a 256)" ] && echo "file unchanged"; ls slopvac.toml 2>&1 | head -1
```

- **Expect:** the first run prints `docs/plain.md: tutorial (explicit)` and a `path-glob:` reason, and exits 0. The unknown genre prints `error[genre-failed]` and exits 2. The malformed value prints `error[genre-failed]` with the text `needs GLOB=GENRE` and exits 2. `file unchanged` prints, and `ls` reports that `slopvac.toml` does not exist.
- **Expect (negative):** `--assign` writes no `[[genres]]` block and writes nothing else to disk.
- **Trace:** `docs/reference/cli.md` (`--assign`: assign a genre to files that match a glob, as a `[[genres]]` block would).

### S13 — Validate documents {#S13}

- **Do:** validate the fixture directory, and then each file with a known problem on its own.

```sh
. "$JLIB"
cd "$JROOT/work/j04"
rc=0; "$SLOPVAC" validate docs/plain.md docs/dir-ok.md docs/fm-tutorial.md || rc=$?; echo "good exit=$rc"
for f in fm-denied fm-unknown dir-bad fm-badgenre; do sv_run "$f:" rc.out "$SLOPVAC" validate docs/$f.md; grep -E '^error\[|^checked' rc.out | tr '\n' ' '; echo; done
```

- **Expect:** the good run prints `checked N file(s): 0 problem(s)` and exits 0. `fm-denied` prints `error[config-frontmatter-field-denied]` and `1 problem(s)`. `fm-unknown` prints `error[config-unknown-key]`. `dir-bad` prints `error[config-unknown-key]`. `fm-badgenre` prints `error[config-invalid-value]`, because `lint` refuses a genre that no layer registers with that code. Each of the four problem runs prints a non-zero `<name>: exit=N` line.
- **Expect (negative):** `validate` does not lint: no run prints a finding, a score or a PASS line.
- **Trace:** `slopvac validate --help` (check config, front matter and inline directives without linting), `docs/contract/config.md` sections 3 and 4.

### S14 — Validate the config alone {#S14}

- **Do:** run `validate` with no path in a directory with a valid config, without a config and with an invalid config.

```sh
. "$JLIB"
cd "$JROOT/work/j04/good"
rc=0; "$SLOPVAC" validate || rc=$?; echo "valid exit=$rc"
cd ..; mkdir -p empty; cd empty
rc=0; "$SLOPVAC" validate || rc=$?; echo "absent config exit=$rc"
cd ..; mkdir -p badcfg; cp bad.toml badcfg/slopvac.toml; cd badcfg
sv_run "invalid" rc.out "$SLOPVAC" validate; cat rc.out | grep -E '^error|^ -->|^checked'
```

- **Expect:** the valid run and the run without a config print `checked 0 file(s): 0 problem(s)` or `checked 1 file(s): 0 problem(s)` and exit 0. The invalid run prints `error[config-unknown-key]`, a location line `--> slopvac.toml:2:1`, a problem count of 1 and a non-zero exit code.
- **Expect (negative):** no run lints a document, because no path was given.
- **Trace:** `slopvac validate --help` (none checks the config alone), `docs/contract/config.md` section 4 (unknown keys are errors with file, line and column).

### S15 — Validate with a chosen config {#S15}

- **Do:** validate a document whose front matter sets a genre. Use the nearest config that forbids it, then `--config` with a config that allows it.

```sh
. "$JLIB"
cd "$JROOT/work/j04/strict"
sv_run "nearest" rc.out "$SLOPVAC" validate doc.md; cat rc.out | grep -E '^error|^checked'
rc=0; "$SLOPVAC" validate --config ../good/slopvac.toml doc.md || rc=$?; echo "--config exit=$rc"
```

- **Expect:** the first run prints `error[config-frontmatter-field-denied]` and `1 problem(s)`, and exits with a non-zero code. The second run prints `0 problem(s)` and exits 0, because `--config` skips discovery.
- **Expect (negative):** the second run does not read `strict/slopvac.toml`.
- **Trace:** `docs/reference/cli.md` (`--config`: use this config for every file and skip discovery), `docs/contract/config.md` section 3.

### S16 — Print the JSON Schemas {#S16}

- **Do:** print the config schema and the front matter schema, and name an unknown schema.

```sh
. "$JLIB"
cd "$JROOT/work/j04"
for s in config frontmatter; do rc=0; "$SLOPVAC" validate --schema "$s" > sc.$s.json || rc=$?; echo "$s exit=$rc"; "$VENV/bin/python" -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d["$schema"].split("/")[2], d["title"], d["type"])' sc.$s.json; done
"$VENV/bin/python" -c 'import json; p = json.load(open("sc.config.json"))["properties"]; print(all(k in p for k in ("exclude", "extends", "formats", "frontmatter", "genres")))'
sv_run "unknown" rc.out "$SLOPVAC" validate --schema nope; cat rc.out | head -1
```

- **Expect:** both runs exit 0 and print valid JSON. The titles are `slopvac v3 configuration (slopvac.toml)` and `slopvac v3 front matter`. The next line prints `True`, because the config schema has the properties `exclude`, `extends`, `formats`, `frontmatter` and `genres`. An unknown schema name prints `error[usage]` and `unknown exit=2`.
- **Expect (negative):** `--schema` checks no file and prints no `checked` line.
- **Trace:** `docs/reference/cli.md` (`--schema`: print a JSON Schema for editors and exit).

### S17 — Validate quietly {#S17}

- **Do:** validate a good file and a bad file with `--quiet`.

```sh
cd "$JROOT/work/j04"
rc=0; "$SLOPVAC" validate --quiet docs/plain.md > q0.txt || rc=$?; echo "good exit=$rc"; wc -c < q0.txt | tr -d ' '
rc=0; "$SLOPVAC" validate --quiet docs/fm-denied.md > q1.txt 2> q1.err || rc=$?; echo "bad exit=$rc"
wc -c < q1.txt | tr -d ' '; grep -c 'config-frontmatter-field-denied' q1.txt q1.err; grep -c '^checked' q1.txt q1.err || true
```

- **Expect:** the good run exits 0 and prints no byte on standard output. The bad run exits with the same code as the non-quiet run of S13, and the error text for `config-frontmatter-field-denied` appears on standard output or standard error. No file holds a `checked` line.
- **Expect (negative):** `--quiet` does not hide a problem.
- **Trace:** `docs/reference/cli.md` (`--quiet`: print problems only).

## Success criteria

- SC1: Steps S1 to S3 print the fields kind, severity, scope, fix and exceptions for `core:prose-inflation.slop-lexicon` in text, JSON and Markdown, and the effective level follows the config (`warning` or `error`).
- SC2: Steps S5 to S8 give a total of 243 rules in 28 categories, a kind sum of 243, and category sets that match the Markdown listing for 3 genres.
- SC3: Step S9 prints one count line for each of the 11 genres and exits 0 each time.
- SC4: Steps S11 and S12 print the four genre sources `detected`, `default` and `explicit` (twice), and no step changes a file.
- SC5: Steps S13 to S17 report each of the 4 invalid documents and the invalid config with a code and a non-zero exit code, and report the valid inputs with 0 problems and exit 0.

## Known gaps

- G1: S8 shows that `--include-excluded` keeps at least the rules of the plain list. It does not show that the flag brings back a rule whose `applies_to.genres` excludes the genre, because the evidence names no shipped rule that does. Checking that needs a plugin rule. Unconfirmed.
- G2: The documents do not say what `slopvac rules --category nosuch` or `--genre nosuch` should print. Both exit 0 with `0 rule(s)` on rc.6. No step asserts either. Unconfirmed: the maintainer has not said whether an unknown value is an error.
- G3: The documents give no exit code for `validate` problems. S13 to S17 assert a non-zero code only. Unconfirmed.
- G4: The steps cover the core catalogue only. Rules, genres and categories from plugins belong to J08. Unconfirmed.
- G5: Resolved by the genre-rules-listing fix (PR #1306). `rules --genre` now inherits recommended categories through `extends`, so six genres list rules and `ui-copy` lists none because no shipped category names it. The rc.6 run printed `0 rule(s)` for six genres (finding JV-0005); that run stays as historical evidence.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
