---
id: J07
title: Manage project terms
version: 5
status: draft
last_reviewed: 2026-12-13
actors: [cli-user]
surfaces: [terms]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/reference/cli.md, docs/contract/plugins.md, docs/reference/error-codes.lock, README.md, CHANGELOG.md, crates/slopvac-terms/src/cli.rs]
---

## Goal

A user keeps a list of product names and other terms in `.slopvac/terms.toml` and checks files against it. Done means each `terms` subcommand changes the terms file, or leaves it byte-identical, as its help text states. `terms check` and `lint` report the same wrong-case positions. Every subcommand exits with the code that `crates/slopvac-terms/src/cli.rs` returns. The code is 0 on success, and 1 for `check` with a finding, `search` with no hit and `remove` of a missing term. It is 2, with a stable `error[<code>]`, for a refused call.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$VENV` and `$SLOPVAC` from that recipe.
- P2: Steps S1 to S8 share one project directory, `$JROOT/work/j07/p`, and run in order. S9 to S12 build their own directories under `$JROOT/work/j07`. This block creates the shared project and the sample documents:

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
J="$JROOT/work/j07"; rm -rf "$J"; mkdir -p "$J/p"; cd "$J/p"; git init -q
printf 'schema_version = 3\n' > slopvac.toml
printf 'Use github and GITHUB, Kubernetes and kubernetes and k8s and K8s, Seamless and seamless.\n' > doc.md
printf 'Use GitHub and Kubernetes and K8s and seamless.\n' > good.md
```

