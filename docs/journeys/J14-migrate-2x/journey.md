---
id: J14
title: Migrate a 2.x project to 3.0
version: 1
status: draft
last_reviewed: 2026-12-13
actors: [cli-user]
surfaces: [migrate]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/migrate-2-to-3.md, docs/contract/config.md, docs/contract/policies.md]
---

## Goal

A user with a 2.x project follows [the migration guide](../../migrate-2-to-3.md) from the first search to verify and undo. Done means each step gives the output and the exit code that the guide states, and `slopvac migrate --restore` puts the project back as it was.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$SLOPVAC` from that recipe.
- P2: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh` in the checkout under test. It defines `sv_run LABEL OUT CMD...`, which prints `LABEL exit=N` and never stops the `set -e` session. The block below builds the 2.x projects by hand from the guide. `p1` holds a `.slopvac.toml`, an unqualified `slopvac-allow` directive and a steering block. `p2` holds a `[tool.slopvac]` table. `p3` holds three settings that 3.0 cannot carry over. `p4` holds a removed category and a removed rule. `p5` holds two config files. `p6` holds an override with a profile and `p6b` holds one with two patterns. `p7` has a `.slopvac/` directory of its own. `tree DIR` prints the path and SHA-256 of every file under `DIR`, and `OUT` names an output file outside the projects, so that a snapshot of a project never holds it.

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
tree() { (cd "$1" && find . -type f -exec shasum -a 256 {} + > "$JROOT/work/tree.tmp" && sort -k2 < "$JROOT/work/tree.tmp"); }
J="$JROOT/work/j14"; rm -rf "$J"; mkdir -p "$J" "$JROOT/work/snap14"; cd "$J"
OUT="$JROOT/work/snap14/out.txt"
mkdir -p p1/docs p2 p3 p4 p5 p6/docs/api p6b p7 rm
printf '# 2.x config\nprofile = "strict"\nexclude = ["build/**"]\n\n[categories]\nprose-format = "warning"\n\n[categories.prose-inflation]\nseverity = "error"\n\n[rules]\n"prose-format.no-unicode-dash" = "off"\n\n[rules."prose-craft.first-person-plural"]\nseverity = "suggestion"\n\n[thresholds]\nmax_errors = 3\n\n[locale]\ndefault = "en-GB"\nallow = ["colour"]\n\n[vale]\nenabled = false\n' > p1/.slopvac.toml
printf '# Guide\n\n<!-- slopvac-allow: rule=prose-format.no-unicode-dash reason=ok -->\nWe leverage a robust parser \342\200\224 it is fine.\n' > p1/docs/a.md
printf '# Agents\n\n<!-- slopvac:begin -->\nOld 2.x steering text.\n<!-- slopvac:end -->\n' > p1/AGENTS.md
printf '[project]\nname = "x"\n\n# 2.x settings\n[tool.slopvac]\nprofile = "relaxed"\n\n[tool.other]\na = 1\n' > p2/pyproject.toml
printf 'profile = "normal"\nbogus = 1\n\n[vale]\nenabled = true\nbinary = "vale"\n\n[rules]\n"no-such.rule" = "off"\n' > p3/.slopvac.toml
printf 'profile = "normal"\n\n[categories]\nste-vocabulary = "off"\n\n[rules]\n"ste-words.inconsistent-term-for-same-thing" = "off"\n' > p4/.slopvac.toml
printf 'profile = "normal"\n' > p5/.slopvac.toml; printf 'schema_version = 3\n' > p5/slopvac.toml
printf 'profile = "strict"\n\n[[overrides]]\nfiles = ["docs/api/**"]\nprofile = "relaxed"\n' > p6/.slopvac.toml
printf 'We leverage a robust parser.\n' > p6/docs/a.md; cp p6/docs/a.md p6/docs/api/b.md
printf 'profile = "strict"\n\n[[overrides]]\nfiles = ["docs/api/**", "docs/x/**"]\nprofile = "relaxed"\n' > p6b/.slopvac.toml
printf 'profile = "normal"\n' > p7/.slopvac.toml; mkdir p7/.slopvac; printf 'mine\n' > p7/.slopvac/keep.txt
printf 'The parser reads one file.\n' > rm/a.md
```

- P3: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 — Find the 2.x surfaces {#S1}

- **Do:** look in `p1` and `p2` for the surfaces that the guide names: a `.slopvac.toml`, a `[tool.slopvac]` table, a `slopvac-allow` directive with an unqualified rule id and the steering markers. Then lint a file in `p1` and one in `p2` before any migration.

```sh
. "$JLIB"
cd "$JROOT/work/j14"
ls -A p1 > "$JROOT/work/t-J14-1.txt"
grep -c '^\.slopvac\.toml$' < "$JROOT/work/t-J14-1.txt"
grep -n 'tool\.slopvac' p2/pyproject.toml
grep -n 'slopvac-allow' p1/docs/a.md > "$JROOT/work/t-J14-1.txt"
cut -c1-60 < "$JROOT/work/t-J14-1.txt"
grep -n 'slopvac:begin\|slopvac:end' p1/AGENTS.md
cd p1
sv_run "lint p1" "$OUT" "$SLOPVAC" lint docs/a.md
grep -o 'error\[config-legacy-version\]' "$OUT"
grep -c 'slopvac migrate' "$OUT"
grep -E '^[0-9]+ documents' "$OUT" > "$JROOT/work/t-J14-1.txt"
cut -d' ' -f1-2 < "$JROOT/work/t-J14-1.txt"
cd ../p2
printf 'The parser reads one file.\n' > a.md
sv_run "lint p2" "$OUT" "$SLOPVAC" lint a.md
grep -o 'error\[config-legacy-version\]' "$OUT"
```

- **Expect:** the searches print `1`, `5:[tool.slopvac]`, `3:<!-- slopvac-allow: rule=prose-format.no-unicode-dash reas`, `3:<!-- slopvac:begin -->` and `5:<!-- slopvac:end -->`. `lint p1 exit=2` prints, then `error[config-legacy-version]`, a count of 1 or more for the lines that name `slopvac migrate`, and a summary that starts `0 documents,`. `lint p2 exit=2` prints, then `error[config-legacy-version]`.
- **Expect (negative):** neither run lints a file: no finding line prints and the summary counts 0 documents.
- **Trace:** `docs/migrate-2-to-3.md` (1. Find the 2.x surfaces; a 2.x config makes every command that reads config exit 2 with `config-legacy-version`), `docs/contract/config.md` (section 5: discovery treats `.slopvac.toml` and `[tool.slopvac]` as 2.x configs).

### S2 — Preview the migration {#S2}

- **Do:** run `slopvac migrate` in `p1`, with no option. Take a snapshot of the project before and after.

```sh
. "$JLIB"
cd "$JROOT/work/j14"
tree p1 > "$JROOT/work/snap14/p1-before.txt"
cd p1
sv_run "preview" "$OUT" "$SLOPVAC" migrate
grep -E '^(--- a/|\+\+\+ b/)' "$OUT"
grep -E '^note: ' "$OUT" > "$JROOT/work/t-J14-1.txt"
cut -c1-100 < "$JROOT/work/t-J14-1.txt"
grep -E '^(Findings|Preview only)' "$OUT" > "$JROOT/work/t-J14-1.txt"
cut -c1-100 < "$JROOT/work/t-J14-1.txt"
grep -E '^  [a-z:.-]+: [0-9]+ -> [0-9]+$' "$OUT" > "$JROOT/work/t-J14-1.txt"
awk '$2 != $4 { c++ } END { print c + 0, "rule counts changed" }' < "$JROOT/work/t-J14-1.txt"
cd ..
tree p1 > "$JROOT/work/snap14/p1-after.txt"
cmp "$JROOT/work/snap14/p1-before.txt" "$JROOT/work/snap14/p1-after.txt"
echo "nothing written"
test ! -e p1/.slopvac
echo "no backup directory"
```

- **Expect:** `preview exit=0` prints. The diff names `--- a/.slopvac.toml`, `+++ b/slopvac.toml`, `--- a/AGENTS.md`, `+++ b/AGENTS.md`, `--- a/docs/a.md` and `+++ b/docs/a.md`. The notes include `note: .slopvac.toml: renamed category prose-format to core:prose-format`, `moved locale.default to locale`, `moved locale.allow to terms.allow`, `deleted vale (Vale is removed in 3.0)` and `renamed to slopvac.toml`. The report prints a line that starts `Findings by rule, from the 3.0 engine on your files before and after migration`, then `1 rule counts changed` or a larger number prints, for the rules whose count changed, then `Preview only. Run again with --write to apply.` prints.
- **Expect (negative):** `nothing written` and `no backup directory` print: the preview changes no file by content and creates no `.slopvac` directory.
- **Trace:** `docs/migrate-2-to-3.md` (2. Preview: it prints a diff and the finding count of each rule that changed, exits 0 and writes nothing).

### S3 — Resolve the blockers {#S3}

- **Do:** run `slopvac migrate` in `p3`, whose config holds an unknown key `bogus` on line 2, `vale.enabled = true` on line 5, `vale.binary` on line 6 and an unknown rule on line 9. Then replace the config with one that holds only a known rule and preview again. Then run `migrate` in `p4`, which holds a removed category and a removed rule, and in `p5`, which holds two config files.

```sh
. "$JLIB"
cd "$JROOT/work/j14"
tree p3 > "$JROOT/work/snap14/p3-before.txt"
cd p3
sv_run "blockers" "$OUT" "$SLOPVAC" migrate
grep -E '^(error\[config-legacy-dropped\]: )? *\.slopvac\.toml:[0-9]+:' "$OUT" > "$JROOT/work/t-J14-1.txt"
sed -E 's/^(error\[config-legacy-dropped\]: )? *(\.slopvac\.toml:[0-9]+): `([^`]*)`.*/\2 \3/' < "$JROOT/work/t-J14-1.txt"
grep -c 'Vale is removed in 3.0' "$OUT"
cd ..
tree p3 > "$JROOT/work/snap14/p3-after.txt"
cmp "$JROOT/work/snap14/p3-before.txt" "$JROOT/work/snap14/p3-after.txt"
echo "nothing written"
printf 'profile = "normal"\n\n[rules]\n"prose-format.no-unicode-dash" = "off"\n' > p3/.slopvac.toml
cd p3
sv_run "fixed" "$OUT" "$SLOPVAC" migrate
grep -E '^Preview only' "$OUT"
cd ../p4
sv_run "removed" "$OUT" "$SLOPVAC" migrate
grep -o 'migrate-[a-z]*-removed' "$OUT"
cd ../p5
sv_run "conflict" "$OUT" "$SLOPVAC" migrate
grep -o 'error\[migrate-config-conflict\]' "$OUT"
```

- **Expect:** `blockers exit=2` prints, then one line per setting in file order: `.slopvac.toml:2 bogus`, `.slopvac.toml:5 vale.enabled`, `.slopvac.toml:6 vale.binary` and `.slopvac.toml:9 rules.no-such.rule`, and a count of `2` for the lines that say `Vale is removed in 3.0`. Then `nothing written` prints. `fixed exit=0` prints, then `Preview only. Run again with --write to apply.` `removed exit=0` prints, then `migrate-category-removed` and `migrate-rule-removed`: each drop is a non-fatal notice. `conflict exit=2` prints, then `error[migrate-config-conflict]`.
- **Expect (negative):** the blocker run lists all four settings in one run, and writes nothing. The `p4` run and the `p3` run after the fix exit 0, not 2.
- **Trace:** `docs/migrate-2-to-3.md` (3. Resolve blockers; a 2.x category with no rules or a removed rule is dropped with `migrate-category-removed` or `migrate-rule-removed` and exit 0; 4. Apply: it stops if one directory holds more than one config), `docs/contract/config.md` (section 5).

### S4 — Apply the migration {#S4}

- **Do:** run `slopvac migrate --write` in `p1`, and look at the config, the directive, the steering block and the backup. Lint a file. Then run `migrate --write` in `p2`.

```sh
. "$JLIB"
cd "$JROOT/work/j14/p1"
sv_run "write" "$OUT" "$SLOPVAC" migrate --write
grep -E '^Wrote ' "$OUT" > "$JROOT/work/t-J14-1.txt"
cut -c1-80 < "$JROOT/work/t-J14-1.txt"
head -1 slopvac.toml
grep -c '^schema_version = 3$' slopvac.toml
grep -n 'core:prose-format' slopvac.toml
test ! -e .slopvac.toml
echo ".slopvac.toml is gone"
grep -o 'rule=[^ ]*' docs/a.md
grep -c 'slopvac prime' AGENTS.md
ls .slopvac/migrate-backup > "$JROOT/work/t-J14-1.txt"
grep -c -E '^[0-9]{8}T[0-9]{6}Z$' < "$JROOT/work/t-J14-1.txt"
sv_run "lint after" "$OUT" "$SLOPVAC" lint docs/a.md
grep -c 'config-legacy-version' "$OUT" || test "$?" -eq 1
cd ../p2
sv_run "write p2" "$OUT" "$SLOPVAC" migrate --write
grep -c 'tool.slopvac' pyproject.toml || test "$?" -eq 1
grep -c 'tool.other' pyproject.toml
cat slopvac.toml
```

- **Expect:** `write exit=0` prints, then a line that starts `Wrote 4 files. Originals are in .slopvac/migrate-backup`. The new config keeps its first comment line (`# 2.x config`), holds `schema_version = 3` once, and names `8:"core:prose-format" = "warning"` and `12:"core:prose-format.no-unicode-dash" = "off"`. `.slopvac.toml is gone` prints. The directive reads `rule=core:prose-format.no-unicode-dash`. The steering block now names `slopvac prime` (count `1`), and the backup directory holds one directory named by a UTC time (`1`). `lint after exit=1` prints with a count of `0` for `config-legacy-version`: the config loads, and the strict gate fails the file. `write p2 exit=0` prints, then `0` for `tool.slopvac` in `pyproject.toml` and `1` for `tool.other`, and the new `slopvac.toml` holds the comment `# 2.x settings`, `profile = "relaxed"` and `schema_version = 3`.
- **Expect (negative):** the `pyproject.toml` of `p2` keeps the table `[tool.other]` and its value, and the directive is not rewritten to any other rule.
- **Trace:** `docs/migrate-2-to-3.md` (4. Apply: it copies each replaced file to `.slopvac/migrate-backup/<UTC time>/`, keeps comments, moves `.slopvac.toml` and `[tool.slopvac]` into `slopvac.toml`, qualifies the rule id, replaces the steering block), `docs/contract/config.md` (section 5.2).

