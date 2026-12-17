---
id: J05
title: Configure a project
version: 1
status: draft
last_reviewed: 2026-12-13
actors: [cli-user]
surfaces: [config]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/contract/config.md, docs/contract/profiles.md, docs/contract/policies.md#19-input-size-caps, docs/reference/cli.md]
---

## Goal

A user configures slopvac for a project and checks which settings apply to each file. Done means `slopvac lint --explain-config` names the expected value and source of each setting, and a lint run applies them.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$VENV` and `$SLOPVAC` from that recipe.
- P2: `git` and `python3` are on `PATH`. The fixtures come from this block. `root/` has a config with a profile, and `root/sub/` has its own config. `other/` has none.

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
J="$JROOT/work/j05"; rm -rf "$J"; mkdir -p "$J/root/sub" "$J/other"; cd "$J"
git init -q
printf 'We leverage a robust parser.\n' > root/a.md
cp root/a.md root/sub/b.md; cp root/a.md other/c.md
printf 'schema_version = 3\nprofile = "relaxed"\n' > root/slopvac.toml
printf 'schema_version = 3\n\n[rules]\n"core:prose-inflation.slop-lexicon" = "off"\n' > root/sub/slopvac.toml
```

- P3: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh` in the checkout under test. The steps source it. It defines `sv_run LABEL OUT CMD...`, which runs `CMD` with standard output and standard error in the file `OUT`, prints `LABEL exit=N` (`exit=N` for an empty label) and never stops the `set -e` session. A step filters `OUT` after it, so a pipe never hides the exit status of the CLI.

- P4: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 — Apply the nearest config {#S1}

- **Do:** explain the settings of three files from the project top: one next to a config, one below a second config, and one without a config on its path.

```sh
. "$JLIB"
cd "$JROOT/work/j05"
sv_run "" sv.out "$SLOPVAC" lint root/a.md root/sub/b.md other/c.md --explain-config; cat sv.out | grep -E '\.md$|^config root|^config file|^profile.name|slop-lexicon'
```

- **Expect:** `root/a.md` has `config root: root`, `config file: slopvac.toml (project)` and `profile.name = "relaxed"` with the origin `[project slopvac.toml:2:1]`. `root/sub/b.md` has `config root: root/sub` and a `rules."core:prose-inflation.slop-lexicon" = "off"` line with the origin `[project slopvac.toml:4:1]`. `other/c.md` has `config root: .` and no `config file:` line. The helper line before the output prints `exit=0`.
- **Expect (negative):** `root/sub/b.md` does not show `profile.name = "relaxed"` from a source named `project`, because the parent config does not merge in unless `extends` names it.
- **Trace:** `docs/contract/config.md` section 2, rules 1 to 5.

### S2 — Choose a config with --config {#S2}

- **Do:** lint and explain a file with `--config`, with a config in another directory.

```sh
. "$JLIB"
cd "$JROOT/work/j05"
sv_run "" sv.out "$SLOPVAC" lint other/c.md --config root/sub/slopvac.toml --explain-config; cat sv.out | grep -E '\.md$|^config root|^config file|slop-lexicon'
sv_run "" sv.out "$SLOPVAC" lint other/c.md --config root/sub/slopvac.toml; cat sv.out | grep -c 'slop-lexicon' || true
sv_run "" sv.out "$SLOPVAC" lint other/c.md; cat sv.out | grep -c 'slop-lexicon' || true
sv_run "missing" rc.out "$SLOPVAC" lint other/c.md --config root/missing.toml; cat rc.out | head -1
```

- **Expect:** the explanation shows `config root: root/sub`, the `config file:` line and the `off` level for the rule. The first count is `0` and the second count is above 0. A missing config file prints an `error[` line and `missing exit=2`. The explanation run prints `exit=0`. The first lint run prints `exit=1` and the count `0`, and the second prints `exit=1` and a count above 0.
- **Expect (negative):** the run with `--config` does not read `root/slopvac.toml`.
- **Trace:** `docs/contract/config.md` section 2, rule 6.

### S3 — Follow an extends chain {#S3}

- **Do:** build a chain of three files and explain a file. Then make a loop, name a missing file and name a 2.x file.

```sh
. "$JLIB"
cd "$JROOT/work/j05"; rm -rf ext; mkdir ext; cd ext
printf 'schema_version = 3\nlocale = "en-GB"\n\n[thresholds]\nmin_score = 10\n' > base.toml
printf 'schema_version = 3\nextends = ["base.toml"]\n\n[thresholds]\nmin_score = 20\n' > mid.toml
printf 'schema_version = 3\nextends = ["mid.toml"]\nprofile = "strict"\n' > slopvac.toml
printf 'The parser reads one file.\n' > a.md
sv_run "" sv.out "$SLOPVAC" lint a.md --explain-config; cat sv.out | grep -E '^config file|^locale|^thresholds.min_score|^profile.name|replaced'
printf 'schema_version = 3\nextends = ["slopvac.toml"]\n' > loop.toml; printf 'schema_version = 3\nextends = ["loop.toml"]\n' > slopvac.toml
sv_run "loop" rc.out "$SLOPVAC" lint a.md; cat rc.out | head -1
printf 'schema_version = 3\nextends = ["nope.toml"]\n' > slopvac.toml
sv_run "missing" rc.out "$SLOPVAC" lint a.md; cat rc.out | head -1
printf 'profile = "normal"\n' > old.toml; printf 'schema_version = 3\nextends = ["old.toml"]\n' > slopvac.toml
sv_run "legacy" rc.out "$SLOPVAC" lint a.md; cat rc.out | head -1
```

- **Expect:** the chain lists `base.toml (extends)`, `mid.toml (extends)` and `slopvac.toml (project)` in that order. `locale = "en-GB"` has the origin `[extends base.toml:2:1]`. `thresholds.min_score = 20` has the origin `[extends mid.toml:...]` and a `replaced 10` line with `base.toml`. `profile.name = "strict"` has the origin `[project slopvac.toml:3:1]`. The loop run prints `error[config-extends-cycle]`, the missing run prints `error[config-extends-missing]`, and the legacy run prints `error[config-legacy-version]`. Each of the three exits 2. The chain run prints `exit=0`.
- **Expect (negative):** the failing runs lint no document.
- **Trace:** `docs/contract/config.md` section 2.1 (later entry wins, the extending file wins over all), section 1.4.

### S4 — Read front matter and inline directives {#S4}

- **Do:** explain a file whose front matter sets the locale and genre. Then set a field that the project does not allow, allow it, turn front matter off, and use an inline directive.

```sh
. "$JLIB"
cd "$JROOT/work/j05"; rm -rf fm; mkdir fm; cd fm
printf 'schema_version = 3\n' > slopvac.toml
printf -- '---\nslopvac:\n  v: 3\n  locale: en-GB\n  genre: tutorial\n---\n# T\n\nThe behavior here.\n' > ok.md
printf -- '---\nslopvac:\n  v: 3\n  profile: relaxed\n---\n# T\n\nText here.\n' > denied.md
printf '# T\n\n<!-- slopvac: locale=en-GB -->\n\nThe behavior here.\n' > dir.md
sv_run "" sv.out "$SLOPVAC" lint ok.md --explain-config; cat sv.out | grep -E '^genre|^locale'
sv_run "" sv.out "$SLOPVAC" lint ok.md --category spelling; cat sv.out | grep -c 'en-GB spelling "behaviour"' || true
sv_run "" sv.out "$SLOPVAC" lint dir.md --explain-config; cat sv.out | grep -E '^locale'
sv_run "denied" rc.out "$SLOPVAC" lint denied.md; cat rc.out | head -1
printf 'schema_version = 3\n\n[frontmatter]\nallow = ["profile", "genre", "locale", "terms"]\n' > slopvac.toml
sv_run "" sv.out "$SLOPVAC" lint denied.md --explain-config; cat sv.out | grep -E '^profile.name'
printf 'schema_version = 3\n\n[frontmatter]\nenabled = false\n' > slopvac.toml
printf -- '---\nslopvac:\n  v: 3\n  bogus: 1\n---\n# T\n\nText here.\n' > plain.md
sv_run "disabled" rc.out "$SLOPVAC" lint plain.md; cat rc.out | tail -1
```

- **Expect:** `ok.md` shows `genre = "tutorial"` with the origin `[front-matter ok.md:5:3]` and `locale = "en-GB"` with the origin `[front-matter ok.md:4:3]`, and the lint run prints `1` for the en-GB spelling. `dir.md` shows `locale = "en-GB"` with the origin `[directive dir.md:3:15]`. `denied.md` prints `error[config-frontmatter-field-denied]` and `denied exit=2`. After `profile` joins `allow`, the explanation shows `profile.name = "relaxed"` with a `front-matter` origin. With `enabled = false`, the file that holds an unknown front matter key passes with `exit=0`. Each explanation run prints `exit=0`.
- **Expect (negative):** with `enabled = false`, no error names `bogus`.
- **Trace:** `docs/contract/config.md` sections 1.1.1, 1.4 and 3.

### S5 — Assign genres by path {#S5}

- **Do:** assign a genre to a glob with a `[[genres]]` block. Then repeat the same `files` in a second block.

```sh
. "$JLIB"
cd "$JROOT/work/j05"; rm -rf gen; mkdir -p gen/guides; cd gen
printf 'schema_version = 3\n\n[[genres]]\nfiles = ["guides/**"]\ngenre = "how-to"\n' > slopvac.toml
printf '# Steps\n\nRun it.\n' > guides/run.md; printf '# Notes\n\nRun it.\n' > other.md
sv_run "" sv.out "$SLOPVAC" lint guides/run.md other.md --explain-config; cat sv.out | grep -E '\.md$|^genre'
sv_run "" sv.out "$SLOPVAC" lint guides/run.md --json; cat sv.out | "$VENV/bin/python" -c 'import json,sys; g=json.load(sys.stdin)["documents"][0]["genre"]; print(g["id"], g["source"], g["reasons"][0]["signal"])'
printf '\n[[genres]]\nfiles = ["guides/**"]\ngenre = "tutorial"\n' >> slopvac.toml
sv_run "duplicate" rc.out "$SLOPVAC" lint guides/run.md; cat rc.out | head -1
```

- **Expect:** `guides/run.md` shows `genre = "how-to"` with an origin that names `override slopvac.toml:5:1`, and `other.md` shows no `genre =` line. The JSON line is `how-to explicit path-glob`. The duplicate block prints `error[config-duplicate-scope]` and `duplicate exit=2`. Each explanation run prints `exit=0`.
- **Expect (negative):** `other.md` does not take the genre of the block.
- **Trace:** `docs/contract/config.md` sections 1.4 (`[[genres]]` uses layer `override`) and 4 (`config-duplicate-scope`).

### S6 — Override settings by path {#S6}

- **Do:** write two `[[overrides]]` blocks that match one file in file order, and explain three files.

```sh
. "$JLIB"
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
printf 'We leverage a robust parser.\n' > docs/plain.md; cp docs/plain.md docs/strict.md; cp docs/plain.md top.md
sv_run "" sv.out "$SLOPVAC" lint docs/plain.md docs/strict.md top.md --explain-config; cat sv.out | grep -E '\.md$|^profile.name|slop-lexicon'
sv_run "" sv.out "$SLOPVAC" lint docs/strict.md; cat sv.out | grep -c 'slop-lexicon' || true
sv_run "" sv.out "$SLOPVAC" lint docs/plain.md; cat sv.out | grep -c 'slop-lexicon' || true
```

- **Expect:** `docs/plain.md` shows `profile.name = "relaxed"` with an `override` origin at `slopvac.toml:5:1`. `docs/strict.md` shows `profile.name = "strict"` with an `override` origin at `slopvac.toml:9:1`, which is the later block, and shows the rule `off`. `top.md` shows no override value. The first count is `0` and the second count is above 0. The explanation run prints `exit=0`. The `docs/strict.md` lint run prints `exit=1` and the `docs/plain.md` run prints `exit=0`, because `relaxed` has no minimum score.
- **Expect (negative):** the rule that the second block lowers does not change `docs/plain.md`.
- **Trace:** `docs/contract/config.md` sections 1.2 ("Scopes that apply to one file combine in file order") and 1.4.

### S7 — Apply styles {#S7}

- **Do:** list a shipped style, an unknown style, and lint a file with three first-person warnings.

```sh
. "$JLIB"
cd "$JROOT/work/j05"; rm -rf sty; mkdir sty; cd sty
printf 'We think this is fine. We think this is fine. We think this is fine.\n' > p.md
printf 'schema_version = 3\n' > slopvac.toml
sv_run "" sv.out "$SLOPVAC" lint p.md; cat sv.out | grep -c 'first-person-plural' || true
printf 'schema_version = 3\nstyles = ["core:legacy-relaxed"]\n' > slopvac.toml
sv_run "" rc.out "$SLOPVAC" lint p.md; cat rc.out | tail -1
printf 'schema_version = 3\nstyles = ["nostyle"]\n' > slopvac.toml
sv_run "unknown" rc.out "$SLOPVAC" lint p.md; cat rc.out | head -1 | cut -c1-90
```

- **Expect:** the first count is 3. With `core:legacy-relaxed`, the summary line ends with `0 findings (0 errors, 0 warnings, 0 suggestions), score 100.0: PASS` and the exit code is 0. The unknown style prints `error[unknown-style]` and `unknown exit=2`. Both lint runs before the unknown style print `exit=0`.
- **Expect (negative):** the unknown style lints no document.
- **Trace:** `docs/contract/profiles.md` ("The styles"), `docs/contract/plugins.md` (a style sets levels for categories and rules).

### S8 — Choose a profile {#S8}

- **Do:** lint the same file under `strict`, `normal` and `relaxed`. Then set an explicit threshold beside a profile, and name an unknown profile.

```sh
. "$JLIB"
cd "$JROOT/work/j05/sty"
for p in strict normal relaxed; do printf 'schema_version = 3\nprofile = "%s"\n' "$p" > slopvac.toml; sv_run "$p:" rc.out "$SLOPVAC" lint p.md; grep -E '^p\.md: (PASS|FAIL)' rc.out; done
printf 'schema_version = 3\nprofile = "strict"\n\n[thresholds]\nmin_score = 60\n' > slopvac.toml
sv_run "explicit" rc.out "$SLOPVAC" lint p.md; cat rc.out | grep -E '^p\.md: (PASS|FAIL)'
printf 'schema_version = 3\nprofile = "bogus"\n' > slopvac.toml
sv_run "bogus" rc.out "$SLOPVAC" lint p.md; cat rc.out | head -1
```

- **Expect:** the file has 3 warnings and a score of 70.0. `strict` prints `p.md: FAIL score 70.0` and `exit=1`, because its minimum score is 85. `normal` and `relaxed` print `PASS` and `exit=0`. With `profile = "strict"` and `min_score = 60`, the run prints `PASS` and exits 0, because an explicit threshold survives the profile. The unknown profile prints `error[config-invalid-value]` and `bogus exit=2`.
- **Expect (negative):** the strict run does not print a gate line about errors, because the file has no error finding.
- **Trace:** `docs/contract/profiles.md` section 2 (`min_score` 85, 70 and unset), `docs/contract/config.md` section 1.2.

### S9 — Refuse inputs over the size caps {#S9}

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
for d in cfg-at cfg-over blocks-at blocks-over index-at index-over deep; do (cd $d; sv_run "$d:" rc.out "$SLOPVAC" lint a.md; head -1 rc.out | cut -c1-80); done
sv_run "file" rc.out "$SLOPVAC" lint big.md; cat rc.out | head -1
sv_run "stdin" rc.out "$SLOPVAC" lint --stdin < big.md; cat rc.out | head -1
rm -f big.md
```

- **Expect:** `cfg-at`, `blocks-at` and `index-at` print `a.md: PASS` and exit 0. `cfg-over` prints `error[config-too-large]`. `blocks-over` prints `error[config-budget-exceeded]` with the text `more than 256`. `index-over` prints `error[config-budget-exceeded]` with `more than 16`. `deep` prints `error[config-budget-exceeded]` with `deeper than 32 levels`. The file and stdin runs print `error[document-too-large]`. Every refusal exits 2.
- **Expect (negative):** no refused input reaches a parser, so no run prints a finding or runs longer than a few seconds.
- **Trace:** `docs/contract/policies.md` section 1.9 (config file 1 MiB, document 64 MiB, `extends-depth` 32, `file-blocks` 256, `index-extra` 16).

### S10 — Refuse 2.x configs and invalid settings {#S10}

- **Do:** lint with a `.slopvac.toml`, a `[tool.slopvac]` table, `schema_version = 2`, an unknown category, an unknown rule, the 2.x table form of a rule, and an override that sets `guidance`.

```sh
. "$JLIB"
cd "$JROOT/work/j05"; rm -rf inv; mkdir inv; cd inv; git init -q
printf 'The parser reads one file.\n' > a.md
t() { sv_run "" rc.out "$SLOPVAC" lint a.md; head -1 rc.out | cut -c1-70; }
printf 'profile = "normal"\n' > .slopvac.toml; t; rm .slopvac.toml
printf '[tool.slopvac]\nprofile = "normal"\n' > pyproject.toml; t; rm pyproject.toml
printf 'schema_version = 2\n' > slopvac.toml; t
printf 'schema_version = 3\n[categories]\nnocat = "error"\n' > slopvac.toml; t
printf 'schema_version = 3\n[rules]\n"core:nosuch.rule" = "error"\n' > slopvac.toml; t
printf 'schema_version = 3\n[rules."core:prose-inflation.slop-lexicon"]\nseverity = "off"\n' > slopvac.toml; t
printf 'schema_version = 3\n[[overrides]]\nfiles = ["a.md"]\n[overrides.guidance]\nlevel = "full"\n' > slopvac.toml; t
```

- **Expect:** the first three runs print `error[config-legacy-version]` and exit 2. The unknown category prints `error[config-unknown-category]` and exits 2. The unknown rule prints `a.md: PASS` and exits 0, with a `notice[config-unknown-rule]` line in the full output. The table form prints `error[config-invalid-type]` and exits 2. The override with `guidance` prints `error[config-unknown-key]` and exits 2.
- **Expect (negative):** the unknown rule does not change the exit code.
- **Trace:** `docs/contract/config.md` sections 1.3, 2 (rule 10), 4 and 5.

## Success criteria

- SC1: Steps S1 to S3 name, for each setting, the file, the line and the layer, and the values that it replaced, with no absolute path in any origin.
- SC2: Steps S4 to S8 change the lint result as the explanation says: the locale, genre, profile and style that `--explain-config` names are the ones that the lint run applies.
- SC3: Step S9 refuses all 7 inputs over a cap or budget with exit 2, and accepts the 3 inputs at the cap.
- SC4: Step S10 refuses 6 of the 7 invalid configs with exit 2, and accepts the unknown rule with a notice and exit 0.

## Known gaps

- G1: The `extends-files`, `extends-bytes` and `extends-applied-bytes` budgets and the document cap at exactly 64 MiB are not exercised. A run at the cap takes minutes. Unconfirmed.
- G2: Config values from a plugin (`<plugin>:<name>` in `extends`, plugin genres and plugin styles) belong to J08. Unconfirmed.
- G3: `[formats]`, `[guidance]`, `[review]` and `[network] update_check` are not covered. Unconfirmed.
- G4: `--explain-config` prints the layer `project` for a config that `--config` names, while `doctor` prints `explicit`. The evidence does not say which name the explanation should use, so S2 does not assert it. Unconfirmed.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
