---
id: J15
title: Run slopvac in git hooks and CI
version: 7
status: draft
last_reviewed: 2026-12-13
actors: [ci-maintainer]
surfaces: [hooks, action, integrations]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/hooks.md, docs/ci/megalinter-trunk.md, docs/ci/github-action.md, docs/contract/policies.md, action.yml]
---

## Goal

A maintainer runs slopvac on staged files from a git hook and on pull requests from CI. Done means each hook manager and each CI descriptor runs `slopvac lint` on the expected files and passes its exit code through ([hooks](../../hooks.md)), so that a failing or incomplete check blocks the commit.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$SLOPVAC`, `$VENV`, `$SLOPVAC_VERSION` and `$SLOPVAC_SEMVER` from that recipe.
- P2: The hook-manager steps (pre-commit, prek, lefthook, hk) inherit `PATH` and run a bare `slopvac`. The recipe proves that `command -v slopvac` is `"$SLOPVAC"` before any step runs, and S1 checks it again.
- P3: The GitHub Action and the `integrations/` descriptors select their own slopvac. Each of their steps sets the candidate (the Action's `binary` input, or a replay of the descriptor command line with `"$SLOPVAC"`) and records the `slopvac --version` of the binary that runs. A run that cannot make a tool run the candidate records that step with the reason kind `environment`. S7 (the Action on a runner) and S9 (Trunk and MegaLinter) need such tools. S11 (hk) runs when `hk` 2.12.0 and `pkl` 0.33.2 are on `PATH` and GitHub is reachable.
- P4: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh`, and `REPO` holds the absolute path of the checkout under test, whose `HEAD` holds `.pre-commit-hooks.yaml`. The block below builds four throwaway git repositories under `$JROOT/work/j15` and nothing else. `GIT_CONFIG_NOSYSTEM=1` keeps a machine-wide `core.hooksPath` out of them, because pre-commit refuses to install a hook while one is set. `PRE_COMMIT_HOME` and `PREK_HOME` point at scratch directories. `pc` and `pk` name this checkout as the hook repository at its `HEAD` commit (a local clone, no network), `lh` holds the lefthook config of `docs/hooks.md`, and `ac` holds two commits for the Action steps. No hook is installed into `REPO`. The hook managers print text, so the steps read what slopvac linted from a JSON report. `rcfg ID FILE` writes a second pre-commit config that runs hook `ID` with `args: [--json, --out, $RPT]` and `require_serial: true`, so one slopvac process writes the whole report. `docs FILE` prints one line per document of the report (`D path pass|fail`, from `gate.passed`), one line per run-level notice (`M code`) and the document count from `summary.documents`. The commit steps use the documented config and read the result from the exit code and the commit count. `YPY` is the Python of a second scratch virtual environment that holds PyYAML and docutils from PyPI. The steps therefore parse YAML instead of searching it, and S14 has an interpreter that reads reStructuredText (`SLOPVAC_RST_CONVERTER`). `SHIM` holds a `slopvac` that appends its arguments to `ARGV_LOG` and then runs the candidate. `shimmed CMD...` runs `CMD` with `SHIM` first on `PATH`, so a step reads what a hook manager ran from the log and not from an exit code. `argv_is ARGS` fails unless the log holds exactly the one line `argv: ARGS`, and `argv_lines` prints the number of lines.

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
for name in GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_COMMON_DIR GIT_NAMESPACE GIT_CEILING_DIRECTORIES GIT_DISCOVERY_ACROSS_FILESYSTEM GIT_CONFIG GIT_CONFIG_GLOBAL GIT_CONFIG_PARAMETERS GIT_CONFIG_COUNT $(env | sed -n 's/^\(GIT_CONFIG_\(KEY\|VALUE\)_[0-9][0-9]*\)=.*/\1/p'); do unset "$name"; done
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null PRE_COMMIT_HOME="$JROOT/pc-home" PREK_HOME="$JROOT/prek-home"
JR="$(cd "$JROOT" && pwd -P)"
YV="$JROOT/yamlvenv"; YPY="$YV/bin/python"
rm -rf "$YV"
uv venv --no-config --python 3.12 "$YV"
uv pip install --no-config --no-cache --default-index https://pypi.org/simple --only-binary :all: --python "$YPY" pyyaml docutils
SHIM="$JROOT/work/shim15"; ARGV_LOG="$JROOT/work/snap15/argv.log"
rm -rf "$SHIM"; mkdir -p "$SHIM"
printf '#!/bin/sh\nprintf "argv:" >> "$ARGV_LOG"\nfor a in "$@"; do printf " %%s" "$a" >> "$ARGV_LOG"; done\nprintf "\\n" >> "$ARGV_LOG"\nexec "%s" "$@"\n' "$SLOPVAC" > "$SHIM/slopvac"
chmod +x "$SHIM/slopvac"
shimmed() { env PATH="$SHIM:$PATH" ARGV_LOG="$ARGV_LOG" "$@"; }
argv_is() { test "$(cat "$ARGV_LOG")" = "argv: $1"; echo "argv: $1"; }
argv_lines() { if test -e "$ARGV_LOG"; then wc -l < "$ARGV_LOG" | tr -d ' '; else echo 0; fi; }
in_scratch() {
  gd="$(git -C "$1" rev-parse --absolute-git-dir)"
  case "$gd" in "$JR"/*) ;; *) echo "fail: git directory $gd of $1 is outside the scratch directory"; exit 1 ;; esac
}
J="$JROOT/work/j15"; rm -rf "$J"; mkdir -p "$J" "$JROOT/work/snap15"
OUT="$JROOT/work/snap15/out.txt"
RPT="$JROOT/work/snap15/hook.json"
docs() { PYTHONDONTWRITEBYTECODE=1 "$VENV/bin/python" -c '
import json, sys
d = json.load(open(sys.argv[1]))
for x in sorted(d["documents"], key=lambda x: x["path"]):
    print("D", x["path"], "pass" if x["gate"]["passed"] else "fail")
for n in d["notices"]:
    print("M", n["code"])
print("documents", d["summary"]["documents"])
' "$1"; }
REV="$(git -C "$REPO" rev-parse HEAD)"
newrepo() {
  mkdir -p "$J/$1"; git -C "$J/$1" init -q
  in_scratch "$J/$1"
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
rcfg() { printf 'repos:\n  - repo: %s\n    rev: %s\n    hooks:\n      - id: %s\n        require_serial: true\n        args: [--json, --out, %s]\n' "$REPO" "$REV" "$1" "$RPT" > "$2"; }
rcfg slopvac "$JROOT/work/snap15/report.yaml"
newrepo lh
printf 'pre-commit:\n  commands:\n    slopvac:\n      glob: "*.{md,rst,txt,html}"\n      run: slopvac lint {staged_files}\n' > "$J/lh/lefthook.yml"
newrepo ac
for r in pc pk lh ac; do in_scratch "$J/$r"; git -C "$J/$r" add -A; git -C "$J/$r" commit -q -m init; done
```

- P5: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 -- Run pre-commit on staged files {#S1}

- **Do:** stage `bad.md`, `bad.txt`, `bad.html` and `code.py` in `pc`, leave `skipped.md` untracked, and run `pre-commit run` with the report config. Then stage only `code.py` and run the hook again. Stage the four files again for S2.

```sh
. "$JLIB"
cd "$JROOT/work/j15/pc"
in_scratch .
test "$(command -v slopvac)" = "$SLOPVAC"
echo "hook finds the candidate"
put
rm -f "$RPT"
sv_run "pre-commit run" "$OUT" pre-commit run -c "$JROOT/work/snap15/report.yaml"
docs "$RPT"
git reset -q
git add code.py
rm -f "$RPT"
sv_run "code only" "$OUT" pre-commit run -c "$JROOT/work/snap15/report.yaml"
test ! -e "$RPT"
echo "code only ran no lint"
git reset -q
put
```

- **Expect:** `hook finds the candidate` prints. `pre-commit run exit=1` prints, then `D bad.html fail`, `D bad.md fail`, `D bad.txt fail` and `documents 3`. `code only exit=0` prints, then `code only ran no lint`.
- **Expect (negative):** the hook does not lint `code.py` (its type is not a prose type, and it holds a comment with findings), `skipped.md` (not staged) or `good.md` (not changed): no `D` line names them.
- **Trace:** `docs/hooks.md` (pre-commit and prek: the `slopvac` hook runs `slopvac lint <files>` on staged prose files), `.pre-commit-hooks.yaml` (`types_or: [markdown, rst, plain-text, html]`).

### S2 -- Block a commit with pre-commit {#S2}

- **Do:** install the hook of the documented config into `pc` and commit the staged files. Then unstage them, stage a clean file and commit again.

```sh
. "$JLIB"
cd "$JROOT/work/j15/pc"
in_scratch .
sv_run "pre-commit install" "$OUT" pre-commit install
test -x .git/hooks/pre-commit
echo "hook installed"
sv_run "commit bad" "$OUT" git commit -q -m bad
git rev-list --count HEAD
git reset -q
printf 'Another clean file.\n' > good2.md
git add good2.md
sv_run "commit clean" "$OUT" git commit -q -m clean
git rev-list --count HEAD
```

- **Expect:** `pre-commit install exit=0` prints, then `hook installed`. `commit bad exit=1` prints, then `1` for the commit count: the commit is refused. `commit clean exit=0` prints, then `2` for the commit count.
- **Expect (negative):** the refused commit creates no commit: the count stays `1`.
- **Trace:** `docs/hooks.md` (Exit codes: each runner treats a nonzero exit as a failed hook).

### S3 -- Block a commit when the check is incomplete {#S3}

- **Do:** in `pc`, stage `binary.md`, a Markdown file whose bytes are not UTF-8. Run the report config on it, then commit.

```sh
. "$JLIB"
cd "$JROOT/work/j15/pc"
in_scratch .
printf '\377\376bad\n' > binary.md
git add binary.md
rm -f "$RPT"
sv_run "run incomplete" "$OUT" pre-commit run -c "$JROOT/work/snap15/report.yaml" --files binary.md
docs "$RPT"
sv_run "commit incomplete" "$OUT" git commit -q -m incomplete
git rev-list --count HEAD
```

- **Expect:** `run incomplete exit=1` prints, then `M input-not-utf8` and `documents 0`: the check could not read the file. `commit incomplete exit=1` prints, then `2` for the commit count: the incomplete check blocks the commit.
- **Expect (negative):** the commit count does not rise.
- **Trace:** `docs/hooks.md` (Exit codes: 2 means the check was incomplete, and an incomplete check blocks the commit), `docs/contract/policies.md` (exit 2 is never a pass).

### S4 -- Run the hook with prek {#S4}

- **Do:** in `pk`, stage the same files as S1 and run `prek run` with the report config. Install the hook of the documented config, commit the files, then commit a clean file and a non-UTF-8 file.

```sh
. "$JLIB"
cd "$JROOT/work/j15/pk"
in_scratch .
put
rm -f "$RPT"
sv_run "prek run" "$OUT" prek run -c "$JROOT/work/snap15/report.yaml"
docs "$RPT"
sv_run "prek install" "$OUT" prek install
test -x .git/hooks/pre-commit
echo "hook installed"
sv_run "commit bad" "$OUT" git commit -q -m bad
git rev-list --count HEAD
git reset -q
printf 'Another clean file.\n' > good2.md
git add good2.md
sv_run "commit clean" "$OUT" git commit -q -m clean
git rev-list --count HEAD
printf '\377\376bad\n' > binary.md
git add binary.md
rm -f "$RPT"
sv_run "prek incomplete" "$OUT" prek run -c "$JROOT/work/snap15/report.yaml" --files binary.md
docs "$RPT"
sv_run "commit incomplete" "$OUT" git commit -q -m incomplete
git rev-list --count HEAD
```

- **Expect:** `prek run exit=1` prints, then `D bad.html fail`, `D bad.md fail`, `D bad.txt fail` and `documents 3`. `prek install exit=0` prints, then `hook installed`. `commit bad exit=1` prints, then `1`. `commit clean exit=0` prints, then `2`. `prek incomplete exit=1` prints, then `M input-not-utf8` and `documents 0`. `commit incomplete exit=1` prints, then `2`.
- **Expect (negative):** no `D` line names `code.py`, `skipped.md` or `good.md`, and neither refused commit creates a commit.
- **Trace:** `docs/hooks.md` (prek reads the same file, so `prek run` and `pre-commit run` behave the same).

### S5 -- Run the command in lefthook {#S5}

- **Do:** in `lh`, put a recorder named `slopvac` first on the `PATH` of lefthook. It appends its arguments to a log and then runs the candidate. Stage `bad.md` and `code.py` and run `lefthook run pre-commit`. Unstage `bad.md` and run it with only `code.py` staged. Stage `good.md` after an edit and run it again. Install the hook and commit `bad.md`. The log, not the exit code, shows what lefthook ran.

```sh
. "$JLIB"
cd "$JROOT/work/j15/lh"
in_scratch .
rm -f "$ARGV_LOG"
printf 'We leverage a robust parser.\n' > bad.md
printf '# We leverage a robust parser\n' > code.py
git add bad.md code.py
sv_run "lefthook bad" "$OUT" shimmed lefthook run pre-commit
argv_is "lint bad.md"
git rm -q --cached bad.md
: > "$ARGV_LOG"
sv_run "lefthook code only" "$OUT" shimmed lefthook run pre-commit
test "$(argv_lines)" = 0
echo "calls: 0"
printf 'The parser reads one file and one more.\n' > good.md
git add good.md
: > "$ARGV_LOG"
sv_run "lefthook clean" "$OUT" shimmed lefthook run pre-commit
argv_is "lint good.md"
sv_run "lefthook install" "$OUT" lefthook install
test -x .git/hooks/pre-commit
echo "hook installed"
git add bad.md
: > "$ARGV_LOG"
sv_run "commit bad" "$OUT" shimmed git commit -q -m bad
argv_is "lint bad.md good.md"
git rev-list --count HEAD
```

- **Expect:** `lefthook bad exit=1` prints, then `argv: lint bad.md`: lefthook passes only the staged file that the glob keeps. `lefthook code only exit=0` prints, then `calls: 0`: the glob keeps `code.py` out, so lefthook starts no `slopvac`, although the comment in `code.py` has findings. `lefthook clean exit=0` prints, then `argv: lint good.md`. `lefthook install exit=0` and `hook installed` print. `commit bad exit=1` prints, then `argv: lint bad.md good.md` (both staged prose files, one call), then `1`.
- **Expect (negative):** the refused commit creates no commit. The exit code 0 of `lefthook code only` is not taken as proof of a lint. The empty log is the proof that none ran, and the one line of `lefthook clean` is the proof that a clean file did run.
- **Trace:** `docs/hooks.md` (lefthook: `glob: "*.{md,rst,txt,html}"`, `run: slopvac lint {staged_files}`).

### S6 -- Refuse the removed hook ids {#S6}

- **Do:** parse the hook file as YAML and list its ids. Run a report config for the working id `slopvac` as a control. Then point a report config at each removed id, `slopvac-strict` and `slopvac-no-vale`, and run it.

```sh
. "$JLIB"
cd "$JROOT/work/j15/pc"
in_scratch .
"$YPY" -c '
import sys, yaml
ids = [hook["id"] for hook in yaml.safe_load(open(sys.argv[1]))]
print("hook ids", ids)
assert ids == ["slopvac"], ids' "$REPO/.pre-commit-hooks.yaml"
rcfg slopvac "$JROOT/work/snap15/slopvac.yaml"
rm -f "$RPT"
sv_run "slopvac" "$OUT" pre-commit run -c "$JROOT/work/snap15/slopvac.yaml" --files good.md
test -s "$RPT"
docs "$RPT"
for id in slopvac-strict slopvac-no-vale; do
  rcfg "$id" "$JROOT/work/snap15/$id.yaml"
  rm -f "$RPT"
  sv_run "$id" "$OUT" pre-commit run -c "$JROOT/work/snap15/$id.yaml" --all-files
  test "$sv_rc" -ne 0
  test ! -e "$RPT"
  echo "$id ran no lint"
done
```

- **Expect:** `hook ids ['slopvac']` prints: the parsed hook file defines one id. The control `slopvac exit=0` prints, then `D good.md pass` and `documents 1`: the same config shape lints with the working id and writes a report. Each removed id prints `<id> exit=1` and `<id> ran no lint`: pre-commit finds no such hook.
- **Expect (negative):** no run of a removed id lints a file: no report is written. A comment or a quoted id in the hook file cannot raise the count, because the file is parsed, not searched.
- **Trace:** `docs/migrate-2-to-3.md` (6. Removed in 3.0: the hook ids `slopvac-no-vale` and `slopvac-strict`), `docs/hooks.md` (the hook table lists one id).

### S7 -- Run the Action on a runner {#S7}

- **Do:** in a scratch GitHub repository that the run may push to, add a workflow that runs the `slopvac/slopvac` action on a pull request that adds a Markdown file with findings. Pin the action to the full commit SHA of the candidate's tag, with `version: <SLOPVAC_VERSION>`, `paths: .`, `sarif: 'true'`, `codeclimate: 'true'` and `reporter: none`. Wait for the run, then read the job, its log and its artifacts. Reset by deleting the branch after the run.

```sh
. "$JLIB"
: "${J15_SCRATCH_REPO:?owner/name of a scratch repository}"; : "${J15_ACTION_SHA:?full SHA of the candidate tag}"
printf '%s\n' "$J15_ACTION_SHA" | grep -Eq '^[0-9a-f]{40}$' || { echo "not a full 40-digit SHA"; exit 1; }
S7="$JROOT/work/j15/s7"; rm -rf "$S7"; mkdir -p "$S7"; cd "$S7"
CAND=$(gh api "repos/slopvac/slopvac/commits/$J15_ACTION_SHA" --jq .sha); test "$CAND" = "$J15_ACTION_SHA" || { echo "SHA does not resolve to itself"; exit 1; }
printf '%s\n' "$CAND" > candidate.sha; echo "candidate commit $CAND"
gh repo clone "$J15_SCRATCH_REPO" r -- -q; cd r
ACTION_REF="slopvac""/slopvac@$J15_ACTION_SHA"
BR="journey-s7-$(date -u +%Y%m%d%H%M%S)"; git checkout -q -b "$BR" "origin/$(git symbolic-ref --short refs/remotes/origin/HEAD | sed 's|^origin/||')"
mkdir -p .github/workflows; printf 'schema_version = 3\n' > slopvac.toml
cat > .github/workflows/slopvac.yml <<YML
on: pull_request
permissions: { contents: read, security-events: write }
jobs:
  prose:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - id: slop
        uses: $ACTION_REF
        with: { version: "$SLOPVAC_VERSION", paths: ".", sarif: "true", codeclimate: "true", reporter: none }
      - if: always()
        run: |
          echo "OUT passed=\${{ steps.slop.outputs.passed }} findings=\${{ steps.slop.outputs.findings }} score=\${{ steps.slop.outputs.score }}"
          ls slopvac.sarif slopvac.rdjsonl
YML
printf '# Notes\n\nWe leverage a robust, seamless approach.\n' > bad.md
git add -A; git -c user.name=journey -c user.email=journey@example.invalid commit -q -m "journey S7"; git push -q origin "$BR"
PR=$(gh pr create --repo "$J15_SCRATCH_REPO" --head "$BR" --title "journey S7" --body "scratch" | sed 's|.*/||')
sleep 20; RUN=$(gh run list --repo "$J15_SCRATCH_REPO" --branch "$BR" --limit 1 --json databaseId --jq '.[0].databaseId')
rc=0; gh run watch "$RUN" --repo "$J15_SCRATCH_REPO" --exit-status > watch.txt 2> watch.err || rc=$?; echo "run exit=$rc"
gh run view "$RUN" --repo "$J15_SCRATCH_REPO" --json conclusion,jobs > run.json
gh run view "$RUN" --repo "$J15_SCRATCH_REPO" --log > run.log
"$VENV/bin/python" - <<'PY'
import json, re
d = json.load(open("run.json"))
steps = {s["name"]: s["conclusion"] for j in d["jobs"] for s in j["steps"]}
log = open("run.log").read()
print(d["conclusion"], steps.get("Check the slopvac version"), steps.get("Lint"))
print(sorted(set(re.findall(r"slopvac==[0-9a-z.]+", log))))
print(re.findall(r"OUT passed=(\w+) findings=(\d+) score=(\S+)", log)[-1][:2])
PY
gh api "repos/$J15_SCRATCH_REPO/actions/runs/$RUN/artifacts" --jq '[.artifacts[].name]'
gh pr close "$PR" --repo "$J15_SCRATCH_REPO" --delete-branch > /dev/null; cd "$JROOT/work/j15"; rm -rf "$S7"
```

- **Expect:** `run exit=1`: `gh run watch --exit-status` fails because the job fails. The first line is `failure success failure`: the run's conclusion is failure, the step `Check the slopvac version` passed and the step `Lint` failed with exit 1. The second line is `['slopvac==<SLOPVAC_VERSION>']` for the candidate in the log of the install. The third line is `('false', ...)` with a findings count above 0 that equals the `findings` of the JSON report of the same file. The artifact list holds `slopvac-codeclimate`. The `ls` of `slopvac.sarif` and `slopvac.rdjsonl` succeeds in the last step.
- **Expect (negative):** the Action installs no other slopvac than `<SLOPVAC_VERSION>`, and the step ends with the branch and the pull request closed, so a rerun starts from the default branch of the scratch repository.
- **Trace:** `action.yml` (inputs `version`, `paths`, `sarif`, `codeclimate`, `reporter`, `fail-on-findings`; outputs `passed`, `findings`, `score`; artifact `slopvac-codeclimate`).
- **Needs:** `gh` with push and pull-request rights on `J15_SCRATCH_REPO`, and the full SHA `J15_ACTION_SHA` of the candidate's tag. A run without them records the reason kind `environment`: S8 runs the script that the composite Action calls, with the candidate as `binary`, and S15 runs every `run:` step of `action.yml` on this host. What needs the workflow run is each `uses:` step (setup-uv, the SARIF upload and the artifact upload) and the `permissions` of a real job.

### S8 -- Run the Action's scripts with the candidate {#S8}

- **Do:** in `ac`, add `bad.md`, `notes.txt` and `code.py` in a second commit. Run `scripts/action_v3.py resolve-targets` for the changed files since the first commit, with the environment that `action.yml` sets, and then `lint` with `BINARY` set to `$SLOPVAC`. Run `lint` again with `FAIL_ON_FINDINGS=false`, and once more after adding the non-UTF-8 file `binary.md` to the targets. The block first clears every variable that `scripts/action_v3.py` reads and pins every report path (`REPORT_JSON`, `SARIF_FILE`, `RDJSONL_FILE`, `CODECLIMATE_FILE`) into the scratch repository or `$RUNNER_TEMP`, because the script lets `REPORT_JSON` leave the workspace. The step reads the targets from the NUL-separated path list and the results from the `GITHUB_OUTPUT` file.

```sh
. "$JLIB"
cd "$JROOT/work/j15/ac"
in_scratch .
printf 'We leverage a robust parser.\n' > bad.md
printf 'The parser reads one file.\n' > notes.txt
printf '# We leverage a robust parser\n' > code.py
git add -A
git commit -q -m second
BASE="$(git rev-parse HEAD~1)"
unset CONFIG MIN_SCORE MAX_PER_100 LOCKFILE RDJSONL REVIEWDOG REPORTER EVENT_NAME GITHUB_EVENT_NAME GITHUB_ACTIONS HEAD_REPO BASE_REPO ACTOR PR_HEAD_SHA GITHUB_SHA INPUT_PATHS SARIF CODECLIMATE CHANGED_ONLY BASE_SHA FAIL_ON_FINDINGS PATH_LIST BINARY VERSION UV_TOOL_BIN_DIR SLOPVAC_STDERR_RELAYED GIT_NO_LAZY_FETCH
export PYTHONDONTWRITEBYTECODE=1 RUNNER_TEMP="$JROOT/tmp" GITHUB_WORKSPACE="$PWD" GITHUB_OUTPUT="$JROOT/work/snap15/gh-out.txt"
export REPORT_JSON="$RUNNER_TEMP/slopvac-report.json" RDJSONL_FILE=slopvac.rdjsonl SARIF_FILE=slopvac.sarif CODECLIMATE_FILE=slopvac-codeclimate.json
PATH_LIST="$RUNNER_TEMP/slopvac-paths"
reset() { : > "$GITHUB_OUTPUT"; rm -f slopvac.sarif slopvac.rdjsonl slopvac-codeclimate.json "$RUNNER_TEMP/slopvac-report.json" "$PATH_LIST"; }
paths() { tr '\0' '\n' < "$PATH_LIST" > "$JROOT/work/snap15/paths.txt"; LC_ALL=C sort < "$JROOT/work/snap15/paths.txt"; }
"$SLOPVAC" --version
reset
sv_run "resolve" "$OUT" env CHANGED_ONLY=true BASE_SHA="$BASE" python3 "$REPO/scripts/action_v3.py" resolve-targets
paths
grep -c "^list=$PATH_LIST\$" "$GITHUB_OUTPUT"
cp "$PATH_LIST" "$RUNNER_TEMP/slopvac-paths-good"
: > "$GITHUB_OUTPUT"
sv_run "lint" "$OUT" env PATH_LIST="$RUNNER_TEMP/slopvac-paths-good" BINARY="$SLOPVAC" python3 "$REPO/scripts/action_v3.py" lint
sort "$GITHUB_OUTPUT"
ls slopvac.sarif slopvac.rdjsonl slopvac-codeclimate.json
test -s "$RUNNER_TEMP/slopvac-report.json"
echo "json report written"
"$VENV/bin/python" -c '
import json, sys
out_file, report, sarif, rdjsonl, climate = sys.argv[1:]
out = dict(line.rstrip("\n").split("=", 1) for line in open(out_file) if "=" in line)
data = json.load(open(report))
for key in ("findings", "errors", "warnings", "suggestions", "score"):
    assert out[key] == str(data["summary"][key]).lower(), (key, out[key], data["summary"][key])
for name, key in (("documents", "documents"), ("words", "words"), ("per-100-words", "per_100_words")):
    assert out.get(name) == str(data["summary"][key]).lower(), (name, out.get(name), data["summary"][key])
assert float(out["score"]) < 85, out["score"]
paths = sorted(doc["path"] for doc in data["documents"])
assert paths == ["bad.md", "notes.txt"], paths
doc = json.load(open(sarif))
assert doc["version"] == "2.1.0" and doc["runs"][0]["results"], "no SARIF result"
assert [json.loads(line) for line in open(rdjsonl) if line.strip()], "no rdjsonl line"
assert json.load(open(climate)), "no Code Climate entry"
print("outputs match the JSON summary; the report lists", " ".join(paths))
' "$GITHUB_OUTPUT" "$RUNNER_TEMP/slopvac-report.json" slopvac.sarif slopvac.rdjsonl slopvac-codeclimate.json
reset
sv_run "soft" "$OUT" env FAIL_ON_FINDINGS=false PATH_LIST="$RUNNER_TEMP/slopvac-paths-good" BINARY="$SLOPVAC" python3 "$REPO/scripts/action_v3.py" lint
grep -q '^passed=false$' "$GITHUB_OUTPUT"
test "$(sed -n 's/^findings=//p' "$GITHUB_OUTPUT")" -gt 0
echo "soft run still counts the findings"
ls slopvac.sarif slopvac.rdjsonl slopvac-codeclimate.json
test -s "$RUNNER_TEMP/slopvac-report.json"
echo "soft run wrote fresh reports"
printf '\377\376bad\n' > binary.md
printf '%s\0%s\0' bad.md binary.md > "$RUNNER_TEMP/slopvac-paths-bad"
reset
sv_run "incomplete" "$OUT" env FAIL_ON_FINDINGS=false PATH_LIST="$RUNNER_TEMP/slopvac-paths-bad" BINARY="$SLOPVAC" python3 "$REPO/scripts/action_v3.py" lint
grep -q '^passed=false$' "$GITHUB_OUTPUT"
echo "incomplete run is not a pass"
```

- **Expect:** the version line is `slopvac $SLOPVAC_SEMVER`. `resolve exit=0` prints, then the path list `bad.md` and `notes.txt`, then `1` for the `list=` output that names it. `lint exit=1` prints. Then the sorted outputs print: `codeclimate-file=`, `documents=2`, `errors=` above 0, `findings=` above 0, `json-file=` the path of the JSON report, `passed=false`, `per-100-words=` above 0, `rdjsonl-file=`, `sarif-file=`, `score=` below 85, `suggestions=`, `warnings=` and `words=10`. The score is the mean of the document scores, and `notes.txt` has no finding. Each report path is inside the scratch repository or `$RUNNER_TEMP`. Then the three report files and `json report written` print, then `outputs match the JSON summary; the report lists bad.md notes.txt`. Each count, `per-100-words` and the score in `GITHUB_OUTPUT` equals the value in the parsed JSON report, and the report lists exactly the two prose files (`bad.md` holds the findings). The SARIF, rdjsonl and Code Climate files hold at least one result. `soft exit=0` prints: `fail-on-findings: false` softens exit 1. Then `soft run still counts the findings`, the three report files and `soft run wrote fresh reports` print. `incomplete exit=2` prints, then `incomplete run is not a pass`: exit 2 fails whatever `fail-on-findings` says.
- **Expect (negative):** the list does not hold `code.py`, whose suffix is not a prose type. `soft` does not hide the findings: the outputs still count them.
- **Trace:** `action.yml` (`changed-files-only`, `fail-on-findings`: only exit 1 is softened, exit 2 always fails; outputs `passed`, `findings`, `errors`, `warnings`, `suggestions`, `score`, `json`, `sarif`, `rdjsonl`, `codeclimate`), `scripts/action_v3.py` (docstrings of `resolve_targets` and `_lint`).

### S9 -- Run the Trunk and MegaLinter descriptors {#S9}

- **Do:** copy both descriptors into a scratch directory and rewrite the pin of each copy to the candidate (`known_good_version` and `slopvac==`, in the PyPI spelling `$SLOPVAC_VERSION`). The shipped files pin `3.0.0`, and neither has an input for the candidate, so only a copy can run it. Run `trunk check` with the copied Trunk definition, and MegaLinter with the copied plugin descriptor loaded through `PLUGINS`, each on `bad.md` (findings) and `binary.md` (not UTF-8). Reset by deleting the scratch directory first and last.

```sh
. "$JLIB"
command -v trunk > /dev/null; command -v docker > /dev/null
S9="$JROOT/work/j15/s9"; rm -rf "$S9"; mkdir -p "$S9/trunk/linters/slopvac" "$S9/mega/mega-linter-plugin-slopvac" "$S9/w"; cd "$S9"
sed "s/known_good_version: 3.0.0/known_good_version: $SLOPVAC_VERSION/" "$REPO/integrations/trunk/linters/slopvac/plugin.yaml" > trunk/linters/slopvac/plugin.yaml
sed "s/slopvac==3.0.0/slopvac==$SLOPVAC_VERSION/" "$REPO/integrations/megalinter/mega-linter-plugin-slopvac/slopvac.megalinter-descriptor.yml" > mega/mega-linter-plugin-slopvac/slopvac.megalinter-descriptor.yml
grep -c "$SLOPVAC_VERSION" trunk/linters/slopvac/plugin.yaml mega/mega-linter-plugin-slopvac/slopvac.megalinter-descriptor.yml
cd w; git init -q; printf 'schema_version = 3\n' > slopvac.toml
printf '# Notes\n\nWe leverage a robust, seamless approach.\n' > bad.md; printf '# Notes\n\n\377\376 not UTF-8\n' > binary.md
mkdir -p .trunk; printf 'version: 0.1\ncli: { version: 1.22.0 }\nlint:\n  definitions:\n    - import: ../trunk/linters/slopvac/plugin.yaml\n' > .trunk/trunk.yaml
rc=0; trunk check --no-fix --filter=slopvac --output=json bad.md > t-bad.json 2> t-bad.err || rc=$?; echo "trunk bad exit=$rc"
rc=0; trunk check --no-fix --filter=slopvac --output=json binary.md > t-bin.json 2> t-bin.err || rc=$?; echo "trunk binary exit=$rc"
for f in bad binary; do
  rc=0; docker run --rm -v "$S9:/tmp/lint" -e DEFAULT_WORKSPACE=/tmp/lint/w -e PLUGINS=file:///tmp/lint/mega/mega-linter-plugin-slopvac/slopvac.megalinter-descriptor.yml -e ENABLE_LINTERS=PROSE_SLOPVAC -e SARIF_REPORTER=true -e FILTER_REGEX_INCLUDE="$f\\.md" oxsecurity/megalinter-ci_light:v8 > m-$f.log 2> m-$f.err || rc=$?; echo "mega $f exit=$rc"
done
"$VENV/bin/python" - <<'PY'
import json, re
t = json.load(open("t-bad.json"))
print(sorted({i.get("code", "") for i in t.get("issues", [])})[:3], len(t.get("issues", [])) > 0)
for f in ("bad", "binary"):
    log = open(f"m-{f}.log").read()
    print(f, re.findall(r"slopvac [0-9][0-9a-z.\-]*", log)[:1], "PROSE_SLOPVAC" in log)
PY
cd "$JROOT/work/j15"; rm -rf "$S9"
```

- **Expect:** each of the two `grep -c` lines ends with a count of 1 or more. `trunk bad exit=1` and a non-empty list of issues. `trunk binary` exits non-zero and lists no finding for the file: Trunk reports a tool failure, because exit 2 is outside `success_codes`. `mega bad` and `mega binary` each exit non-zero: MegaLinter fails the job on exit 1 or 2. The last lines show `slopvac $SLOPVAC_SEMVER` in the log of each MegaLinter run and the linter name `PROSE_SLOPVAC`.
- **Expect (negative):** neither tool runs a slopvac other than the candidate: the pins of both copies name `$SLOPVAC_VERSION`, and no log shows an installed version other than `$SLOPVAC_VERSION`.
- **Trace:** `docs/ci/megalinter-trunk.md`, `integrations/trunk/linters/slopvac/plugin.yaml` (`known_good_version: 3.0.0`), `integrations/megalinter/mega-linter-plugin-slopvac/slopvac.megalinter-descriptor.yml` (`slopvac==3.0.0` in the image; the `PLUGINS` rules for the directory and file name). The `trunk` import form, the `oxsecurity/megalinter-ci_light:v8` image and the `file://` `PLUGINS` value are assumptions about those tools. A run that they refuse is recorded as `environment`, and S10 replays the command lines of both descriptors with the candidate.
- **Needs:** Trunk, Docker with a registry, and the network for both tools to install the candidate wheel from PyPI. A run without them records the reason kind `environment`.

### S10 -- Replay the descriptor command lines with the candidate {#S10}

- **Do:** parse the Trunk descriptor and the MegaLinter descriptor as YAML. Read the Trunk command and the MegaLinter command parts (`cli_lint_extra_args`, `cli_sarif_args`, `cli_config_arg_name` and `config_file_name`) from the parsed data. Run both with `"$SLOPVAC"` on a Markdown file with findings and then on the non-UTF-8 file. This step replays command lines. It does not stand in for S9: neither tool runs, and both descriptors pin `3.0.0`. Check that the file types and pins of both descriptors read as the docs say.

```sh
. "$JLIB"
cd "$JROOT/work/j15/ac"
in_scratch .
SN="$JROOT/work/snap15"
TRUNK="$REPO/integrations/trunk/linters/slopvac/plugin.yaml"
MEGA="$REPO/integrations/megalinter/mega-linter-plugin-slopvac/slopvac.megalinter-descriptor.yml"
ydesc() { "$YPY" -c '
import json, re, sys, yaml
trunk = yaml.safe_load(open(sys.argv[1]))
mega = yaml.safe_load(open(sys.argv[2]))
definition = trunk["lint"]["definitions"][0]
command = definition["commands"][0]
linter = mega["linters"][0]
run = command["run"]
assert run.startswith("slopvac lint "), run
values = {
    "trunk-run": run[len("slopvac lint "):],
    "trunk-ok": json.dumps(command["success_codes"]),
    "trunk-ext": json.dumps(trunk["lint"]["files"][0]["extensions"]),
    "trunk-pin": "known_good_version: " + definition["known_good_version"],
    "mega-extra": " ".join(linter["cli_lint_extra_args"]),
    "mega-sarif": " ".join(linter["cli_sarif_args"]),
    "mega-cfg": linter["cli_config_arg_name"],
    "mega-cfgfile": linter["config_file_name"],
    "mega-ext": str(len(mega["file_extensions"])),
    "mega-pin": " ".join(re.findall(r"slopvac==[0-9.]+", " ".join(linter["install"]["dockerfile"]))),
}
print(values[sys.argv[3]])' "$TRUNK" "$MEGA" "$1"; }
ydesc trunk-run > "$SN/trunk-run.txt"
test "$(wc -l < "$SN/trunk-run.txt" | tr -d ' ')" = 1
ydesc trunk-ok
MEXTRA="$(ydesc mega-extra)"
MSARIF="$(ydesc mega-sarif)"
MCFG="$(ydesc mega-cfg)"
MCFGFILE="$(ydesc mega-cfgfile)"
printf 'schema_version = 3\n' > "$MCFGFILE"
echo "mega: $MEXTRA $MSARIF $MCFG $MCFGFILE"
"$SLOPVAC" --version
sarif_ok() { "$VENV/bin/python" -c 'import json, sys
d = json.load(open(sys.argv[1]))
assert d["version"] == "2.1.0" and d["runs"][0]["results"], "no SARIF result"
print(d["version"], len(d["runs"][0]["results"]) > 0)' "$1"; }
for target in bad.md binary.md; do
  TARGS="$(sed "s|\${tmpfile}|trunk-$target.sarif|; s|\${target}|$target|" "$SN/trunk-run.txt")"
  echo "trunk args: $TARGS"
  sv_run "trunk $target" "$OUT" "$SLOPVAC" lint $TARGS
  if test "$target" = bad.md; then test "$sv_rc" -eq 1; sarif_ok "trunk-$target.sarif"; else test "$sv_rc" -eq 2; fi
  MARGS="$(printf '%s' "$MSARIF" | sed "s|{{SARIF_OUTPUT_FILE}}|mega-$target.sarif|")"
  sv_run "mega $target" "$OUT" "$SLOPVAC" $MEXTRA $MARGS $MCFG "$MCFGFILE" "$target"
  if test "$target" = bad.md; then test "$sv_rc" -eq 1; sarif_ok "mega-$target.sarif"; else test "$sv_rc" -eq 2; fi
done
ydesc trunk-ext
ydesc mega-ext
ydesc trunk-pin
ydesc mega-pin
```

- **Expect:** the `success_codes` line prints `[0, 1]`. The MegaLinter line prints `mega: lint --format sarif --out {{SARIF_OUTPUT_FILE}} --config slopvac.toml`, and the version line is `slopvac $SLOPVAC_SEMVER`. For each target the Trunk arguments print as `--format sarif --out trunk-<target>.sarif <target>`. `trunk bad.md exit=1` and `mega bad.md exit=1` each print `2.1.0 True`: the SARIF file has version 2.1.0 and at least one result. `trunk binary.md exit=2` and `mega binary.md exit=2` print: the incomplete input is exit 2, which Trunk lists outside its success codes and MegaLinter treats as a failure. The Trunk extensions are `["md", "markdown", "rst", "txt", "html"]` and the MegaLinter list holds `5` extensions. The pins print as `known_good_version: 3.0.0` and `slopvac==3.0.0`, which is not the candidate.
- **Expect (negative):** no run prints a `config-legacy-version` error, and the descriptors name no option that the candidate refuses.
- **Trace:** `docs/ci/megalinter-trunk.md`, `docs/hooks.md` (Exit codes), `integrations/trunk/linters/slopvac/plugin.yaml` (`commands`, `success_codes`), `integrations/megalinter/mega-linter-plugin-slopvac/slopvac.megalinter-descriptor.yml` (`cli_sarif_args`, `cli_config_arg_name`).

### S11 -- Run the hook in hk {#S11}

- **Do:** in a repository `hk` with the `hk.pkl` of `docs/hooks.md` (`amends` the package `hk@2.12.0`, `check = "slopvac lint {{files}}"`), with hk 2.12.0 and pkl 0.33.2 on `PATH`, stage `bad.md` and `code.py` and run `hk check`. The recorder of P4 logs the arguments of every `slopvac` call. Remove `bad.md` and run it with only `code.py` staged. Stage an edit of `good.md` and run it again. Then stage a file that is not UTF-8.

```sh
. "$JLIB"
cd "$JROOT/work/j15"
hk --version
pkl --version
newrepo hk
printf 'amends "package://github.com/jdx/hk/releases/download/v2.12.0/hk@2.12.0#/Config.pkl"\n\nsteps {\n  ["slopvac"] {\n    glob = List("*.md", "*.rst", "*.txt", "*.html")\n    check = "slopvac lint {{files}}"\n  }\n}\n' > hk/hk.pkl
cd hk
in_scratch .
git add -A
git commit -q -m init
printf 'We leverage a robust parser.\n' > bad.md
printf '# We leverage a robust parser\n' > code.py
git add bad.md code.py
rm -f "$ARGV_LOG"
sv_run "hk bad" "$OUT" shimmed hk check
argv_is "lint bad.md"
git rm -q -f bad.md
: > "$ARGV_LOG"
sv_run "hk code only" "$OUT" shimmed hk check
test "$(argv_lines)" = 0
echo "calls: 0"
printf 'The parser reads one file and one more.\n' > good.md
git add good.md
: > "$ARGV_LOG"
sv_run "hk clean" "$OUT" shimmed hk check
argv_is "lint good.md"
git checkout -q HEAD -- good.md
printf '\377\376not utf-8\n' > bad-bytes.md
git add bad-bytes.md
: > "$ARGV_LOG"
sv_run "hk incomplete" "$OUT" shimmed hk check
argv_is "lint bad-bytes.md"
grep -q 'input-not-utf8' "$OUT"
echo "notice: input-not-utf8"
git rev-list --count HEAD
```

- **Expect:** `hk --version` and `pkl --version` print `hk 2.12.0` and a `Pkl 0.33.2` line. `hk bad exit=1` prints, then `argv: lint bad.md`: hk passes the staged prose file and not `code.py`. `hk code only exit=0` prints, then `calls: 0`: the glob keeps `code.py` out, so hk starts no `slopvac`. `hk clean exit=0` prints, then `argv: lint good.md`. `hk incomplete exit=2` prints, then `argv: lint bad-bytes.md`, then `notice: input-not-utf8`, then `1` for the one commit: hk gives the exit code 2 of slopvac.
- **Expect (negative):** the exit code 0 of `hk code only` is not taken as a lint: the empty log is the proof. `hk check` makes no commit.
- **Trace:** `docs/hooks.md` (hk), `docs/design/0003-release-validation.md#inventory`.
- **Needs:** `hk`, `pkl` and access to GitHub for the `amends` package. A run without them records the reason kind `environment`.

### S12 -- Pass a pull request that changes no prose file {#S12}

- **Do:** in `ac`, commit only a code file. Resolve the changed files since the second commit, and run `lint` on the empty list.

```sh
. "$JLIB"
cd "$JROOT/work/j15/ac"
in_scratch .
printf '# The parser reads one file.\n' > code2.py
git add code2.py
git commit -q -m third
reset
SENT="$JROOT/work/snap15/sentinel"; SENT_LOG="$JROOT/work/snap15/sentinel.log"
printf '#!/bin/sh\nprintf "called: %%s\\n" "$*" >> "%s"\nexit 99\n' "$SENT_LOG" > "$SENT"
chmod +x "$SENT"
rm -f "$SENT_LOG"
sv_run "resolve none" "$OUT" env CHANGED_ONLY=true BASE_SHA="$(git rev-parse HEAD~1)" python3 "$REPO/scripts/action_v3.py" resolve-targets
test -e "$PATH_LIST"
test ! -s "$PATH_LIST"
echo "empty path list"
: > "$GITHUB_OUTPUT"
sv_run "lint none" "$OUT" env PATH_LIST="$PATH_LIST" BINARY="$SENT" python3 "$REPO/scripts/action_v3.py" lint
sort "$GITHUB_OUTPUT"
for f in slopvac.sarif slopvac.rdjsonl slopvac-codeclimate.json "$RUNNER_TEMP/slopvac-report.json"; do test ! -e "$f"; done
echo "no report written"
test ! -e "$SENT_LOG"
echo "binary not called"
printf '%s\0' bad.md > "$RUNNER_TEMP/slopvac-paths-one"
: > "$GITHUB_OUTPUT"
sv_run "lint control" "$OUT" env PATH_LIST="$RUNNER_TEMP/slopvac-paths-one" BINARY="$SENT" python3 "$REPO/scripts/action_v3.py" lint
test -s "$SENT_LOG"
echo "control called the binary $(wc -l < "$SENT_LOG" | tr -d ' ') times"
```

- **Expect:** `resolve none exit=0` prints, then `empty path list`. `lint none exit=0` prints, then the outputs of an empty run: `documents=0`, `errors=0`, `findings=0`, `passed=true`, `per-100-words=0`, `score=100`, `suggestions=0`, `warnings=0` and `words=0`, with no report file output. Then `no report written` and `binary not called`: the recording stand-in for `BINARY` found no call. `lint control exit=2` prints, then `control called the binary 5 times`: with one target the same stand-in is called once for `--version` and once per report (JSON, rdjsonl, SARIF and Code Climate), and its exit 99 ends the step incomplete. The count proves the stand-in records a call when a lint starts.
- **Expect (negative):** the empty run renders no report and starts no lint: the stand-in for `BINARY` records no process, which a missing report file alone does not show.
- **Trace:** `action.yml` (output `passed`: a run with no targets reports `"true"` without rendering reports), `scripts/action_v3.py` (`_lint`: no target paths), PR #1844 (the empty-run values).

### S13 -- Resolve the changed files of a pull request head {#S13}

- **Do:** in `ac`, make the base diverge from the head: a branch `side` that starts at the first commit and edits `good.md`, a file that the head branch leaves alone. Resolve the changed files as a `pull_request_target` event whose head is the checked-out commit and whose base is the tip of `side`. Then resolve them for a head commit that the checkout does not contain.

```sh
. "$JLIB"
cd "$JROOT/work/j15/ac"
in_scratch .
MAIN="$(git rev-parse --abbrev-ref HEAD)"
git switch -q -c side "$(git rev-list --max-parents=0 HEAD)"
printf 'The parser reads one file and one more.\n' > good.md
git commit -q -a -m side
SIDE="$(git rev-parse HEAD)"
git switch -q "$MAIN"
git diff --name-only "$SIDE" HEAD -- '*.md' | LC_ALL=C sort
reset
sv_run "pr target" "$OUT" env CHANGED_ONLY=true GITHUB_EVENT_NAME=pull_request_target PR_HEAD_SHA="$(git rev-parse HEAD)" BASE_SHA="$SIDE" python3 "$REPO/scripts/action_v3.py" resolve-targets
paths
reset
sv_run "head missing" "$OUT" env CHANGED_ONLY=true GITHUB_EVENT_NAME=pull_request_target PR_HEAD_SHA=0123456789abcdef0123456789abcdef01234567 BASE_SHA="$BASE" python3 "$REPO/scripts/action_v3.py" resolve-targets
test ! -e "$PATH_LIST"
grep -c '^list=' "$GITHUB_OUTPUT" || test "$?" -eq 1
```

- **Expect:** the two-dot comparison of the base with the head prints `bad.md` and `good.md`: `good.md` differs between the two tips although the head never touched it. `pr target exit=0` prints, then `bad.md` and `notes.txt`, and no `good.md`. The comparison runs from the merge base of the two tips, so a change that only the base branch made is not a change of the pull request. `head missing exit=1` prints, then `0` for the `list=` output: no path list is written.
- **Expect (negative):** the `pr target` run does not list `good.md`. The refused run writes no path list, so no later `lint` step can run on a smaller set of files. Neither run fetches from a remote: `ac` has none.
- **Trace:** `action.yml` (`changed-files-only`: under `pull_request_target` a base-only checkout fails), `docs/ci/github-action.md` (Pull requests from forks), `scripts/action_v3.py` (`_diff_range`: a checkout must contain the pull request head; under `pull_request_target` the comparison uses the base SHA).

### S14 -- Lint a reStructuredText file with the second config {#S14}

- **Do:** point `SLOPVAC_RST_CONVERTER` at the Python of `YV`, which holds docutils 0.21 or later, because the `.rst` reader needs such an interpreter. In a new repository `rs`, use the hook with the `files` and `args` of the second-config pattern of `docs/hooks.md`: `files: ^docs/reference/` and `args: [--config, slopvac-strict.toml]`. The config `slopvac-strict.toml` holds `profile = "strict"` and `styles = ["core:legacy-strict"]`. Stage a `.rst` file with findings under `docs/reference` and a copy of it under `docs/other`. The recorder of P4 logs the arguments of every `slopvac` call. Run `pre-commit run`, then stage only a Python file under `docs/reference`, then a clean `.rst` file. Install the hook and commit the bad file, then the clean one.

```sh
. "$JLIB"
cd "$JROOT/work/j15"
"$YPY" -c 'import docutils; assert tuple(map(int, docutils.__version__.split(".")[:2])) >= (0, 21)'
export SLOPVAC_RST_CONVERTER="$YPY"
echo "docutils found"
newrepo rs
mkdir -p rs/docs/reference rs/docs/other
printf 'schema_version = 3\nprofile = "strict"\nstyles = ["core:legacy-strict"]\n' > rs/slopvac-strict.toml
printf 'repos:\n  - repo: %s\n    rev: %s\n    hooks:\n      - id: slopvac\n        files: ^docs/reference/\n        args: [--config, slopvac-strict.toml]\n' "$REPO" "$REV" > rs/.pre-commit-config.yaml
cd rs
in_scratch .
git add -A
git commit -q -m init
printf 'We leverage a robust parser.\n' > docs/reference/bad.rst
cp docs/reference/bad.rst docs/other/bad.rst
git add docs
rm -f "$ARGV_LOG"
sv_run "rst" "$OUT" shimmed pre-commit run
argv_is "lint --config slopvac-strict.toml docs/reference/bad.rst"
git rm -q -f --cached docs/reference/bad.rst docs/other/bad.rst
printf '# We leverage a robust parser\n' > docs/reference/code.py
git add docs/reference/code.py
: > "$ARGV_LOG"
sv_run "code only" "$OUT" shimmed pre-commit run
test "$(argv_lines)" = 0
echo "calls: 0"
git rm -q -f --cached docs/reference/code.py
printf 'The parser reads one file.\n' > docs/reference/good.rst
git add docs/reference/good.rst
: > "$ARGV_LOG"
sv_run "clean" "$OUT" shimmed pre-commit run
argv_is "lint --config slopvac-strict.toml docs/reference/good.rst"
sv_run "install" "$OUT" pre-commit install
git rm -q -f --cached docs/reference/good.rst
git add -f docs/reference/bad.rst
sv_run "commit bad" "$OUT" git commit -q -m bad
git rev-list --count HEAD
git rm -q -f --cached docs/reference/bad.rst
git add docs/reference/good.rst
sv_run "commit clean" "$OUT" git commit -q -m clean
git rev-list --count HEAD
```

- **Expect:** `docutils found` prints. `rst exit=1` prints, then `argv: lint --config slopvac-strict.toml docs/reference/bad.rst`: the `files` pattern keeps `docs/other/bad.rst` out and the hook passes the second config on. `code only exit=0` prints, then `calls: 0`. `clean exit=0` prints, then `argv: lint --config slopvac-strict.toml docs/reference/good.rst`. `install exit=0` prints. `commit bad exit=1` prints, then `1`. `commit clean exit=0` prints, then `2`.
- **Expect (negative):** the exit code 0 of `code only` is not taken as a lint: the empty log is the proof that none ran. The refused commit adds no commit.
- **Trace:** `docs/hooks.md` (pre-commit and prek: the `files` and `args` of the second config), `.pre-commit-hooks.yaml` (`types_or` holds `rst`).

### S15 -- Run the composite steps of the Action on this host {#S15}

- **Do:** run the `run:` steps of `action.yml` in order with `lib/actrun.py`. It reads the file with PyYAML, evaluates each `if:` and each `${{ }}` expression, and runs each shell step with bash. It never runs a step with `uses:` (setup-uv, reviewdog, upload-sarif, upload-artifact): such a step prints `needs runner`. The runs use a repository `am` with `docs/bad.md` (findings, two of them from rules that `lenient.toml` keeps on), `docs/good.md` and a `lenient.toml` that turns the `slop-lexicon` rule off. The helper `act` prints the exit code and one token per step. The token is `r<N>` for a step that ran with exit N and `-` for a step that its `if:` skipped. It is `af` for one skipped after a failure and `U` for one that needs a runner. Cover the defaults, `paths`, `config`, `reporter`, the report switches, the file names and the seven removed inputs. Replace the binary with the recording stand-in of P4 to read the arguments that `config`, `min-score`, `max-per-100-words` and `paths` give the CLI. Then run the plugin sync with and without a lockfile, an ordinary `pull_request` with a local merge ref, the omitted `version` and an explicit `version`.

```sh
. "$JLIB"
cd "$JROOT/work/j15"
AM="$JROOT/work/j15/am"; rm -rf "$AM"; mkdir -p "$AM/docs"; cd "$AM"
git init -q; git config user.email journey@example.invalid; git config user.name journey
in_scratch .
printf 'We leverage a robust parser.\nIt brings synergy.\n' > docs/bad.md
printf 'The parser reads one file.\n' > docs/good.md
printf 'schema_version = 3\n\n[rules]\n"core:prose-inflation.slop-lexicon" = "off"\n' > lenient.toml
git add -A; git commit -q -m init
export RUNNER_TEMP="$JROOT/tmp" GITHUB_WORKSPACE="$AM"
AR="$REPO/docs/journeys/lib/actrun.py"
ACT_OUT="$JROOT/work/snap15/act.txt"
steps() { grep '^step ' "$ACT_OUT" | sed -E 's/^step ([0-9]+) [^:]*: (ran exit=([0-9]+)|skipped \(if\)|skipped \(after failure\)|needs runner.*)$/\1:\2/; s/ran exit=/r/; s/skipped \(if\)/-/; s/skipped \(after failure\)/af/; s/needs runner.*/U/' | tr '\n' ' '; echo; }
outs() { grep '^outputs: ' "$ACT_OUT" | tr ' ' '\n' | grep -E '^(passed|findings)=' | tr '\n' ' '; echo; }
files() { for f in slopvac.sarif slopvac.rdjsonl slopvac-codeclimate.json custom.rdjsonl custom.sarif; do if test -e "$f"; then printf '%s ' "$f"; fi; done; echo; }
act() {
  label=$1; shift
  rm -f slopvac.sarif slopvac.rdjsonl slopvac-codeclimate.json custom.rdjsonl custom.sarif "$RUNNER_TEMP/slopvac-report.json"
  sv_run "$label" "$ACT_OUT" "$YPY" "$AR" "$REPO/action.yml" --temp "$RUNNER_TEMP" --github action_path="$REPO" --github event_name=push --input binary="$SLOPVAC" "$@"
}
act "default"; steps; outs; files
act "good file" --input paths=docs/good.md; steps; outs
act "config" --input config=lenient.toml; outs
act "reporter none" --input reporter=none; steps
act "reports off" --input sarif=false --input codeclimate=false; steps; files
act "file names" --input rdjsonl-file=custom.rdjsonl --input sarif-file=custom.sarif --input sarif-category=other; files
for k in profile vale vale-version rules-dir annotate upload-sarif source; do
  act "removed $k" --input "$k=x"; steps; grep '^::error' "$ACT_OUT"
done
act "removed false" --input upload-sarif=false; steps; grep '^::error' "$ACT_OUT"
act "removed empty" --input annotate=; steps; grep '^::error' "$ACT_OUT"
act "removed sentinel" --input 'annotate=<removed in 3.0>' --input 'upload-sarif=<removed in 3.0>' --input paths=docs/good.md; steps; outs
if grep -q '^::error' "$ACT_OUT"; then echo "sentinel refused"; else echo "sentinel accepted"; fi
export ARGV_LOG
: > "$ARGV_LOG"
act "argv" --input binary="$SHIM/slopvac" --input config=lenient.toml --input min-score=90 --input max-per-100-words=3 --input paths=docs/bad.md
sed 's|/[^ ]*/||g' "$ARGV_LOG"
printf 'schema_version = 3\n' > slopvac.toml
PYTHONDONTWRITEBYTECODE=1 "$VENV/bin/python" "$JFIX" extractor "$AM/plugins/ext"
"$SLOPVAC" plugins add ext --source plugins/ext > "$JROOT/work/snap15/add.txt" 2>&1
act "lockfile" --input paths=docs/good.md; steps
grep -c '^ext 1.0.0: in place$' "$ACT_OUT"
rm -rf .slopvac slopvac.toml plugins
act "no lockfile" --input paths=docs/good.md; steps
grep -o 'no .slopvac/plugins.lock; skipping plugins sync' "$ACT_OUT"
```

```sh
. "$JLIB"
cd "$JROOT/work/j15/am"
git branch -q -M base; BASE0="$(git rev-parse HEAD)"
git switch -q -c feature
printf 'We leverage a robust parser again.\n' > docs/new.md
git add -A; git commit -q -m feature; FEAT="$(git rev-parse HEAD)"
git switch -q base
printf 'The base moves on.\n' > docs/base-only.md
git add -A; git commit -q -m basemove; BASE1="$(git rev-parse HEAD)"
git switch -q -c merge-ref
git merge -q --no-ff -m merge feature
MERGE="$(git rev-parse HEAD)"
rm -f "$ACT_OUT"
sv_run "pull_request" "$ACT_OUT" "$YPY" "$AR" "$REPO/action.yml" --temp "$RUNNER_TEMP" --github action_path="$REPO" --github event_name=pull_request --github sha="$MERGE" --github event.pull_request.base.sha="$BASE1" --github event.pull_request.head.sha="$FEAT" --input binary="$SLOPVAC" --input changed-files-only=true
grep '^- ' "$ACT_OUT"
steps; outs
```

```sh
. "$JLIB"
cd "$JROOT/work/j15/am"
unset SLOPVAC_OFFLINE
sv_run "omitted version" "$ACT_OUT" "$YPY" "$AR" "$REPO/action.yml" --temp "$RUNNER_TEMP" --github action_path="$REPO" --github event_name=push --input paths=docs/good.md
steps
grep -o 'slopvac [0-9.]* is older than 3.0' "$ACT_OUT"
sv_run "explicit version" "$ACT_OUT" "$YPY" "$AR" "$REPO/action.yml" --temp "$RUNNER_TEMP" --github action_path="$REPO" --github event_name=push --input "version=$SLOPVAC_VERSION" --input paths=docs/good.md
steps
"$RUNNER_TEMP/slopvac-bin/slopvac" --version
export SLOPVAC_OFFLINE=1
```

- **Expect:** `default exit=1` prints `0:r0 1:- 2:- 3:- 4:r0 5:r0 6:r1 7:U 8:r0 9:U 10:U 11:r1`, then `findings=4 passed=false`, then `slopvac.sarif slopvac.rdjsonl slopvac-codeclimate.json`. The removed-input guard, the target, the sync and the report step run, and the install steps are skipped because `binary` is set. The failed lint step does not stop the later steps, and the last step marks the job failed. `good file exit=0` prints `... 6:r0 ... 11:-`, then `findings=0 passed=true`. `config exit=1` prints `findings=2 passed=false`: the config turned off the rule that gave 2 of the 4 findings. The `business-jargon` error that remains still fails the gate. `reporter none` prints `7:- 8:-`. `reports off` prints `9:- 10:-` and a file list of `slopvac.rdjsonl` only. `file names` lists `slopvac-codeclimate.json custom.rdjsonl custom.sarif`: the two renamed reports have their new names, and the Code Climate report keeps its default. Each `removed <input>` of the seven (`profile`, `vale`, `vale-version`, `rules-dir`, `annotate`, `upload-sarif`, `source`) prints `exit=1`, then `0:r2 1:af ... 6:af`, then one `::error title=slopvac::the input '<input>' was removed in 3.0; delete it from the workflow. See docs/migrate-2-to-3.md#6-removed-in-30` line. The line of `annotate` ends with `Use 'reporter' (annotations or none).`, the line of `upload-sarif` with `Set 'sarif: false' to skip the SARIF write and upload; no write-only mode.` and the line of `source` with `Pass a prebuilt binary as 'binary', or pin a release with 'version'.` `removed false` and `removed empty` print the same for `upload-sarif=false` (with its guidance) and an empty `annotate` (with its guidance): any value except the reserved sentinel fails the step, so a literal `false` or an empty string is refused too. `removed sentinel` sets `annotate` and `upload-sarif` to the sentinel `<removed in 3.0>`, the default of each removed input, which counts as omitted: it prints `exit=0`, `findings=0 passed=true` and `sentinel accepted`. The sentinel rule is in `docs/contract/compat/matrix.md` (the rows `action:input:annotate` and `action:input:upload-sarif`) and `action.yml` (the step `Refuse removed 2.x inputs`). The `argv` run prints the line `argv: --version` and four `argv: --offline lint --format <json|rdjsonl|sarif|codeclimate> --out <file> --config lenient.toml --min-score 90 --max-per-100-words 3 -- docs/bad.md` lines, so each input reaches every report call. `lockfile exit=0` prints `... 5:r0 6:r0 ...` and `1` for the line `ext 1.0.0: in place` that `plugins sync` printed, and `no lockfile exit=0` prints `no .slopvac/plugins.lock; skipping plugins sync`. `pull_request exit=1` prints `- docs/new.md` only, then `findings=3 passed=false`: the comparison uses the first parent of the merge commit as base, so `docs/base-only.md` is not a change of the pull request. `omitted version exit=1` prints `2:r1` and `slopvac 2.18.1 is older than 3.0`, or the number of the newest stable release at the time: an empty `version` pins the latest stable release, and the guard refuses it. `explicit version exit=0` prints `2:r0 3:r0` and `slopvac $SLOPVAC_SEMVER`.
- **Expect (negative):** no run starts reviewdog or an upload, because those steps have `uses:` and print `U`. The `no lockfile` run does not run `plugins sync`. `reports off` writes neither a SARIF file nor a Code Climate file. `file names` writes no `slopvac.sarif` and no `slopvac.rdjsonl`. The run with `reporter none` starts no reviewdog step.
- **Trace:** `action.yml` (the inputs `paths`, `config`, `min-score`, `max-per-100-words`, `reporter`, `sarif`, `sarif-file`, `sarif-category`, `codeclimate`, `rdjsonl-file`, `version`, `binary` and the seven removed inputs; the step conditions), `scripts/action_v3.py` (`install`, `sync`, `resolve-targets`, `lint`, `report`), `docs/ci/github-action.md`.
- **Needs:** the rows of the table that need a runner belong to S7: the reviewdog post with a `github-token` (it exits 2 when `reporter` names a mode and `reviewdog` is not installed), the upload of SARIF and Code Climate, and the `permissions` of a real job. The omitted and the explicit `version` need PyPI.

## Success criteria

- SC1: S1 and S4 lint exactly the 3 staged prose files and none of the staged `code.py`, each with exit 1, and S1 and S5 pass a run with only `code.py` staged (exit 0).
- SC2: S2, S4 and S5 refuse 1 commit each for findings (the commit count stays `1`), and S2 and S4 accept 1 clean commit (the count rises to `2`).
- SC3: S3 and S4 report `input-not-utf8` with 0 documents for a non-UTF-8 file and refuse its commit (the count stays `2`).
- SC4: S6 finds 0 removed hook ids in the hook file and 2 runs that write no report.
- SC5: S8 runs the Action's scripts with the candidate: `lint` exits 1, `soft` exits 0, `incomplete` exits 2, and each writes `passed=false`.
- SC6: S10 runs 4 descriptor command lines with the candidate and sees exit 1 and exit 2 where the descriptors expect them.
- SC7: S12 passes an empty target list with exit 0 and `passed=true`, and S13 resolves 2 files for a `pull_request_target` head and refuses 1 missing head with exit 1.
- SC8: S11 shows hk passing exactly the staged prose file (1 call), no call for a code-only change, and exit 2 for a non-UTF-8 file. S14 passes 1 file of 2 staged `.rst` files to the second config, makes 0 calls for a code-only change, refuses 1 commit and accepts 1. S15 runs the 12 steps of `action.yml` in 22 runs (the 7 removed-input runs, `removed false`, `removed empty` and `removed sentinel` among them), reads the 4 report calls with the arguments of 4 inputs, and refuses all 7 removed inputs with a value, a literal `false` and an empty string, and accepts the sentinel `<removed in 3.0>`.

## Known gaps

- G1: S7 and S9 need a workflow run, Trunk and a container registry, which the validation host lacks. Neither descriptor can be pointed at a candidate (`known_good_version: 3.0.0`, `slopvac==3.0.0`). A maintainer has not confirmed this gap.
- G2: S15 does not run the `uses:` steps of `action.yml`: the reviewdog setup, the reviewdog post with a `github-token` (the `report` step exits 2 with an explicit `reporter` and no `reviewdog` binary), the SARIF upload and the Code Climate artifact upload, including the `permissions` (`security-events: write`, `pull-requests: write`) of an enabled upload. A maintainer has not confirmed this gap.
- G3: S15 builds the merge ref of an ordinary `pull_request` locally, so the fetch of a merge commit that a head-only checkout lacks (`git fetch origin <sha>`) has no step. S13 and S15 never reach a remote. A maintainer has not confirmed this gap.
- G4: S14 runs the `.rst` type with a docutils that the step names through `SLOPVAC_RST_CONVERTER`. It does not run a host whose `PATH` has an `rst2html` and no docutils for the Python of the `PATH`, which gives `rst-converter-missing` and exit 2. A maintainer has not confirmed this gap.
- G5: S14 runs the second-config pattern with pre-commit only, not with prek. A maintainer has not confirmed this gap.
- G6: The hook managers print text only, so S1, S3, S4 and S6 read the linted files from a report config that adds `--json --out` and `require_serial: true` to the documented hook. S5, S11 and S14 read the arguments of each `slopvac` call from a recording stand-in. The documented config runs in the commit steps, which check the exit code and the commit count. A maintainer has not confirmed this gap.
- G7: S11 checks hk with `hk check` on the documented config, which has no `hooks` table, so no step installs hk as a git hook or counts commits through it. A maintainer has not confirmed this gap.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
- **Δ7** 2026-12-29 · S8, S12, S15 · behavior-change
  The Action writes the `documents`, `words` and `per-100-words` outputs again, and a run with no targets writes the 2.x empty-run values, not `passed=true` alone. S8 expects a score below 85 that equals the JSON summary, not a fixed value, because rule changes move it: PR #1763 folded the `core:orwell.unsupported-evaluative` error on `robust` into `core:prose-inflation.slop-lexicon`, which already matched it. S15 reads the candidate version from `SLOPVAC_VERSION`.
  Evidence: PR #1844 (`29c41526e`), PR #1763, journeys pre-pass rc.15 · by: journeys pre-pass fixes (intent-gated)
- **Δ6** 2026-12-29 · S15 · behavior-change
  `core:orwell.unsupported-evaluative` merged into `core:prose-inflation.slop-lexicon`. `docs/bad.md` gains a `business-jargon` line, so the run with `lenient.toml` still fails, and the `pull_request` run counts 3 findings.
  Evidence: PR #1763, `docs/reference/rules.md` · by: rc.13 cut sweep (intent-gated)

- **Δ5** 2026-12-24 · S15 · behavior-change
  The Action refuses the 2.x inputs `annotate`, `upload-sarif` and `source` with exit 2 and the replacement, as it does `profile`, `vale`, `vale-version` and `rules-dir`. Any set value is refused, a literal `false` and an empty string included.
  Evidence: PR #1703, `action.yml`, `docs/migrate-2-to-3.md` section 6 · by: journey-scribe (intent-gated)
- **Δ2** 2026-12-22 · +S13 · behavior-change
  With `changed-files-only`, the Action refuses a checkout that does not contain the pull request head, and under `pull_request_target` it compares against the base SHA.
  Evidence: PR #1215 (refuse changed-files-only on a base-only checkout), `action.yml` input `changed-files-only` · by: journey-scribe (intent-gated)
- **Δ3** 2026-12-22 · S11, +S14, +S15, S13 · behavior-change
  S11 runs hk with its package. S14 adds the `.rst` type and the second config. S15 runs every shell step of the composite Action locally. S13 resolves the changed files from a base that diverges from the head.
  Evidence: `docs/hooks.md`, `action.yml`, `scripts/action_v3.py` (`_diff_range`) · by: journey-scribe (intent-gated)
- **Δ4** 2026-12-24 · S7, S9 · behavior-change
  S7 runs the Action in a scratch repository, and S9 runs copies of the Trunk and MegaLinter descriptors that pin the candidate. Each starts from a reset directory and asserts on the exit code and structured fields.
  Evidence: review of PR #1650 · by: journey-scribe (intent-gated)
