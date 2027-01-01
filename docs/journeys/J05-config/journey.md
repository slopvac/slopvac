---
id: J05
title: Configure a project
version: 7
status: draft
last_reviewed: 2026-12-13
actors: [cli-user]
surfaces: [config]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/contract/config.md, docs/contract/profiles.md, docs/contract/policies.md#19-input-size-caps, docs/reference/cli.md]
---

## Goal

A user configures slopvac for a project and checks which settings apply to each file. Done means `slopvac lint --explain-config --format json` names the expected value and source of each setting, and a lint run applies them. An invalid config, a `[hooks]` route that nothing claims or an input over a cap stops the run with exit 2 and its code.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$VENV` and `$SLOPVAC` from that recipe.
- P2: `git` and `python3` are on `PATH`. The fixtures come from this block. `root/` has a config with a profile, and `root/sub/` has its own config. `other/` has none.

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
JREP="$(dirname "$JLIB")/jreport.py"
J="$JROOT/work/j05"; rm -rf "$J"; mkdir -p "$J/root/sub" "$J/other"; cd "$J"
git init -q
printf 'We leverage a robust parser.\n' > root/a.md
cp root/a.md root/sub/b.md; cp root/a.md other/c.md
printf 'schema_version = 3\nprofile = "relaxed"\n' > root/slopvac.toml
printf 'schema_version = 3\n\n[rules]\n"core:prose-inflation.slop-lexicon" = "off"\n' > root/sub/slopvac.toml
```