- P3: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh` in the checkout under test. The steps source it. It defines `sv_run LABEL OUT CMD...`, which runs `CMD` with standard output and standard error in the file `OUT`, prints `LABEL exit=N` (`exit=N` for an empty label) and never stops the `set -e` session. A step filters `OUT` after it, so a pipe never hides the exit status of the CLI.
- P4: `terms` has no `--format` option (`crates/slopvac-terms/src/cli.rs:30-122`). Its structured output is the tab-separated rows of `list`, `search` and `suggest` (`cli.rs:209-218`, `cli.rs:398-401`) and the `path:line:col: found -> expected` lines of `check`. It also includes the terms file itself, which the steps read with `tomllib`, and the stable code in `error[<code>]` on standard error. No step asserts on the wording of a confirmation or an error message.
- P5: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 -- List terms when there are none {#S1}

- **Do:** list the terms of the new project, then with `--builtin`.

```sh
cd "$JROOT/work/j07/p"
rc=0; "$SLOPVAC" terms list > l.txt || rc=$?; echo "exit=$rc"; wc -c < l.txt | tr -d ' '
rc=0; "$SLOPVAC" terms list --builtin > b.txt || rc=$?; echo "builtin exit=$rc"
wc -l < b.txt | tr -d ' '; awk -F'\t' '{print NF}' b.txt | sort -u; awk -F'\t' '{print $3}' b.txt | sort -u; grep -c "^Kubernetes$(printf '\t')" b.txt || true
test -e .slopvac && echo "DIR CREATED" || echo "no .slopvac"
```

- **Expect:** the first run exits 0 and prints 0 bytes. The `--builtin` run exits 0 and prints more than 100 rows. Every row has 3 tab-separated fields (term, kind, source), and the source field holds only `builtin`. One row starts with `Kubernetes`. The last line is `no .slopvac`.
- **Expect (negative):** a list run creates no `.slopvac` directory.
- **Trace:** `crates/slopvac-terms/src/cli.rs:197-235` (`rows`, `print_row`, `cmd_list`).

### S2 -- Add terms {#S2}

- **Do:** add four terms with different options. Read the file.

```sh
cd "$JROOT/work/j07/p"
"$SLOPVAC" terms add GitHub > /dev/null; echo "a=$?"
"$SLOPVAC" terms add Kubernetes --variant K8s --kind tool > /dev/null; echo "b=$?"
"$SLOPVAC" terms add seamless > /dev/null; echo "c=$?"
"$SLOPVAC" terms add zorblax --case-sensitive > /dev/null; echo "d=$?"
"$VENV/bin/python" -c 'import tomllib; d=tomllib.load(open(".slopvac/terms.toml","rb")); print(d["schema_version"]); [print(t) for t in d["terms"]]'
```

- **Expect:** each add exits 0 (`a=0` to `d=0`). The Python lines are `3`, then `{'term': 'GitHub'}`, `{'term': 'Kubernetes', 'kind': 'tool', 'variants': ['K8s']}`, `{'term': 'seamless', 'ignore_case': True}` and `{'term': 'zorblax', 'case_sensitive': True}`, in that order.
- **Expect (negative):** `GitHub` has no `ignore_case` key and no `case_sensitive` key: a term with an uppercase letter flags wrong case by default (`crates/slopvac-terms/src/edit.rs:277-279`).
- **Trace:** `docs/reference/cli.md` (`terms add`: lower-case terms default to ignoring case), `crates/slopvac-terms/src/cli.rs:260-302`, `docs/contract/plugins.md` section 6.

### S3 -- Refuse invalid additions {#S3}

- **Do:** add a term that exists, an empty term, and a term with two conflicting case options. Compare the file before and after.

```sh
. "$JLIB"
cd "$JROOT/work/j07/p"
before=$(shasum -a 256 .slopvac/terms.toml)
sv_run "duplicate" rc.out "$SLOPVAC" terms add GitHub; grep -o '^error\[[a-z0-9-]*\]' rc.out
sv_run "empty" rc.out "$SLOPVAC" terms add ''; grep -o '^error\[[a-z0-9-]*\]' rc.out
sv_run "conflict" rc.out "$SLOPVAC" terms add Bar --ignore-case --case-sensitive; grep -o '^error\[[a-z0-9-]*\]' rc.out
[ "$before" = "$(shasum -a 256 .slopvac/terms.toml)" ] && echo "file unchanged"
```

- **Expect:** each of the three runs exits 2. The duplicate and the empty term print the code `error[terms-entry]`; the conflict prints `error[usage]`, because clap refuses the pair (`cli.rs:66-70`). `file unchanged` prints.
- **Expect (negative):** no refused call changes the terms file.
- **Trace:** `docs/reference/error-codes.lock` (`terms-entry`, `usage`), `CHANGELOG.md` ("the terms schema refuses a whitespace-only term").

### S4 -- List and search terms {#S4}

- **Do:** list the project terms, and filter by a kind that one term has and by a kind that none has. Search by substring in two cases, and search for a word that no term holds.

```sh
. "$JLIB"
cd "$JROOT/work/j07/p"
sv_run "list" sv.out "$SLOPVAC" terms list; awk -F'\t' '{print $1, $2, $3}' sv.out
sv_run "kind" sv.out "$SLOPVAC" terms list --kind tool; cut -f1 sv.out
sv_run "nokind" sv.out "$SLOPVAC" terms list --kind nosuch; wc -c < sv.out | tr -d ' '
sv_run "kube" sv.out "$SLOPVAC" terms search KUBE; awk -F'\t' '{print $1, $3}' sv.out | sort -u
sv_run "zorb" sv.out "$SLOPVAC" terms search zorb; cut -f1,3 sv.out
sv_run "none" sv.out "$SLOPVAC" terms search qqqqq; wc -c < sv.out | tr -d ' '
```

- **Expect:** `list exit=0`, and four rows in file order: `GitHub - project`, `Kubernetes tool project`, `seamless - project`, `zorblax - project`. `kind exit=0` with the one row `Kubernetes`. `nokind exit=0` with 0 bytes. `kube exit=0`; the search ignores case and also searches the built-in list, so its rows include `Kubernetes project`, `Kubernetes builtin` and `kubectl builtin`. `zorb exit=0` with the one row `zorblax project`. `none exit=1` with 0 bytes, because a search with no hit returns 1 (`crates/slopvac-terms/src/cli.rs:237-258`).
- **Expect (negative):** the search for `qqqqq` prints no row.
- **Trace:** `docs/reference/cli.md` (`terms search`: find terms by substring, ignoring case).

### S5 -- Check files for wrong-case terms {#S5}

- **Do:** check the document with wrong spellings and the document with right ones, both together, and a file that does not exist.

```sh
. "$JLIB"
cd "$JROOT/work/j07/p"
sum=$(cat doc.md good.md | shasum -a 256)
sv_run "doc" sv.out "$SLOPVAC" terms check doc.md; cat sv.out
sv_run "good" sv.out "$SLOPVAC" terms check good.md; wc -c < sv.out | tr -d ' '
sv_run "both" sv.out "$SLOPVAC" terms check doc.md good.md; wc -l < sv.out | tr -d ' '
sv_run "missing" rc.out "$SLOPVAC" terms check missing.md; grep -o '^error\[[a-z0-9-]*\]' rc.out
[ "$sum" = "$(cat doc.md good.md | shasum -a 256)" ] && echo "docs unchanged"
```

- **Expect:** `doc exit=1` and four lines: `doc.md:1:5: github -> GitHub`, `doc.md:1:16: GITHUB -> GitHub`, `doc.md:1:39: kubernetes -> Kubernetes` and `doc.md:1:54: k8s -> Kubernetes`. No line for the accepted variant `K8s`, and none for `Seamless` or `seamless`, because that term ignores case. `good exit=0` with 0 bytes. `both exit=1` with `4` lines. `missing exit=2` with `error[terms-io]`. `docs unchanged` prints.
- **Expect (negative):** the check run changes no file.
- **Trace:** `docs/reference/cli.md` (`terms check`: exit 1 when any are found), `crates/slopvac-terms/src/cli.rs:328-356`.

### S6 -- Lint with the same terms {#S6}

- **Do:** lint the document with `--format json` and compare the positions of the casing findings with the `terms check` lines.

```sh
. "$JLIB"
cd "$JROOT/work/j07/p"
sv_run "check" sv.out "$SLOPVAC" terms check doc.md; cut -d: -f2,3 sv.out | sort > check.pos
rc=0; "$SLOPVAC" lint doc.md --category terms --format json > lint.json 2> lint.err || rc=$?; echo "lint exit=$rc"
"$VENV/bin/python" - <<'EOF' > lint.pos
import json
d = json.load(open("lint.json"))
for f in d["documents"][0]["findings"]:
    print(f["rule_id"], f["matched_text"], f"{f['line']}:{f['column']}", sep="\t")