### S5 — Keep the 2.x gates with `--preserve-behavior` {#S5}

- **Do:** run `migrate --preserve-behavior` in `p6`, which sets the `strict` profile and an override with the `relaxed` profile for `docs/api/**`. Apply it and lint the two documents. Then run it in `p6b`, whose override has two patterns.

```sh
. "$JLIB"
cd "$JROOT/work/j14/p6"
sv_run "preserve preview" "$OUT" "$SLOPVAC" migrate --preserve-behavior
grep -E '^note: ' "$OUT" > "$JROOT/work/t-J14-1.txt"
cut -c1-120 < "$JROOT/work/t-J14-1.txt"
sv_run "preserve write" "$OUT" "$SLOPVAC" migrate --preserve-behavior --write
grep -n '^styles\|^profile' slopvac.toml
sv_run "preserve lint" "$OUT" "$SLOPVAC" lint docs
grep -E '^docs/.*: (PASS|FAIL)' "$OUT" > "$JROOT/work/t-J14-1.txt"
cut -d' ' -f1-2 < "$JROOT/work/t-J14-1.txt"
cd ../p6b
sv_run "overlap" "$OUT" "$SLOPVAC" migrate --preserve-behavior
grep -o 'error\[migrate-override-overlap\]' "$OUT"
```