- P3: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh` in the checkout under test. The steps source it. It defines `sv_run LABEL OUT CMD...`, which runs `CMD` with standard output and standard error in the file `OUT`, prints `LABEL exit=N` (`exit=N` for an empty label) and never stops the `set -e` session. A step filters `OUT` after it, so a pipe never hides the exit status of the CLI.
- P4: `JREP` is `lib/jreport.py` next to `sv.sh`, which the block of P2 sets. `"$VENV/bin/python" "$JREP" explain FILE` reads an `--explain-config --format json` report and prints these lines. It leaves out the built-in `core` layer. It prints one `I <path> root=<config root> profile=<profile> genre=<id>/<source>` line per input and one `C <path> <layer> <file>` line per config file. It prints one `V <path> <key> <value> <layer> <file>:<line>:<column>` line per setting, and one `X ...` line, in the same form, per value that the `V` line above it replaced. `lint FILE` prints the summary (`S`), documents (`D`) and findings (`F path line rule`) of a `lint --format json` report. `codes FILE` prints the message id of each `error[...]`, `warning[...]` or `notice[...]` line. No step reads message text.
- P5: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 -- Apply the nearest config {#S1}

- **Do:** explain the settings of three files from the project top: one next to a config, one below a second config, and one without a config on its path.

```sh
cd "$JROOT/work/j05"
rc=0; "$SLOPVAC" lint root/a.md root/sub/b.md other/c.md --explain-config --format json > e.json || rc=$?; echo "exit=$rc"
"$VENV/bin/python" "$JREP" explain e.json | grep -E '^(I|C) |profile\.name|slop-lexicon'
```

- **Expect:** the status line is `exit=0`. `root/a.md` has `root=root profile=relaxed`, `C root/a.md project slopvac.toml` and `V root/a.md profile.name "relaxed" project slopvac.toml:2:1`. `root/sub/b.md` has `root=root/sub profile=normal` and a `V` line for `core:prose-inflation.slop-lexicon` with the value `"off"` from `project slopvac.toml:4:1`. `other/c.md` has `root=. profile=normal` and no `C` line.
- **Expect (negative):** `root/sub/b.md` has no `profile.name "relaxed"` line, because the parent config does not merge in unless `extends` names it.
- **Trace:** `docs/contract/config.md` section 2, rules 1 to 5.

### S2 -- Choose a config with --config {#S2}

- **Do:** explain and lint a file with `--config`, with a config in another directory. Then lint without it, and name a missing config.

```sh
. "$JLIB"
cd "$JROOT/work/j05"
"$SLOPVAC" lint other/c.md --config root/sub/slopvac.toml --explain-config --format json > e.json
"$VENV/bin/python" "$JREP" explain e.json | grep -E '^(I|C) |slop-lexicon'
for c in "--config root/sub/slopvac.toml" ""; do rc=0; "$SLOPVAC" lint other/c.md $c --json > l.json || rc=$?; jrc=0; "$VENV/bin/python" "$JREP" lint l.json > l.txt || jrc=$?; echo "lint ${c:-nearest}: exit=$rc report=$jrc slop-lexicon=$(grep -c 'slop-lexicon' l.txt || true)"; done
sv_run "missing" rc.out "$SLOPVAC" lint other/c.md --config root/missing.toml; "$VENV/bin/python" "$JREP" codes rc.out
```

- **Expect:** the explanation gives `root=root/sub`, a `C other/c.md project slopvac.toml` line and the value `"off"` for `core:prose-inflation.slop-lexicon`. The lint with `--config` prints `exit=0 report=0 slop-lexicon=0`: that config turns off the only rule with an error. The lint without it prints `exit=1 report=0` and a count above 0. A count is valid only after `report=0`: the helper exits 1 on a missing or malformed report, so an empty report prints `report=1`, never a bare zero. A missing config file prints `missing exit=2` and the code `config-not-found`.
- **Expect (negative):** the run with `--config` does not read `root/slopvac.toml`, so its explanation has no `profile.name "relaxed"` line.
- **Trace:** `docs/contract/config.md` section 2, rule 6.

### S3 -- Follow an extends chain {#S3}

- **Do:** build a chain of three files and explain a file. Then make a loop, name a missing file and name a 2.x file.

```sh
. "$JLIB"
cd "$JROOT/work/j05"; rm -rf ext; mkdir ext; cd ext
printf 'schema_version = 3\nlocale = "en-GB"\n\n[thresholds]\nmin_score = 10\n' > base.toml
printf 'schema_version = 3\nextends = ["base.toml"]\n\n[thresholds]\nmin_score = 20\n' > mid.toml
printf 'schema_version = 3\nextends = ["mid.toml"]\nprofile = "strict"\n' > slopvac.toml
printf 'The parser reads one file.\n' > a.md
rc=0; "$SLOPVAC" lint a.md --explain-config --format json > e.json || rc=$?; echo "exit=$rc"
"$VENV/bin/python" "$JREP" explain e.json | grep -E '^C |locale|min_score|profile\.name'
printf 'schema_version = 3\nextends = ["slopvac.toml"]\n' > loop.toml; printf 'schema_version = 3\nextends = ["loop.toml"]\n' > slopvac.toml
sv_run "loop" rc.out "$SLOPVAC" lint a.md; "$VENV/bin/python" "$JREP" codes rc.out
printf 'schema_version = 3\nextends = ["nope.toml"]\n' > slopvac.toml
sv_run "missing" rc.out "$SLOPVAC" lint a.md; "$VENV/bin/python" "$JREP" codes rc.out
printf 'profile = "normal"\n' > old.toml; printf 'schema_version = 3\nextends = ["old.toml"]\n' > slopvac.toml
sv_run "legacy" rc.out "$SLOPVAC" lint a.md; "$VENV/bin/python" "$JREP" codes rc.out
```

- **Expect:** the chain run prints `exit=0`. Its `C` lines are `extends base.toml`, `extends mid.toml` and `project slopvac.toml`, in that order. The settings are `locale "en-GB" extends base.toml:2:1`, `thresholds.min_score 20 extends mid.toml:5:1` with an `X` line for `10` from `extends base.toml:5:1`, and `profile.name "strict" project slopvac.toml:3:1`. The loop run prints `loop exit=2` and `config-extends-cycle`, the missing run `missing exit=2` and `config-extends-missing`, and the legacy run `legacy exit=2` and `config-legacy-version`.
- **Expect (negative):** the failing runs lint no document, and no origin holds an absolute path.
- **Trace:** `docs/contract/config.md` section 2.1 (later entry wins, the extending file wins over all), section 1.4.

### S4 -- Read front matter and inline directives {#S4}

- **Do:** explain a file whose front matter sets the locale and genre. Then set a field that the project does not allow, allow it, turn front matter off, and use an inline directive.

```sh
. "$JLIB"
cd "$JROOT/work/j05"; rm -rf fm; mkdir fm; cd fm
printf 'schema_version = 3\n' > slopvac.toml
printf -- '---\nslopvac:\n  v: 3\n  locale: en-GB\n  genre: tutorial\n---\n# T\n\nThe behavior here.\n' > ok.md
printf -- '---\nslopvac:\n  v: 3\n  profile: relaxed\n---\n# T\n\nText here.\n' > denied.md
printf '# T\n\n<!-- slopvac: locale=en-GB -->\n\nThe behavior here.\n' > dir.md
"$SLOPVAC" lint ok.md dir.md --explain-config --format json > e.json
"$VENV/bin/python" "$JREP" explain e.json | grep -E '^I | (genre|locale) '
sv_run "denied" rc.out "$SLOPVAC" lint denied.md; "$VENV/bin/python" "$JREP" codes rc.out
printf 'schema_version = 3\n\n[frontmatter]\nallow = ["profile", "genre", "locale", "terms"]\n' > slopvac.toml
"$SLOPVAC" lint denied.md --explain-config --format json > e2.json; "$VENV/bin/python" "$JREP" explain e2.json | grep 'profile\.name'
printf 'schema_version = 3\n\n[frontmatter]\nenabled = false\n' > slopvac.toml
printf -- '---\nslopvac:\n  v: 3\n  bogus: 1\n---\n# T\n\nText here.\n' > plain.md
sv_run "disabled" rc.out "$SLOPVAC" lint plain.md; "$VENV/bin/python" "$JREP" codes rc.out | wc -l | tr -d ' '
```

- **Expect:** `ok.md` has `genre=tutorial/explicit`, `V ok.md genre "tutorial" front-matter ok.md:5:3` and `V ok.md locale "en-GB" front-matter ok.md:4:3`. `dir.md` has `V dir.md locale "en-GB" directive dir.md:3:15`. `denied.md` prints `denied exit=2` and the code `config-frontmatter-field-denied`. After `profile` joins `allow`, the explanation gives `profile.name "relaxed"` from `front-matter denied.md:4:3`. With `enabled = false`, the file that holds an unknown front matter key prints `disabled exit=0` and `0` codes.
- **Expect (negative):** with `enabled = false`, no code names the unknown key `bogus`.
- **Trace:** `docs/contract/config.md` sections 1.1.1, 1.4 and 3.

### S5 -- Assign genres by path {#S5}

- **Do:** assign a genre to a glob with a `[[genres]]` block. Then repeat the same `files` in a second block.

```sh
. "$JLIB"
cd "$JROOT/work/j05"; rm -rf gen; mkdir -p gen/guides; cd gen
printf 'schema_version = 3\n\n[[genres]]\nfiles = ["guides/**"]\ngenre = "how-to"\n' > slopvac.toml
printf '# Steps\n\nRun it.\n' > guides/run.md; printf '# Notes\n\nRun it.\n' > other.md
"$SLOPVAC" lint guides/run.md other.md --explain-config --format json > e.json
"$VENV/bin/python" "$JREP" explain e.json | grep -E '^I | genre '
rc=0; "$SLOPVAC" lint guides/run.md --json > l.json || rc=$?; echo "lint exit=$rc"
"$VENV/bin/python" "$JREP" get l.json documents.0.genre.id documents.0.genre.source documents.0.genre.reasons.0.signal
printf '\n[[genres]]\nfiles = ["guides/**"]\ngenre = "tutorial"\n' >> slopvac.toml
sv_run "duplicate" rc.out "$SLOPVAC" lint guides/run.md; "$VENV/bin/python" "$JREP" codes rc.out
```

- **Expect:** `guides/run.md` has `genre=how-to/explicit` and `V guides/run.md genre "how-to" override slopvac.toml:5:1`. `other.md` has a genre other than `how-to` and no `V other.md genre` line. The lint prints `lint exit=0` and the values `"how-to"`, `"explicit"` and `"path-glob"`. The duplicate block prints `duplicate exit=2` and the code `config-duplicate-scope`.
- **Expect (negative):** `other.md` does not take the genre of the block.
- **Trace:** `docs/contract/config.md` sections 1.4 (`[[genres]]` uses layer `override`) and 4 (`config-duplicate-scope`).

### S6 -- Override settings by path {#S6}

- **Do:** write two `[[overrides]]` blocks that match one file in file order, and explain and lint three files.

```sh
cd "$JROOT/work/j05"; rm -rf ov; mkdir -p ov/docs; cd ov
cat > slopvac.toml <<'EOF'
schema_version = 3

