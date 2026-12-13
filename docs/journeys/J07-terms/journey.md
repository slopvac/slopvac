---
id: J07
title: Manage project terms
version: 1
status: draft
last_reviewed: 2026-12-13
actors: [cli-user]
surfaces: [terms]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/reference/cli.md, docs/contract/plugins.md, docs/drafts/README-3.0.md, CHANGELOG.md]
---

## Goal

A user keeps a list of product names and other terms in `.slopvac/terms.toml` and checks files against it. Done means each subcommand changes or reports the terms file as its help text states, and `terms check` exits 1 when it finds a wrong-case term.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$VENV` and `$SLOPVAC` from that recipe.
- P2: Steps S1 to S6 share one project directory, `$JROOT/work/j07/p`, and run in order. Each of the other steps builds its own directory. This block creates the shared project and the sample document:

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
J="$JROOT/work/j07"; rm -rf "$J"; mkdir -p "$J/p"; cd "$J/p"; git init -q
printf 'schema_version = 3\n' > slopvac.toml
printf 'Use github and GITHUB, Kubernetes and kubernetes and k8s and K8s, Seamless and seamless.\n' > doc.md
printf 'Use GitHub and Kubernetes and K8s and seamless.\n' > good.md
```

## Steps

### S1 — List terms when there are none {#S1}

- **Do:** list the terms of the new project, then with `--builtin`, and with `--files` for a file that does not exist.

```sh
cd "$JROOT/work/j07/p"
rc=0; "$SLOPVAC" terms list || rc=$?; echo "exit=$rc"
rc=0; "$SLOPVAC" terms list --builtin > b.txt || rc=$?; echo "builtin exit=$rc"
wc -l < b.txt | tr -d ' '; awk -F'\t' '{print $3}' b.txt | sort -u; grep -c '^Kubernetes' b.txt || true
test -e .slopvac/terms.toml && echo "FILE CREATED" || echo "no terms file"
```

- **Expect:** the first run prints nothing and exits 0. The `--builtin` run exits 0, prints more than 100 rows with three tab-separated columns (term, kind, source), and the source column holds only `builtin`. One row starts with `Kubernetes`. The last line is `no terms file`.
- **Expect (negative):** a list run creates no `.slopvac` directory.
- **Trace:** `docs/reference/cli.md` (`terms list`: `--kind`, `--builtin`, `--files`).

### S2 — Add terms {#S2}

- **Do:** add four terms with different options. Read the messages and the file.

```sh
cd "$JROOT/work/j07/p"
"$SLOPVAC" terms add GitHub; "$SLOPVAC" terms add Kubernetes --variant K8s --kind tool; "$SLOPVAC" terms add seamless; "$SLOPVAC" terms add zorblax --case-sensitive
cat .slopvac/terms.toml
"$VENV/bin/python" -c 'import tomllib; d=tomllib.load(open(".slopvac/terms.toml","rb")); print(d["schema_version"], [t["term"] for t in d["terms"]])'
```

- **Expect:** the four messages read `added GitHub (flags wrong case)`, `added Kubernetes (flags wrong case)`, `added seamless (ignoring case)` and `added zorblax (exact spelling only)`. The file starts with `schema_version = 3` and holds four `[[terms]]` tables. `Kubernetes` has `variants = ["K8s"]` and `kind = "tool"`. `seamless` has `ignore_case = true`. `zorblax` has `case_sensitive = true`. The Python line is `3 ['GitHub', 'Kubernetes', 'seamless', 'zorblax']`.
- **Expect (negative):** `GitHub` has no `ignore_case` key and no `case_sensitive` key.
- **Trace:** `docs/reference/cli.md` (`terms add`: lower-case terms default to ignoring case; `--variant`, `--ignore-case`, `--case-sensitive`), `docs/contract/plugins.md` section 6.

### S3 — Refuse invalid additions {#S3}

- **Do:** add a term that exists, an empty term, and a term with two conflicting case options. Compare the file before and after.

