---
id: J15
title: Run slopvac in git hooks and CI
version: 1
status: draft
last_reviewed: 2026-12-13
actors: [ci-maintainer]
surfaces: [hooks, action, integrations]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/hooks.md, docs/ci/megalinter-trunk.md, docs/contract/policies.md]
---

## Goal

A maintainer runs slopvac on staged files from a git hook and on pull requests from CI. Done means each hook manager and each CI descriptor runs `slopvac lint` on the expected files and passes its exit code through ([hooks](../../hooks.md)), so that a failing or incomplete check blocks the commit.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$SLOPVAC` and `$SLOPVAC_RC` from that recipe.
- P2: The hook-manager steps (pre-commit, prek, lefthook, hk) inherit `PATH` and run a bare `slopvac`. The recipe proves that `command -v slopvac` is `"$SLOPVAC"` before any step runs, and S1 checks it again.
- P3: The GitHub Action and the `integrations/` descriptors select their own slopvac. Each of their steps sets the candidate (the Action's `binary` input, or a replay of the descriptor command line with `"$SLOPVAC"`) and records the `slopvac --version` of the binary that runs. A step that cannot run the candidate is `blocked` with triage `environment`. S7 (the Action on a runner), S9 (Trunk and MegaLinter) and S10 (hk) are such steps in this campaign.
- P4: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh`, and `REPO` holds the absolute path of the checkout under test, whose `HEAD` holds `.pre-commit-hooks.yaml`. The block below builds four throwaway git repositories under `$JROOT/work/j15` and nothing else. `GIT_CONFIG_NOSYSTEM=1` keeps a machine-wide `core.hooksPath` out of them, because pre-commit refuses to install a hook while one is set. `PRE_COMMIT_HOME` and `PREK_HOME` point at scratch directories. `pc` and `pk` name this checkout as the hook repository at its `HEAD` commit (a local clone, no network), `lh` holds the lefthook config of `docs/hooks.md`, and `ac` holds two commits for the Action steps. No hook is installed into `REPO`.

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
export GIT_CONFIG_NOSYSTEM=1 PRE_COMMIT_HOME="$JROOT/pc-home" PREK_HOME="$JROOT/prek-home"
J="$JROOT/work/j15"; rm -rf "$J"; mkdir -p "$J" "$JROOT/work/snap15"
OUT="$JROOT/work/snap15/out.txt"
REV="$(git -C "$REPO" rev-parse HEAD)"
newrepo() {
  mkdir -p "$J/$1"; git -C "$J/$1" init -q
  git -C "$J/$1" config user.email journey@example.invalid
  git -C "$J/$1" config user.name journey
  printf 'The parser reads one file.\n' > "$J/$1/good.md"
}
put() {
  printf 'We leverage a robust parser.\n' > bad.md; cp bad.md bad.txt; cp bad.md skipped.md
  printf '<p>We leverage a robust parser.</p>\n' > bad.html
  printf '# We leverage a robust parser\n' > code.py
  git add bad.md bad.txt bad.html code.py
}
for r in pc pk; do
  newrepo "$r"
  printf 'repos:\n  - repo: %s\n    rev: %s\n    hooks:\n      - id: slopvac\n' "$REPO" "$REV" > "$J/$r/.pre-commit-config.yaml"