[[overrides]]
files = ["docs/**"]
profile = "relaxed"

[[overrides]]
files = ["docs/strict.md"]
profile = "strict"

[overrides.rules]
"core:prose-inflation.slop-lexicon" = "off"
EOF
printf 'We leverage a robust parser.\n' > docs/plain.md; printf 'We leverage a robust parser. It is effortless.\n' > docs/strict.md; cp docs/plain.md top.md
"$SLOPVAC" lint docs/plain.md docs/strict.md top.md --explain-config --format json > e.json
"$VENV/bin/python" "$JREP" explain e.json | grep -E '^I |profile\.name.*override|slop-lexicon'
for f in docs/strict.md docs/plain.md; do rc=0; "$SLOPVAC" lint $f --json > l.json || rc=$?; echo "$f: exit=$rc $("$VENV/bin/python" "$JREP" lint l.json | grep -c 'slop-lexicon' || true)"; done
```

- **Expect:** `docs/plain.md` has `profile=relaxed` and a `profile.name "relaxed" override slopvac.toml:5:1` line. `docs/strict.md` has `profile=strict`, a `profile.name "strict" override slopvac.toml:9:1` line from the later block, and the value `"off"` for `core:prose-inflation.slop-lexicon` from `override slopvac.toml:12:1`. `top.md` has `profile=normal` and no `override` line. The lint lines are `docs/strict.md: exit=1 0`, because `strict` fails the two warnings that remain with `slop-lexicon` off. Then `docs/plain.md: exit=0` with a count above 0, because `relaxed` has no minimum score and no error limit that the file breaks.
- **Expect (negative):** the rule that the second block turns off still reports in `docs/plain.md`.
- **Trace:** `docs/contract/config.md` sections 1.2 ("Scopes that apply to one file combine in file order") and 1.4.

### S7 -- Apply styles {#S7}

- **Do:** lint a file with three first-person warnings with no style, with a shipped style, and with an unknown style.

```sh
. "$JLIB"
cd "$JROOT/work/j05"; rm -rf sty; mkdir sty; cd sty
printf 'We think this is fine. We think this is fine. We think this is fine.\n' > p.md
for c in 'schema_version = 3\n' 'schema_version = 3\nstyles = ["core:legacy-relaxed"]\n'; do printf "$c" > slopvac.toml; rc=0; "$SLOPVAC" lint p.md --json > l.json || rc=$?; echo "exit=$rc $("$VENV/bin/python" "$JREP" lint l.json | grep '^S' | cut -d' ' -f2,4)"; done
printf 'schema_version = 3\nstyles = ["nostyle"]\n' > slopvac.toml
sv_run "unknown" rc.out "$SLOPVAC" lint p.md; "$VENV/bin/python" "$JREP" codes rc.out
```

- **Expect:** the first line is `exit=0 passed=true findings=3`. With `core:legacy-relaxed`, the line is `exit=0 passed=true findings=0`. The unknown style prints `unknown exit=2` and the code `unknown-style`.
- **Expect (negative):** the unknown style lints no document.
- **Trace:** `docs/contract/profiles.md` ("The styles"), `docs/contract/plugins.md` (a style sets levels for categories and rules).

### S8 -- Choose a profile {#S8}

- **Do:** lint the same file under `strict`, `normal` and `relaxed`. Then set an explicit threshold beside a profile, and name an unknown profile.

```sh
. "$JLIB"
cd "$JROOT/work/j05/sty"
for p in strict normal relaxed; do printf 'schema_version = 3\nprofile = "%s"\n' "$p" > slopvac.toml; rc=0; "$SLOPVAC" lint p.md --json > l.json || rc=$?; echo "$p: exit=$rc $("$VENV/bin/python" "$JREP" lint l.json | grep '^D' | cut -d' ' -f3,4)"; done
printf 'schema_version = 3\nprofile = "strict"\n\n[thresholds]\nmin_score = 60\n' > slopvac.toml
rc=0; "$SLOPVAC" lint p.md --json > l.json || rc=$?; echo "explicit: exit=$rc $("$VENV/bin/python" "$JREP" lint l.json | grep '^D' | cut -d' ' -f3,4)"
printf 'schema_version = 3\nprofile = "bogus"\n' > slopvac.toml
sv_run "bogus" rc.out "$SLOPVAC" lint p.md; "$VENV/bin/python" "$JREP" codes rc.out
```

- **Expect:** the file has 3 warnings and a score of 70.0. The lines are `strict: exit=1 passed=false score=70.0`, because the strict minimum score is 85, `normal: exit=0 passed=true score=70.0` and `relaxed: exit=0 passed=true score=70.0`. With `profile = "strict"` and `min_score = 60`, the line is `explicit: exit=0 passed=true score=70.0`, because an explicit threshold survives the profile. The unknown profile prints `bogus exit=2` and the code `config-invalid-value`.
- **Expect (negative):** the strict run has no gate reason about errors, because the file has no error finding.
- **Trace:** `docs/contract/profiles.md` section 2 (`min_score` 85, 70 and unset), `docs/contract/config.md` section 1.2.

### S9 -- Refuse inputs over the size caps {#S9}

- **Do:** build a config that is 1 MiB and one that is 1 MiB plus one byte, a document over 64 MiB, and configs over the `extends`, block and index budgets. Lint a short file with each.

```sh
. "$JLIB"
cd "$JROOT/work/j05"; rm -rf cap; mkdir cap; cd cap
"$VENV/bin/python" - <<'EOF'
import os
def w(d, name, text):
    os.makedirs(d, exist_ok=True); open(os.path.join(d, name), "w").write(text); open(os.path.join(d, "a.md"), "w").write("The parser reads one file.\n")