```sh
cd "$JROOT/work/j07/p"
before=$(shasum -a 256 .slopvac/terms.toml)
rc=0; "$SLOPVAC" terms add GitHub > rc.out 2>&1 || rc=$?; cat rc.out | head -1; echo "duplicate exit=$rc"
rc=0; "$SLOPVAC" terms add '' > rc.out 2>&1 || rc=$?; cat rc.out | head -1; echo "empty exit=$rc"
rc=0; "$SLOPVAC" terms add Bar --ignore-case --case-sensitive > rc.out 2>&1 || rc=$?; cat rc.out | head -1; echo "conflict exit=$rc"
[ "$before" = "$(shasum -a 256 .slopvac/terms.toml)" ] && echo "file unchanged"
```

- **Expect:** the duplicate prints `error[terms-entry]` with the text `already exists`. The empty term prints `error[terms-entry]` with the text `term is empty`. The conflict prints `error[usage]`. Each of the three exits 2, and `file unchanged` prints.
- **Expect (negative):** no refused call changes the terms file.
- **Trace:** `docs/reference/cli.md` (`terms add`), `CHANGELOG.md` ("the terms schema refuses a whitespace-only term").

### S4 — List and search terms {#S4}

- **Do:** list the project terms, filter by kind, search by substring in two cases, and search for a word that no term holds.

```sh
cd "$JROOT/work/j07/p"
rc=0; "$SLOPVAC" terms list || rc=$?; echo "exit=$rc"
"$SLOPVAC" terms list --kind tool
"$SLOPVAC" terms search KUBE | awk -F'\t' '{print $1, $3}' | sort -u
"$SLOPVAC" terms search zorb
"$SLOPVAC" terms search qqqqq | wc -l | tr -d ' '
```

- **Expect:** the full list has four rows, each with the source `project`, in the order of the file. The `--kind tool` list has one row, `Kubernetes`. The search for `KUBE` ignores case: it prints `Kubernetes project` and also builtin terms such as `kubectl builtin`. The search for `zorb` prints one row for `zorblax`. The last count is `0`.
- **Expect (negative):** the search for `qqqqq` prints no row.
- **Trace:** `docs/reference/cli.md` (`terms search`: find terms by substring, ignoring case).

### S5 — Check files for wrong-case terms {#S5}

- **Do:** check the document with wrong spellings and the document with right ones. Then check a file that does not exist.

```sh
cd "$JROOT/work/j07/p"
rc=0; "$SLOPVAC" terms check doc.md || rc=$?; echo "exit=$rc"
rc=0; "$SLOPVAC" terms check good.md || rc=$?; echo "good exit=$rc"
"$SLOPVAC" terms check doc.md good.md | wc -l | tr -d ' '
rc=0; "$SLOPVAC" terms check missing.md > rc.out 2>&1 || rc=$?; cat rc.out | head -1; echo "missing exit=$rc"
```

- **Expect:** the first run prints four lines and exits 1: `doc.md:1:5: github -> GitHub`, `doc.md:1:16: GITHUB -> GitHub`, `doc.md:1:39: kubernetes -> Kubernetes` and `doc.md:1:54: k8s -> Kubernetes`. It prints no line for the accepted variant `K8s` and none for `Seamless` or `seamless`, because the term ignores case. The second run prints nothing and exits 0. The line count of the third run is `4`, the line count of the first. The last run prints `error[terms-io]` and exits 2.
- **Expect (negative):** the check run does not change any file.
- **Trace:** `docs/reference/cli.md` (`terms check`: report wrong-case terms in files; exit 1 when any are found), `docs/drafts/README-3.0.md` (terms).

### S6 — Lint with the same terms {#S6}

- **Do:** lint the document and compare the casing findings with the `terms check` lines.

```sh
cd "$JROOT/work/j07/p"
rc=0; "$SLOPVAC" lint doc.md --category terms > rc.out || rc=$?; cat rc.out | grep -E '^doc\.md:[0-9]+:[0-9]+ ' | cut -d' ' -f1-3; echo "exit=$rc"
"$SLOPVAC" terms check doc.md | cut -d: -f1-3 | sort > check.pos
"$SLOPVAC" lint doc.md --category terms | grep -E '^doc\.md:[0-9]+:[0-9]+ ' | awk '{print $1}' | sed -E 's/^(doc\.md:[0-9]+:[0-9]+)$/\1/' | sort > lint.pos
diff check.pos lint.pos && echo "same positions"
```