- **Expect:** `preserve preview exit=0` prints, then the notes `added styles = ["core:legacy-strict"] to reproduce the 2.x strict profile`, `merged the switch to the 2.x relaxed profile into overrides[0]` and `renamed to slopvac.toml`. `preserve write exit=0` prints, then `1:profile = "strict"`, `2:styles = ["core:legacy-strict"]` and `7:profile = "relaxed"`. `preserve lint exit=1` prints, then `docs/a.md: FAIL` and `docs/api/b.md: PASS`: the relaxed gate passes the file under `docs/api`, and the strict gate fails the other one. `overlap exit=2` prints, then `error[migrate-override-overlap]`.
- **Expect (negative):** the `p6b` run writes no `slopvac.toml`.
- **Trace:** `docs/migrate-2-to-3.md` (4. Apply: `--preserve-behavior` keeps the 2.x gates with the `core:legacy-<profile>` style; each override needs one pattern, and others fail with `migrate-override-overlap`), `docs/hooks.md` (the strict gate is `profile = "strict"` with `styles = ["core:legacy-strict"]`).

### S6 — Verify and undo {#S6}

- **Do:** in `p1`, run `migrate` again. Add a second steering file and run `migrate --write`. Run `migrate --restore` and compare the project with its snapshot from S2. Write again, change a migrated file, and run `--restore` and then `--restore --force`. In `p7`, which has a `.slopvac/` directory of its own, write and restore.