head = "schema_version = 3\n# "
w("cfg-at", "slopvac.toml", head + "x" * (1024 * 1024 - len(head) - 1) + "\n")
w("cfg-over", "slopvac.toml", head + "x" * (1024 * 1024 - len(head)) + "\n")
blk = lambda n: "schema_version = 3\n" + "".join(f'[[overrides]]\nfiles = ["p{i}/**"]\nprofile = "relaxed"\n' for i in range(n))
w("blocks-at", "slopvac.toml", blk(256)); w("blocks-over", "slopvac.toml", blk(257))
idx = lambda n: "schema_version = 3\n" + "".join(f'[[index.extra]]\nname = "idx{i}x"\nsource = "https://example.invalid/i{i}.json"\n' for i in range(n))
w("index-at", "slopvac.toml", idx(16)); w("index-over", "slopvac.toml", idx(17))
w("deep", "slopvac.toml", 'schema_version = 3\nextends = ["c0.toml"]\n')
for i in range(34):
    open(f"deep/c{i}.toml", "w").write("schema_version = 3\n" + (f'extends = ["c{i+1}.toml"]\n' if i < 33 else ""))
with open("big.md", "w") as f:
    f.write("# T\n\n")
    line = "word " * 1000 + "\n"
    for _ in range((64 * 1024 * 1024) // len(line) + 2):
        f.write(line)
EOF
for d in cfg-at cfg-over blocks-at blocks-over index-at index-over deep; do (cd $d; sv_run "$d:" rc.out "$SLOPVAC" lint a.md; "$VENV/bin/python" "$JREP" codes rc.out | sort -u); done
sv_run "file" rc.out "$SLOPVAC" lint big.md; "$VENV/bin/python" "$JREP" codes rc.out | sort -u
sv_run "stdin" rc.out "$SLOPVAC" lint --stdin < big.md; "$VENV/bin/python" "$JREP" codes rc.out | sort -u
rm -f big.md
```

- **Expect:** `cfg-at`, `blocks-at` and `index-at` print `exit=0` and no code. `cfg-over` prints `exit=2` and `config-too-large`. `blocks-over`, `index-over` and `deep` each print `exit=2` and `config-budget-exceeded`, for the 256-block, 16-index and 32-level budgets. The file and stdin runs print `exit=2` and `document-too-large`.
- **Expect (negative):** no refused input reaches a parser, so no refused run reports a finding.
- **Trace:** `docs/contract/policies.md` section 1.9 (config file 1 MiB, document 64 MiB, `extends-depth` 32, `file-blocks` 256, `index-extra` 16).

### S10 -- Refuse 2.x configs and invalid settings {#S10}

- **Do:** lint with a `.slopvac.toml`, a `[tool.slopvac]` table, `schema_version = 2`, an unknown category, an unknown rule, the 2.x table form of a rule, and an override that sets `guidance`.

```sh
. "$JLIB"
cd "$JROOT/work/j05"; rm -rf inv; mkdir inv; cd inv; git init -q
printf 'The parser reads one file.\n' > a.md
t() { sv_run "$1" rc.out "$SLOPVAC" lint a.md; "$VENV/bin/python" "$JREP" codes rc.out | sort -u | tr '\n' ' '; echo; }
printf 'profile = "normal"\n' > .slopvac.toml; t dotfile; rm .slopvac.toml
printf '[tool.slopvac]\nprofile = "normal"\n' > pyproject.toml; t pyproject; rm pyproject.toml
printf 'schema_version = 2\n' > slopvac.toml; t v2
printf 'schema_version = 3\n[categories]\nnocat = "error"\n' > slopvac.toml; t category
printf 'schema_version = 3\n[rules]\n"core:nosuch.rule" = "error"\n' > slopvac.toml; t rule
printf 'schema_version = 3\n[rules."core:prose-inflation.slop-lexicon"]\nseverity = "off"\n' > slopvac.toml; t table
printf 'schema_version = 3\n[[overrides]]\nfiles = ["a.md"]\n[overrides.guidance]\nlevel = "full"\n' > slopvac.toml; t guidance
```

- **Expect:** `dotfile`, `pyproject` and `v2` print `exit=2` and `config-legacy-version`. `category` prints `exit=2` and `config-unknown-category`. `rule` prints `exit=0` and `config-unknown-rule`, a notice. `table` prints `exit=2` and `config-invalid-type`. `guidance` prints `exit=2` and `config-unknown-key`.
- **Expect (negative):** the unknown rule does not change the exit code.
- **Trace:** `docs/contract/config.md` sections 1.3, 2 (rule 10), 4 and 5.

### S11 -- Check [hooks] routes before the lint {#S11}

- **Do:** write `[hooks]` tables that slopvac must refuse before it lints or starts a plugin. Write a tagger route that no listed plugin declares, an extractor for a suffix that a built-in format already reads, a hook name without a plugin, and an unknown key.

```sh
. "$JLIB"
cd "$JROOT/work/j05"; rm -rf hk; mkdir hk; cd hk
printf 'The parser reads one file.\n' > a.md
h() { printf "schema_version = 3\n\n$2" > slopvac.toml; sv_run "$1" rc.out "$SLOPVAC" lint a.md; "$VENV/bin/python" "$JREP" codes rc.out | sort -u | tr '\n' ' '; echo; }
h unclaimed '[hooks]\ntaggers = ["acme:tags"]\n'
h built-in-suffix '[hooks]\nextractors = { ".md" = "acme:extract" }\n'
h no-plugin '[hooks]\ntaggers = ["tags"]\n'
h unknown-key '[hooks]\nbogus = ["acme:tags"]\n'
h none '[hooks]\n'
h orphan-options '[hooks.options."acme:report"]\nlevel = 1\n'
```

- **Expect:** `unclaimed exit=2` prints with `config-hook-unclaimed`, `built-in-suffix exit=2` and `no-plugin exit=2` with `config-invalid-value`, and `unknown-key exit=2` with `config-unknown-key`. An empty `[hooks]` table prints `none exit=0` and no code. `orphan-options exit=2` prints with `config-hook-options-invalid`, because no `reporters` or `recipes` list names `acme:report` (contract line 105). An options table with no route list is checked like any other.
- **Expect (negative):** no refused run lints the document or starts a plugin process.
- **Trace:** `docs/contract/config.md` section 1.3.4 (each value names one hook as `<plugin>:<hook>`; the extractor key rules; every hook is checked before the lint and a failure exits 2 before any spawn).

### S12 -- Read the mode key of each file's own config {#S12}

- **Do:** set `mode = "code-comments"` in the root config and `mode = "prose"` in a nested config, with a Python file and a Markdown file in each directory. Lint the root Python file, the nested Markdown file and the whole tree, and ask for the mode of each input. Then lint the root Markdown file, and again with `--mode prose` on the command line.

```sh
cd "$JROOT/work/j05"; rm -rf md; mkdir -p md/sub; cd md
printf 'def f():\n    # We leverage a robust parser.\n    return 1\n' > m.py; cp m.py sub/m.py
printf 'We leverage a robust parser.\n' > a.md; cp a.md sub/a.md
printf 'schema_version = 3\nmode = "code-comments"\n' > slopvac.toml
printf 'schema_version = 3\nmode = "prose"\n' > sub/slopvac.toml
pairs() { "$VENV/bin/python" -c 'import json,sys; d=json.load(open(sys.argv[1])); print([(x["path"], len(x["findings"])) for x in d["documents"]], [n["code"] for n in d["notices"]])' "$1"; }
rc=0; "$SLOPVAC" lint m.py --json > k.json 2>/dev/null || rc=$?; echo "key exit=$rc"; pairs k.json
rc=0; "$SLOPVAC" lint sub/a.md --json > n.json 2>/dev/null || rc=$?; echo "nested exit=$rc"; pairs n.json
rc=0; "$SLOPVAC" lint . --json > w.json 2>/dev/null || rc=$?; echo "walk exit=$rc"; pairs w.json
"$SLOPVAC" lint . --explain-config --format json > x.json
"$VENV/bin/python" -c 'import json; print([(i["path"], [(s["value"], s["source"]["layer"], i["config_root"]) for s in i["settings"] if s["key"] == "mode"]) for i in json.load(open("x.json"))["inputs"]])'
rc=0; "$SLOPVAC" lint a.md --json > p.json 2>/dev/null || rc=$?; echo "markdown exit=$rc"; pairs p.json
rc=0; "$SLOPVAC" lint a.md --mode prose --json > f.json 2>/dev/null || rc=$?; echo "flag exit=$rc"; pairs f.json
```

- **Expect:** `key exit=1` and `[('m.py', 3)] []`: the key `mode` of the root config switches its files to code comments, as `--mode code-comments` does. `nested exit=1` and `[('sub/a.md', 3)] []`: the `mode = "prose"` of the nested config applies to the files under it. `walk exit=1` and `[('m.py', 3), ('slopvac.toml', 0), ('sub/a.md', 3)] []`: one run reads the comments of the root files, the root `slopvac.toml` included, and the prose of the nested files. The explanation gives `[('m.py', [('code-comments', 'project', '.')]), ('slopvac.toml', [('code-comments', 'project', '.')]), ('sub/a.md', [('prose', 'project', 'sub')])]`: each input shows the mode of its own config. `markdown exit=2` and `[] ['input-unreadable']`: a code-comments config reads no named Markdown file. `flag exit=1` and `[('a.md', 3)] []`: `--mode` wins over the key.
- **Expect (negative):** the run does not apply the root config's mode to the files of a nested config, and the key does not change the mode of a run that names `--mode`.
- **Trace:** `docs/contract/config.md` section 1.3 (each input takes `mode` from its own effective config; `--mode` wins; `--explain-config` shows the mode of each input), PR #1700 and the per-file mode change.

### S13 -- Report a named input that exclude covers {#S13}

- **Do:** exclude one Markdown file in the config, then lint it by name, and lint the directory that holds it.

```sh
cd "$JROOT/work/j05"; rm -rf xi; mkdir -p xi/docs; cd xi; git init -q
printf 'schema_version = 3\nexclude = ["docs/skip.md"]\n' > slopvac.toml
printf 'We leverage a robust parser.\n' > docs/skip.md; cp docs/skip.md docs/keep.md
rc=0; "$SLOPVAC" lint docs/skip.md --json > n.json 2>/dev/null || rc=$?; echo "named exit=$rc"
"$VENV/bin/python" -c 'import json; d = json.load(open("n.json")); print(len(d["documents"]), [(n["code"], n["level"], n["path"]) for n in d["notices"]])'
rc=0; "$SLOPVAC" lint docs --json > w.json 2>/dev/null || rc=$?; echo "walk exit=$rc"
"$VENV/bin/python" -c 'import json; d = json.load(open("w.json")); print([x["path"] for x in d["documents"]], [n["code"] for n in d["notices"]])'
```

- **Expect:** `named exit=0` and `0 [('input-excluded', 'info', 'docs/skip.md')]`: the named file is not checked and one info notice names it. `walk exit=1` and `['docs/keep.md'] []`: the directory walk drops the same file with no notice.
- **Expect (negative):** the named run does not lint the excluded file, and the walk run does not report a notice for it.
- **Trace:** `docs/contract/config.md` section 4 (a named input that `exclude` covers is not checked and gets an info notice `input-excluded`; a file that a directory walk finds gets none), `docs/reference/error-codes.lock` (`input-excluded`), PR #1690.

### S14 -- Treat the nearest config as the root {#S14}

- **Do:** write a config with a `root` key. Then put a config above a directory and set `HOME` to that directory, to an absolute path above the config and to a relative path, and ask for the profile of a file under it.

```sh
. "$JLIB"
cd "$JROOT/work/j05"; rm -rf nr; mkdir -p nr/home/proj; cd nr
printf 'schema_version = 3\nroot = true\n' > slopvac.toml; printf 'The parser reads one file.\n' > a.md
sv_run "root key" rc.out "$SLOPVAC" lint a.md; "$VENV/bin/python" "$JREP" codes rc.out | sort -u
printf 'schema_version = 3\nprofile = "strict"\n' > slopvac.toml; printf 'We leverage a robust parser.\n' > home/proj/a.md
HERE=$PWD
for h in "$HERE" "$HERE/home" relative; do
  (cd home/proj; HOME=$h "$SLOPVAC" lint a.md --explain-config --format json | "$VENV/bin/python" -c 'import json,sys; print(sys.argv[1], json.load(sys.stdin)["inputs"][0]["profile"])' "${h##*/}")
done
```

- **Expect:** `root key exit=2` and the code `config-unknown-key`: there is no `root` key, because the nearest config is the root for its files and a parent config joins only through `extends`. Then three lines. With `HOME` at `nr` the profile is `strict`, because the walk reaches the config at the ceiling. With `HOME` at `nr/home` the profile is `normal`: the walk stops at the home directory, so a config above it is not found and the file gets the core defaults. With a relative `HOME` the profile is `strict` again: a relative or empty `HOME` sets no ceiling.
- **Expect (negative):** a config above the home directory does not apply to a file below it, and a relative `HOME` does not stop the walk.
- **Trace:** `docs/contract/config.md` section 2 rules 3, 4 and 13 (a home directory ends the walk when `HOME` is absolute; the nearest config is the root; a config that sets `root` is refused with `config-unknown-key`), `docs/reference/error-codes.lock` (`config-key-root-help`), PR #1690, PR #1694.

### S15 -- Leave out only the files of a nested config that does not load {#S15}

- **Do:** put a config with an unknown key in a subdirectory, and lint a file beside the root config, a file in a good subdirectory and a file under the bad config. Then explain the same three inputs.

```sh
. "$JLIB"
cd "$JROOT/work/j05"; rm -rf nb; mkdir -p nb/good nb/bad; cd nb; git init -q
printf 'schema_version = 3\n' > slopvac.toml
printf 'We leverage a robust parser.\n' > a.md; cp a.md good/b.md; cp a.md bad/c.md
printf 'schema_version = 3\nzzz = 1\n' > bad/slopvac.toml
rc=0; "$SLOPVAC" lint a.md good/b.md bad/c.md --json > l.json 2> l.err || rc=$?; echo "lint exit=$rc"
"$VENV/bin/python" "$JREP" lint l.json | grep -E '^(D|N) '
"$VENV/bin/python" "$JREP" lint l.json | grep '^F ' | cut -d' ' -f2 | sort | uniq -c
grep -a -c '^error\[config-unknown-key\]' l.err || test $? -eq 1
rc=0; "$SLOPVAC" lint a.md good/b.md bad/c.md --explain-config --format json > x.json 2> x.err || rc=$?; echo "explain exit=$rc"
"$VENV/bin/python" "$JREP" explain x.json | grep -E '^I ' | cut -d' ' -f1-2
grep -a -c '^error\[config-unknown-key\]' x.err || test $? -eq 1
```

- **Expect:** `lint exit=2` and `explain exit=2`. The lint report holds exactly the lines `D a.md` and `D good/b.md`, with no `D` line for `bad/c.md`, and a notice line `N config-unknown-key bad/slopvac.toml`. The finding lines are counted per document: both `a.md` and `good/b.md` have the same count above 0, and `bad/c.md` has none. Standard error of each run holds one `error[config-unknown-key]` line for the unknown key `zzz`, so both counts are `1`. The explanation holds exactly the input lines `I a.md` and `I good/b.md`, and none for `bad/c.md`.
- **Expect (negative):** the config that fails does not stop the inputs outside its directory, and no input under it is linted with the parent config.
- **Trace:** `docs/contract/config.md` section 1.4.1 (a nested config that cannot be loaded leaves out the inputs under it and no others) and section 2, rule 12, PR #1679.

### S16 -- Count the dashes of the source against the ceiling {#S16}

- **Do:** lint a document that holds one em dash in a code span and one en dash in a fence, with the `no-unicode-dash` rule off, against `thresholds.max_unicode_dashes` of 1 and of 2.

```sh
. "$JLIB"
cd "$JROOT/work/j05"; rm -rf ud; mkdir ud; cd ud; git init -q
printf 'Use \140a \342\200\224 b\140 here.\n\n\140\140\140\nx \342\200\223 y\n\140\140\140\n' > d.md
printf 'schema_version = 3\n[thresholds]\nmax_unicode_dashes = 1\n' > one.toml
printf 'schema_version = 3\n[thresholds]\nmax_unicode_dashes = 2\n' > two.toml
for n in one two; do
  rc=0; "$SLOPVAC" lint d.md --config "$n.toml" --disable core:prose-format.no-unicode-dash --json > "$n.json" 2> "$n.err" || rc=$?
  echo "$n exit=$rc"
  "$VENV/bin/python" "$JREP" get "$n.json" documents.0.gate.passed documents.0.findings.0
  "$VENV/bin/python" "$JREP" get "$n.json" documents.0.gate.reasons.0 | grep -o '[0-9][0-9]*' | tr '\n' ' '; echo
done
```

- **Expect:** `one exit=1`, then `false`, `<absent>` (no finding: the rule is off) and the numbers `2 1`, the dash count and the ceiling of the one gate reason. `two exit=0`, then `true`, `<absent>` and an empty line, because no gate reason exists: two dashes meet a ceiling of 2. The step reads the numbers of the reason and not its wording, because message text is not stable (`docs/engineering.md`, the rule on error codes).
- **Expect (negative):** the dashes inside the code span and the fence still count, and turning the rule off does not lift the ceiling, because the ceiling counts the dashes of the source and not the findings.
- **Trace:** `docs/contract/config.md` section 1.3 (`thresholds.max_unicode_dashes`), PR #1679.

### S17 -- Apply the exclude of an enclosing config {#S17}

- **Do:** exclude one file in the root config, give the directory of that file its own config with an empty `exclude`, and lint the project by directory walk and the excluded file by name.

```sh
cd "$JROOT/work/j05" && rm -rf ee && mkdir -p ee/sub && cd ee && git init -q || exit 1
printf 'schema_version = 3\nexclude = ["sub/skip.md"]\n' > slopvac.toml
printf 'schema_version = 3\nexclude = []\n' > sub/slopvac.toml
printf 'We leverage a robust parser.\n' > sub/skip.md; cp sub/skip.md sub/keep.md; cp sub/skip.md top.md
rc=0; "$SLOPVAC" lint . --json > w.json 2>/dev/null || rc=$?; echo "walk exit=$rc"
"$VENV/bin/python" -c 'import json; d = json.load(open("w.json")); print(sorted(x["path"] for x in d["documents"]), [n["code"] for n in d["notices"]])'
rc=0; "$SLOPVAC" lint sub/skip.md --json > n.json 2>/dev/null || rc=$?; echo "named exit=$rc"
"$VENV/bin/python" -c 'import json; d = json.load(open("n.json")); print(len(d["documents"]), [(n["code"], n["level"], n["path"]) for n in d["notices"]])'
```

- **Expect:** `walk exit=1` and `['sub/keep.md', 'top.md'] []`: the walk drops `sub/skip.md` with no notice, although the nearest config of that file has an empty `exclude`. `named exit=0` and `0 [('input-excluded', 'info', 'sub/skip.md')]`.
- **Expect (negative):** the config of `sub/` does not undo the `exclude` of the root config, and the walk lints no excluded file.
- **Trace:** `docs/contract/config.md` section 2, rule 8 (the `exclude` of every enclosing config also applies, and a nested config cannot undo it) and section 4 (`input-excluded`), PR #1731.

### S18 -- Show the config files of an explanation as relative paths {#S18}

- **Do:** extend a config from the parent directory of its own directory, explain a file under it, and read the file of each config layer and of the value that came from the extended file.

```sh
cd "$JROOT/work/j05" && rm -rf rp && mkdir -p rp/sub && cd rp && git init -q || exit 1
printf 'schema_version = 3\nprofile = "relaxed"\n' > base.toml
printf 'schema_version = 3\nextends = ["../base.toml"]\n' > sub/slopvac.toml
printf 'We leverage a robust parser.\n' > sub/a.md
"$SLOPVAC" lint sub/a.md --explain-config --format json > e.json
"$VENV/bin/python" "$JREP" explain e.json | grep -E '^(I|C) |profile\.name'
"$VENV/bin/python" - e.json <<'PY'
import json, sys

files = []

def walk(node):
    if isinstance(node, dict):
        files.extend(v for k, v in node.items() if k == "file")
        for v in node.values():
            walk(v)
    elif isinstance(node, list):
        for v in node:
            walk(v)

walk(json.load(open(sys.argv[1])))
print("files", len(files), "absolute", sum(f.startswith("/") or f[1:2] == ":" for f in files))
PY
```

- **Expect:** `I sub/a.md root=sub profile=relaxed ...`, then `C sub/a.md extends ../base.toml`, `C sub/a.md project slopvac.toml` and a `V` line for `profile.name "relaxed"` from `extends ../base.toml:2:1`, then an `X` line for the `"normal"` that the genre set. A file of the same repository shows as a path relative to the config root, and `..` names the parent.
- **Expect (negative):** the last command prints `files 8 absolute 0`: it reads every `file` field in `e.json`, whatever the key above it (origins, replaced values and config sources), and counts the ones that are absolute paths.
- **Trace:** `docs/contract/config.md` section 1.4.1: a config file below the config root shows relative to it, and an `extends` target above it shows with `..` for each directory up from the config root (lines 179 and 182). The config root is the reference point of `..`, so the contract leaves nothing unclear here. PR #1731.

### S19 -- Set the threshold of a metric rule with [rule_thresholds] {#S19}

- **Do:** lint two copies of a line that holds "every" in five words, first with no threshold and then with a `[rule_thresholds]` value of 500 for the project and 100 for `api/**`. Explain the settings. Then give a threshold to a rule that measures no metric, a threshold of 0 and a threshold to an unknown rule.

```sh
. "$JLIB"
cd "$JROOT/work/j05"; rm -rf rt; mkdir -p rt/api; cd rt; git init -q
K='"ai-tells-structure.blanket-universal-density"'
printf 'The server checks every request.\n' > a.md; cp a.md api/b.md
printf 'schema_version = 3\n' > default.toml
printf 'schema_version = 3\n\n[rule_thresholds]\n%s = 500\n\n[[overrides]]\nfiles = ["api/**"]\nrule_thresholds = { %s = 100 }\n' "$K" "$K" > slopvac.toml
for c in "--config default.toml" ""; do rc=0; "$SLOPVAC" lint a.md api/b.md $c --json > l.json || rc=$?; echo "${c:-nearest}: exit=$rc"; "$VENV/bin/python" "$JREP" lint l.json > l.txt; awk '$1 == "D" {print $1, $2} $1 == "F" {print $1, $2, $4}' l.txt | LC_ALL=C sort; done
"$SLOPVAC" lint a.md api/b.md --explain-config --format json > e.json; "$VENV/bin/python" "$JREP" explain e.json | grep rule_thresholds
printf 'schema_version = 3\n[rule_thresholds]\n"prose-inflation.slop-lexicon" = 5\n' > kind.toml
printf 'schema_version = 3\n[rule_thresholds]\n%s = 0\n' "$K" > zero.toml
printf 'schema_version = 3\n[rule_thresholds]\n"no-such.rule" = 5\n' > unknown.toml
for n in kind zero unknown; do sv_run "$n" rc.out "$SLOPVAC" lint a.md --config $n.toml; "$VENV/bin/python" "$JREP" codes rc.out | sort -u; done
```

- **Expect:** `--config default.toml: exit=0` prints, then `D a.md`, `D api/b.md`, `F a.md core:ai-tells-structure.blanket-universal-density` and `F api/b.md core:ai-tells-structure.blanket-universal-density`: the line has 200 "every" per 1,000 words, above the default of 3. `nearest: exit=0` prints, then `D a.md`, `D api/b.md` and `F api/b.md core:ai-tells-structure.blanket-universal-density`, with no `F a.md` line, because 200 is below 500 and above 100. The explanation gives `rule_thresholds."core:ai-tells-structure.blanket-universal-density"` as `500` from `project slopvac.toml:4:1` for `a.md`, and as `100` from `override` with an `X` line for the replaced `500` for `api/b.md`. `kind exit=2` prints with `config-rule-threshold-not-metric`, `zero exit=2` with `config-invalid-value`, and `unknown exit=0` with `config-unknown-rule`.
- **Expect (negative):** the `nearest` run checks `a.md` (`D a.md`) and reports no finding for it: the value for `api/**` does not reach a file outside that directory.
- **Trace:** `docs/contract/config.md` (`rule_thresholds`: the keys are read as `rules` keys, the value is a finite number above 0, and a rule of another kind is `config-rule-threshold-not-metric`), `docs/reference/rules.md` (`core:ai-tells-structure.blanket-universal-density`), PR #1908.

## Success criteria

- SC1: Steps S1 to S3 name, for each setting, the file, the line and the layer, and the values that it replaced, with no absolute path in any origin.
- SC2: Steps S4 to S8 change the lint result as the explanation says: the locale, genre, profile and style that `--explain-config` names are the ones that the lint run applies.
- SC3: Step S9 refuses all 7 inputs over a cap or budget with exit 2, and accepts the 3 inputs at the cap.
- SC4: Step S10 refuses 6 of the 7 invalid configs with exit 2, and accepts the unknown rule with a notice and exit 0.
- SC5: Step S11 refuses all 4 invalid `[hooks]` tables and the orphan options table with exit 2 and a code, and accepts the empty table with exit 0.
- SC6: Step S12 gives each file the mode of its own config: one walk reads 2 root files as code comments and 1 nested file as prose, and `--mode` overrides the key. Step S13 gives 1 `input-excluded` notice for the named file and 0 for the walk. Step S14 refuses 1 `root` key and gives `strict`, `normal`, `strict` for the 3 `HOME` values.
- SC7: Step S15 lints 2 of 3 inputs and leaves out the 1 under the config that fails, and S16 fails the ceiling of 1 and passes the ceiling of 2 on the same 2 dashes.
- SC8: Step S17, whose nested config has `exclude = []`, lints 2 documents in the walk and gives 1 notice for the named file. Step S18 shows 0 absolute paths in the origins.
- SC9: Step S19 reports 2 findings without a threshold and 1 with it. It names the project and override values of `rule_thresholds`. It exits 2 for 2 of the 3 bad keys and values, and 0 with a notice for the unknown rule.

## Known gaps

- G1: The `extends-files`, `extends-bytes` and `extends-applied-bytes` budgets and the document cap at exactly 64 MiB are not exercised. A run at the cap takes minutes. Unconfirmed.
- G2: Config values from a plugin (`<plugin>:<name>` in `extends`, plugin genres and plugin styles) belong to J08. Unconfirmed.
- G3: `[formats]`, `[guidance]`, `[review]` and `[network] update_check` are not covered here. `[network]` runs in J01 and J06. Unconfirmed.
- G4: `--explain-config` names the layer `project` for a config that `--config` names, while `doctor` names it `explicit`. The evidence does not say which name the explanation should use, so S2 does not assert the difference. Unconfirmed.
- G5: some cases need an installed and trusted code plugin, which belongs to J08. They are a `[hooks]` route that a plugin claims, the `config-hook-unsupported` and repeated-scorer refusals, and the `config-hook-options-invalid` refusal of a table for a hook that a plugin claims. Scorer, fixer and reporter results need such a plugin too. S11 covers the refusals that need no plugin, including the orphan options table, which needs none.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
- **Δ7** 2026-12-31 · +S19 · behavior-change
  `[rule_thresholds]` sets the threshold of a metric rule, per project or per `[[overrides]]` block, and refuses a rule of another kind.
  Evidence: PR #1908, `docs/contract/config.md` · by: rc.17 sweep (intent-gated)
- **Δ6** 2026-12-29 · S2, S6, S12 · behavior-change
  `core:orwell.unsupported-evaluative` merged into `core:prose-inflation.slop-lexicon`. With that rule off, the S2 file passes; the S6 strict file gains a second warning so the `strict` profile still fails it, and S12 counts 3 findings, not 4.
  Evidence: PR #1763, `docs/reference/rules.md` · by: rc.13 cut sweep (intent-gated)

- **Δ5** 2026-12-25 · +S17, +S18 · behavior-change
  The `exclude` of a root config reaches the files under a nested config, and an explanation shows a config file of the repository as a path relative to the config root.
  Evidence: PR #1731, `docs/contract/config.md` sections 1.4 and 2 · by: journey sweep
- **Δ4** 2026-12-24 · +S15, +S16 · behavior-change
  A nested config that does not load leaves out only the inputs under it, and `thresholds.max_unicode_dashes` counts the dashes of the source, code spans and fences included.
  Evidence: PR #1679, `docs/contract/config.md` sections 1.3, 1.4.1 and 2 · by: journey-scribe (intent-gated)
- **Δ3** 2026-12-24 · +S12, +S13, +S14 · behavior-change
  Each file takes the `mode` key of its own config, and `--mode` wins. A named input that `exclude` covers gets an `input-excluded` info notice. A `root` key is refused, the walk up ends at an absolute `HOME`, and a configless file gets the core defaults.
  Evidence: PR #1700, PR #1690, PR #1694, `docs/contract/config.md` sections 1.3, 2 and 4 · by: journey-scribe (intent-gated)
- **Δ2** 2026-12-22 · +S11 · behavior-change
  The config accepts a `[hooks]` table, and `lint` checks every listed route before it lints and refuses a route that no listed plugin claims with exit 2.
  Evidence: PR #1608 (`f721a090`), PR #1610 (`2036212f`), `docs/contract/config.md` section 1.3.4 · by: journey author (intent-gated)
