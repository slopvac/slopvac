---
id: J04
title: Inspect rules, genres and config without linting
version: 7
status: draft
last_reviewed: 2026-12-13
actors: [cli-user]
surfaces: [explain, rules, genre, validate]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/reference/cli.md, docs/reference/rules.md, docs/contract/rules.md, docs/contract/config.md, docs/contract/policies.md#33-unknown-field-handling]
---

## Goal

A user looks up a rule, lists rules, checks the genre of a file and validates a config before a lint run. Done means `explain` and `rules` give the documented fields in each of their formats, and `genre` and `validate` report the expected genre or problem code. The JSON Schemas carry the 3.0 ids, and each command exits as its help text states.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$VENV` and `$SLOPVAC` from that recipe.
- P2: The fixtures come from this block. `warn/` holds a config that lowers one rule to a warning. `strict/` holds a config that stops front matter from setting a genre. `docs/` holds one document for each genre source and each validation problem.

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
JREP="$(dirname "$JLIB")/jreport.py"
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
- P4: `JREP` is `lib/jreport.py` next to `sv.sh`, which the block of P2 sets. `"$VENV/bin/python" "$JREP" get FILE KEY...` prints the JSON value at each dotted key, `lint FILE` prints one `D path passed=... score=... genre=<id>/<source>` line per document of a `lint --format json` report, and `codes FILE` prints the message id of each `error[...]`, `warning[...]` or `notice[...]` line. No step reads message text.
- P5: `genre` and `validate` have no JSON format. The steps read the genre from the `<path>: <genre> (<source>)` line that `genre` prints for each file, and compare it with the `genre` object of the JSON lint report. They read `validate` by its exit code and its message ids.
- P6: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 -- Explain a rule as text {#S1}

- **Do:** explain a rule by its qualified ID as text, and check that the text carries the fields of the JSON explanation.

```sh
cd "$JROOT/work/j04"
R=core:prose-inflation.slop-lexicon
rc=0; "$SLOPVAC" explain $R > e.txt || rc=$?; echo "exit=$rc"
"$SLOPVAC" explain $R --json > e.json
head -1 e.txt | cut -d' ' -f1
for k in kind severity scope url; do v=$("$VENV/bin/python" "$JREP" get e.json $k | tr -d '"'); grep -qF -- "$v" e.txt && echo "$k in text" || echo "$k MISSING"; done
for x in quotation proper-noun; do grep -cxF "  - $x" e.txt; done
LC_ALL=C grep -c "$(printf '\033')" e.txt || true
```

- **Expect:** the exit code is 0. The first word of the text is `core:prose-inflation.slop-lexicon`. `kind in text`, `severity in text`, `scope in text` and `url in text` print. Each named exception, `quotation` and `proper-noun`, has one list line. The escape count is `0`.
- **Expect (negative):** the output holds no lint finding and no escape byte.
- **Trace:** `docs/reference/rules.md` (entry of `core:prose-inflation.slop-lexicon`: kind, ships as, scope, fix, suppressible with), `docs/reference/cli.md`.

### S2 -- Explain a rule as JSON and Markdown {#S2}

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
"$VENV/bin/python" "$JREP" get x1.json schema_version id kind severity effective_severity scope category
"$VENV/bin/python" -c 'import json; d=json.load(open("x1.json")); print([e["name"] for e in d["exceptions"]], bool(d["fix"]), len(d["examples"]) >= 1, bool(d["what"]), bool(d["why"]))'
grep -c '^### `core:prose-inflation.slop-lexicon`' x1.md || true
grep -cE '^- (Kind|Severity|Scope|Fix):' x1.md || true
grep -nE '^- (What|Why):' x1.md | cut -d: -f2 | tr '\n' ' '; echo
```