```sh
. "$JLIB"
cd "$JROOT/work/j14/p1"
sv_run "again" "$OUT" "$SLOPVAC" migrate
cat "$OUT"
printf '# More\n\n<!-- slopvac:begin -->\nold\n<!-- slopvac:end -->\n' > CLAUDE.md
sv_run "second write" "$OUT" "$SLOPVAC" migrate --write
grep -o 'error\[migrate-unsafe-path\]' "$OUT"
grep -c 'slopvac migrate --restore' "$OUT"
grep -c '^old$' CLAUDE.md
rm CLAUDE.md
sv_run "restore" "$OUT" "$SLOPVAC" migrate --restore
grep -E '^Restored' "$OUT"
cd ..
tree p1 > "$JROOT/work/snap14/p1-restored.txt"
cmp "$JROOT/work/snap14/p1-before.txt" "$JROOT/work/snap14/p1-restored.txt"
echo "project is back as it was"
cd p1
sv_run "write again" "$OUT" "$SLOPVAC" migrate --write
printf 'extra line\n' >> docs/a.md
sv_run "restore stopped" "$OUT" "$SLOPVAC" migrate --restore
grep -o 'error\[migrate-file-changed\]' "$OUT"
test -e slopvac.toml
echo "slopvac.toml still there"
sv_run "restore forced" "$OUT" "$SLOPVAC" migrate --restore --force
grep -E '^Restored' "$OUT"
cd ..
tree p1 > "$JROOT/work/snap14/p1-forced.txt"
cmp "$JROOT/work/snap14/p1-before.txt" "$JROOT/work/snap14/p1-forced.txt"
echo "project is back as it was"
cd p7
sv_run "p7 write" "$OUT" "$SLOPVAC" migrate --write
sv_run "p7 restore" "$OUT" "$SLOPVAC" migrate --restore
cat .slopvac/keep.txt
ls .slopvac
```

