---
id: J15
title: Run slopvac in git hooks and CI
version: 2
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

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$SLOPVAC`, `$VENV` and `$SLOPVAC_RC` from that recipe.
- P2: The hook-manager steps (pre-commit, prek, lefthook, hk) inherit `PATH` and run a bare `slopvac`. The recipe proves that `command -v slopvac` is `"$SLOPVAC"` before any step runs, and S1 checks it again.
- P3: The GitHub Action and the `integrations/` descriptors select their own slopvac. Each of their steps sets the candidate (the Action's `binary` input, or a replay of the descriptor command line with `"$SLOPVAC"`) and records the `slopvac --version` of the binary that runs. A step that cannot run the candidate is `blocked` with triage `environment`. S7 (the Action on a runner), S9 (Trunk and MegaLinter) and S11 (hk) are such steps in this campaign.
- P4: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh`, and `REPO` holds the absolute path of the checkout under test, whose `HEAD` holds `.pre-commit-hooks.yaml`. The block below builds four throwaway git repositories under `$JROOT/work/j15` and nothing else. `GIT_CONFIG_NOSYSTEM=1` keeps a machine-wide `core.hooksPath` out of them, because pre-commit refuses to install a hook while one is set. `PRE_COMMIT_HOME` and `PREK_HOME` point at scratch directories. `pc` and `pk` name this checkout as the hook repository at its `HEAD` commit (a local clone, no network), `lh` holds the lefthook config of `docs/hooks.md`, and `ac` holds two commits for the Action steps. No hook is installed into `REPO`. The hook managers print text, so the steps read what slopvac linted from a JSON report: `rcfg ID FILE` writes a second pre-commit config that runs hook `ID` with `args: [--json, --out, $RPT]` and `require_serial: true`, so one slopvac process writes the whole report, and `docs FILE` prints one line per document of the report (`D path pass|fail`, from `gate.passed`), one line per run-level notice (`M code`) and the document count from `summary.documents`. The commit steps use the documented config and read the result from the exit code and the commit count. `YPY` is the Python of a second scratch virtual environment that holds PyYAML from PyPI, so the steps parse YAML instead of searching it. `SHIM` holds a `slopvac` that appends its arguments to `ARGV_LOG` and then runs the candidate, and `shimmed CMD...` runs `CMD` with `SHIM` first on `PATH`, so a step reads what a hook manager ran from the log and not from an exit code. `argv_is ARGS` fails unless the log holds exactly the one line `argv: ARGS`, and `argv_lines` prints the number of lines.

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
for name in GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_COMMON_DIR GIT_NAMESPACE GIT_CEILING_DIRECTORIES GIT_DISCOVERY_ACROSS_FILESYSTEM GIT_CONFIG GIT_CONFIG_GLOBAL GIT_CONFIG_PARAMETERS GIT_CONFIG_COUNT $(env | sed -n 's/^\(GIT_CONFIG_\(KEY\|VALUE\)_[0-9][0-9]*\)=.*/\1/p'); do unset "$name"; done
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null PRE_COMMIT_HOME="$JROOT/pc-home" PREK_HOME="$JROOT/prek-home"
JR="$(cd "$JROOT" && pwd -P)"
YV="$JROOT/yamlvenv"; YPY="$YV/bin/python"
rm -rf "$YV"
uv venv --no-config --python 3.12 "$YV"
uv pip install --no-config --no-cache --default-index https://pypi.org/simple --only-binary :all: --python "$YPY" pyyaml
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

### S1 — Run pre-commit on staged files {#S1}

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

### S2 — Block a commit with pre-commit {#S2}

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

### S3 — Block a commit when the check is incomplete {#S3}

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

### S4 — Run the hook with prek {#S4}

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

### S5 — Run the command in lefthook {#S5}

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
- **Expect (negative):** the refused commit creates no commit. The exit code 0 of `lefthook code only` is not taken as proof of a lint: the empty log is the proof that none ran, and the one line of `lefthook clean` is the proof that a clean file did run.
- **Trace:** `docs/hooks.md` (lefthook: `glob: "*.{md,rst,txt,html}"`, `run: slopvac lint {staged_files}`).