- **Expect:** all four helper lines print `exit=0`, and both pairs print `same bytes`. The JSON values are `3`, `"core:prose-inflation.slop-lexicon"`, `"pattern"`, `"error"`, `"error"`, `"prose"` and `"prose-inflation"`. The next line is `['quotation', 'proper-noun'] True True True True`: the last two values say that the rule states `what` and `why`. The Markdown heading count is `1`, and the count of the four field items for kind, severity, scope and fix is `4`. The last line is `- What - Why`, the `What` item before the `Why` item.
- **Expect (negative):** the JSON file holds one document and no other text.
- **Trace:** `docs/reference/rules.md`, `docs/contract/policies.md` section 3.2 (`schema_version`), `docs/reference/cli.md` (`--json`, `--md`), `docs/contract/rules.md` section "What and why" (`what` and `why`, shown in the order what, why, examples, fix), PR #1717.

### S3 -- Explain a rule under a config {#S3}

- **Do:** explain the same rule in a directory that has a config that lowers it, with the nearest config and with `--config`.

```sh
cd "$JROOT/work/j04/warn"
R=core:prose-inflation.slop-lexicon
"$SLOPVAC" explain $R --json > ../x3a.json; "$SLOPVAC" explain $R --json --config ../good/slopvac.toml > ../x3b.json
cd ..
"$SLOPVAC" explain $R --json > x3c.json; "$SLOPVAC" explain $R --json --config warn/slopvac.toml > x3d.json
for f in x3a x3b x3c x3d; do echo "$f $("$VENV/bin/python" "$JREP" get $f.json severity effective_severity | tr '\n' ' ')"; done
```

- **Expect:** the four lines are `x3a "error" "warning"`, `x3b "error" "error"`, `x3c "error" "error"` and `x3d "error" "warning"`. The nearest config lowers the effective level, `--config` replaces that config, and the shipped level stays `error` throughout.
- **Expect (negative):** no run fails, and the explanation runs write no file of their own.
- **Trace:** `docs/contract/config.md` section 2 (nearest config, `--config`), `docs/reference/cli.md` (`--config`).

### S4 -- Refuse an unknown rule {#S4}

- **Do:** explain a rule that does not exist, a 2.x ID without a plugin prefix, a call with no rule and an unknown format.

```sh
. "$JLIB"
cd "$JROOT/work/j04"
sv_run "unknown" rc.out "$SLOPVAC" explain core:nosuch.rule; "$VENV/bin/python" "$JREP" codes rc.out
sv_run "2.x id" rc.out "$SLOPVAC" explain prose-inflation.slop-lexicon; "$VENV/bin/python" "$JREP" codes rc.out; grep -c 'slopvac migrate' rc.out || true
sv_run "no rule" rc.out "$SLOPVAC" explain; "$VENV/bin/python" "$JREP" codes rc.out
sv_run "format" rc.out "$SLOPVAC" explain core:prose-inflation.slop-lexicon --format xml; "$VENV/bin/python" "$JREP" codes rc.out
```

- **Expect:** the first two runs print the code `unknown-rule`, and the second names the command `slopvac migrate` once. The last two runs print the code `usage`. All four runs print `exit=2` (`unknown exit=2` and so on).
- **Expect (negative):** no run prints an explanation or exits 0 or 1.
- **Trace:** `docs/contract/config.md` section 4 (qualified IDs), `docs/migrate-2-to-3.md`.

### S5 -- List all rules {#S5}

- **Do:** list every rule as text and as JSON, then compare the rule ids of the two lists and the categories of the rules with the category list.

```sh
cd "$JROOT/work/j04"
rc=0; "$SLOPVAC" rules > r.txt || rc=$?; echo "exit=$rc"
"$SLOPVAC" rules --json > r.json
"$VENV/bin/python" -c 'import json
d = json.load(open("r.json"))
ids = sorted(x["id"] for x in d["rules"])
text = sorted(line.split()[0] for line in open("r.txt") if line.startswith("core:"))
print("ids unique", bool(ids) and len(ids) == len(set(ids)))
print("text ids match", text == ids)
print("categories match", sorted({x["category"] for x in d["rules"]}) == sorted(c["id"] for c in d["categories"]))
print("judgement rules listed", any(x["kind"] == "judgement" for x in d["rules"]))'
awk '$1 ~ /^core:/ && NF < 5' r.txt | wc -l | tr -d ' '
```