- **Expect:** `again exit=0` prints, then `Nothing to migrate.` `second write exit=2` prints, then `error[migrate-unsafe-path]`, a count of `1` for the line that names `slopvac migrate --restore` and `1` for the line `old` that `CLAUDE.md` still holds. `restore exit=0` prints, then a line that starts `Restored 4 files from the backup.`, then `project is back as it was`. `write again exit=0`, then `restore stopped exit=2` prints, then `error[migrate-file-changed]` and `slopvac.toml still there`. `restore forced exit=0` prints, then `Restored 4 files from the backup.` and `project is back as it was`. `p7 write exit=0` and `p7 restore exit=0` print, then `mine`, and `ls` prints only `keep.txt`.
- **Expect (negative):** the stopped second write leaves `CLAUDE.md` with its old steering text (the count of `old` lines is `1`). The stopped restore changes nothing, and the restore deletes the backup directory and keeps `.slopvac/keep.txt`.
- **Trace:** `docs/migrate-2-to-3.md` (5. Verify and undo: `--restore` uses the backup of the last write, restores backed-up files, removes created files and deletes the backup; it keeps a `.slopvac/` directory you had before; without `--force` a changed file stops it; a write that still has changes stops until you restore or remove that backup; a second `slopvac migrate` finds nothing to change).

### S7 — Fail on the removed surfaces {#S7}

- **Do:** run each removed option of the guide's last table, and then each removed command with its options. Flags that 2.x had on `lint`, `rules`, `explain`, `init`, `prime`, `reference` and `doctor` come first.