### S6 — Refuse the removed hook ids {#S6}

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

### S7 — Run the Action on a runner {#S7}

- **Do:** in a workflow on a GitHub-hosted runner, run the `slopvac/slopvac` action, pinned to the full commit SHA of the candidate's tag, with `version: 3.0.0rcN` for the candidate and `paths: .`, on a pull request that adds a Markdown file with findings. Read the job log and the outputs.
- **Expect:** the step `Check the slopvac version` passes and the log of the install shows `slopvac==3.0.0rcN`. The lint step ends with exit 1, the job fails, `passed` is `false`, and the outputs `findings` and `score` match the JSON report. The report files `slopvac.sarif`, `slopvac.rdjsonl` and the Code Climate artifact exist.
- **Expect (negative):** the Action installs no other slopvac than `3.0.0rcN`.
- **Trace:** `action.yml` (inputs `version`, `paths`, `fail-on-findings`; outputs `passed`, `findings`, `score`).
- **Result in this campaign:** `blocked`, triage `environment`: the campaign runs no GitHub workflow. S8 runs the script that the composite Action calls, with the candidate as `binary`.

### S8 — Run the Action's scripts with the candidate {#S8}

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

- **Expect:** the version line is `slopvac 3.0.0-rc.N`, with N from `SLOPVAC_RC`. `resolve exit=0` prints, then the path list `bad.md` and `notes.txt`, then `1` for the `list=` output that names it. `lint exit=1` prints, then the sorted outputs: `codeclimate-file=`, `errors=` above 0, `findings=` above 0, `json-file=` the path of the JSON report, `passed=false`, `rdjsonl-file=`, `sarif-file=`, `score=` below 70, `suggestions=` and `warnings=`, each report path inside the scratch repository or `$RUNNER_TEMP`. Then the three report files and `json report written` print, then `outputs match the JSON summary; the report lists bad.md notes.txt`: each count and the score in `GITHUB_OUTPUT` equals the value in the parsed JSON report, the report lists exactly the two prose files (`bad.md` holds the findings), and the SARIF, rdjsonl and Code Climate files hold at least one result. `soft exit=0` prints: `fail-on-findings: false` softens exit 1. Then `soft run still counts the findings`, the three report files and `soft run wrote fresh reports` print. `incomplete exit=2` prints, then `incomplete run is not a pass`: exit 2 fails whatever `fail-on-findings` says.
- **Expect (negative):** the list does not hold `code.py`, whose suffix is not a prose type. `soft` does not hide the findings: the outputs still count them.
- **Trace:** `action.yml` (`changed-files-only`, `fail-on-findings`: only exit 1 is softened, exit 2 always fails; outputs `passed`, `findings`, `errors`, `warnings`, `suggestions`, `score`, `json`, `sarif`, `rdjsonl`, `codeclimate`), `scripts/action_v3.py` (docstrings of `resolve_targets` and `_lint`).

### S9 — Run the Trunk and MegaLinter descriptors {#S9}

- **Do:** run `trunk check` with `integrations/trunk/linters/slopvac/plugin.yaml` as a plugin linter, and run MegaLinter with the plugin descriptor `integrations/megalinter/mega-linter-plugin-slopvac/slopvac.megalinter-descriptor.yml`, each on a Markdown file with findings. Read the version that each runs.
- **Expect:** each tool runs the candidate and records its `slopvac --version` (`slopvac 3.0.0-rc.N`). Trunk reports the findings as SARIF, and MegaLinter fails the job on exit 1 or 2.
- **Expect (negative):** neither tool runs a slopvac other than the candidate.
- **Trace:** `docs/ci/megalinter-trunk.md`, `integrations/trunk/linters/slopvac/plugin.yaml` (`known_good_version: 3.0.0`), `integrations/megalinter/mega-linter-plugin-slopvac/slopvac.megalinter-descriptor.yml` (`slopvac==3.0.0` in the image).
- **Result in this campaign:** `blocked`, triage `environment`: Trunk is not installed here, MegaLinter runs in an image that needs a container registry, and both descriptors pin `3.0.0`, not the candidate. S10 replays the command lines of both descriptors with the candidate.