- **Expect:** the exit code is 0. `ids unique True`, `text ids match True`, `categories match True` and `judgement rules listed True` print: the text list and `rules --json` hold the same rule ids, and each category of the list holds a rule. The last command prints `0`, because each row has an ID, a kind, a severity, a scope and a source.
- **Expect (negative):** the list holds no rule of a plugin other than `core`, because the project loads none.
- **Trace:** `docs/reference/rules.md` (opening paragraph), `docs/reference/cli.md`. #1773 removed the `spelling` category.

### S6 -- Filter rules by category {#S6}

- **Do:** list one category, then two categories, then a category and a kind, as JSON, and compare the ids of each list with the matching ids of the unfiltered list. Then name an unknown category.

```sh
. "$JLIB"
cd "$JROOT/work/j04"
"$SLOPVAC" rules --json > all.json
c() { "$VENV/bin/python" -c 'import json,sys
cats, kinds = sys.argv[1].split(","), sys.argv[2:]
want = [r for r in json.load(open("all.json"))["rules"] if r["category"] in cats and (not kinds or r["kind"] in kinds)]
got = sorted(r["id"] for r in json.load(sys.stdin)["rules"])
ok = {r["category"] for r in want} == set(cats) and got == sorted(r["id"] for r in want)
print(",".join(cats), *kinds, "ids match" if ok else "MISMATCH")' "$@"; }
"$SLOPVAC" rules --category prose-inflation --json | c prose-inflation
"$SLOPVAC" rules --category prose-inflation --category orwell --json | c prose-inflation,orwell
"$SLOPVAC" rules --category prose-inflation --kind pattern --json | c prose-inflation pattern
sv_run "nosuch category" rc.out "$SLOPVAC" rules --category nosuch; "$VENV/bin/python" "$JREP" codes rc.out
```

- **Expect:** `prose-inflation ids match`, `prose-inflation,orwell ids match` and `prose-inflation pattern ids match` print: each filtered list holds exactly the ids of the unfiltered list with those categories and that kind, and each named category gives at least one id. `--category nosuch` prints `nosuch category exit=2` and the code `usage`.
- **Expect (negative):** no line reads `MISMATCH`: no list holds a rule of another category or kind, and none drops a rule.
- **Trace:** `docs/reference/cli.md` (`--category`: only this category, repeatable; `--kind`), `docs/reference/rules.md`.

### S7 -- Filter rules by match kind {#S7}

- **Do:** list each match kind as JSON, compare its ids with the ids of that kind in the unfiltered list, add the counts and compare them with the total. Then name an unknown kind.

```sh
. "$JLIB"
cd "$JROOT/work/j04"
t=0
"$SLOPVAC" rules --json > all.json
total=$("$VENV/bin/python" -c 'import json; print(len(json.load(open("all.json"))["rules"]))')
for k in tokens pattern substitution metric structure capitalization vocabulary judgement; do n=$("$SLOPVAC" rules --kind "$k" --json | "$VENV/bin/python" -c 'import json,sys
want = sorted(r["id"] for r in json.load(open("all.json"))["rules"] if r["kind"] == sys.argv[1])
got = sorted(r["id"] for r in json.load(sys.stdin)["rules"])
print(len(got) if got == want else -1000)' "$k"); t=$((t + n)); echo "$k=$n"; done; echo "sum=$t total=$total"
sv_run "nosuch" rc.out "$SLOPVAC" rules --kind nosuch; "$VENV/bin/python" "$JREP" codes rc.out
```

- **Expect:** each kind prints `<kind>=<n>` with `n` at least 0, so each list holds exactly the ids of that kind in the unfiltered list (any other list prints `-1000`). `sum` equals `total`, the rule count that `rules --json` lists. `n` for `judgement` is above 0. `--kind nosuch` prints `nosuch exit=2` and the code `usage`.
- **Expect (negative):** no rule is counted under two kinds, which the sum shows.
- **Trace:** `docs/reference/rules.md` (judgement rules), `docs/reference/cli.md` (`--kind`).

### S8 -- Filter rules by genre {#S8}