done
newrepo lh
printf 'pre-commit:\n  commands:\n    slopvac:\n      glob: "*.{md,rst,txt,html}"\n      run: slopvac lint {staged_files}\n' > "$J/lh/lefthook.yml"
newrepo ac
for r in pc pk lh ac; do git -C "$J/$r" add -A; git -C "$J/$r" commit -q -m init; done
```

## Steps

### S1 — Run pre-commit on staged files {#S1}

- **Do:** stage `bad.md`, `bad.txt`, `bad.html` and `code.py` in `pc`, leave `skipped.md` untracked, and run `pre-commit run` with the `slopvac` hook.

```sh
. "$JLIB"
cd "$JROOT/work/j15/pc"
test "$(command -v slopvac)" = "$SLOPVAC" && echo "hook finds the candidate"
put
sv_run "pre-commit run" "$OUT" pre-commit run
grep -E 'Failed|exit code' "$OUT" | cut -c1-60
grep -o '^[a-z.]*: FAIL' "$OUT" | sort
grep -c 'code\.py\|skipped\.md\|good\.md' "$OUT" || test "$?" -eq 1
grep -E '^[0-9]+ documents' "$OUT" | cut -d' ' -f1-2
```

- **Expect:** `hook finds the candidate` prints. `pre-commit run exit=1` prints, then a `slopvac prose gate` line that ends `Failed` and `- exit code: 1`, the three lines `bad.html: FAIL`, `bad.md: FAIL` and `bad.txt: FAIL`, a count of `0` for the lines that name `code.py`, `skipped.md` or `good.md`, and a summary that starts `3 documents`.
- **Expect (negative):** the hook does not lint `code.py` (its type is not a prose type), `skipped.md` (not staged) or `good.md` (not changed).
- **Trace:** `docs/hooks.md` (pre-commit and prek: the `slopvac` hook runs `slopvac lint <files>` on staged prose files), `.pre-commit-hooks.yaml` (`types_or: [markdown, rst, plain-text, html]`).

### S2 — Block a commit with pre-commit {#S2}

- **Do:** install the hook into `pc` and commit the staged files. Then unstage them, stage a clean file and commit again.

```sh
. "$JLIB"
cd "$JROOT/work/j15/pc"
pre-commit install | tail -1 | cut -c1-40
sv_run "commit bad" "$OUT" git commit -q -m bad
grep -E 'Failed|exit code' "$OUT" | cut -c1-60
git rev-list --count HEAD
git reset -q
printf 'Another clean file.\n' > good2.md
git add good2.md
sv_run "commit clean" "$OUT" git commit -q -m clean
grep -c 'Passed' "$OUT"
git rev-list --count HEAD
```

- **Expect:** `pre-commit installed` prints. `commit bad exit=1` prints, then the `Failed` line and `- exit code: 1`, and `1` for the commit count: the commit is refused. `commit clean exit=0` prints, then `1` for the count of `Passed` lines and `2` for the commit count.
- **Expect (negative):** the refused commit creates no commit: the count stays `1`.
- **Trace:** `docs/hooks.md` (Exit codes: each runner treats a nonzero exit as a failed hook).

### S3 — Block a commit when the check is incomplete {#S3}

- **Do:** in `pc`, stage `binary.md`, a Markdown file whose bytes are not UTF-8, and commit.

```sh
. "$JLIB"
cd "$JROOT/work/j15/pc"
printf '\377\376bad\n' > binary.md
git add binary.md
sv_run "commit incomplete" "$OUT" git commit -q -m incomplete
grep -E 'exit code|error\[' "$OUT" | cut -c1-60
git rev-list --count HEAD
```

- **Expect:** `commit incomplete exit=1` prints, then `- exit code: 2` and a line that starts `error[input-not-utf8]`, then `2` for the commit count: exit 2 of the check blocks the commit.
- **Expect (negative):** the commit count does not rise, and no line says `Passed`.
- **Trace:** `docs/hooks.md` (Exit codes: 2 means the check was incomplete, and an incomplete check blocks the commit), `docs/contract/policies.md` (exit 2 is never a pass).

### S4 — Run the hook with prek {#S4}

- **Do:** in `pk`, stage the same files as S1 and run `prek run`. Install the hook, commit them, then commit a clean file and a non-UTF-8 file.

```sh
. "$JLIB"
cd "$JROOT/work/j15/pk"
put
sv_run "prek run" "$OUT" prek run
grep -E 'Failed|exit code' "$OUT" | cut -c1-60
grep -o '^ *[a-z.]*: FAIL' "$OUT" | sort
grep -c 'code\.py\|skipped\.md\|good\.md' "$OUT" || test "$?" -eq 1
prek install | tail -1 | cut -c1-40
sv_run "commit bad" "$OUT" git commit -q -m bad
git rev-list --count HEAD
git reset -q
printf 'Another clean file.\n' > good2.md
git add good2.md
sv_run "commit clean" "$OUT" git commit -q -m clean
git rev-list --count HEAD
printf '\377\376bad\n' > binary.md
git add binary.md
sv_run "commit incomplete" "$OUT" git commit -q -m incomplete
grep -E 'exit code' "$OUT" | cut -c1-60
git rev-list --count HEAD
```

- **Expect:** `prek run exit=1` prints, then a `Failed` line, `- exit code: 1`, the lines `bad.html: FAIL`, `bad.md: FAIL` and `bad.txt: FAIL` and `0` for the lines that name `code.py`, `skipped.md` or `good.md`. The install prints a line that names the installed hook. `commit bad exit=1` prints, then `1`. `commit clean exit=0` prints, then `2`. `commit incomplete exit=1` prints, then `- exit code: 2` and `2`.
- **Expect (negative):** neither refused commit creates a commit.
- **Trace:** `docs/hooks.md` (prek reads the same file, so `prek run` and `pre-commit run` behave the same).

### S5 — Run the command in lefthook {#S5}

- **Do:** in `lh`, stage `bad.md` and `code.py` and run `lefthook run pre-commit`. Unstage `bad.md`, stage `good.md` after an edit and run it again. Install the hook and commit `bad.md`.

```sh
. "$JLIB"
cd "$JROOT/work/j15/lh"
printf 'We leverage a robust parser.\n' > bad.md
printf '# We leverage a robust parser\n' > code.py
git add bad.md code.py
sv_run "lefthook bad" "$OUT" lefthook run pre-commit
grep -o '^[a-z.]*: FAIL' "$OUT"
grep -c 'code\.py' "$OUT" || test "$?" -eq 1
git rm -q --cached bad.md
printf 'The parser reads one file and one more.\n' > good.md
git add good.md
sv_run "lefthook clean" "$OUT" lefthook run pre-commit
grep -o '^[a-z.]*: PASS' "$OUT"
lefthook install > "$OUT" 2>&1
git add bad.md
sv_run "commit bad" "$OUT" git commit -q -m bad
git rev-list --count HEAD
```

- **Expect:** `lefthook bad exit=1` prints, then `bad.md: FAIL` and `0` for the lines that name `code.py`. `lefthook clean exit=0` prints, then `good.md: PASS`. `commit bad exit=1` prints, then `1`.
- **Expect (negative):** the glob keeps `code.py` out, and the refused commit creates no commit.
- **Trace:** `docs/hooks.md` (lefthook: `glob: "*.{md,rst,txt,html}"`, `run: slopvac lint {staged_files}`).

### S6 — Refuse the removed hook ids {#S6}

- **Do:** check that the hook file defines one id, `slopvac`. Point a pre-commit config at the removed ids `slopvac-strict` and `slopvac-no-vale` and run each.

```sh
. "$JLIB"
cd "$JROOT/work/j15/pc"
grep -c '^- id: ' "$REPO/.pre-commit-hooks.yaml"
grep -c 'slopvac-strict\|slopvac-no-vale' "$REPO/.pre-commit-hooks.yaml" || test "$?" -eq 1
for id in slopvac-strict slopvac-no-vale; do
  printf 'repos:\n  - repo: %s\n    rev: %s\n    hooks:\n      - id: %s\n' "$REPO" "$REV" "$id" > "$JROOT/work/snap15/$id.yaml"
  sv_run "$id" "$OUT" pre-commit run -c "$JROOT/work/snap15/$id.yaml" --all-files
  grep -o "\`$id\` is not present" "$OUT"
