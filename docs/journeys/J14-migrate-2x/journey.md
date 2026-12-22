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

A user with a 2.x project follows [the migration guide](../../migrate-2-to-3.md) from the first search to verify and undo. Done means each step gives the exit code, the error codes and the files that the guide states, and `slopvac migrate --restore` puts the project back as it was.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$SLOPVAC` and `$VENV` from that recipe.
- P2: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh` in the checkout under test. It defines `sv_run LABEL OUT CMD...`, which prints `LABEL exit=N` and never stops the `set -e` session. The block below builds the 2.x projects by hand from the guide. `p1` holds a `.slopvac.toml`, an unqualified `slopvac-allow` directive and a steering block. `p2` holds a `[tool.slopvac]` table. `p3` holds three settings that 3.0 cannot carry over. `p4` holds a removed category and a removed rule. `p5` holds two config files. `p6` holds an override with a profile and `p6b` holds one with two patterns. `p7` has a `.slopvac/` directory of its own. `REPORT` names the JSON report of each lint run, beside `OUT`. `tree DIR` prints one `dir` line for every directory and the SHA-256 and path of every file under `DIR`, so a snapshot changes when a file, its bytes or a directory changes, and `OUT` names an output file outside the projects, so that a snapshot of a project never holds it. `migrate` has no structured output, so the steps read its result from the exit code, the `error[<code>]` and notice codes, the unified diff headers of a preview and the files it writes. `tq FILE` prints each value of a TOML file as one `path=value` line, in file order, with `/` between the parts of the path and the value as JSON. `docs FILE` prints one line per document of a `lint --json --out` file (`D path pass|fail`, from `gate.passed`), one line per run-level notice (`M code`) and the document count from `summary.documents`.

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
tq() { PYTHONDONTWRITEBYTECODE=1 "$VENV/bin/python" -c '
import json, sys, tomllib
def walk(path, value):
    if isinstance(value, dict):
        for key, inner in value.items():
            walk(path + [key], inner)
    elif isinstance(value, list) and value and all(isinstance(x, dict) for x in value):
        for index, inner in enumerate(value):
            walk(path + [str(index)], inner)
    else:
        print("/".join(path) + "=" + json.dumps(value))
walk([], tomllib.load(open(sys.argv[1], "rb")))
' "$1"; }
docs() { PYTHONDONTWRITEBYTECODE=1 "$VENV/bin/python" -c '
import json, sys
d = json.load(open(sys.argv[1]))
for x in sorted(d["documents"], key=lambda x: x["path"]):
    print("D", x["path"], "pass" if x["gate"]["passed"] else "fail")
for n in d["notices"]:
    print("M", n["code"])
print("documents", d["summary"]["documents"])
' "$1"; }
tree() { (cd "$1" && { find . -type d | sed 's/^/dir  /'; find . -type f -exec shasum -a 256 {} +; } | LC_ALL=C sort); }
J="$JROOT/work/j14"; rm -rf "$J"; mkdir -p "$J" "$JROOT/work/snap14"; cd "$J"
OUT="$JROOT/work/snap14/out.txt"
REPORT="$JROOT/work/snap14/report.json"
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

- **Do:** look in `p1` and `p2` for the surfaces that the guide names: a `.slopvac.toml`, a `[tool.slopvac]` table, a `slopvac-allow` directive with an unqualified rule id and the steering markers. Then lint a file in `p1` and one in `p2` before any migration, each with a JSON report.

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
sv_run "lint p1" "$OUT" "$SLOPVAC" lint --json --out "$REPORT" docs/a.md
docs "$REPORT"
cd ../p2
printf 'The parser reads one file.\n' > a.md
sv_run "lint p2" "$OUT" "$SLOPVAC" lint --json --out "$REPORT" a.md
docs "$REPORT"
```

- **Expect:** the searches print `1`, `5:[tool.slopvac]`, `3:<!-- slopvac-allow: rule=prose-format.no-unicode-dash reas`, `3:<!-- slopvac:begin -->` and `5:<!-- slopvac:end -->`. `lint p1 exit=2` prints, then `M config-legacy-version` and `documents 0`. `lint p2 exit=2` prints, then `M config-legacy-version` and `documents 0`.
- **Expect (negative):** neither run lints a file: no `D` line prints, and each report counts 0 documents.
- **Trace:** `docs/migrate-2-to-3.md` (1. Find the 2.x surfaces; a 2.x config makes every command that reads config exit 2 with `config-legacy-version`), `docs/contract/config.md` (section 5: discovery treats `.slopvac.toml` and `[tool.slopvac]` as 2.x configs).

### S2 — Preview the migration {#S2}

- **Do:** run `slopvac migrate` in `p1`, with no option, and keep its standard output apart from its standard error. Take a snapshot of the project before and after. Then apply the preview as a patch to a copy of `p1`, run `migrate --write` in another copy, and compare the two copies.

```sh
. "$JLIB"
cd "$JROOT/work/j14"
tree p1 > "$JROOT/work/snap14/p1-before.txt"
PREV="$JROOT/work/snap14/preview.diff"
rc=0
(cd p1 && "$SLOPVAC" migrate > "$PREV" 2> "$OUT") || rc=$?
echo "preview exit=$rc"
grep -E '^(--- a/|\+\+\+ b/)' "$PREV" > "$JROOT/work/t-J14-1.txt"
LC_ALL=C sort < "$JROOT/work/t-J14-1.txt"
tree p1 > "$JROOT/work/snap14/p1-after.txt"
cmp "$JROOT/work/snap14/p1-before.txt" "$JROOT/work/snap14/p1-after.txt"
echo "nothing written"
test ! -e p1/.slopvac
echo "no backup directory"
PATCHED="$JROOT/work/j14-patched"; WRITTEN="$JROOT/work/j14-written"
rm -rf "$PATCHED" "$WRITTEN"; mkdir -p "$PATCHED" "$WRITTEN"
cp -R p1/. "$PATCHED"; cp -R p1/. "$WRITTEN"
patch -s -p1 -d "$PATCHED" < "$PREV"
sv_run "twin write" "$OUT" sh -c 'cd "$1" && exec "$2" migrate --write' sh "$WRITTEN" "$SLOPVAC"
tree "$PATCHED" > "$JROOT/work/snap14/patched.txt"
tree "$WRITTEN" | grep -v ' \./\.slopvac$' | grep -v ' \./\.slopvac/' > "$JROOT/work/snap14/written.txt"
cmp "$JROOT/work/snap14/patched.txt" "$JROOT/work/snap14/written.txt"
echo "the preview is the write"
```

- **Expect:** `preview exit=0` prints. The sorted diff headers are `+++ b/AGENTS.md`, `+++ b/docs/a.md`, `+++ b/slopvac.toml`, `--- a/.slopvac.toml`, `--- a/AGENTS.md` and `--- a/docs/a.md`: the preview renames the config to `slopvac.toml` and changes the steering file and the directive. Then `nothing written` and `no backup directory` print. `twin write exit=0` prints, then `the preview is the write`: the copy that took the preview as a patch holds the same files and bytes as the copy that `migrate --write` changed.
- **Expect (negative):** the preview changes no file by path or content and creates no `.slopvac` directory. A preview whose hunk text differs from what the write stores fails the last comparison, whatever its headers say.
- **Trace:** `docs/migrate-2-to-3.md` (2. Preview: it prints a diff and the finding count of each rule that changed, exits 0 and writes nothing).

### S3 — Resolve the blockers {#S3}

- **Do:** run `slopvac migrate` in `p3`, whose config holds an unknown key `bogus` on line 2, `vale.enabled = true` on line 5, `vale.binary` on line 6 and an unknown rule on line 9. Then replace the config with one that holds only a known rule and preview again. Then run `migrate` in `p4`, which holds a removed category and a removed rule, and in `p5`, which holds two config files.

```sh
. "$JLIB"
cd "$JROOT/work/j14"
tree p3 > "$JROOT/work/snap14/p3-before.txt"
cd p3
sv_run "blockers" "$OUT" "$SLOPVAC" migrate
grep -o 'error\[[a-z-]*\]' "$OUT" > "$JROOT/work/t-J14-1.txt"
sort -u < "$JROOT/work/t-J14-1.txt"
grep -E '^(error\[config-legacy-dropped\]: )? *\.slopvac\.toml:[0-9]+:' "$OUT" > "$JROOT/work/t-J14-1.txt"
sed -E 's/^(error\[config-legacy-dropped\]: )? *(\.slopvac\.toml:[0-9]+): `([^`]*)`.*/\2 \3/' < "$JROOT/work/t-J14-1.txt"
cd ..
tree p3 > "$JROOT/work/snap14/p3-after.txt"
cmp "$JROOT/work/snap14/p3-before.txt" "$JROOT/work/snap14/p3-after.txt"
echo "nothing written"
printf 'profile = "normal"\n\n[rules]\n"prose-format.no-unicode-dash" = "off"\n' > p3/.slopvac.toml
tree p3 > "$JROOT/work/snap14/p3-before.txt"
cd p3
sv_run "fixed" "$OUT" "$SLOPVAC" migrate
grep -c '^+++ b/slopvac.toml$' "$OUT"
cd ..
tree p3 > "$JROOT/work/snap14/p3-after.txt"
cmp "$JROOT/work/snap14/p3-before.txt" "$JROOT/work/snap14/p3-after.txt"
echo "fixed preview wrote nothing"
cd p4
sv_run "removed" "$OUT" "$SLOPVAC" migrate
grep -o 'migrate-[a-z]*-removed' "$OUT"
cd ../p5
sv_run "conflict" "$OUT" "$SLOPVAC" migrate
grep -o 'error\[migrate-config-conflict\]' "$OUT"
```

- **Expect:** `blockers exit=2` prints, then the one code `error[config-legacy-dropped]`, then one line per setting in file order: `.slopvac.toml:2 bogus`, `.slopvac.toml:5 vale.enabled`, `.slopvac.toml:6 vale.binary` and `.slopvac.toml:9 rules.no-such.rule`. Then `nothing written` prints. `fixed exit=0` prints, then `1` for the diff header of the new `slopvac.toml`, then `fixed preview wrote nothing`. `removed exit=0` prints, then `migrate-category-removed` and `migrate-rule-removed`: each drop is a non-fatal notice. `conflict exit=2` prints, then `error[migrate-config-conflict]`.
- **Expect (negative):** the blocker run lists all four settings in one run, and writes nothing. The `p4` run and the `p3` run after the fix exit 0, not 2.
- **Trace:** `docs/migrate-2-to-3.md` (3. Resolve blockers; a 2.x category with no rules or a removed rule is dropped with `migrate-category-removed` or `migrate-rule-removed` and exit 0; `migrate-config-conflict`: one directory holds more than one config source), `docs/contract/config.md` (section 5).

### S4 — Apply the migration {#S4}

- **Do:** run `slopvac migrate --write` in `p1`, and read the new config, the directive, the steering block and the backup. Lint a file. Then run `migrate --write` in `p2`.

```sh
. "$JLIB"
cd "$JROOT/work/j14/p1"
STEER="$JROOT/work/j14-steer"; rm -rf "$STEER"; mkdir -p "$STEER"
cp AGENTS.md "$STEER/AGENTS.md"
sv_run "setup twin" "$OUT" sh -c 'cd "$1" && exec "$2" setup agents --root . --no-skill' sh "$STEER" "$SLOPVAC"
sv_run "write" "$OUT" "$SLOPVAC" migrate --write
test ! -e .slopvac.toml
echo ".slopvac.toml is gone"
head -1 slopvac.toml
tq slopvac.toml
grep -o 'rule=[^ ]*' docs/a.md
cmp AGENTS.md "$STEER/AGENTS.md"
echo "steering equals setup output"
ls .slopvac/migrate-backup > "$JROOT/work/t-J14-1.txt"
grep -c -E '^[0-9]{8}T[0-9]{6}Z$' < "$JROOT/work/t-J14-1.txt"
sv_run "lint after" "$OUT" "$SLOPVAC" lint --json --out "$REPORT" docs/a.md
docs "$REPORT"
cd ../p2
sv_run "write p2" "$OUT" "$SLOPVAC" migrate --write
grep -c 'tool.slopvac' pyproject.toml || test "$?" -eq 1
grep -c 'tool.other' pyproject.toml
head -1 slopvac.toml
tq slopvac.toml
```

- **Expect:** `write exit=0` prints, then `.slopvac.toml is gone`. The new config keeps its first comment line (`# 2.x config`), and `tq` prints these 10 lines in this order: `profile="strict"`, `exclude=["build/**"]`, `locale="en-GB"`, `schema_version=3`, `categories/core:prose-format="warning"`, `categories/core:prose-inflation="error"`, `rules/core:prose-format.no-unicode-dash="off"`, `rules/core:prose-craft.first-person-plural="suggestion"`, `thresholds/max_errors=3` and `terms/allow=["colour"]`, with no `vale` line. A category or rule with only a `severity` becomes a bare level. The directive reads `rule=core:prose-format.no-unicode-dash`. `setup twin exit=0` prints before the write. After it, `steering equals setup output` prints: the migrated `AGENTS.md` equals byte for byte the file that `slopvac setup agents` writes from a copy of the same 2.x file, so an empty or half-written managed block fails. The backup directory holds one directory named by a UTC time (`1`). `lint after exit=1` prints, then `D docs/a.md fail` and `documents 1`, with no `M config-legacy-version` line: the config loads, and the strict gate fails the file. `write p2 exit=0` prints, then `0` for `tool.slopvac` in `pyproject.toml` and `1` for `tool.other`, then `# 2.x settings`, `profile="relaxed"` and `schema_version=3`.
- **Expect (negative):** the migrated steering file differs from its 2.x text. The `pyproject.toml` of `p2` keeps the table `[tool.other]` and its value, and the directive is not rewritten to any other rule.
- **Trace:** `docs/migrate-2-to-3.md` (4. Apply: it copies each replaced file to `.slopvac/migrate-backup/<UTC time>/`, keeps comments and key order, moves `.slopvac.toml` and `[tool.slopvac]` into `slopvac.toml` and adds `schema_version = 3`, renames categories and rules, moves `locale.default` to `locale` and `locale.allow` to `terms.allow`, deletes a `[vale]` table with `enabled = false`, qualifies the rule id, replaces the steering block), `docs/contract/config.md` (section 5.2).

### S5 — Keep the 2.x gates with `--preserve-behavior` {#S5}

- **Do:** run `migrate --preserve-behavior` in `p6`, which sets the `strict` profile and an override with the `relaxed` profile for `docs/api/**`. Apply it, read the config and lint the two documents. Then run it in `p6b`, whose override has two patterns.

```sh
. "$JLIB"
cd "$JROOT/work/j14/p6"
sv_run "preserve preview" "$OUT" "$SLOPVAC" migrate --preserve-behavior
test ! -e slopvac.toml
echo "preview wrote no slopvac.toml"
sv_run "preserve write" "$OUT" "$SLOPVAC" migrate --preserve-behavior --write
tq slopvac.toml > "$JROOT/work/snap14/tq.txt"
grep -v '^overrides/0/\(categories\|rules\)/' "$JROOT/work/snap14/tq.txt"
sv_run "preserve lint" "$OUT" "$SLOPVAC" lint --json --out "$REPORT" docs
docs "$REPORT"
cd ../p6b
sv_run "overlap" "$OUT" "$SLOPVAC" migrate --preserve-behavior
grep -o 'error\[migrate-override-overlap\]' "$OUT"
test ! -e slopvac.toml
echo "overlap wrote no slopvac.toml"
```

- **Expect:** `preserve preview exit=0` prints, then `preview wrote no slopvac.toml`. `preserve write exit=0` prints, then `profile="strict"`, `styles=["core:legacy-strict"]`, `schema_version=3`, `overrides/0/files=["docs/api/**"]` and `overrides/0/profile="relaxed"`. The step leaves out the `categories` and `rules` entries of the override, which carry the 2.x levels. `preserve lint exit=1` prints, then `D docs/a.md fail`, `D docs/api/b.md pass` and `documents 2`: the relaxed gate passes the file under `docs/api`, and the strict gate fails the other one. `overlap exit=2` prints, then `error[migrate-override-overlap]` and `overlap wrote no slopvac.toml`.
- **Expect (negative):** neither the preview nor the refused `p6b` run writes a `slopvac.toml`.
- **Trace:** `docs/migrate-2-to-3.md` (4. Apply: `--preserve-behavior` keeps the 2.x gates with the `core:legacy-<profile>` style; each override needs one pattern, and others fail with `migrate-override-overlap`), `docs/hooks.md` (the strict gate is `profile = "strict"` with `styles = ["core:legacy-strict"]`).

### S6 — Verify and undo {#S6}

- **Do:** in `p1`, run `migrate` again. Add a second steering file and run `migrate --write`. Run `migrate --restore` and compare the project with its snapshot from S2. Write again, change a migrated file, and run `--restore` and then `--restore --force`. In `p7`, which has a `.slopvac/` directory of its own, write and restore.

```sh
. "$JLIB"
cd "$JROOT/work/j14/p1"
tree . > "$JROOT/work/snap14/p1-again0.txt"
sv_run "again" "$OUT" "$SLOPVAC" migrate
grep -c -E '^(--- a/|\+\+\+ b/)' "$OUT" || test "$?" -eq 1
tree . > "$JROOT/work/snap14/p1-again1.txt"
cmp "$JROOT/work/snap14/p1-again0.txt" "$JROOT/work/snap14/p1-again1.txt"
echo "again wrote nothing"
printf '# More\n\n<!-- slopvac:begin -->\nold\n<!-- slopvac:end -->\n' > CLAUDE.md
tree . > "$JROOT/work/snap14/p1-refuse0.txt"
sv_run "second write" "$OUT" "$SLOPVAC" migrate --write
grep -o 'error\[migrate-unsafe-path\]' "$OUT"
grep -c '^old$' CLAUDE.md
tree . > "$JROOT/work/snap14/p1-refuse1.txt"
cmp "$JROOT/work/snap14/p1-refuse0.txt" "$JROOT/work/snap14/p1-refuse1.txt"
echo "refused write changed no file or directory"
rm CLAUDE.md
sv_run "restore" "$OUT" "$SLOPVAC" migrate --restore
cd ..
tree p1 > "$JROOT/work/snap14/p1-restored.txt"
cmp "$JROOT/work/snap14/p1-before.txt" "$JROOT/work/snap14/p1-restored.txt"
echo "project is back as it was"
cd p1
sv_run "write again" "$OUT" "$SLOPVAC" migrate --write
printf 'extra line\n' >> docs/a.md
tree . > "$JROOT/work/snap14/p1-stop0.txt"
sv_run "restore stopped" "$OUT" "$SLOPVAC" migrate --restore
grep -o 'error\[migrate-file-changed\]' "$OUT"
tree . > "$JROOT/work/snap14/p1-stop1.txt"
cmp "$JROOT/work/snap14/p1-stop0.txt" "$JROOT/work/snap14/p1-stop1.txt"
echo "stopped restore changed no file or directory"
test -e slopvac.toml
echo "slopvac.toml still there"
sv_run "restore forced" "$OUT" "$SLOPVAC" migrate --restore --force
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

- **Expect:** `again exit=0` prints, then `0` for the diff headers and `again wrote nothing`: a migrated project has nothing to change. `second write exit=2` prints, then `error[migrate-unsafe-path]`, `1` for the line `old` that `CLAUDE.md` still holds and `refused write changed no file or directory`. `restore exit=0` prints, then `project is back as it was`. `write again exit=0`, then `restore stopped exit=2` prints, then `error[migrate-file-changed]`, `stopped restore changed no file or directory` and `slopvac.toml still there`. `restore forced exit=0` prints, then `project is back as it was`. `p7 write exit=0` and `p7 restore exit=0` print, then `mine`, and `ls` prints only `keep.txt`.
- **Expect (negative):** the stopped second write leaves `CLAUDE.md` with its old steering text (the count of `old` lines is `1`). The stopped restore changes no file, no byte of the edited `docs/a.md` and no directory, and the restore deletes the backup directory and keeps `.slopvac/keep.txt`.
- **Trace:** `docs/migrate-2-to-3.md` (5. Verify and undo: `--restore` uses the backup of the last write, restores backed-up files, removes created files and deletes the backup; it keeps a `.slopvac/` directory you had before; without `--force` a changed file stops it with `migrate-file-changed`; a write that still has changes stops until you restore or remove that backup; a second `slopvac migrate` finds nothing to change; `migrate-unsafe-path`: a backup is in the way).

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

### S8 — Migrate a 3.0 project by path, and refuse a restore without a backup {#S8}

- **Do:** from the journey directory, run `migrate p8` on a project whose config already has `schema_version = 3`. Then run `migrate --restore p8`, which has no backup, `migrate --force p8` without `--restore`, and `migrate --write --restore p8`. Take a snapshot of `p8` before and after.

```sh
. "$JLIB"
cd "$JROOT/work/j14"
mkdir -p p8
printf 'schema_version = 3\n' > p8/slopvac.toml
tree p8 > "$JROOT/work/snap14/p8-0.txt"
sv_run "3.0 config" "$OUT" "$SLOPVAC" migrate p8
grep -c -E '^(--- a/|\+\+\+ b/)' "$OUT" || test "$?" -eq 1
sv_run "restore no backup" "$OUT" "$SLOPVAC" migrate --restore p8
grep -o 'error\[migrate-unsafe-path\]' "$OUT"
sv_run "force alone" "$OUT" "$SLOPVAC" migrate --force p8
grep -o 'error\[usage\]' "$OUT"
sv_run "write and restore" "$OUT" "$SLOPVAC" migrate --write --restore p8
grep -o 'error\[usage\]' "$OUT"
tree p8 > "$JROOT/work/snap14/p8-1.txt"
cmp "$JROOT/work/snap14/p8-0.txt" "$JROOT/work/snap14/p8-1.txt"
ls -A p8
```

- **Expect:** `3.0 config exit=0` prints, then `0` for the diff headers. `restore no backup exit=2` prints, then `error[migrate-unsafe-path]`. `force alone exit=2` and `write and restore exit=2` each print `error[usage]`. `ls -A` prints only `slopvac.toml`.
- **Expect (negative):** no run writes a file in `p8`: the snapshot after the four runs equals the one before, and no `.slopvac` directory appears.
- **Trace:** `docs/migrate-2-to-3.md` (a config with `schema_version = 3` alone has nothing to migrate; `migrate-unsafe-path`), `docs/reference/cli.md` (`slopvac migrate [path]`: the project root; `--force` works with `--restore`), `docs/contract/policies.md` (`usage`: slopvac refuses a combination of options).

## Success criteria

- SC1: S1 shows 2 lint runs with exit 2, the notice `config-legacy-version` and 0 documents linted.
- SC2: S2 previews with exit 0 and leaves the snapshot of the project identical (0 differing paths); S3 lists 4 blocking settings in one run, exits 2 and leaves 0 files changed.
- SC3: S4 and S5 write 3 migrated configs with `schema_version=3` and 1 backup directory for `p1`; the `p6` lint shows `D docs/a.md fail` and `D docs/api/b.md pass`.
- SC4: S6 restores `p1` to a snapshot with 0 differing paths twice (plain and with `--force`), and `p7` keeps its own `.slopvac/keep.txt`.
- SC5: S7 exits 2 for 17 removed surfaces, 12 of them with `removed-option`.
- SC6: S8 exits 0 for a 3.0 config with 0 diff headers, refuses 3 restore calls with exit 2, and leaves 0 files changed.

## Known gaps

- G1: The hook ids `slopvac-no-vale` and `slopvac-strict` and the Action inputs `profile`, `vale`, `vale-version` and `rules-dir` are removed surfaces of the guide's last table. They are not CLI calls. Steps of J15 check them against `.pre-commit-hooks.yaml` and `action.yml`. A maintainer has not confirmed this split.
- G2: No step covers `--preserve-behavior` with a `vocabulary.path` (the companion style `core:legacy-<profile>-vocabulary`), a blocklist file (the `pos` rewrite, the refused blocklists), `migrate-output-invalid`, `migrate-io-failed`, or the limits (`document-too-large`, `config-too-large`, `terms-file-too-large`, `migrate-run-limit`, `migrate-not-utf8`). They need large, crafted or unwritable files. A maintainer has not confirmed this gap.
- G3: No step covers the warning for a `slopvac-allow` comment that ends on a later line (`migrate-directive-invalid`). The text form of the preview prints the message without the code, so a step has nothing to match the code against. A maintainer has not confirmed this gap.
- G4: `migrate` has no JSON output. The per-rule finding counts of the preview and the notes it prints are message text, so no step asserts on them. The comparison of lint output before and after migration (the guide's "Compare `slopvac lint` with the preview report") is covered only by the `p6` lint of S5. A maintainer has not confirmed this gap.
- G5: Section 7 of the guide (schema ids moved to `https://slopvac.dev/schemas/v3/`) and the trust step for data plugins after migration have no `migrate` surface. J06 (the `init` template) and J08 (plugins) cover them. A maintainer has not confirmed this split.
- G6: The blocker lines of S3 (`.slopvac.toml:<line> <key>`) come from the text of the diagnostic, because `migrate` has no JSON output (G4). A change of the diagnostic layout fails S3 without a change of behavior. A maintainer has not confirmed this gap.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