EOF
cut -f1 lint.pos | sort -u; cut -f2 lint.pos | tr '\n' ' '; echo
cut -f3 lint.pos | sort | diff check.pos - && echo "same positions"
```

- **Expect:** `check exit=1` and `lint exit=1`. The only `rule_id` is `core:terms.casing`. The `matched_text` values are `github GITHUB kubernetes k8s`. `same positions` prints.
- **Expect (negative):** no finding has the `matched_text` `K8s`, `Seamless` or `seamless`. The terms of this document are also built in (S1), so this step does not show that `lint` reads the project file; S13 does.
- **Trace:** `README.md` ("A term sets the spelling that the casing rule checks"), `crates/slopvac/src/lint_terms.rs`.

### S7 -- Remove a term {#S7}

- **Do:** remove one term, list the rest, remove a term that does not exist, and compare the file.

```sh
. "$JLIB"
cd "$JROOT/work/j07/p"
sv_run "remove" sv.out "$SLOPVAC" terms remove GitHub
sv_run "list" sv.out "$SLOPVAC" terms list; cut -f1 sv.out | tr '\n' ' '; echo
cp .slopvac/terms.toml after.toml
sv_run "missing" sv.out "$SLOPVAC" terms remove nothere
cmp .slopvac/terms.toml after.toml && echo "file unchanged"
```

- **Expect:** `remove exit=0`. `list exit=0` and the terms `Kubernetes seamless zorblax`. `missing exit=1` (`crates/slopvac-terms/src/cli.rs:306-326`) and `file unchanged`.
- **Expect (negative):** the remove run does not touch the other three terms.
- **Trace:** `docs/reference/cli.md` (`terms remove`).

### S8 -- Choose another terms file with --files {#S8}

- **Do:** add a term to the default file and another term to a second file with `--files`. List the second file and check a document against each file.

```sh
. "$JLIB"
cd "$JROOT/work/j07/p"
"$SLOPVAC" terms add Quuxify > /dev/null
sv_run "add" sv.out "$SLOPVAC" terms add Widget --files extra/terms.toml
"$VENV/bin/python" -c 'import tomllib; d=tomllib.load(open("extra/terms.toml","rb")); print(d["schema_version"], [t["term"] for t in d["terms"]])'
sv_run "list" sv.out "$SLOPVAC" terms list --files extra/terms.toml; cut -f1,3 sv.out
printf 'The widget and Widget and quuxify and Quuxify.\n' > w.md
sv_run "check files" sv.out "$SLOPVAC" terms check w.md --files extra/terms.toml; cat sv.out
sv_run "check default" sv.out "$SLOPVAC" terms check w.md; cat sv.out
sv_run "search" sv.out "$SLOPVAC" terms search wid --files extra/terms.toml; awk -F'\t' '$3 == "project" {print $1}' sv.out
```

- **Expect:** `add exit=0`, and the Python line is `3 ['Widget']`. `list exit=0` with one row, `Widget project`. `check files exit=1` with the one line `w.md:1:5: widget -> Widget`, because `--files` replaces the default `.slopvac/terms.toml` (`crates/slopvac-terms/src/cli.rs:124-135`). `check default exit=1` with the one line `w.md:1:27: quuxify -> Quuxify`. `search exit=0` with one project row, `Widget`.
- **Expect (negative):** the check with `--files` does not report `quuxify`, which sits only in the default file, and neither check run changes a terms file.
- **Trace:** `docs/reference/cli.md` (`--files`: terms file, default `.slopvac/terms.toml`).

### S9 -- Suggest terms from files {#S9}

- **Do:** ask for suggestions from a document with repeated names, raise the minimum, check that nothing is written, accept one, and accept a name that is not a suggestion.

```sh
. "$JLIB"
cd "$JROOT/work/j07"; rm -rf s; mkdir s; cd s; git init -q; printf 'schema_version = 3\n' > slopvac.toml
printf 'Zephyr Cloud runs on Zephyr Cloud. ACME ACME ACME.\n' > s.md
sv_run "suggest" sv.out "$SLOPVAC" terms suggest s.md; cat sv.out
sv_run "min 3" sv.out "$SLOPVAC" terms suggest s.md --min 3; cut -f1 sv.out
test -e .slopvac/terms.toml && echo "FILE CREATED" || echo "nothing written"
sv_run "accept" sv.out "$SLOPVAC" terms suggest s.md --accept 'Zephyr Cloud'
"$VENV/bin/python" -c 'import tomllib; print([t["term"] for t in tomllib.load(open(".slopvac/terms.toml","rb"))["terms"]])'
sv_run "again" sv.out "$SLOPVAC" terms suggest s.md; cut -f1 sv.out
cp .slopvac/terms.toml keep.toml
sv_run "bad accept" rc.out "$SLOPVAC" terms suggest s.md --accept Nothing; grep -o '^error\[[a-z0-9-]*\]' rc.out
cmp .slopvac/terms.toml keep.toml && echo "file unchanged"
```

- **Expect:** `suggest exit=0` and two rows of four tab-separated fields (term, count, files, first location): `ACME 3 1 s.md:1:36` and `Zephyr Cloud 2 1 s.md:1:1`. `min 3 exit=0` with only `ACME`. `nothing written` prints. `accept exit=0`, and the Python line is `['Zephyr Cloud']`. `again exit=0` with only `ACME`. `bad accept exit=2` with `error[terms-entry]`, and `file unchanged`.
- **Expect (negative):** a suggestion run without `--accept` writes no file, and a refused `--accept` adds no term.
- **Trace:** `docs/reference/cli.md` (`terms suggest`: nothing is written unless you name a term with `--accept`; `--min`), `crates/slopvac-terms/src/cli.rs:358-431`.

### S10 -- Import words from other tools {#S10}

- **Do:** import a Vale `accept.txt`, a cspell JSON config and a codespell list. Import the first file again. Then import a cspell YAML file, a Vale pattern, a missing file and an unknown source.

```sh
. "$JLIB"
cd "$JROOT/work/j07"; rm -rf i; mkdir i; cd i; git init -q; printf 'schema_version = 3\n' > slopvac.toml
printf 'Alpha\nBeta\n' > accept.txt; printf '{"words":["Gamma"]}\n' > cspell.json; printf 'delta\n' > ignore.txt
printf 'words:\n  - Omega\n' > cspell.yaml; printf '[Aa]lpha\n' > pattern.txt
terms() { "$VENV/bin/python" -c 'import tomllib; print(" ".join(t["term"] for t in tomllib.load(open(".slopvac/terms.toml","rb"))["terms"]))'; }
sv_run "vale" sv.out "$SLOPVAC" terms import --from vale accept.txt; terms
sv_run "cspell" sv.out "$SLOPVAC" terms import --from cspell cspell.json; terms
sv_run "codespell" sv.out "$SLOPVAC" terms import --from codespell ignore.txt; terms
cp .slopvac/terms.toml keep.toml
sv_run "again" sv.out "$SLOPVAC" terms import --from vale accept.txt; cmp .slopvac/terms.toml keep.toml && echo "again unchanged"
sv_run "yaml" rc.out "$SLOPVAC" terms import --from cspell cspell.yaml; grep -o '^error\[[a-z0-9-]*\]' rc.out
sv_run "pattern" sv.out "$SLOPVAC" terms import --from vale pattern.txt; terms
sv_run "missing" rc.out "$SLOPVAC" terms import --from vale missing.txt; grep -o '^error\[[a-z0-9-]*\]' rc.out
sv_run "from" rc.out "$SLOPVAC" terms import --from nosuch accept.txt; grep -o '^error\[[a-z0-9-]*\]' rc.out
cmp .slopvac/terms.toml keep.toml && echo "file unchanged"
```

- **Expect:** `vale exit=0` then `Alpha Beta`; `cspell exit=0` then `Alpha Beta Gamma`; `codespell exit=0` then `Alpha Beta Gamma delta`. `again exit=0` and `again unchanged`, because a word already present is not added twice (`crates/slopvac-terms/src/cli.rs:447-457`). `yaml exit=2` with `error[terms-parse]`. `pattern exit=0` and still `Alpha Beta Gamma delta`: a Vale regular expression is skipped, not imported. `missing exit=2` with `error[terms-io]`. `from exit=2` with `error[usage]`. The last line is `file unchanged`.
- **Expect (negative):** the failing runs and the pattern run add no term.
- **Trace:** `docs/reference/cli.md` (`terms import`: a Vale `accept.txt`, a cspell JSON config (YAML configs are not supported) or a codespell ignore list), `crates/slopvac-terms/src/import.rs`.

### S11 -- Read two terms files, write the first {#S11}

- **Do:** name two terms files with repeated `--files`. List and check against both, then add a term with both named.

```sh
. "$JLIB"
cd "$JROOT/work/j07"; rm -rf m; mkdir m; cd m; git init -q; printf 'schema_version = 3\n' > slopvac.toml
"$SLOPVAC" terms add Widget --files a.toml > /dev/null; "$SLOPVAC" terms add Quuxify --files b.toml > /dev/null
printf 'The widget and quuxify.\n' > w.md
sv_run "list" sv.out "$SLOPVAC" terms list --files a.toml --files b.toml; cut -f1 sv.out | tr '\n' ' '; echo
sv_run "check" sv.out "$SLOPVAC" terms check w.md --files a.toml --files b.toml; cut -d: -f2,3 sv.out | tr '\n' ' '; echo
sv_run "add" sv.out "$SLOPVAC" terms add Gizmo --files a.toml --files b.toml
for f in a.toml b.toml; do "$VENV/bin/python" -c 'import sys,tomllib; print(sys.argv[1], [t["term"] for t in tomllib.load(open(sys.argv[1],"rb"))["terms"]])' "$f"; done
test -e .slopvac && echo "DEFAULT CREATED" || echo "no default file"
```

- **Expect:** `list exit=0` and `Widget Quuxify`. `check exit=1` with the positions `1:5 1:16`. `add exit=0`. The file lines are `a.toml ['Widget', 'Gizmo']` and `b.toml ['Quuxify']`: `list`, `search` and `check` read every named file, and `add`, `remove`, `suggest --accept` and `import` write only the first (`load_project` at `crates/slopvac-terms/src/cli.rs:147` reads every file; `paths[0]` at `crates/slopvac-terms/src/cli.rs:285`, `cli.rs:311`, `cli.rs:415` and `cli.rs:444`). The last line is `no default file`.
- **Expect (negative):** the add does not touch `b.toml`, and no run creates `.slopvac/terms.toml`.
- **Trace:** `crates/slopvac-terms/src/cli.rs:21-27` (`--files` takes `ArgAction::Append`).

### S12 -- Built-in terms, code spans and unreadable terms files {#S12}

- **Do:** in a project without a terms file, check a document with a wrong-case built-in name inside and outside a code span. Then point `--files` at a terms file newer than the build and at a malformed one.

```sh
. "$JLIB"
cd "$JROOT/work/j07"; rm -rf b; mkdir b; cd b; git init -q; printf 'schema_version = 3\n' > slopvac.toml
printf 'Use github here and `github` in code.\n' > c.md
sv_run "builtin" sv.out "$SLOPVAC" terms check c.md; cat sv.out
printf 'schema_version = 99\n' > new.toml; printf 'schema_version = 3\nterms = [\n' > bad.toml
sv_run "newer" rc.out "$SLOPVAC" terms list --files new.toml; grep -o '^error\[[a-z0-9-]*\]' rc.out
sv_run "malformed" rc.out "$SLOPVAC" terms check c.md --files bad.toml; grep -o '^error\[[a-z0-9-]*\]' rc.out
```

- **Expect:** `builtin exit=1` with the one line `c.md:1:5: github -> GitHub`: `check` uses the built-in list when the project has no terms file, and skips inline code and code blocks (`crates/slopvac-terms/src/cli.rs:334-342`). `newer exit=2` with `error[terms-schema-version]`. `malformed exit=2` with `error[terms-parse]`.
- **Expect (negative):** no finding is reported for the `github` inside the backticks, and the refused runs print no finding line.
- **Trace:** `docs/reference/error-codes.lock` (`terms-schema-version`, `terms-parse`), `crates/slopvac/src/owners.rs:215-221` (a newer file is refused with the upgrade help).

### S13 -- Lint reads the project terms file {#S13}

- **Do:** in a project whose only terms are in `.slopvac/terms.toml`, lint a document that misspells a term that is not built in. Then name the same file in `terms.files` of `slopvac.toml` and lint again. Then name another file, and then an empty list.

```sh
. "$JLIB"
cd "$JROOT/work/j07"; rm -rf t; mkdir t; cd t; git init -q; printf 'schema_version = 3\n' > slopvac.toml
"$SLOPVAC" terms add Zorblax > /dev/null
printf 'Zorblax is here. Use zorblax here.\n' > z.md
ids() { "$VENV/bin/python" -c 'import json,sys; d=json.load(open(sys.argv[1])); print([(f["rule_id"], f["line"], f["column"]) for f in d["documents"][0]["findings"]])' "$1"; }
sv_run "check" sv.out "$SLOPVAC" terms check z.md; cut -d: -f2,3 sv.out
rc=0; "$SLOPVAC" lint z.md --category terms --format json > d.json 2> d.err || rc=$?; echo "default exit=$rc"; ids d.json
printf 'schema_version = 3\n\n[terms]\nfiles = [".slopvac/terms.toml"]\n' > slopvac.toml
rc=0; "$SLOPVAC" lint z.md --category terms --format json > n.json 2> n.err || rc=$?; echo "named exit=$rc"; ids n.json
printf 'schema_version = 3\n[[terms]]\nterm = "Acme"\n' > other.toml
printf 'schema_version = 3\n\n[terms]\nfiles = ["other.toml"]\n' > slopvac.toml
rc=0; "$SLOPVAC" lint z.md --category terms --format json > o.json 2> o.err || rc=$?; echo "other exit=$rc"; ids o.json
printf 'schema_version = 3\n\n[terms]\nfiles = []\n' > slopvac.toml
rc=0; "$SLOPVAC" lint z.md --category terms --format json > e.json 2> e.err || rc=$?; echo "empty exit=$rc"; ids e.json
```

- **Expect:** `check exit=1` with the position `1:22`. `default exit=0` and `[('core:terms.casing', 1, 22)]`: one warning keeps the run above the score gate, so the exit stays 0. The project file `.slopvac/terms.toml` merges with the terms of plugins and styles (`docs/contract/plugins.md` section 6, line 119), and `README.md:130` says that terms live there and set the spelling that the casing rule checks. `named exit=0` with the same list. `other exit=0` and `[]`: a `terms.files` list replaces the default file. `empty exit=0` and `[]`: `files = []` reads no terms file.
- **Expect (negative):** `lint` does not need a `terms.files` entry to read `.slopvac/terms.toml`, so the default run is not clean.
- **Trace:** `docs/contract/plugins.md` section 6, `README.md` (terms), PR #1644 (lint reads `.slopvac/terms.toml` when `terms.files` is not set; a list replaces it). Finding JV-0020.

### S14 -- Write only the first file with remove, accept and import {#S14}

- **Do:** build two terms files that both hold `Beta`. Run `remove`, `suggest --accept` and `import` with both files named, and compare `b.toml` byte for byte after each run.

```sh
. "$JLIB"
cd "$JROOT/work/j07"; rm -rf f; mkdir f; cd f; git init -q; printf 'schema_version = 3\n' > slopvac.toml
"$SLOPVAC" terms add Alpha --files a.toml > /dev/null; "$SLOPVAC" terms add Beta --files a.toml > /dev/null
"$SLOPVAC" terms add Beta --files b.toml > /dev/null; "$SLOPVAC" terms add Gamma --files b.toml > /dev/null
names() { "$VENV/bin/python" -c 'import sys,tomllib; print(sys.argv[1], [t["term"] for t in tomllib.load(open(sys.argv[1],"rb"))["terms"]])' "$1"; }
cp b.toml b.keep
sv_run "remove" sv.out "$SLOPVAC" terms remove Beta --files a.toml --files b.toml; names a.toml; cmp b.toml b.keep && echo "b unchanged"
sv_run "remove only in b" sv.out "$SLOPVAC" terms remove Gamma --files a.toml --files b.toml; cmp b.toml b.keep && echo "b unchanged"
printf 'Zephyr Cloud runs on Zephyr Cloud.\n' > s.md
sv_run "accept" sv.out "$SLOPVAC" terms suggest s.md --accept 'Zephyr Cloud' --files a.toml --files b.toml; names a.toml; cmp b.toml b.keep && echo "b unchanged"
printf 'Imported\n' > accept.txt
sv_run "import" sv.out "$SLOPVAC" terms import --from vale accept.txt --files a.toml --files b.toml; names a.toml; cmp b.toml b.keep && echo "b unchanged"
test -e .slopvac && echo "DEFAULT CREATED" || echo "no default file"
```

- **Expect:** `remove exit=0` and `a.toml ['Alpha']`, then `b unchanged`. `remove only in b exit=1` and `b unchanged`: `Gamma` sits only in the second file, and `remove` looks at the first file alone. `accept exit=0` and `a.toml ['Alpha', 'Zephyr Cloud']`, then `b unchanged`. `import exit=0` and `a.toml ['Alpha', 'Zephyr Cloud', 'Imported']`, then `b unchanged`. The last line is `no default file`.
- **Expect (negative):** `b.toml` stays byte-identical through all four runs, although it holds `Beta`, and no run creates `.slopvac/terms.toml`.
- **Trace:** `crates/slopvac-terms/src/cli.rs:285`, `cli.rs:311`, `cli.rs:415` and `cli.rs:444` (each writes `paths[0]`); S11 shows the same rule for `add`.

### S15 -- A capitalized multi-word term exempts its span from lexical rules {#S15}

- **Do:** lint a sentence that starts with the product name `Seamless Pay`. The slop-lexicon rule flags `Seamless`. Run it without the term as the control, then with the term, then with a wrong-case copy of the sentence, and last with a single lower-case term. `terms.files` names the project file in every run, because `lint` does not read `.slopvac/terms.toml` by default (S13). A config that sets `terms.files` leaves `terms add` with no default file, so each `terms add` passes `--files .slopvac/terms.toml`.

```sh
. "$JLIB"
cd "$JROOT/work/j07"; rm -rf x; mkdir x; cd x; git init -q
printf 'schema_version = 3\n\n[terms]\nfiles = [".slopvac/terms.toml"]\n' > slopvac.toml
printf 'Seamless Pay is here.\n' > a.md; printf 'Try seamless pay now.\n' > b.md; printf 'Seamless is here.\n' > c.md
lex() { rc=0; "$SLOPVAC" lint "$1" --format json > "$1.json" 2> "$1.err" || rc=$?; "$VENV/bin/python" -c 'import json,sys; d=json.load(open(sys.argv[1])); print(sys.argv[1], sorted((f["rule_id"], f["matched_text"], f["line"], f["column"]) for f in d["documents"][0]["findings"] if f["rule_id"] == "core:prose-inflation.slop-lexicon"))' "$1.json"; }
"$SLOPVAC" terms add Zorblax --files .slopvac/terms.toml > /dev/null
echo "control"; lex a.md
"$SLOPVAC" terms add 'Seamless Pay' --files .slopvac/terms.toml > /dev/null
echo "term"; lex a.md; lex b.md
rm -rf .slopvac; "$SLOPVAC" terms add seamless --files .slopvac/terms.toml > /dev/null
echo "lower single"; lex c.md
```

- **Expect:** `control` (the file holds only an unrelated term, `Zorblax`) prints `a.md.json [('core:prose-inflation.slop-lexicon', 'Seamless', 1, 1)]`. Under `term`, `a.md.json` prints `[]`, and `b.md.json` prints one finding with `matched_text` `seamless` at line 1, column 5: the wrong-case spelling is not an occurrence of the case-sensitive term. Under `lower single`, `c.md.json` prints one finding for `Seamless` at 1, 1: a lower-case single-word term exempts no span (`docs/contract/plugins.md` section 6, line 117).
- **Expect (negative):** the exemption removes only the slop-lexicon finding of the covered span. The step does not assert on any other rule.
- **Trace:** `docs/contract/plugins.md` section 6, lines 117 and 119. Cross-reference: `terms.allow`, explicit `terms.files`, `terms.blocklists`, relative path resolution and list replacement belong to [J05](../J05-config/journey.md) (G4).

### S16 -- A configless nested repository reads no terms file {#S16}

- **Do:** put a terms file and a config in an outer repository, and a nested repository below it that holds no `slopvac.toml`. Lint the same text in both, from the outer directory and from the nested one.

```sh
cd "$JROOT/work/j07"; rm -rf nest; mkdir -p nest/inner; cd nest; git init -q; git init -q inner
printf 'schema_version = 3\n' > slopvac.toml
"$SLOPVAC" terms add Zorblax > /dev/null
printf 'Zorblax is here. Use zorblax here.\n' > z.md; cp z.md inner/z.md
ids() { "$VENV/bin/python" -c 'import json,sys; d=json.load(open(sys.argv[1])); print([(x["path"], [(f["rule_id"], f["line"]) for f in x["findings"]]) for x in d["documents"]])' "$1"; }
rc=0; "$SLOPVAC" lint z.md inner/z.md --category terms --format json > o.json 2>/dev/null || rc=$?; echo "outer exit=$rc"; ids o.json
cd inner; rc=0; "$SLOPVAC" lint z.md --category terms --format json > i.json 2>/dev/null || rc=$?; echo "inner exit=$rc"; ids i.json
```

- **Expect:** `outer exit=0` and `[('z.md', [('core:terms.casing', 1)]), ('inner/z.md', [])]`: the document under the config gets the wrong-case finding, and the nested one gets none. `inner exit=0` and `[('z.md', [])]`: the same text gives no finding when the run starts in the nested repository.
- **Expect (negative):** a document that no `slopvac.toml` governs does not read the `.slopvac/terms.toml` of an outer repository or of the run root, whatever the working directory.
- **Trace:** `docs/contract/config.md` section 1.2 (a file under no `slopvac.toml` reads no terms file) and section 2 rule 4, PR #1694.

### S17 -- Name the place of a refused terms file and never quote it {#S17}

- **Do:** read three refused terms files that hold a duplicate term, an unknown key and a broken line, each with a distinctive word. Look for the words in the output.

```sh
. "$JLIB"
cd "$JROOT/work/j07"; rm -rf q; mkdir q; cd q; git init -q; printf 'schema_version = 3\n' > slopvac.toml
printf 'schema_version = 3\n[[terms]]\nterm = "Zephyrleak"\n[[terms]]\nterm = "Zephyrleak"\n' > dup.toml
printf 'schema_version = 3\nleakedkey = 1\n' > unk.toml
printf 'schema_version = 3\nterms = ["leakedsnippet"\n' > bad.toml
for f in dup unk bad; do
  sv_run "$f" $f.out "$SLOPVAC" terms list --files $f.toml
  grep -o '^error\[[a-z-]*\]' $f.out
  grep -c "$f.toml" $f.out
  grep -o '[0-9][0-9]*' $f.out | tr '\n' ' '; echo