- **Expect:** the lint run lists findings of `core:terms.casing` at the same positions as the `terms check` lines, and exits 1. `same positions` prints.
- **Expect (negative):** the lint run lists no finding for `K8s`, `Seamless` or `seamless`.
- **Trace:** `docs/drafts/README-3.0.md` ("A term sets the spelling that the casing rule checks"), `docs/reference/cli.md`.

### S7 — Remove a term {#S7}

- **Do:** remove one term, check the file, remove a term that does not exist, and check again.

```sh
cd "$JROOT/work/j07/p"
rc=0; "$SLOPVAC" terms remove GitHub || rc=$?; echo "exit=$rc"
"$SLOPVAC" terms list | cut -f1
cp .slopvac/terms.toml after.toml
rc=0; "$SLOPVAC" terms remove nothere || rc=$?; echo "missing exit=$rc"
cmp .slopvac/terms.toml after.toml && echo "file unchanged"
```

- **Expect:** the first run prints `removed GitHub` and exits 0. The list shows `Kubernetes`, `seamless` and `zorblax`. The run for a missing term prints `no term nothere in .slopvac/terms.toml`, exits with a non-zero code, and leaves the file unchanged.
- **Expect (negative):** the remove run does not touch the other three terms.
- **Trace:** `docs/reference/cli.md` (`terms remove`). The evidence gives no exit code for a missing term (G2).

### S8 — Choose another terms file with --files {#S8}

- **Do:** add a term to the default file and another term to a second file with `--files`. List the second file and check a document against each file.

```sh
cd "$JROOT/work/j07/p"
"$SLOPVAC" terms add Quuxify > /dev/null
rc=0; "$SLOPVAC" terms add Widget --files extra/terms.toml || rc=$?; echo "exit=$rc"
"$SLOPVAC" terms list --files extra/terms.toml
printf 'The widget and Widget and quuxify and Quuxify.\n' > w.md
"$SLOPVAC" terms check w.md --files extra/terms.toml || true
"$SLOPVAC" terms check w.md || true
"$SLOPVAC" terms search wid --files extra/terms.toml | awk -F'\t' '$3 == "project"'
```

- **Expect:** the file `extra/terms.toml` is created with `schema_version = 3`. The list shows one row, `Widget`. The check with `--files` prints `w.md:1:5: widget -> Widget` only, because `--files` names the project terms file for the command, in place of the default `.slopvac/terms.toml`. The check without it prints `w.md:1:27: quuxify -> Quuxify` only. The search prints one project row for `Widget`.
- **Expect (negative):** the check with `--files` does not report `quuxify`, which sits only in the default file, and neither run changes a terms file.
- **Trace:** `docs/reference/cli.md` (`--files`: terms file, default `.slopvac/terms.toml`).

### S9 — Suggest terms from files {#S9}

- **Do:** ask for suggestions from a document with repeated names, raise the minimum, check that nothing is written, and accept one.

```sh
cd "$JROOT/work/j07"; rm -rf s; mkdir s; cd s; git init -q; printf 'schema_version = 3\n' > slopvac.toml
printf 'Zephyr Cloud runs on Zephyr Cloud. ACME ACME ACME.\n' > s.md
rc=0; "$SLOPVAC" terms suggest s.md || rc=$?; echo "exit=$rc"
rc=0; "$SLOPVAC" terms suggest s.md --min 3 || rc=$?; echo "min 3 exit=$rc"
test -e .slopvac/terms.toml && echo "FILE CREATED" || echo "nothing written"
rc=0; "$SLOPVAC" terms suggest s.md --accept 'Zephyr Cloud' || rc=$?; echo "accept exit=$rc"
"$SLOPVAC" terms list
"$SLOPVAC" terms suggest s.md | cut -f1
rc=0; "$SLOPVAC" terms suggest s.md --accept Nothing > rc.out 2>&1 || rc=$?; cat rc.out | head -1; echo "bad accept exit=$rc"
```