- **Do:** list the rules for three genres that extend no other genre, and compare the categories of each list with the categories whose `recommended_for` names that genre. Then add `--include-excluded`.

```sh
cd "$JROOT/work/j04"
"$SLOPVAC" rules --json > all.json
for g in consumer reference informal; do
  "$SLOPVAC" rules --genre "$g" --json > g.json; "$SLOPVAC" rules --genre "$g" --include-excluded --json > gx.json
  "$VENV/bin/python" -c 'import json,sys; g=sys.argv[1]; want=sorted(c["id"] for c in json.load(open("all.json"))["categories"] if g in c.get("recommended_for", [])); a=json.load(open("g.json"))["rules"]; b=json.load(open("gx.json"))["rules"]; got=sorted({r["category"] for r in a}); print(g, "categories match" if want == got else "MISMATCH", len(a), len(b) >= len(a))' "$g"
done
```

- **Expect:** the lines read `consumer categories match <n> True`, `reference categories match <n> True` and `informal categories match <n> True`. The `reference` count is below the `consumer` count.
- **Expect (negative):** a category whose `recommended_for` does not name the genre never appears in the list for that genre, and `--include-excluded` never drops a rule.
- **Trace:** `docs/contract/rules.md` ("`recommended_for` is only a filter of `slopvac rules --genre`", `applies_to.genres`), `docs/reference/cli.md`.

### S9 -- List rules for every shipped genre {#S9}

- **Do:** read the shipped genres from `plugins list`, then list the rules for each of the 13. `security` has no detection signals, so `genre` never scores it, but it is a valid `--genre` value.

```sh
cd "$JROOT/work/j04"
"$SLOPVAC" plugins list --format json > p.json
for g in $("$VENV/bin/python" -c 'import json; print(" ".join(p.rsplit("/", 1)[-1].removesuffix(".yaml") for p in json.load(open("p.json"))["result"]["core"]["provides"]["genres"]))'); do rc=0; "$SLOPVAC" rules --genre "$g" --json > g.json || rc=$?; echo "$g exit=$rc $("$VENV/bin/python" -c 'import json; print(len(json.load(open("g.json"))["rules"]))')"; done
```

- **Expect:** each of the 13 lines reads `<genre> exit=0 <N>`, one for each genre file of the core, `decision-record` included. `N` is above 0 for every genre except `ui-copy`, where it is `0`, because `ui-copy` extends no genre and no shipped category names it. `how-to`, `tutorial`, `explanation`, `reference-page` and `agent-instructions` inherit recommendations from `consumer` or `reference`, `security` from `reference`, and `decision-record` from `internal`.
- **Expect (negative):** no genre exits 2.
- **Trace:** `docs/reference/cli.md` (`--genre`: only rules in categories recommended for this genre or a genre it extends), `docs/contract/rules.md` (a genre inherits the recommendations of the genres it extends).