### S10 — Replay the descriptor command lines with the candidate {#S10}

- **Do:** parse the Trunk descriptor and the MegaLinter descriptor as YAML and read the Trunk command and the MegaLinter command parts (`cli_lint_extra_args`, `cli_sarif_args`, `cli_config_arg_name` and `config_file_name`) from the parsed data, and run both with `"$SLOPVAC"` on a Markdown file with findings and then on the non-UTF-8 file. This step replays command lines. It does not stand in for S9: neither tool runs, and both descriptors pin `3.0.0`. Check that the file types and pins of both descriptors read as the docs say.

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

- **Expect:** the `success_codes` line prints `[0, 1]`. The MegaLinter line prints `mega: lint --format sarif --out {{SARIF_OUTPUT_FILE}} --config slopvac.toml`, and the version line is `slopvac 3.0.0-rc.N`. For each target the Trunk arguments print as `--format sarif --out trunk-<target>.sarif <target>`. `trunk bad.md exit=1` and `mega bad.md exit=1` each print `2.1.0 True`: the SARIF file has version 2.1.0 and at least one result. `trunk binary.md exit=2` and `mega binary.md exit=2` print: the incomplete input is exit 2, which Trunk lists outside its success codes and MegaLinter treats as a failure. The Trunk extensions are `["md", "markdown", "rst", "txt", "html"]` and the MegaLinter list holds `5` extensions. The pins print as `known_good_version: 3.0.0` and `slopvac==3.0.0`, which is not the candidate.
- **Expect (negative):** no run prints a `config-legacy-version` error, and the descriptors name no option that the candidate refuses.
- **Trace:** `docs/ci/megalinter-trunk.md`, `docs/hooks.md` (Exit codes), `integrations/trunk/linters/slopvac/plugin.yaml` (`commands`, `success_codes`), `integrations/megalinter/mega-linter-plugin-slopvac/slopvac.megalinter-descriptor.yml` (`cli_sarif_args`, `cli_config_arg_name`).

### S11 — Run the hook in hk {#S11}

- **Do:** run `hk check` in a repository with the `hk.pkl` of `docs/hooks.md` (`check = "slopvac lint {{files}}"`) and staged files with findings.
- **Expect:** hk runs `slopvac lint` on the staged `.md`, `.rst`, `.txt` and `.html` files, the step fails with the exit code of slopvac, and a non-UTF-8 file gives exit 2 and blocks.
- **Expect (negative):** hk does not lint a `.py` file.
- **Trace:** `docs/hooks.md` (hk).
- **Result in this campaign:** `blocked`, triage `environment`: `hk` and `pkl` are not installed here, and the `amends` line of the config names a package that hk fetches from GitHub, which this campaign does not reach.

### S12 — Pass a pull request that changes no prose file {#S12}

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

- **Expect:** `resolve none exit=0` prints, then `empty path list`. `lint none exit=0` prints, then `passed=true` as the only output, then `no report written` and `binary not called`: the recording stand-in for `BINARY` found no call. `lint control exit=2` prints, then `control called the binary 5 times`: with one target the same stand-in is called once for `--version` and once per report (JSON, rdjsonl, SARIF and Code Climate), and its exit 99 ends the step incomplete. That proves the stand-in records a call when a lint starts.
- **Expect (negative):** the empty run renders no report and starts no lint: the stand-in for `BINARY` records no process, which a missing report file alone does not show.
- **Trace:** `action.yml` (output `passed`: a run with no targets reports `"true"` without rendering reports), `scripts/action_v3.py` (`_lint`: no target paths).

### S13 — Resolve the changed files of a pull request head {#S13}

- **Do:** in `ac`, resolve the changed files as a `pull_request_target` event whose head is the checked-out commit, with the first commit as base. Then resolve them for a head commit that the checkout does not contain.