done
for f in dup unk bad; do n=$(grep -c -i -E 'Zephyrleak|leakedkey|leakedsnippet' $f.out) || [ $? -eq 1 ]; echo "$f.out matches=$n"; done
```

- **Expect:** each run exits 2. `dup` prints the code `error[terms-entry]`, then `1` (the output names `dup.toml` on one line) and the place `2` (entry 2). `unk` prints `error[terms-unknown-key]`, `1` and an empty line (it has no number: the refusal is about the key, not a place). `bad` prints `error[terms-parse]`, `1` and the place `2 25` (line 2, column 25). The last three lines are `dup.out matches=0`, `unk.out matches=0` and `bad.out matches=0`. The step pins the codes, the file name and the numbers of the place, and not the wording of the message, which is not stable (`docs/engineering.md`, the rule on error codes: codes are part of the interface and message text is not).
- **Expect (negative):** no refusal quotes the duplicate term, the key or the text of the line.
- **Trace:** `docs/contract/policies.md` section 1.7 (a message names the file and the place, not its text), `docs/engineering.md` (Logging and output), PR #1704.

### S18 -- A term inside a hyphenated name is not a whole word {#S18}

- **Do:** add the term `SARIF` to the file that `terms.files` names, then lint a sentence that holds `upload-sarif`, `sarif-based` and a standalone `sarif`.

```sh
. "$JLIB"
cd "$JROOT/work/j07" && rm -rf hy && mkdir hy && cd hy && git init -q || exit 1
printf 'schema_version = 3\n\n[terms]\nfiles = [".slopvac/terms.toml"]\n' > slopvac.toml
"$SLOPVAC" terms add SARIF --files .slopvac/terms.toml > /dev/null
printf 'Run the upload-sarif step, the sarif-based tool and sarif now.\n' > h.md
rc=0; "$SLOPVAC" lint h.md --format json > l.json 2> l.err || rc=$?; echo "lint exit=$rc"
"$VENV/bin/python" -c 'import json; d=json.load(open("l.json")); print(sorted((f["rule_id"], f["matched_text"], f["line"], f["column"]) for f in d["documents"][0]["findings"] if f["rule_id"] == "core:terms.casing"))'
```

- **Expect:** `lint exit=0` and one finding, `[('core:terms.casing', 'sarif', 1, 53)]`: the standalone `sarif` is the only match. `upload-sarif` and `sarif-based` give none.
- **Expect (negative):** a hyphen between word characters does not split a name into words, so no finding names `upload-sarif` or `sarif-based`.
- **Trace:** `docs/contract/plugins.md` section 6 (the casing check matches a term only as a whole word, and a hyphen between word characters is part of the word), PR #1731.

## Success criteria

- SC1: Steps S2 to S12 and S14 each change the terms file, or leave it byte-identical, as the Expect says. Every refused call (S3, S7 missing term, S9 bad accept, S10 errors, S12) leaves 0 bytes changed.
- SC2: Step S5 exits 1 with exactly 4 wrong-case lines for the sample document, and 0 with 0 bytes for the corrected one.
- SC3: Step S6 gives the same set of positions for `lint --format json` and `terms check`.
- SC4: Steps S8 and S11 read only the files that `--files` names, and S11 and S14 write only the first one, for `add`, `remove`, `suggest --accept` and `import`.
- SC5: Every exit code in S1 to S13 is 0, 1 or 2, and each one matches the Expect.
- SC6: In S13 `lint` reports the 1 wrong-case project term that `terms check` reports, with and without `terms.files`.
- SC7: In S14 `b.toml` stays byte-identical through `remove`, `suggest --accept` and `import` with two files named. In S15 the slop-lexicon finding for `Seamless` disappears only with the case-sensitive multi-word term `Seamless Pay`, and stays in the wrong-case and single-word lower-case controls.
- SC8: In S16 the nested repository without a `slopvac.toml` gets 0 findings from the outer terms file, from either working directory, while the document under the config gets 1.
- SC9: Step S17 refuses 3 of 3 bad terms files with exit 2 and their codes, and 0 of the 3 distinctive words reach the output.
- SC10: Step S18 gives 1 casing finding, for the standalone `sarif`, and 0 for the 2 hyphenated names.

## Known gaps

- G1: The `terms.allow`, explicit `terms.files`, `terms.blocklists`, relative path resolution and list replacement cases of `docs/contract/plugins.md` section 6 belong to J05, the config journey. J07 links there and does not repeat them. Unconfirmed.
- G2: No document outside the code names the exit 1 of `terms search` with no hit or of `terms remove` of a missing term. S4 and S7 assert the code's value (`crates/slopvac-terms/src/cli.rs:257`, `cli.rs:324`). Unconfirmed.
- G3: The built-in term list is not checked beyond its columns and a sample row. Unconfirmed.
- G4: Terms files named in `slopvac.toml` through `terms.files` and `terms.blocklists` belong to J05. Unconfirmed.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->

- **Δ5** 2026-12-25 · +S18 · behavior-change
  A term inside a hyphenated name is not a whole word, so the casing check does not flag `upload-sarif` for the term `SARIF`.
  Evidence: PR #1731, `docs/contract/plugins.md` section 6 · by: journey sweep
- **Δ4** 2026-12-24 · +S17 · behavior-change
  A refused terms file or blocklist is named by its file and the place of the fault. The refusal no longer quotes a term, a key or a line of the file.
  Evidence: PR #1704, `docs/contract/policies.md` section 1.7 · by: journey-scribe (intent-gated)
- **Δ3** 2026-12-24 · +S16 · behavior-change
  A document that no `slopvac.toml` governs reads no terms file, whatever directory the run starts in. Before, it read the run root's file.
  Evidence: PR #1694, `docs/contract/config.md` sections 1.2 and 2 · by: journey-scribe (intent-gated)
- **Δ2** 2026-12-23 · S13 · behavior-change
  Lint reads `.slopvac/terms.toml` when `terms.files` is not set. A `terms.files` list replaces that default, and `files = []` reads no terms file.
  Evidence: PR #1644, bead slopvac-8l4.9.214.15 · by: journey-scribe (intent-gated)