### S10 -- Write the rule list as JSON and Markdown {#S10}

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
"$VENV/bin/python" -c 'import json; d=json.load(open("l1.json")); r=json.load(open("r.json")); print(d["schema_version"], *(sorted(x["id"] for x in d[k]) == sorted(x["id"] for x in r[k]) for k in ("rules", "categories")), d["plugins"])'
for c in "" "--config warn/slopvac.toml"; do "$SLOPVAC" rules --category prose-inflation --json $c | "$VENV/bin/python" -c 'import json,sys; print([r["effective_severity"] for r in json.load(sys.stdin)["rules"] if r["id"] == "core:prose-inflation.slop-lexicon"])'; done
```

- **Expect:** the four helper lines print `exit=0`, and both pairs print `same bytes`. The Python line is `3 True True ['core']`: the rule ids and the category ids equal those of S5. The two last lines are `['error']` and `['warning']`.
- **Expect (negative):** the list runs write no file of their own.
- **Trace:** `docs/reference/cli.md` (`--json`, `--md`, `--config`), `docs/contract/config.md` section 2 (`--config`).

### S11 -- Print the genre of files {#S11}

- **Do:** print the genre of four files: a release-notes file, a plain file, a file with a front matter genre, and a file named by a `[[genres]]` block. Compare each with the JSON lint report. Then name a missing file, and give no file.

```sh
. "$JLIB"
cd "$JROOT/work/j04"
mkdir -p g && cd g
printf 'schema_version = 3\n\n[[genres]]\nfiles = ["guides/**"]\ngenre = "how-to"\n' > slopvac.toml
mkdir -p guides; printf '# Steps\n\nRun it.\n' > guides/run.md
cp ../docs/notes.md ../docs/plain.md ../docs/fm-tutorial.md .
sv_run "genre" rc.out "$SLOPVAC" genre notes.md plain.md fm-tutorial.md guides/run.md
grep -E '^[a-z./-]+\.md: [a-z-]+ \([a-z]+\)$' rc.out | sed -E 's/^(.*): (.*) \((.*)\)$/\1 \2\/\3/'
"$SLOPVAC" lint notes.md plain.md fm-tutorial.md guides/run.md --json > l.json || true
"$VENV/bin/python" "$JREP" lint l.json | grep '^D' | awk '{print $2, substr($5, 7)}'
sv_run "missing" rc.out "$SLOPVAC" genre missing.md; "$VENV/bin/python" "$JREP" codes rc.out
sv_run "no file" rc.out "$SLOPVAC" genre; "$VENV/bin/python" "$JREP" codes rc.out
```

- **Expect:** `genre exit=0` prints. The four `genre` pairs are `notes.md change-comms/detected`, `plain.md consumer/default`, `fm-tutorial.md tutorial/explicit` and `guides/run.md how-to/explicit`, and the four lint pairs are the same. A missing file prints `missing exit=2` and the code `input-unreadable`, as `lint` reports it. A call with no file prints `no file exit=2` and the code `usage`.
- **Expect (negative):** the `genre` command prints no lint finding, and its genre never differs from the one that `lint` applies.
- **Trace:** `docs/contract/config.md` section 3 (front matter `genre`), section 4 (`[[genres]]`), `docs/contract/lint-report.md` (genre `source`: `explicit`, `detected`, `default`), `docs/contract/policies.md` (an unreadable input keeps the `lint` codes, such as `input-unreadable`), `docs/reference/cli.md`.

### S12 -- Assign a genre from the command line {#S12}

- **Do:** assign a genre to a glob, assign an unknown genre, and give a malformed assignment. Check that no file changes.

```sh
. "$JLIB"
cd "$JROOT/work/j04"
before=$(cksum < docs/plain.md)
sv_run "assign" rc.out "$SLOPVAC" genre docs/plain.md --assign 'docs/**=tutorial'; grep -cxF 'docs/plain.md: tutorial (explicit)' rc.out || true
sv_run "unknown genre" rc.out "$SLOPVAC" genre docs/plain.md --assign 'docs/**=nosuchgenre'; "$VENV/bin/python" "$JREP" codes rc.out
sv_run "malformed" rc.out "$SLOPVAC" genre docs/plain.md --assign x; "$VENV/bin/python" "$JREP" codes rc.out
[ "$before" = "$(cksum < docs/plain.md)" ] && echo "file unchanged"; test -e slopvac.toml && echo "CONFIG WRITTEN" || echo "no config"
```

- **Expect:** `assign exit=0` prints and the genre line count is `1`, so the file has the genre `tutorial` from an explicit source. The unknown genre prints `unknown genre exit=2` and the code `genre-failed`. The malformed value prints `malformed exit=2` and `genre-failed`. `file unchanged` and `no config` print.
- **Expect (negative):** `--assign` writes no `[[genres]]` block and writes nothing else to disk.
- **Trace:** `docs/reference/cli.md` (`--assign`: assign a genre to files that match a glob, as a `[[genres]]` block would).

### S13 -- Validate documents {#S13}

- **Do:** validate three good documents, and then each file with a known problem on its own.

```sh
. "$JLIB"
cd "$JROOT/work/j04"
sv_run "good:" rc.out "$SLOPVAC" validate docs/plain.md docs/dir-ok.md docs/fm-tutorial.md; "$VENV/bin/python" "$JREP" codes rc.out | wc -l | tr -d ' '
for f in fm-denied fm-unknown dir-bad fm-badgenre; do sv_run "$f:" rc.out "$SLOPVAC" validate docs/$f.md; "$VENV/bin/python" "$JREP" codes rc.out; done
```

- **Expect:** `good: exit=0` prints, with `0` codes. `fm-denied: exit=1` prints with the code `config-frontmatter-field-denied`, `fm-unknown: exit=1` and `dir-bad: exit=1` with `config-unknown-key`, and `fm-badgenre: exit=1` with `config-invalid-value`, the code that `lint` gives a genre that no layer registers.
- **Expect (negative):** `validate` does not lint: no run exits 1 because of a finding, and the good run passes although none of its files is checked for prose.
- **Trace:** `slopvac validate --help` (check config, front matter and inline directives without linting), `docs/contract/config.md` sections 3 and 4.

### S14 -- Validate the config alone {#S14}

- **Do:** run `validate` with no path in a directory with a valid config, without a config and with an invalid config.

```sh
. "$JLIB"
cd "$JROOT/work/j04/good"
sv_run "valid" "$JROOT/work/j04/rc.out" "$SLOPVAC" validate
cd ..; mkdir -p empty; cd empty
sv_run "absent config" "$JROOT/work/j04/rc.out" "$SLOPVAC" validate
cd ..; mkdir -p badcfg; cp bad.toml badcfg/slopvac.toml; cd badcfg
sv_run "invalid" "$JROOT/work/j04/rc.out" "$SLOPVAC" validate; "$VENV/bin/python" "$JREP" codes "$JROOT/work/j04/rc.out"; grep -cxF ' --> slopvac.toml:2:1' "$JROOT/work/j04/rc.out" || true
```

- **Expect:** `valid exit=0` and `absent config exit=0` print. The invalid run prints `invalid exit=2`, the code `config-unknown-key` and the location count `1`, for the line that holds one space and `--> slopvac.toml:2:1`.
- **Expect (negative):** no run lints a document, because no path was given.
- **Trace:** `slopvac validate --help` (none checks the config alone), `docs/contract/config.md` section 4 (unknown keys are errors with file, line and column).

### S15 -- Validate with a chosen config {#S15}

- **Do:** validate a document whose front matter sets a genre. Use the nearest config that forbids it, then `--config` with a config that allows it.

```sh
. "$JLIB"
cd "$JROOT/work/j04/strict"
sv_run "nearest" rc.out "$SLOPVAC" validate doc.md; "$VENV/bin/python" "$JREP" codes rc.out
sv_run "--config" rc.out "$SLOPVAC" validate --config ../good/slopvac.toml doc.md; "$VENV/bin/python" "$JREP" codes rc.out | wc -l | tr -d ' '
```

- **Expect:** the first run prints `nearest exit=1` and the code `config-frontmatter-field-denied`. The second run prints `--config exit=0` and `0` codes, because `--config` skips discovery.
- **Expect (negative):** the second run does not read `strict/slopvac.toml`.
- **Trace:** `docs/reference/cli.md` (`--config`: use this config for every file and skip discovery), `docs/contract/config.md` section 3.

### S16 -- Print the JSON Schemas {#S16}

- **Do:** print the config schema and the front matter schema, and name an unknown schema.

```sh
. "$JLIB"
cd "$JROOT/work/j04"
for s in config frontmatter; do rc=0; "$SLOPVAC" validate --schema "$s" > sc.$s.json || rc=$?; echo "$s exit=$rc"; "$VENV/bin/python" "$JREP" get sc.$s.json '$schema' title type; done
"$VENV/bin/python" -c 'import json; p = json.load(open("sc.config.json"))["properties"]; print(all(k in p for k in ("exclude", "extends", "formats", "frontmatter", "genres")))'
sv_run "unknown" rc.out "$SLOPVAC" validate --schema nope; "$VENV/bin/python" "$JREP" codes rc.out
```

- **Expect:** both runs exit 0 and print valid JSON. Each `$schema` is `"https://json-schema.org/draft/2020-12/schema"` and each `type` is `"object"`. The titles are `"slopvac v3 configuration (slopvac.toml)"` and `"slopvac v3 front matter"`. The next line prints `True`, because the config schema has the properties `exclude`, `extends`, `formats`, `frontmatter` and `genres`. An unknown schema name prints `unknown exit=2` and the code `usage`.
- **Expect (negative):** `--schema` checks no file.
- **Trace:** `docs/reference/cli.md` (`--schema`: print a JSON Schema for editors and exit).

### S17 -- Validate quietly {#S17}

- **Do:** validate a good file and a bad file with `--quiet`.

```sh
cd "$JROOT/work/j04"
rc=0; "$SLOPVAC" validate --quiet docs/plain.md > q0.txt 2> q0.err || rc=$?; echo "good exit=$rc"; cat q0.txt q0.err | wc -c | tr -d ' '
rc=0; "$SLOPVAC" validate --quiet docs/fm-denied.md > q1.txt 2> q1.err || rc=$?; echo "bad exit=$rc"
cat q1.txt q1.err | "$VENV/bin/python" "$JREP" codes -
"$SLOPVAC" validate docs/fm-denied.md > q2.txt 2>&1 || true; [ "$(wc -l < q2.txt)" -gt "$(cat q1.txt q1.err | wc -l)" ] && echo "quiet is shorter"
```

- **Expect:** the good run prints `good exit=0` and `0` bytes. The bad run prints `bad exit=1`, the same code as the run of S13, and the code `config-frontmatter-field-denied`. `quiet is shorter` prints, because `--quiet` drops the summary.
- **Expect (negative):** `--quiet` does not hide a problem.
- **Trace:** `docs/reference/cli.md` (`--quiet`: print problems only).

### S18 -- Find the 3.0 schema ids and rule pages {#S18}

- **Do:** read the `$id` of both schemas, look for the `[hooks]` table in the config schema, and read the page URL of a rule from `explain --json` and `rules --json`.

```sh
cd "$JROOT/work/j04"
"$SLOPVAC" validate --schema config > s18c.json; "$SLOPVAC" validate --schema frontmatter > s18f.json
"$VENV/bin/python" "$JREP" get s18c.json '$id' properties.hooks; "$VENV/bin/python" "$JREP" get s18f.json '$id'
"$SLOPVAC" explain core:prose-inflation.slop-lexicon --json > s18e.json; "$VENV/bin/python" "$JREP" get s18e.json url
"$SLOPVAC" rules --json | "$VENV/bin/python" -c 'import json,sys; r=json.load(sys.stdin)["rules"]; s5=json.load(open("r.json"))["rules"]; print(len(r), sum(x["url"].startswith("https://slopvac.dev/v3/rules/") for x in r), len(r) > 0 and sorted(x["id"] for x in r) == sorted(x["id"] for x in s5))'
```

- **Expect:** the ids are `"https://slopvac.dev/schemas/v3/config.schema.json"` and `"https://slopvac.dev/schemas/v3/frontmatter.schema.json"`, and the config schema has a `hooks` property, `{"$ref":"#/$defs/Hooks"}`. The rule page is `"https://slopvac.dev/v3/rules/prose-inflation/slop-lexicon/"`. The last line is `N N True`: the listing is not empty, it holds the same rule IDs as `r.json` of S5, and every rule page is on `slopvac.dev`.
- **Expect (negative):** no id and no rule page names the retired `slopvac.github.io` host.
- **Trace:** `docs/contract/config.md` section 1.3.4 (`[hooks]`). PR #1624 moved the site and the schema ids to `slopvac.dev`, and PR #1644 reads the docs base from `docs/site.toml` in every build profile.

## Success criteria

- SC1: Steps S1 to S3 give the fields kind, severity, scope, fix and exceptions for `core:prose-inflation.slop-lexicon` in text, JSON and Markdown, and the effective level follows the config (`warning` or `error`).
- SC2: Steps S5 to S8 give text, category and kind lists with the matching ids of `rules --json`, a kind sum that equals its rule count, and category sets that match `recommended_for` for 3 genres.
- SC3: Step S9 gives exit 0 for all 13 shipped genres that `plugins list` names, and a rule count of 0 for `ui-copy` only.
- SC4: Steps S11 and S12 give the genre sources `detected`, `default` and `explicit` (twice), the same genre as `lint` for 4 files, and no step changes a file.
- SC5: Steps S13 to S17 report each of the 4 invalid documents and the invalid config with a code and a non-zero exit code, and the valid inputs with exit 0 and no code.
- SC6: Step S18 gives 2 schema ids and one rule page on `slopvac.dev` for each listed rule.

## Known gaps

- G1: S8 shows that `--include-excluded` keeps at least the rules of the plain list. It does not show that the flag brings back a rule whose `applies_to.genres` excludes the genre, because the evidence names no shipped rule that does. Checking that needs a plugin rule. Unconfirmed.
- G2: The documents do not say what `slopvac rules --genre nosuch` should print. It exits 0 with an empty list. No step asserts it. Unconfirmed: the maintainer has not said whether an unknown value is an error.
- G3: The documents give no exit code for `validate` problems in a document. S13, S15 and S17 observe 1, and S14 observes 2 for a config that does not load. Unconfirmed.
- G4: The steps cover the core catalogue only. Rules, genres and categories from plugins belong to J08. Unconfirmed.
- G5: Resolved by the genre-rules-listing fix (PR #1306). `rules --genre` inherits recommended categories through `extends`, so six genres list rules and `ui-copy` lists none because no shipped category names it.
- G6: `genre` and `validate` have no JSON format, so S11, S12 and S14 read the documented `path: genre (source)` line and the `--> file:line:column` location line. Unconfirmed.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->

- **Δ7** 2026-12-31 · S5, S6 · behavior-change
  `rules --category` with a value that names no category is a usage error (exit 2). The core ships 245 rules: 173 checked rules and 72 judgement rules, in 28 categories.
  Evidence: PR #1752 (`a54dd3397`), PR #1908, PR #1909, `docs/reference/cli.md` · by: rc.17 sweep (intent-gated)
- **Δ6** 2026-12-29 · S5, S7, S10, S18 · behavior-change
  The core ships 242 rules: 170 checked rules and 72 judgement rules, in 28 categories. The steps read the count from `rules --json` instead of a literal.
  Evidence: `slopvac rules --format json` on the rc.15 candidate · by: rc.15 cut fixes
- **Δ5** 2026-12-28 · S5, S6, S8, S18 · behavior-change
  The core ships 241 rules, 72 of them judgement rules, because rules 43, 31 and 125 merged into other rules.
  Evidence: PR #1763, bead slopvac-sc49.19 · by: journey author (intent-gated)
- **Δ4** 2026-12-25 · S9 · behavior-change
  The core ships the `decision-record` genre, 13 genres in all, and S9 reads the genre list from `plugins list` instead of a fixed list.
  Evidence: PR #1739, bead slopvac-sc49.17 · by: journey author (intent-gated)
- **Δ3** 2026-12-25 · S2 · behavior-change
  `explain` shows the `what` and `why` of a rule, in the order what, why, examples, fix.
  Evidence: PR #1717, `docs/contract/rules.md` · by: journey sweep
- **Δ2** 2026-12-22 · +S18 · behavior-change
  The JSON Schemas carry `$id` values under `https://slopvac.dev/schemas/v3/`, rule pages moved to `https://slopvac.dev/v3/rules/`, and the config schema gained the `[hooks]` table.
  Evidence: PR #1624 (`6a919a0b`), PR #1608 (`f721a090`), `docs/contract/config.md` section 1.3.4 · by: journey author (intent-gated)
- **Δ5** 2026-12-28 · S11 · behavior-change
  `genre` on a missing file reports `input-unreadable`, as `lint` does, not `genre-failed`.
  Evidence: commit `4bd3580c7`, `docs/contract/policies.md` (`genre` keeps the `lint` codes) · by: journey sweep 2