```sh
. "$JLIB"
cd "$JROOT/work/j15/ac"
in_scratch .
reset
sv_run "pr target" "$OUT" env CHANGED_ONLY=true GITHUB_EVENT_NAME=pull_request_target PR_HEAD_SHA="$(git rev-parse HEAD)" BASE_SHA="$BASE" python3 "$REPO/scripts/action_v3.py" resolve-targets
paths
reset
sv_run "head missing" "$OUT" env CHANGED_ONLY=true GITHUB_EVENT_NAME=pull_request_target PR_HEAD_SHA=0123456789abcdef0123456789abcdef01234567 BASE_SHA="$BASE" python3 "$REPO/scripts/action_v3.py" resolve-targets
test ! -e "$PATH_LIST"
grep -c '^list=' "$GITHUB_OUTPUT" || test "$?" -eq 1
```

- **Expect:** `pr target exit=0` prints, then `bad.md` and `notes.txt`. `head missing exit=1` prints, then `0` for the `list=` output: no path list is written.
- **Expect (negative):** the refused run writes no path list, so no later `lint` step can run on a smaller set of files. Neither run fetches from a remote: `ac` has none.
- **Trace:** `action.yml` (`changed-files-only`: under `pull_request_target` a base-only checkout fails), `docs/ci/github-action.md` (Pull requests from forks), `scripts/action_v3.py` (`_diff_range`: a checkout must contain the pull request head; under `pull_request_target` the comparison uses the base SHA).

## Success criteria

- SC1: S1 and S4 lint exactly the 3 staged prose files and none of the staged `code.py`, each with exit 1, and S1 and S5 pass a run with only `code.py` staged (exit 0).
- SC2: S2, S4 and S5 refuse 1 commit each for findings (the commit count stays `1`), and S2 and S4 accept 1 clean commit (the count rises to `2`).
- SC3: S3 and S4 report `input-not-utf8` with 0 documents for a non-UTF-8 file and refuse its commit (the count stays `2`).
- SC4: S6 finds 0 removed hook ids in the hook file and 2 runs that write no report.
- SC5: S8 runs the Action's scripts with the candidate: `lint` exits 1, `soft` exits 0, `incomplete` exits 2, and each writes `passed=false`.
- SC6: S10 runs 4 descriptor command lines with the candidate and sees exit 1 and exit 2 where the descriptors expect them.
- SC7: S12 passes an empty target list with exit 0 and `passed=true`, and S13 resolves 2 files for a `pull_request_target` head and refuses 1 missing head with exit 1.

## Known gaps

- G1: S7, S9 and S11 cannot run here and are `blocked` with triage `environment` (no workflow run, no Trunk, no container registry, no hk or pkl). A maintainer has not confirmed this gap.
- G2: The shell steps of `action.yml` (refusing the removed inputs `profile`, `vale`, `vale-version` and `rules-dir`, the `install` command of `scripts/action_v3.py`, which pins an empty `version` to the latest stable release and its PyPI hashes, the version check) and the reviewdog, SARIF and Code Climate upload steps run only on a runner, or need PyPI. A maintainer has not confirmed this gap.
- G3: `changed-files-only` for a `pull_request` head (`PR_HEAD_SHA` with a merge commit in `GITHUB_SHA`) fetches the merge commit from `origin`, and `sync` runs `plugins sync`. Both can reach the network, and only the candidate's own offline guard would prevent it, so no step runs them. S13 runs only the `pull_request_target` form, which fetches nothing. A maintainer has not confirmed this gap.
- G4: The `.rst` type of the hooks needs `rst2html` on `PATH`, which depends on the host. No step runs it. A maintainer has not confirmed this gap.
- G5: The second-config pattern of `docs/hooks.md` (`args: [--config, slopvac-strict.toml]` with `files`) is not run. A maintainer has not confirmed this gap.
- G6: The hook managers print text only, so S1, S3, S4 and S6 read the linted files from a report config that adds `--json --out` and `require_serial: true` to the documented hook. The documented config runs in the commit steps, which check the exit code and the commit count. A maintainer has not confirmed this gap.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
- **Δ2** 2026-12-22 · +S13 · behavior-change
  With `changed-files-only`, the Action refuses a checkout that does not contain the pull request head, and under `pull_request_target` it compares against the base SHA.
  Evidence: PR #1215 (refuse changed-files-only on a base-only checkout), `action.yml` input `changed-files-only` · by: journey-scribe (intent-gated)