done
```

- **Expect:** the first count is `1` and the second is `0`. Each run prints `<id> exit=1` and a line `` `<id>` is not present ``: pre-commit finds no such hook.
- **Expect (negative):** no run lints a file.
- **Trace:** `docs/migrate-2-to-3.md` (6. Removed in 3.0: the hook ids `slopvac-no-vale` and `slopvac-strict`), `docs/hooks.md` (the hook table lists one id).

### S7 — Run the Action on a runner {#S7}

- **Do:** in a workflow on a GitHub-hosted runner, run `uses: slopvac/slopvac@<ref>` with `version: 3.0.0rcN` for the candidate and `paths: .`, on a pull request that adds a Markdown file with findings. Read the job log and the outputs.
- **Expect:** the step `Check the slopvac version` passes and the log of the install shows `slopvac==3.0.0rcN`. The lint step ends with exit 1, the job fails, `passed` is `false`, and the outputs `findings` and `score` match the JSON report. The report files `slopvac.sarif`, `slopvac.rdjsonl` and the Code Climate artifact exist.
- **Expect (negative):** the Action installs no other slopvac than `3.0.0rcN`.
- **Trace:** `action.yml` (inputs `version`, `paths`, `fail-on-findings`; outputs `passed`, `findings`, `score`).
- **Result in this campaign:** `blocked`, triage `environment`: the campaign runs no GitHub workflow. S8 runs the script that the composite Action calls, with the candidate as `binary`.

### S8 — Run the Action's scripts with the candidate {#S8}

- **Do:** in `ac`, add `bad.md`, `notes.txt` and `code.py` in a second commit. Run `scripts/action_v3.py resolve-targets` for the changed files since the first commit, with the environment that `action.yml` sets, and then `lint` with `BINARY` set to `$SLOPVAC`. Run `lint` again with `FAIL_ON_FINDINGS=false`, and once more after adding the non-UTF-8 file `binary.md` to the targets.

```sh
. "$JLIB"
cd "$JROOT/work/j15/ac"
printf 'We leverage a robust parser.\n' > bad.md
printf 'The parser reads one file.\n' > notes.txt
printf '# We leverage a robust parser\n' > code.py
git add -A
git commit -q -m second
BASE="$(git rev-parse HEAD~1)"
export PYTHONDONTWRITEBYTECODE=1 RUNNER_TEMP="$JROOT/tmp" GITHUB_WORKSPACE="$PWD" GITHUB_OUTPUT="$JROOT/work/snap15/gh-out.txt"
: > "$GITHUB_OUTPUT"
"$SLOPVAC" --version
sv_run "resolve" "$OUT" env CHANGED_ONLY=true BASE_SHA="$BASE" python3 "$REPO/scripts/action_v3.py" resolve-targets
cat "$OUT"
PATH_LIST="$RUNNER_TEMP/slopvac-paths"
test -s "$PATH_LIST" && echo "path list written"
LINT="env PATH_LIST=$PATH_LIST BINARY=$SLOPVAC python3 $REPO/scripts/action_v3.py lint"
sv_run "lint" "$OUT" $LINT
grep -E '^(passed|findings|errors|score)=' "$GITHUB_OUTPUT"
ls slopvac.sarif slopvac.rdjsonl slopvac-codeclimate.json
test -s "$RUNNER_TEMP/slopvac-report.json" && echo "json report written"
sv_run "soft" "$OUT" env FAIL_ON_FINDINGS=false PATH_LIST="$PATH_LIST" BINARY="$SLOPVAC" python3 "$REPO/scripts/action_v3.py" lint
printf '\377\376bad\n' > binary.md
printf '%s\0%s\0' bad.md binary.md > "$RUNNER_TEMP/slopvac-paths-bad"
: > "$GITHUB_OUTPUT"
sv_run "incomplete" "$OUT" env FAIL_ON_FINDINGS=false PATH_LIST="$RUNNER_TEMP/slopvac-paths-bad" BINARY="$SLOPVAC" python3 "$REPO/scripts/action_v3.py" lint
grep -E '^passed=' "$GITHUB_OUTPUT"
```

- **Expect:** the version line is `slopvac 3.0.0-rc.N`, with N from `SLOPVAC_RC`. `resolve exit=0` prints a list that holds `bad.md` and `notes.txt`. `path list written` prints. `lint exit=1` prints, then `passed=false`, a `findings=` count above 0, `errors=` above 0 and a `score=` below 70, then the three report files, then `json report written`. `soft exit=0` prints: `fail-on-findings: false` softens exit 1. `incomplete exit=2` prints, then `passed=false`: exit 2 fails whatever `fail-on-findings` says.
- **Expect (negative):** the list does not hold `code.py`, whose suffix is not a prose type. `soft` does not hide the findings: the outputs still count them.
- **Trace:** `action.yml` (`changed-files-only`, `fail-on-findings`: only exit 1 is softened, exit 2 always fails; outputs), `scripts/action_v3.py` (docstrings of `resolve_targets` and `lint`).

### S9 — Run the Trunk and MegaLinter descriptors {#S9}

- **Do:** run `trunk check` with `integrations/trunk/linters/slopvac/plugin.yaml` as a plugin linter, and run MegaLinter with the plugin descriptor `integrations/megalinter/mega-linter-plugin-slopvac/slopvac.megalinter-descriptor.yml`, each on a Markdown file with findings. Read the version that each runs.
- **Expect:** each tool runs the candidate and records its `slopvac --version` (`slopvac 3.0.0-rc.N`). Trunk reports the findings as SARIF, and MegaLinter fails the job on exit 1 or 2.
- **Expect (negative):** neither tool runs a slopvac other than the candidate.
- **Trace:** `docs/ci/megalinter-trunk.md`, `integrations/trunk/linters/slopvac/plugin.yaml` (`known_good_version: 3.0.0`), `integrations/megalinter/mega-linter-plugin-slopvac/slopvac.megalinter-descriptor.yml` (`slopvac==3.0.0` in the image).
- **Result in this campaign:** `blocked`, triage `environment`: Trunk is not installed here, MegaLinter runs in an image that needs a container registry, and both descriptors pin `3.0.0`, not the candidate. S10 replays the command lines of both descriptors with the candidate.

### S10 — Replay the descriptor command lines with the candidate {#S10}

- **Do:** read the command of the Trunk descriptor and the arguments of the MegaLinter descriptor, and run them with `"$SLOPVAC"` on a Markdown file with findings, then on the non-UTF-8 file. Check that the file types of both descriptors match the hook types.

```sh
. "$JLIB"
cd "$JROOT/work/j15/ac"
TRUNK="$REPO/integrations/trunk/linters/slopvac/plugin.yaml"
MEGA="$REPO/integrations/megalinter/mega-linter-plugin-slopvac/slopvac.megalinter-descriptor.yml"
ARGS="$(sed -n 's/^ *run: slopvac lint //p' "$TRUNK" | sed 's|${tmpfile}|trunk.sarif|; s|${target}|bad.md|')"
echo "trunk args: $ARGS"
"$SLOPVAC" --version
sv_run "trunk findings" "$OUT" "$SLOPVAC" lint $ARGS
"$VENV/bin/python" -c '
import json
doc = json.load(open("trunk.sarif"))
print(doc["version"], len(doc["runs"][0]["results"]) > 0)
'
ARGS="$(sed -n 's/^ *run: slopvac lint //p' "$TRUNK" | sed 's|${tmpfile}|trunk.sarif|; s|${target}|binary.md|')"
sv_run "trunk incomplete" "$OUT" "$SLOPVAC" lint $ARGS
sed -n 's/^ *success_codes: //p' "$TRUNK"
sed -n '/cli_sarif_args:/,/examples:/p' "$MEGA" | grep -E '^ +- ' | sed -E 's/^ +- //' | tr -d '"'
printf 'schema_version = 3\n' > slopvac.toml
sv_run "mega findings" "$OUT" "$SLOPVAC" lint --format sarif --out mega.sarif --config slopvac.toml bad.md
sed -n 's/^ *extensions: //p' "$TRUNK"
sed -n '/file_extensions:/,/linters:/p' "$MEGA" | grep -c '^  - "'
grep -o 'known_good_version: [0-9.]*' "$TRUNK" | sort -u
grep -o 'slopvac==[0-9.]*' "$MEGA"
```

- **Expect:** the Trunk arguments are `--format sarif --out trunk.sarif bad.md`, and the version line is `slopvac 3.0.0-rc.N`. `trunk findings exit=1` prints, then `2.1.0 True`: the SARIF file has version 2.1.0 and at least one result. `trunk incomplete exit=2` prints. The descriptor lists `[0, 1]` as its success codes, so exit 1 passes and exit 2 is a tool failure. The MegaLinter SARIF arguments print as `--format`, `sarif`, `--out` and `{{SARIF_OUTPUT_FILE}}` on four lines, and `mega findings exit=1` prints for the same arguments with `--config slopvac.toml`. The Trunk extensions are `[md, markdown, rst, txt, html]` and the MegaLinter list holds 5 extensions. The pins print as `known_good_version: 3.0.0` and `slopvac==3.0.0`, which is not the candidate.
- **Expect (negative):** no run prints a `config-legacy-version` error, and the descriptors name no option that the candidate refuses.
- **Trace:** `docs/ci/megalinter-trunk.md`, `docs/hooks.md` (Exit codes), `integrations/trunk/linters/slopvac/plugin.yaml` (`commands`, `success_codes`), `integrations/megalinter/mega-linter-plugin-slopvac/slopvac.megalinter-descriptor.yml` (`cli_sarif_args`, `cli_config_arg_name`).

### S11 — Run the hook in hk {#S11}

- **Do:** run `hk check` in a repository with the `hk.pkl` of `docs/hooks.md` (`check = "slopvac lint {{files}}"`) and staged files with findings.
- **Expect:** hk runs `slopvac lint` on the staged `.md`, `.rst`, `.txt` and `.html` files, the step fails with the exit code of slopvac, and a non-UTF-8 file gives exit 2 and blocks.
- **Expect (negative):** hk does not lint a `.py` file.
- **Trace:** `docs/hooks.md` (hk).
- **Result in this campaign:** `blocked`, triage `environment`: `hk` and `pkl` are not installed here, and the `amends` line of the config names a package that hk fetches from GitHub, which this campaign does not reach.

## Success criteria

- SC1: S1, S4 and S5 lint exactly the 3 staged prose files (pre-commit, prek) or the 1 staged `.md` file (lefthook) and none of the staged `code.py`, each with exit 1.
- SC2: S2, S4 and S5 refuse 1 commit each for findings (the commit count stays `1`), and S2 and S4 accept 1 clean commit (the count rises to `2`).
- SC3: S3 and S4 refuse the commit of a non-UTF-8 file with `- exit code: 2` (the count stays `2`).
- SC4: S6 finds 0 removed hook ids in the hook file and 2 refusals by pre-commit.
- SC5: S8 runs the Action's scripts with the candidate: `lint` exits 1, `soft` exits 0, `incomplete` exits 2, and the outputs record the candidate version line.
- SC6: S10 runs 4 descriptor command lines with the candidate and sees exit 1 and exit 2 where the descriptors expect them.

## Known gaps

- G1: S7, S9 and S11 cannot run here and are `blocked` with triage `environment` (no workflow run, no Trunk, no container registry, no hk or pkl). A maintainer has not confirmed this gap.
- G2: The shell steps of `action.yml` (refusing the removed inputs `profile`, `vale`, `vale-version` and `rules-dir`, installing uv and slopvac, the version check) and the reviewdog, SARIF and Code Climate upload steps run only on a runner. A maintainer has not confirmed this gap.
- G3: `changed-files-only` for a pull request head (`PR_HEAD_SHA`) fetches the merge commit from `origin`, and `sync` runs `plugins sync`. Both can reach the network, and only the candidate's own offline guard would prevent it, so no step runs them. A maintainer has not confirmed this gap.
- G4: The `.rst` type of the hooks needs `rst2html` on `PATH`, which depends on the host. No step runs it. A maintainer has not confirmed this gap.
- G5: The second-config pattern of `docs/hooks.md` (`args: [--config, slopvac-strict.toml]` with `files`) is not run. A maintainer has not confirmed this gap.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