- **Expect:** the first run lists `ACME` and `Zephyr Cloud` with their counts and a location, and exits 0. The run with `--min 3` lists only `ACME`. `nothing written` prints. The accept run prints `added Zephyr Cloud` and exits 0, and the list shows that term with the source `project`. The next suggestion run lists `ACME` and no longer lists `Zephyr Cloud`. The bad accept prints `error[terms-entry]` and `bad accept exit=2`.
- **Expect (negative):** a suggestion run without `--accept` writes no file.
- **Trace:** `docs/reference/cli.md` (`terms suggest`: nothing is written unless you name a term with `--accept`; `--min`).

### S10 — Import words from other tools {#S10}

- **Do:** import a Vale `accept.txt`, a cspell JSON config and a codespell list. Import the first file again. Then import a cspell YAML file and a Vale pattern.

```sh
cd "$JROOT/work/j07"; rm -rf i; mkdir i; cd i; git init -q; printf 'schema_version = 3\n' > slopvac.toml
printf 'Alpha\nBeta\n' > accept.txt; printf '{"words":["Gamma"]}\n' > cspell.json; printf 'delta\n' > ignore.txt
printf 'words:\n  - Omega\n' > cspell.yaml; printf '[Aa]lpha\n' > pattern.txt
rc=0; "$SLOPVAC" terms import --from vale accept.txt || rc=$?; echo "vale exit=$rc"
rc=0; "$SLOPVAC" terms import --from cspell cspell.json || rc=$?; echo "cspell exit=$rc"
rc=0; "$SLOPVAC" terms import --from codespell ignore.txt || rc=$?; echo "codespell exit=$rc"
rc=0; "$SLOPVAC" terms import --from vale accept.txt || rc=$?; echo "again exit=$rc"
rc=0; "$SLOPVAC" terms import --from cspell cspell.yaml > rc.out 2>&1 || rc=$?; cat rc.out | head -1; echo "yaml exit=$rc"
rc=0; "$SLOPVAC" terms import --from vale pattern.txt || rc=$?; echo "pattern exit=$rc"
rc=0; "$SLOPVAC" terms import --from vale missing.txt > rc.out 2>&1 || rc=$?; cat rc.out | head -1; echo "missing exit=$rc"
rc=0; "$SLOPVAC" terms import --from nosuch accept.txt > rc.out 2>&1 || rc=$?; cat rc.out | head -1; echo "from exit=$rc"
"$SLOPVAC" terms list | cut -f1 | tr '\n' ' '; echo
```

- **Expect:** the Vale run prints `imported 2 terms (0 already present, 0 patterns skipped)`. The cspell and codespell runs each print `imported 1 terms`. The repeat prints `imported 0 terms (2 already present`. The YAML run prints `error[terms-parse]` with the text `YAML configs are not supported` and exits 2. The pattern run prints `0 terms` and `1 patterns skipped`, and a `skipped pattern: [Aa]lpha` line, and exits 0. The missing file prints `error[terms-io]` and exits 2. The unknown source prints `error[usage]` and exits 2. The final list is `Alpha Beta Gamma delta`.
- **Expect (negative):** the failing runs add no term.
- **Trace:** `docs/reference/cli.md` (`terms import`: a Vale `accept.txt`, a cspell JSON config (YAML configs are not supported) or a codespell ignore list).

## Success criteria

- SC1: Steps S2 to S10 each change the terms file, or leave it unchanged, as the Expect says, and every refused call (S3, S7 missing term, S9 bad accept, S10 errors) leaves 0 bytes changed.
- SC2: Step S5 exits 1 with at least 3 wrong-case lines for the sample document, and 0 with no line for the corrected one.
- SC3: Step S6 gives the same set of positions for `lint` and `terms check`.
- SC4: Step S8 reads only the file that `--files` names.

## Known gaps

- G1: The effect of a term on lexical rules (a term with an uppercase letter or a space hides lexical findings inside it, `docs/contract/plugins.md` section 6) is not exercised. It needs a document that triggers a lexical rule on a capitalized name. Unconfirmed.
- G2: The documents give no exit code for `terms remove` of a missing term, for `terms search` with no match, or for a term kind outside a list. S7 asserts a non-zero code, and no step asserts the others. Unconfirmed.
- G3: The built-in term list is not checked beyond its columns and a sample row. Unconfirmed.
- G4: Terms files named in `slopvac.toml` through `terms.files` and `terms.blocklists` belong to J05. Unconfirmed.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