```sh
. "$JLIB"
cd "$JROOT/work/j14/rm"
SN="$JROOT/work/snap14"
tree . > "$SN/rm-0.txt"
test -s "$SN/rm-0.txt"
bad=0
for c in "lint --profile strict a.md" "rules --profile strict" "explain --profile strict core:prose-format.no-unicode-dash" "init --profile strict" "lint --rules-dir x a.md" "rules --rules-dir x" "explain --rules-dir x core:prose-format.no-unicode-dash" "prime --rules-dir x" "reference --rules-dir x" "lint --no-vale a.md" "doctor --binary x" "lint --comments a.md"; do
  sv_run "$c" "$OUT" "$SLOPVAC" $c
  test "$sv_rc" -eq 2 || bad=1
  grep -o 'error\[[a-z-]*\]' "$OUT" > "$JROOT/work/t-J14-1.txt"
  head -1 < "$JROOT/work/t-J14-1.txt"
  grep -q 'error\[removed-option\]' "$OUT" || { echo "$c: not removed-option"; bad=1; }
  tree . > "$SN/rm-1.txt"
  cmp "$SN/rm-0.txt" "$SN/rm-1.txt" || bad=1
done
for c in compile "compile --outdir o" cache "cache --prune" "cache --all"; do
  sv_run "$c" "$OUT" "$SLOPVAC" $c
  test "$sv_rc" -eq 2 || bad=1
  tree . > "$SN/rm-1.txt"
  cmp "$SN/rm-0.txt" "$SN/rm-1.txt" || bad=1
done
ls -A
test "$bad" -eq 0
```

- **Expect:** each of the 12 option runs prints `<command> exit=2` and `error[removed-option]`, a 2.x option that 3.0 removed with a message that points to what replaces it. Each of the 5 runs of the removed commands prints `<command> exit=2`. `ls -A` prints only `a.md`. A line `<command>: not removed-option` prints for each option run that answers another code, and the step fails.
- **Expect (negative):** no run writes a file: the path and SHA-256 snapshot of the directory after each of the 17 runs equals the snapshot before the first, and no run lints `a.md`.
- **Trace:** `docs/migrate-2-to-3.md` (6. Removed in 3.0), `docs/contract/policies.md` (`removed-option`: a 2.x option that 3.0 removed, with a message that points to what replaces it).

## Success criteria

- SC1: S1 shows 2 lint runs with exit 2 and `config-legacy-version`, and 0 documents linted.
- SC2: S2 previews with exit 0 and leaves the snapshot of the project identical (0 differing paths); S3 lists 4 blocking settings in one run, exits 2 and leaves 0 files changed.
- SC3: S4 and S5 write 2 migrated projects with `schema_version = 3` and 1 backup directory each; the `p6` lint shows `docs/a.md: FAIL` and `docs/api/b.md: PASS`.
- SC4: S6 restores `p1` to a snapshot with 0 differing paths twice (plain and with `--force`), and `p7` keeps its own `.slopvac/keep.txt`.
- SC5: S7 exits 2 for 17 removed surfaces, 12 of them with `removed-option`.

## Known gaps

- G1: The hook ids `slopvac-no-vale` and `slopvac-strict` and the Action inputs `profile`, `vale`, `vale-version` and `rules-dir` are removed surfaces of the guide's last table. They are not CLI calls. Steps of J15 check them against `.pre-commit-hooks.yaml` and `action.yml`. A maintainer has not confirmed this split.
- G2: No step covers `--preserve-behavior` with a `vocabulary.path` (the companion style `core:legacy-<profile>-vocabulary`), a blocklist file (the `pos` rewrite, the refused blocklists), `migrate-output-invalid`, or the limits (`document-too-large`, `config-too-large`, `migrate-run-limit`, `migrate-not-utf8`). They need large or crafted files. A maintainer has not confirmed this gap.
- G3: No step covers the warning for a `slopvac-allow` comment that ends on a later line, whose text is `invalid 2.x directive, left as is` (`migrate-directive-invalid`). The text form of the preview prints the message without the code, so a step has nothing to match the code against. A maintainer has not confirmed this gap.
- G4: The comparison of lint output before and after migration (the guide's "Compare `slopvac lint` with the preview report") is covered only by the `p6` lint of S5. A maintainer has not confirmed this gap.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
