---
id: J10
title: Guide an agent through writing and review
version: 3
status: draft
last_reviewed: 2026-12-13
actors: [agent]
surfaces: [prime, setup, review, claims, onboard]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/reference/cli.md, docs/contract/policies.md, docs/contract/config.md, docs/guides/choosing-review-models.md, schemas/v3/setup-output.schema.json, CHANGELOG.md, "#1611", "#1618"]
---

## Goal

An agent reads slopvac guidance, installs project steering for its harness, and plans a review of a revision. Done means each command prints or writes the documented output for each topic, level, harness and review type. The JSON documents of `setup`, `review --dry-run` and `claims` hold the documented fields, each refusal exits 2 with its code, and no step calls a hosted model provider.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$VENV` and `$SLOPVAC` from that recipe.
- P2: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh` in the checkout under test. The steps source it. It defines `sv_run LABEL OUT CMD...`, which runs `CMD` with standard output and standard error in the file `OUT`, prints `LABEL exit=N` (`exit=N` for an empty label) and never stops the `set -e` session. A step filters `OUT` after it, so a pipe never hides the exit status of the CLI.
- P3: Steps S1 to S18 run in order, each in a directory under `$JROOT/work/j10`. The project `p` holds a `slopvac.toml` with `schema_version = 3`, and the project `rv` holds an old and a new version of a short document and a long one. This block creates both:

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
J="$JROOT/work/j10"; rm -rf "$J"; mkdir -p "$J/p" "$J/rv"
cd "$J/p"; git init -q; printf 'schema_version = 3\n' > slopvac.toml
cd "$J/rv"; git init -q; printf 'schema_version = 3\n' > slopvac.toml
printf '# Cache\n\nThe cache holds 10 entries. It evicts the oldest entry first.\n\nSet `size` to change the limit.\n' > old.md
printf '# Cache\n\nThe cache holds 20 entries. It evicts the least recently used entry first.\n\nSet `size` to change the limit. A new `ttl` option expires entries after 60 seconds.\n' > new.md
"$VENV/bin/python" - <<'PY'
sents = [f"Step {i} runs the check for module {i} and reports the count." for i in range(1, 21)]
old = "# Guide\n\n" + "\n".join(sents) + "\n"
open("big-old.md", "w").write(old)
open("big-word.md", "w").write(old.replace("module 4 and reports", "module 4 and returns"))
open("big-fact.md", "w").write(old.replace("module 5 and reports the count", "module 5. It never reports the count").replace("module 7 ", "module seven ").replace("module 9 ", "module nine "))
PY
```

- P4: The review type and claims steps (S12, S13, S15) make no model call. S14 does not run: it needs a hosted model provider. S19 calls a scripted local provider. S18 runs `setup` under `"$DENY"` from the recipe, because a plugin recipe reads the plugin state. `setup`, `claims` and `review --dry-run` print JSON with `--format json` (`claims` and `review` by default), and the steps read it with `$VENV/bin/python`. `prime` and `onboard` print guidance text, which the steps check by exit code, headings, sizes and hashes, never by wording.

- P5: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 -- Read the base guidance {#S1}

- **Do:** print the base guide in a project, and list the directory afterwards.

```sh
. "$JLIB"
cd "$JROOT/work/j10/p"
sv_run "" o.txt "$SLOPVAC" prime
head -1 o.txt | cut -c1-2
v=$("$SLOPVAC" --version | cut -d' ' -f2); grep -c -F "$v" o.txt
grep -c '^## ' o.txt
ls -A | tr '\n' ' '; echo
```

- **Expect:** the run prints `exit=0`. The guide starts with a level-1 Markdown heading (a line starting with `#` and a space), names the binary version at least once (count `1` or more), and has at least `2` second-level sections. The directory holds `.git o.txt slopvac.toml` and nothing else: `o.txt` is the output file of the step.
- **Expect (negative):** `prime` writes no file and creates no `.slopvac` directory.
- **Trace:** `docs/reference/cli.md` (`slopvac prime`: print guidance for agents, one topic at a time), `docs/contract/policies.md` section 1 (`prime` reads local files only), `crates/slopvac-agents/src/prime.rs:31-35`.

### S2 -- Read each topic {#S2}

- **Do:** print each of the eight topics, then an unknown topic.

```sh
. "$JLIB"
cd "$JROOT/work/j10/p"
for t in write review report diagrams configure migrate setup rules; do
  sv_run "$t" "tp-$t.txt" "$SLOPVAC" prime "$t"; head -1 "tp-$t.txt" | cut -c1-2; wc -l < "tp-$t.txt" | tr -d ' '
done
cat tp-*.txt | wc -c > /dev/null; shasum -a 256 tp-*.txt | awk '{print $1}' | sort -u | wc -l | tr -d ' '
sv_run "unknown" o.txt "$SLOPVAC" prime nosuch; grep -o '^error\[[a-z0-9-]*\]' o.txt
rm tp-*.txt
```

- **Expect:** each topic prints `<topic> exit=0`, starts with a level-1 Markdown heading (a line starting with `#` and a space) and holds more than `5` lines. The eight outputs are distinct: the count of distinct hashes is `8`. `unknown exit=2` with `error[usage]`.
- **Trace:** `docs/reference/cli.md` (`slopvac prime`), `slopvac prime --help` (the eight topics), `crates/slopvac-agents/src/prime.rs:33-45`.

### S3 -- Choose the detail level {#S3}

- **Do:** print the base guide at each level, and with a config that sets the level. Then override the config with `--level`.

```sh
. "$JLIB"
cd "$JROOT/work/j10/p"
for l in minimal default full; do sv_run "$l" o.txt "$SLOPVAC" prime --level $l; eval "rc_$l=\$sv_rc"; wc -c < o.txt | tr -d ' '; cp o.txt "lv-$l.txt"; done
printf 'schema_version = 3\n[guidance]\nlevel = "full"\n' > full.toml
sv_run "config" o.txt "$SLOPVAC" prime --config full.toml; [ "$sv_rc" = 0 ] && [ "$rc_full" = 0 ] && cmp o.txt lv-full.txt && echo "config gives full"
sv_run "override" o.txt "$SLOPVAC" prime --config full.toml --level minimal; [ "$sv_rc" = 0 ] && [ "$rc_minimal" = 0 ] && cmp o.txt lv-minimal.txt && echo "flag beats config"
sv_run "bad" o.txt "$SLOPVAC" prime --level bogus; head -1 o.txt
```

- **Expect:** the three runs exit 0 and print byte counts that grow: the `minimal` count is smaller than the `default` count, and the `default` count is smaller than the `full` count. `config exit=0` and `config gives full`, which prints only when both runs exited 0 and their bytes are equal. `override exit=0` and `flag beats config`, on the same terms against the `minimal` run. `bad exit=2` with `error[usage]`.
- **Trace:** `docs/reference/cli.md` (`slopvac prime`: `--level` sets the detail level; `--config`: the `[guidance]` table sets the level and `--level` overrides it).

### S4 -- Read the review steps for each type {#S4}

- **Do:** print the review topic with no type, then once for each type.

```sh
. "$JLIB"
cd "$JROOT/work/j10/p"
sv_run "none" rt-none.txt "$SLOPVAC" prime review
for t in mechanical update rewrite; do
  sv_run "$t" "rt-$t.txt" "$SLOPVAC" prime review --type "$t"; test -s "rt-$t.txt" && echo "$t printed"
  cmp -s rt-none.txt "rt-$t.txt" && echo "$t SAME AS NO TYPE"
done
shasum -a 256 rt-*.txt | awk '{print $1}' | sort -u | wc -l | tr -d ' '
sv_run "bad" o.txt "$SLOPVAC" prime review --type nosuch; grep -o '^error\[[a-z0-9-]*\]' o.txt
```

- **Expect:** `none exit=0`. Each typed run prints `<type> exit=0` and `<type> printed`, and no line says `SAME AS NO TYPE`: the type selects its own topic text. The four outputs are distinct: the count is `4`. The step compares outputs and pins no heading or wording. `bad exit=2` with `error[usage]`.
- **Trace:** `docs/reference/cli.md` (`slopvac prime`: `--type` is the review type, for the review topic), `slopvac prime review` (the three types).

### S5 -- Let the report topic follow the recorded consent {#S5}

- **Do:** print the report topic with the consent unset, with it on, and with it off again, and read the consent record. Print it with a config that turns the report guidance off.

```sh
. "$JLIB"
cd "$JROOT/work/j10/p"
REC="$XDG_STATE_HOME/slopvac/reporting.json"
consent() { "$VENV/bin/python" -c 'import json,sys; print(json.load(open(sys.argv[1]))["consent"])' "$REC"; }
sv_run "unset" rc-unset.txt "$SLOPVAC" prime report; unset_rc=$sv_rc
sv_run "on" o.txt "$SLOPVAC" report consent on; consent
sv_run "prime-on" rc-on.txt "$SLOPVAC" prime report; consent
cmp -s rc-unset.txt rc-on.txt && echo "SAME TEXT" || echo "on changes the text"
sv_run "off" o.txt "$SLOPVAC" report consent off; consent
sv_run "prime-off" rc-off.txt "$SLOPVAC" prime report; prime_rc=$sv_rc
[ "$unset_rc" = 0 ] && [ "$prime_rc" = 0 ] && cmp rc-unset.txt rc-off.txt && echo "off reads as unset"
printf 'schema_version = 3\n[guidance]\nreport = "off"\n' > repoff.toml
sv_run "disabled" o.txt "$SLOPVAC" prime report --config repoff.toml; wc -l < o.txt | tr -d ' '
```

- **Expect:** `unset`, `on`, `prime-on`, `off` and `prime-off` each exit 0. The record reads `on` after `consent on`, still `on` after `prime report`, and `off` after `consent off`. `on changes the text`: the unattended steps show only on a release candidate with the consent on. `off reads as unset` prints only when both runs exited 0 and their bytes are equal. `disabled exit=0` with `1` line in place of the topic.
- **Expect (negative):** `prime report` leaves the consent record as it was.
- **Trace:** `docs/contract/policies.md` section 1.5 and `docs/contract/config.md` (`guidance.report`). `slopvac prime report` reads the record to choose its text, and shows the unattended steps only on a release candidate with the consent on. A record that is unset or off gives the text for a user who has not opted in (`reporting.json` in the state directory, line 135).

### S6 -- List the harnesses {#S6}

- **Do:** list the harnesses that `setup` supports, in JSON.

```sh
. "$JLIB"
cd "$JROOT/work/j10/p"
sv_run "" list.json "$SLOPVAC" setup --list --format json
"$VENV/bin/python" - <<'EOF'
import json
d = json.load(open("list.json"))
print(d["schema_version"], d["mode"], d["exit"])
for h in d["harnesses"]:
    print(h["name"], h["source"], len(h["files"]), sum("/agents/" in f for f in h["files"]))
EOF
ls -A | grep -c -E '^(AGENTS.md|CLAUDE.md|\.agents)$' || true
```

- **Expect:** `exit=0` and `3 list 0`. Then one line for each harness, in this order: `agents built-in 2 0`, `codex built-in 2 0`, `pi built-in 2 0`, `omp built-in 2 0`, `kiro built-in 2 0`, `claude built-in 3 1` and `opencode built-in 3 1`: only `claude` and `opencode` list a reviewer agent file under an `agents/` directory. The last count is `0`: `--list` writes nothing.
- **Trace:** `docs/reference/cli.md` (`slopvac setup`: `--list`, `--format`), `docs/contract/policies.md` line 435 (`setup --format json` prints the `setup-output` document; a consumer reads `state` and never parses the text report), `schemas/v3/setup-output.schema.json`. Behaviour of 3.0 after #1618.

### S7 -- Install steering into a project {#S7}

- **Do:** write an `AGENTS.md` with a line of your own, run `setup agents`, check it, run it again, and switch to the minimal block.

```sh
. "$JLIB"
J="$JROOT/work/j10"; rm -rf "$J/s7"; mkdir "$J/s7"; cd "$J/s7"; git init -q
printf '# My project\n\nKeep this line.\n' > AGENTS.md
sv_run "setup" o.txt "$SLOPVAC" setup agents
grep -c 'slopvac:begin' AGENTS.md; grep -c 'slopvac:end' AGENTS.md; grep -c 'Keep this line' AGENTS.md
s1=$(wc -c < AGENTS.md); sum=$(find . -type f -not -path './.git/*' -not -name o.txt -exec shasum -a 256 {} + | sort)
sv_run "check" o.txt "$SLOPVAC" setup agents --check
sv_run "again" o.txt "$SLOPVAC" setup agents
[ "$sum" = "$(find . -type f -not -path './.git/*' -not -name o.txt -exec shasum -a 256 {} + | sort)" ] && echo "rerun changed nothing"
sv_run "minimal" o.txt "$SLOPVAC" setup agents --block minimal
[ "$(wc -c < AGENTS.md)" -lt "$s1" ] && echo "minimal is smaller"
find . -type f -not -path './.git/*' -not -name o.txt | sort
```

- **Expect:** `setup exit=0`. `AGENTS.md` holds `1` begin marker, `1` end marker and `1` copy of your line. `check exit=0`, `again exit=0` and `rerun changed nothing`. `minimal exit=0` and `minimal is smaller`. The file list is `./.agents/skills/slopvac-prose/SKILL.md` and `./AGENTS.md`.
- **Expect (negative):** the installer does not touch the text outside the managed block, and `--check` writes no file.
- **Trace:** `docs/reference/cli.md` (`slopvac setup`: `--check`, `--block`), `slopvac prime setup` (`--check`: exit 0 is current), `docs/contract/policies.md` (setup writes only the managed files).

### S8 -- Install the files of each harness {#S8}

- **Do:** for each harness, set up a new project, install it and compare the files that exist with the files that `setup --list --format json` names for it. Install the reviewer agent for `claude` and `opencode` and skip the skill for `codex`.

```sh
. "$JLIB"
J="$JROOT/work/j10"
sv_run "list" "$J/list.json" "$SLOPVAC" setup --list --format json; list_rc=$sv_rc
want() { "$VENV/bin/python" -c 'import json,sys; [print(f) for h in json.load(open(sys.argv[1]))["harnesses"] if h["name"] == sys.argv[2] for f in sorted(h["files"]) if sys.argv[3] == "all" or "/agents/" not in f]' "$J/list.json" "$1" "$2"; }
for h in agents codex pi omp kiro claude opencode; do
  rm -rf "$J/h-$h"; mkdir "$J/h-$h"; cd "$J/h-$h"; git init -q
  sv_run "$h" o.txt "$SLOPVAC" setup "$h"; run_rc=$sv_rc
  find . -type f -not -path './.git/*' -not -name o.txt | sort > "$J/got.txt"
  want "$h" base | sort > "$J/want.txt"
  [ "$list_rc" = 0 ] && [ "$run_rc" = 0 ] && cmp "$J/got.txt" "$J/want.txt" > /dev/null && echo "$h: files match the list" || echo "$h: FILES DIFFER"
done
for h in claude opencode; do
  cd "$J/h-$h"
  sv_run "$h-agent" o.txt "$SLOPVAC" setup "$h" --agent; run_rc=$sv_rc
  find . -type f -not -path './.git/*' -not -name o.txt | sort > "$J/got.txt"
  want "$h" all | sort > "$J/want.txt"
  [ "$list_rc" = 0 ] && [ "$run_rc" = 0 ] && cmp "$J/got.txt" "$J/want.txt" > /dev/null && echo "$h: agent file added" || echo "$h: AGENT FILES DIFFER"
done
rm -rf "$J/h-noskill"; mkdir "$J/h-noskill"; cd "$J/h-noskill"; git init -q
sv_run "noskill" o.txt "$SLOPVAC" setup codex --no-skill
find . -type f -not -path './.git/*' -not -name o.txt | sort
```

- **Expect:** `list exit=0`. Each of the seven first runs prints `<harness> exit=0` and `<harness>: files match the list`: the files of a harness, without the reviewer agent, are the files that the list document names for it. The two `--agent` runs exit 0 and print `claude: agent file added` and `opencode: agent file added`. `noskill exit=0` and the only file is `./AGENTS.md`.
- **Expect (negative):** an install without `--agent` writes no reviewer agent file, and `--no-skill` writes no skill.
- **Trace:** `docs/reference/cli.md` (`slopvac setup`: `--list`, `--agent`: install the reviewer agent file, `--no-skill`), `slopvac prime setup`. The list document is behaviour of 3.0 after #1618.

### S9 -- Check for stale and malformed steering {#S9}

- **Do:** edit the managed block by hand and check, then repair it with `setup`. Delete the end marker and check, then run `setup` again.

```sh
. "$JLIB"
cd "$JROOT/work/j10/s7"
sv_run "before" o.txt "$SLOPVAC" setup agents --block minimal --check
cp AGENTS.md pre-edit.md && sed -i.bak 's/follow it\./Edited by hand./' AGENTS.md && rm AGENTS.md.bak || exit 1
edit_rc=0
cmp -s AGENTS.md pre-edit.md || edit_rc=$?
[ "$edit_rc" = 1 ] && echo "edit changed the file" || { echo "EDIT PROVED NOTHING (cmp status $edit_rc)"; exit 1; }
cp AGENTS.md edited.md
sv_run "stale" o.txt "$SLOPVAC" setup agents --block minimal --check
cmp -s AGENTS.md edited.md && echo "check wrote nothing"
sv_run "repair" o.txt "$SLOPVAC" setup agents --block minimal
sv_run "current" o.txt "$SLOPVAC" setup agents --block minimal --check
sed -i.bak '/slopvac:end/d' AGENTS.md; rm AGENTS.md.bak
cp AGENTS.md before.md
sv_run "malformed" o.txt "$SLOPVAC" setup agents --block minimal --check
sv_run "refused" o.txt "$SLOPVAC" setup agents --block minimal; refused_rc=$sv_rc; grep -c '^error\[steering-malformed\]' o.txt || true
[ "$refused_rc" = 2 ] && cmp AGENTS.md before.md && echo "file unchanged"
```

- **Expect:** `before exit=0` and `edit changed the file` (when the edit runs but `cmp` reports no change or an error, the step prints `EDIT PROVED NOTHING (cmp status N)` and stops; when the copy or the edit itself fails, `set -eu` stops the step before the comparison). `stale exit=1` and `check wrote nothing`. `repair exit=0` and `current exit=0`. `malformed exit=2`. `refused exit=2` with a count of `1` for `error[steering-malformed]`, and `file unchanged`.
- **Expect (negative):** `setup` does not repair a malformed block by itself: it refuses and leaves the file as it was.
- **Trace:** `slopvac prime setup` (`--check`: exit 0 is current, 1 is missing or stale, 2 is malformed; repair a malformed file by hand).

### S10 -- Remove the steering {#S10}

- **Do:** restore a clean project with your own line, install, and remove. Remove it a second time.

```sh
. "$JLIB"
J="$JROOT/work/j10"; rm -rf "$J/s10"; mkdir "$J/s10"; cd "$J/s10"; git init -q
printf '# My project\n\nKeep this line.\n' > AGENTS.md; cp AGENTS.md orig.md
sv_run "install" o.txt "$SLOPVAC" setup agents
sv_run "remove" o.txt "$SLOPVAC" setup agents --remove; remove_rc=$sv_rc
[ "$remove_rc" = 0 ] && cmp AGENTS.md orig.md && echo "your text is back"
test -e .agents/skills/slopvac-prose/SKILL.md && echo "SKILL REMAINS" || echo "skill removed"
sv_run "again" o.txt "$SLOPVAC" setup agents --remove
cmp AGENTS.md orig.md && echo "still your text"
sv_run "check" o.txt "$SLOPVAC" setup agents --check
```

- **Expect:** `install exit=0`. `remove exit=0`, `your text is back` and `skill removed`. `again exit=0` and `still your text`. `check exit=1`, because the managed files are missing.
- **Expect (negative):** `--remove` deletes nothing outside the managed block and the skill.
- **Trace:** `docs/reference/cli.md` (`slopvac setup`: `--remove` removes the managed block, skill and reviewer agent).

### S11 -- Refuse invalid setup calls {#S11}

- **Do:** run setup with no harness, an unknown harness, a reviewer model without `--agent`, and a reviewer model that is not valid for the harness. Compare the files before and after.

```sh
. "$JLIB"
J="$JROOT/work/j10"; rm -rf "$J/s11"; mkdir "$J/s11"; cd "$J/s11"; git init -q
code() { grep -o '^error\[[a-z0-9-]*\]' o.txt | head -1; }
sv_run "none" o.txt "$SLOPVAC" setup; code
sv_run "unknown" o.txt "$SLOPVAC" setup nosuch; code
sv_run "nomodel" o.txt "$SLOPVAC" setup claude --reviewer-model sonnet; code
sv_run "badmodel" o.txt "$SLOPVAC" setup claude --agent --reviewer-model foo-model; code
find . -type f -not -path './.git/*' -not -name o.txt | wc -l | tr -d ' '
```

- **Expect:** each run exits 2. `none` and `unknown` print `error[setup-usage]`: a harness that is neither built in nor a listed recipe is a setup usage error, because the argument also takes `<plugin>:<harness>`. `nomodel` prints `error[usage]`, and `badmodel` prints `error[setup-reviewer-model-format]`. The last count is `0`.
- **Expect (negative):** no refused call writes a file.
- **Trace:** `docs/reference/cli.md` (`slopvac setup`: `<HARNESS>` is required unless `--list` is used; `--reviewer-model`). The `setup-usage` code for an unknown harness is behaviour of 3.0 after #1618 (a bare harness name resolves against the listed recipes).

### S12 -- Plan a review {#S12}

- **Do:** plan the review of three revisions with `--dry-run`: a small change in wording, a change that alters a fact, and a change that rewrites most of a short document. Read the review type of each, and the payload, the scope and the provider flag.

```sh
. "$JLIB"
cd "$JROOT/work/j10/rv"
rt() { "$VENV/bin/python" -c 'import json; d=json.load(open("o.txt")); print(d["schema_version"], d["review_type"], d["uses_provider"])'; }
for f in big-word big-fact; do
  sv_run "$f" o.txt "$SLOPVAC" review $f.md --original big-old.md --dry-run; rt
done
sv_run "short" o.txt "$SLOPVAC" review new.md --original old.md --dry-run; rt
"$VENV/bin/python" -c 'import json; d=json.load(open("o.txt")); print(sorted(d), d["payload"]["kind"], [i["role"] for i in d["payload"]["items"]], d["request"]["task"])'
for t in mechanical update rewrite; do
  sv_run "$t" o.txt "$SLOPVAC" review big-word.md --original big-old.md --type $t --dry-run; rt
done
sv_run "reference" o.txt "$SLOPVAC" review big-word.md --original big-old.md --genre reference --dry-run; rt
sv_run "extra" o.txt "$SLOPVAC" review big-fact.md --original big-old.md --dry-run --extra 2 --scope-approved
"$VENV/bin/python" -c 'import json; d=json.load(open("o.txt")); print(d["scope"]["required"], d["scope"]["extra_budget"])'
ls -A | tr '\n' ' '; echo
```

- **Expect:** every run exits 0. `big-word` prints `3 mechanical False`: the change rewords sentences and changes no literal, negation or fact, and a mechanical review calls no provider (`crates/slopvac-agents/src/review.rs:787`). `big-fact` prints `3 update True`: a changed sentence changes a literal. `short` prints `3 rewrite True`, because the change touches half of the document or more; its keys are `['notices', 'payload', 'reason', 'request', 'review_type', 'reviewer_model_checked', 'schema_version', 'scope', 'stats', 'uses_provider']`, its payload kind is `document` with the roles `['original_document', 'revised_document']`, and the task is `rewrite`. The three typed runs print `3 mechanical False`, `3 update True` and `3 rewrite True`: a type heavier than the change needs is never refused, because only a type that is too light gives `review-type-ineligible` (S13). `reference` prints `3 update True`: a genre with contract weight never runs as `mechanical`. The scope line is `4 7` for `big-fact`: 4 required checks, and a budget of 5 plus half of 4. The listing holds `.git big-fact.md big-old.md big-word.md new.md o.txt old.md slopvac.toml`, and no file that a review wrote.
- **Expect (negative):** a dry run writes no file and calls no provider; `uses_provider` says whether a run without `--dry-run` would.
- **Trace:** `docs/reference/cli.md` (`slopvac review`: `--type` auto picks from the change; `--dry-run` prints the exact payload and calls no provider), `slopvac prime review` (the three types; a genre with contract weight never runs as `mechanical`; the scope rule: 5 checks plus half the required checks, rounded up), `docs/contract/policies.md` (`review --dry-run` prints the exact payload).

### S13 -- Refuse a review plan that does not hold {#S13}

- **Do:** ask for a type that is too light for the change, a scope above the budget, a revision with no original, a file that does not exist and a same-model pair.

```sh
. "$JLIB"
cd "$JROOT/work/j10/rv"
code() { grep -o '^error\[[a-z0-9-]*\]' o.txt | head -1; }
sv_run "light" o.txt "$SLOPVAC" review big-fact.md --original big-old.md --type mechanical --dry-run; code
sv_run "scope" o.txt "$SLOPVAC" review big-fact.md --original big-old.md --dry-run --extra 9; code
sv_run "noorig" o.txt "$SLOPVAC" review new.md --dry-run; code
sv_run "missing" o.txt "$SLOPVAC" review missing.md --original old.md --dry-run; grep -c '^error\[' o.txt
sv_run "same" o.txt "$SLOPVAC" review big-fact.md --original big-old.md --dry-run --reviewer-model m1 --author-model m1
"$VENV/bin/python" -c 'import json; d=json.load(open("o.txt")); print([n["code"] for n in d["notices"]], d["reviewer_model_checked"])'
```

- **Expect:** `light exit=2` with `error[review-type-ineligible]`. `scope exit=2` with `error[review-scope-approval]`. `noorig exit=2` with `error[usage]`. `missing exit=2` with `1` error line. `same exit=0`, and the notice codes include `review-model-same`.
- **Trace:** `slopvac prime review` (scope: ask above the budget, then rerun with `--scope-approved`; "A match adds the notice `review-model-same`"), `docs/reference/cli.md` (`slopvac review`).

### S14 -- Run a review against a live provider {#S14}

- **Do:** with an approved budget of one model call, trust a provider plugin that holds the credentials, set it under `[review]` with a model, and review a revision once. The step starts from a new project, so no earlier config or lock decides the result. S19 runs the same command against a scripted local provider.

```sh
. "$JLIB"
: "${J10_LIVE_PROVIDER:?a provider plugin directory with credentials}"; : "${J10_LIVE_MODEL:?the model name}"
J="$JROOT/work/j10"; rm -rf "$J/s14"; mkdir -p "$J/s14"; cd "$J/s14"; git init -q; printf 'schema_version = 3\n' > slopvac.toml
printf '# Cache\n\nThe cache holds 10 entries. It evicts the oldest entry first.\n' > old.md
printf '# Cache\n\nThe cache holds 20 entries. It evicts the least recently used entry first.\n' > new.md
cp -R "$J10_LIVE_PROVIDER" plug-live
PID=$("$VENV/bin/python" -c 'import tomllib; print(tomllib.load(open("plug-live/slopvac-plugin.toml","rb"))["id"])')
sv_run "add" o.txt "$DENY" "$SLOPVAC" plugins add "$PID" --source plug-live
sv_run "trust" o.txt "$DENY" "$SLOPVAC" plugins trust "$PID"
printf '\n[review]\nprovider = "%s"\nmodel = "%s"\n' "$PID" "$J10_LIVE_MODEL" >> slopvac.toml
rc=0; env -u SLOPVAC_OFFLINE -u SLOPVAC_NO_UPDATE_CHECK "$SLOPVAC" review new.md --original old.md > r.json 2> r.err || rc=$?; echo "review exit=$rc"
"$VENV/bin/python" - "$J10_LIVE_MODEL" <<'PY'
import json, sys
d = json.load(open("r.json"))
print(d["uses_provider"], d["reviewer_model"] == sys.argv[1], isinstance(d["report"], str) and d["report"] != "", sorted(d))
PY
cd "$J"; rm -rf s14
```

- **Expect:** `add exit=0`, `trust exit=0` and `review exit=0`. The Python line starts with `True True True`: the review used the provider, the reviewer model is the one that the run asked for, and the report holds text. The list of keys holds `author_model`, `notices`, `report`, `reviewer_model`, `reviewer_model_checked` and `uses_provider`. The step reads the exit code and the keys of the JSON, never the wording of the model's answer. The last command removes the project and its copy of the credentials.
- **Expect (negative):** no earlier step or config decides the result: the project is new, and the last command removes it.
- **Trace:** `slopvac prime review` (a model provider is a plugin that runs only after `slopvac plugins trust` and a `[review] provider` entry), `docs/contract/policies.md` lines 160-167.
- **Needs:** an approved budget for one live model call per release, a provider plugin directory in `J10_LIVE_PROVIDER` and its model in `J10_LIVE_MODEL`. A run without them records the reason kind `environment`: a validation run makes no live call unless the budget is approved.

### S15 -- List the claims that a revision changed {#S15}

- **Do:** list the claims of a revised document in JSON, compare a document with itself, and list a document that drops a sentence.

```sh
. "$JLIB"
cd "$JROOT/work/j10/rv"
sv_run "json" o.txt "$SLOPVAC" claims new.md --original old.md
"$VENV/bin/python" - <<'EOF'
import json
d = json.load(open("o.txt"))
print(d["schema_version"], d["summary"]["changed"], d["summary"]["added"], d["summary"]["dropped"])
for c in d["claims"]:
    print(c["change"], c["line"], sorted((l["kind"], l["text"]) for l in c["literals_removed"]), sorted((l["kind"], l["text"]) for l in c["literals_added"]))
EOF
sv_run "same" o.txt "$SLOPVAC" claims old.md --original old.md
"$VENV/bin/python" -c 'import json; d=json.load(open("o.txt")); print(len(d["claims"]), len(d["dropped"]))'
printf '# Cache\n\nThe cache holds 10 entries.\n\nSet `size` to change the limit.\n' > drop.md
sv_run "drop" o.txt "$SLOPVAC" claims drop.md --original old.md
"$VENV/bin/python" -c 'import json; d=json.load(open("o.txt")); print(d["summary"]["dropped"], len(d["dropped"]))'
sv_run "text" o.txt "$SLOPVAC" claims new.md --original old.md --format text
sv_run "noorig" o.txt "$SLOPVAC" claims new.md; grep -o '^error\[[a-z0-9-]*\]' o.txt
sv_run "missing" o.txt "$SLOPVAC" claims missing.md --original old.md
```

- **Expect:** `json exit=0` and `3 2 1 0`. The claim lines are `changed 3 [('number', '10')] [('number', '20')]`, `changed 3 [] []` for the eviction sentence, and `added 5 [] [('code', 'ttl'), ('number', '60')]`. `same exit=0` and `0 0`. `drop exit=0` and `1 1`. `text exit=0`. `noorig exit=2` with `error[usage]`, and `missing exit=2`.
- **Expect (negative):** `claims` writes no file and makes no network call.
- **Trace:** `docs/reference/cli.md` (`slopvac claims`: list the claims a revision changed, added or dropped; `--format` `json` or `text`; JSON is the default), `docs/contract/policies.md` line 437 (the claims report, schema `claims`).

### S16 -- Read the onboarding text {#S16}

- **Do:** snapshot the project directory (every path with the SHA-256 of its content), print the onboarding text, snapshot again, run it a second time and snapshot a third time.

```sh
. "$JLIB"
cd "$JROOT/work/j10/p"
snap() { find . -type f -exec shasum -a 256 {} + | sort -k 2 > "../$1"; }
snap snap0.txt
sv_run "" ../onboard.txt "$SLOPVAC" onboard; first_rc=$sv_rc; wc -l < ../onboard.txt | tr -d ' '
snap snap1.txt
sv_run "again" ../onboard.txt "$SLOPVAC" onboard; again_rc=$sv_rc
snap snap2.txt
[ "$first_rc" = 0 ] && [ "$again_rc" = 0 ] && cmp ../snap0.txt ../snap1.txt && cmp ../snap1.txt ../snap2.txt && echo "no file written"
```

- **Expect:** the run exits 0 and prints at least one line. `again exit=0`. The last line is `no file written`, which the step prints only when both runs exit 0 and the three snapshots (paths and content hashes) are identical: neither run creates, changes or removes a file, including `slopvac.toml`. The step writes its own output and snapshots outside the project directory, so that they are not part of the comparison.
- **Expect (negative):** `onboard` writes no file.
- **Trace:** `docs/reference/cli.md` (`slopvac onboard`: print the agent onboarding text), `crates/slopvac/src/onboard.rs`.

### S17 -- Read each setup outcome as JSON {#S17}

- **Do:** in a new project with a line of your own, run `setup agents --format json` to install, again, to check, after a hand edit, to remove and to check again. Then delete the end marker and install.

```sh
. "$JLIB"
J="$JROOT/work/j10"; rm -rf "$J/s17"; mkdir "$J/s17"; cd "$J/s17"; git init -q
printf '# My project\n\nKeep this line.\n' > AGENTS.md
st() {
  rc=0; "$SLOPVAC" setup agents --block minimal --format json "$@" > j.json 2> j.err || rc=$?
  "$VENV/bin/python" - "$rc" "$*" <<'EOF'
import json, sys
d = json.load(open("j.json"))
print(sys.argv[2] or "apply", sys.argv[1], d["schema_version"], d["mode"], d["exit"], [(f["path"], f["state"]) for f in d["files"]])
EOF
}
st; st; st --check
sed -i.bak 's/follow it\./Edited by hand./' AGENTS.md; rm AGENTS.md.bak
st --check; st; st --remove; st --check
printf '# My project\n\nKeep this line.\n<!-- slopvac:begin -->\n' > AGENTS.md
rc=0; "$SLOPVAC" setup agents --format json > j.json 2> j.err || rc=$?; echo "malformed exit=$rc"; wc -c < j.json | tr -d ' '; grep -o '^error\[[a-z0-9-]*\]' j.err
```

- **Expect:** the lines are, in order:
  - `apply 0 3 apply 0 [('./AGENTS.md', 'committed'), ('./.agents/skills/slopvac-prose/SKILL.md', 'committed')]`
  - `apply 0 3 apply 0 [('./AGENTS.md', 'unchanged'), ('./.agents/skills/slopvac-prose/SKILL.md', 'unchanged')]`
  - `--check 0 3 check 0 [('./AGENTS.md', 'current'), ('./.agents/skills/slopvac-prose/SKILL.md', 'current')]`
  - `--check 1 3 check 1 [('./AGENTS.md', 'stale'), ('./.agents/skills/slopvac-prose/SKILL.md', 'current')]`
  - `apply 0 3 apply 0 [('./AGENTS.md', 'committed'), ('./.agents/skills/slopvac-prose/SKILL.md', 'unchanged')]`
  - `--remove 0 3 remove 0 [('./AGENTS.md', 'removed'), ('./.agents/skills/slopvac-prose/SKILL.md', 'removed')]`
  - `--check 1 3 check 1 [('./AGENTS.md', 'missing'), ('./.agents/skills/slopvac-prose/SKILL.md', 'missing')]`

  The `exit` field always equals the exit code. `malformed exit=2`, `0` bytes on standard output and `error[steering-malformed]` on standard error.
- **Expect (negative):** a refused run prints no partial document, and `--check` writes no file.
- **Trace:** `docs/contract/policies.md` line 435 (the `setup-output` document: `mode`, and each file with its `action`, `path`, `needs_allow_path` and `state`; a consumer reads `state` and never parses the text report), `schemas/v3/setup-output.schema.json` (`FileState`), `crates/slopvac-agents/src/setup_output.rs`. Behaviour of 3.0 after #1618.

### S18 -- Refuse a plugin recipe that no hook serves {#S18}

- **Do:** in an empty project, ask `setup` for a plugin recipe `<plugin>:<harness>` that `[hooks] recipes` does not list, with and without `--apply`. Pass the recipe options `--apply` and `--allow-path` to a built-in harness, and `--list` with a harness.

```sh
. "$JLIB"
J="$JROOT/work/j10"; rm -rf "$J/s18"; mkdir "$J/s18"; cd "$J/s18"; git init -q; printf 'schema_version = 3\n' > slopvac.toml
code() { grep -o '^error\[[a-z0-9-]*\]' o.txt | head -1; }
sv_run "recipe" o.txt "$DENY" "$SLOPVAC" setup acme:agents; code
sv_run "recipe apply" o.txt "$DENY" "$SLOPVAC" setup acme:agents --apply; code
sv_run "apply" o.txt "$DENY" "$SLOPVAC" setup agents --apply; code
sv_run "allow" o.txt "$DENY" "$SLOPVAC" setup agents --allow-path AGENTS.md; code
sv_run "list" o.txt "$DENY" "$SLOPVAC" setup --list agents; code
find . -type f -not -path './.git/*' -not -name o.txt | sort
```

- **Expect:** `recipe exit=2` and `recipe apply exit=2`, each with `error[hook-not-allowed]`: a recipe runs only for a hook that `[hooks] recipes` lists. `apply exit=2` and `allow exit=2`, each with `error[setup-recipe-only]`. `list exit=2` with `error[usage]`. The file list holds only `./slopvac.toml`.
- **Expect (negative):** no refused call writes a file or starts a plugin process.
- **Trace:** `docs/contract/config.md` section 1.3.4 (`recipes` lists the recipe hooks that `setup` may run; a selector that names an unlisted hook exits 2 with `hook-not-allowed`), `docs/reference/cli.md` (`slopvac setup`: `--apply`, `--allow-path`, `--diff` act on a plugin recipe), `crates/slopvac/src/rule_catalog/messages.rs:93`. Behaviour of 3.0 after #1611 and #1618.

### S19 -- Run a review against a scripted local provider {#S19}

- **Do:** build two scripted provider plugins in a new project: `provp` answers with the model that the host asked for, and `provm` answers with another model. Trust both, name `provp` under `[review] provider` and run the review. Then override the reviewer model, set the author model equal to it, switch the provider to `provm`, remove the model, and remove the provider. The spawn runs with the offline guard unset and every proxy variable set to a closed port, because `"$DENY"` cannot start a plugin on Linux (G3).

```sh
. "$JLIB"
J="$JROOT/work/j10"; rm -rf "$J/s19"; mkdir "$J/s19"; cd "$J/s19"; git init -q; printf 'schema_version = 3\n' > slopvac.toml
JPLUG="$(dirname "$JFIX")/jplugin.py"
printf '# Cache\n\nThe cache holds 10 entries. It evicts the oldest entry first.\n' > old.md
printf '# Cache\n\nThe cache holds 20 entries. It evicts the least recently used entry first.\n' > new.md
prov() {
  "$SLOPVAC" plugins new "$1" --dir "plug/$1" > /dev/null
  rm -f "plug/$1/categories/"*.json; rmdir "plug/$1/categories"
  printf 'schema_version = 3\nid = "%s"\nversion = "0.1.0"\nslopvac_api = 1\nkind = "code"\ndescription = "A provider."\n\n[plugin]\nnetwork = false\nhooks = [{ kind = "provider", id = "prov" }]\nfeatures = { required = [], optional = [] }\ncommand = "run"\n' "$1" > "plug/$1/slopvac-plugin.toml"
  cp "$JPLUG" "plug/$1/jplugin.py"
  printf '#!/bin/sh\nexec "%s" "${0%%/*}/jplugin.py"\n' "$VENV/bin/python" > "plug/$1/run"; chmod 755 "plug/$1/run"
  printf '{"name": "%s", "hooks": [{"kind": "provider", "id": "prov"}], "results": {}, "text": "The numbers match."%s}\n' "$1" "$2" > "plug/$1/spec.json"
  sv_run "add $1" o.txt "$DENY" "$SLOPVAC" plugins add "$1" --source "plug/$1"
  sv_run "trust $1" o.txt "$DENY" "$SLOPVAC" plugins trust "$1"
}
prov provp ''; prov provm ', "returned_model": "other"'
printf '\n[review]\nprovider = "provp"\nmodel = "m1"\nauthor_model = "m2"\n' >> slopvac.toml
RV() { env -u SLOPVAC_OFFLINE -u SLOPVAC_NO_UPDATE_CHECK HTTPS_PROXY=http://127.0.0.1:9 HTTP_PROXY=http://127.0.0.1:9 ALL_PROXY=http://127.0.0.1:9 "$SLOPVAC" review new.md --original old.md "$@"; }
show() { "$VENV/bin/python" -c 'import json; d=json.load(open("o.txt")); print(d["uses_provider"], d["reviewer_model_checked"], d["reviewer_model"], d["author_model"], sorted({n["code"] for n in d["notices"]}), "The numbers match." in d["report"])'; }
code() { grep -o '^error\[[a-z0-9-]*\]' o.txt | head -1; }
sv_run "run" o.txt RV; show
sv_run "override" o.txt RV --reviewer-model m3; show
sv_run "same" o.txt RV --author-model m1; show
sed -i.bak 's/^provider = .*/provider = "provm"/' slopvac.toml; rm slopvac.toml.bak
sv_run "mismatch" o.txt RV; show
sed -i.bak '/^model = /d' slopvac.toml; rm slopvac.toml.bak
sv_run "no model" o.txt RV; code
sed -i.bak '/^provider = /d' slopvac.toml; rm slopvac.toml.bak
sv_run "no provider" o.txt RV --reviewer-model m1; code
```

- **Expect:** `add provp exit=0`, `trust provp exit=0`, `add provm exit=0` and `trust provm exit=0`. `run exit=0` and the line `True True m1 m2 [] True`: the review calls the provider, the reviewer model `m1` differs from the author model `m2`, the provider returned the requested model, and the report holds the provider's text. `override exit=0` and the line `True True m3 m2 [] True`: the flag beats `[review] model`. `same exit=0` and the line `True True m1 m1 ['review-model-same'] True`: the run goes on, and the notice says that the reviewer is not an independent check. `mismatch exit=0` and the line `True True m1 m2 ['review-model-reported-mismatch'] True`: the provider reported `other` for the items, so the review stays complete and an `info` notice says that the reviewer model is unverified. `no model exit=2` with `error[review-model-missing]`. `no provider exit=2` with `error[review-provider-missing]`.
- **Expect (negative):** no run reaches a registry or a model host, because the provider is a local script. The two refused runs print no report.
- **Trace:** `docs/contract/policies.md` lines 160-167 (a provider is a trusted plugin named under `[review] provider`; the reviewer model comes from `--reviewer-model` or `[review] model`; `review-model-missing` before the provider starts), `docs/contract/plugin-protocol.md` section 5.1 (`provider/complete`) and line 143 (the provider reports its model), `docs/reference/cli.md` (`review --reviewer-model`, `--author-model`).

### S20 -- Plan, apply and remove a plugin recipe {#S20}

- **Do:** build a scripted recipe plugin that plans two files, `notes/recipe.md` and `.github/workflows/slop.yml`. Trust it and list `rcp:rec` under `[hooks] recipes`. Plan with `--diff --root`, with and without `--allow-path` for the workflow file, apply, apply again with `--allow-path`, and remove with the journal, without and with the flag.

```sh
. "$JLIB"
J="$JROOT/work/j10"; rm -rf "$J/s20"; mkdir "$J/s20"; cd "$J/s20"; git init -q; printf 'schema_version = 3\n' > slopvac.toml
JPLUG="$(dirname "$JFIX")/jplugin.py"
"$SLOPVAC" plugins new rcp --dir plug/rcp > /dev/null
rm -f plug/rcp/categories/*.json; rmdir plug/rcp/categories
printf 'schema_version = 3\nid = "rcp"\nversion = "0.1.0"\nslopvac_api = 1\nkind = "code"\ndescription = "A recipe."\n\n[plugin]\nnetwork = false\nhooks = [{ kind = "recipe", id = "rec", harnesses = ["agents"] }]\nfeatures = { required = [], optional = [] }\ncommand = "run"\n' > plug/rcp/slopvac-plugin.toml
cp "$JPLUG" plug/rcp/jplugin.py
printf '#!/bin/sh\nexec "%s" "${0%%/*}/jplugin.py"\n' "$VENV/bin/python" > plug/rcp/run; chmod 755 plug/rcp/run
printf '{"name": "rcp", "hooks": [{"kind": "recipe", "id": "rec", "harnesses": ["agents"]}], "results": {"recipe/plan": {"files": [{"path": "notes/recipe.md", "action": "write", "content": "recipe\\n"}, {"path": ".github/workflows/slop.yml", "action": "write", "content": "on: push\\n"}]}}}\n' > plug/rcp/spec.json
sv_run "validate" o.txt "$SLOPVAC" plugins validate plug/rcp
sv_run "add" o.txt "$DENY" "$SLOPVAC" plugins add rcp --source plug/rcp
sv_run "trust" o.txt "$DENY" "$SLOPVAC" plugins trust rcp
printf '\n[hooks]\nrecipes = ["rcp:rec"]\n' >> slopvac.toml
code() { grep -o '^error\[[a-z0-9-]*\]' o.txt | head -1; }
files() { find . -type f -not -path './.git/*' -not -path './plug/*' -not -path './.slopvac/*' -not -name o.txt -not -name slopvac.toml | sort | tr '\n' ' '; echo; }
SU() { env HTTPS_PROXY=http://127.0.0.1:9 "$SLOPVAC" --offline setup "$@"; }
sv_run "plan" o.txt SU rcp:agents --diff --root .; code; files
sv_run "plan allowed" o.txt SU rcp:agents --diff --root . --allow-path .github/workflows/slop.yml; code; files
sv_run "apply" o.txt SU rcp:agents --apply --root .; code; files
sv_run "allow" o.txt SU rcp:agents --apply --root . --allow-path .github/workflows/slop.yml; code; files
sv_run "remove" o.txt SU rcp:agents --remove --root .; code; files
sv_run "remove allowed" o.txt SU rcp:agents --remove --root . --allow-path .github/workflows/slop.yml; code; files
```

- **Expect:** `validate exit=0`, `add exit=0` and `trust exit=0`. `plan exit=2` with `error[recipe-path-needs-allow]`, and an empty file list: the path policy runs when the plan is checked, so a plan that holds a file the policy holds back is refused before anything is shown. `plan allowed exit=0`, no error code and an empty file list: with the flag the plan writes nothing. `apply exit=2` with `error[recipe-path-needs-allow]`, and an empty file list. `allow exit=0` and the list `./.github/workflows/slop.yml ./notes/recipe.md`. `remove exit=2` with `error[recipe-path-needs-allow]`: removing a file on an `--allow-path` row needs the same flag again, and the list keeps `./.github/workflows/slop.yml`. `remove allowed exit=0` and an empty list: the journal names the files the recipe wrote, and removal deletes exactly those.
- **Expect (negative):** the `apply` without `--allow-path` leaves no `notes/recipe.md`: the refusal comes before the first write.
- **Trace:** `docs/reference/cli.md` (`slopvac setup`: `--apply`, `--diff`, `--allow-path`, `--remove`, `--root`), `docs/contract/plugin-protocol.md` section 11 (the setup journal and `recipe-path-needs-allow`, `recipe-remove-unowned`), `docs/reference/error-codes.json` (`recipe-path-needs-allow`). Behaviour of 3.0 after #1611 and #1618.

### S21 -- Keep the level, the project notes and the plugin notes apart {#S21}

- **Do:** print the base guide without a `[guidance]` table, with `[guidance] level = "standard"`, and with `--level default`. Write `.slopvac/PRIME.md`, print the guide, print a topic, and replace the notes file by a link. Then list a data plugin that ships a `prime` snippet and trusts it.

```sh
. "$JLIB"
J="$JROOT/work/j10"; rm -rf "$J/s21"; mkdir "$J/s21"; cd "$J/s21"; git init -q; printf 'schema_version = 3\n' > slopvac.toml
sv_run "none" base.txt "$SLOPVAC" prime
sv_run "default" def.txt "$SLOPVAC" prime --level default; cmp base.txt def.txt && echo "default equals none"
printf 'schema_version = 3\n\n[guidance]\nlevel = "standard"\n' > std.toml
sv_run "standard" std.txt "$SLOPVAC" prime --config std.toml; cmp base.txt std.txt && echo "standard equals none"
mkdir .slopvac; printf 'Project marker line.\n' > .slopvac/PRIME.md
sv_run "notes" n.txt "$SLOPVAC" prime; grep -c '^## Project notes' n.txt; grep -c 'Project marker line' n.txt
head -c "$(wc -c < base.txt)" n.txt | cmp - base.txt && echo "built-in text first and whole"
sv_run "topic" t.txt "$SLOPVAC" prime write; grep -c 'Project marker line' t.txt || true
rm .slopvac/PRIME.md; ln -s ../base.txt .slopvac/PRIME.md
sv_run "link" l.txt "$SLOPVAC" prime; grep -c 'prime-override-symlink' l.txt
grep -c 'Project notes' l.txt || true
rm .slopvac/PRIME.md
"$SLOPVAC" plugins new notep --dir plug/notep > /dev/null
mkdir plug/notep/prime; printf 'Plugin marker line.\n' > plug/notep/prime/notes.md
sed -i.bak 's#^categories = .*#categories = ["categories/*.json"]\nprime = ["prime/*.md"]#' plug/notep/slopvac-plugin.toml; rm plug/notep/slopvac-plugin.toml.bak
sv_run "validate" o.txt "$SLOPVAC" plugins validate plug/notep
sv_run "add" o.txt "$DENY" "$SLOPVAC" plugins add notep --source plug/notep
sv_run "trust" o.txt "$DENY" "$SLOPVAC" plugins trust notep
sv_run "plugin notes" p.txt "$SLOPVAC" prime; grep -c '^## Plugin notes' p.txt; grep -c 'Plugin marker line' p.txt
head -c "$(wc -c < base.txt)" p.txt | cmp - base.txt && echo "built-in text first and whole"
sv_run "plugin topic" q.txt "$SLOPVAC" prime write; grep -c 'Plugin marker line' q.txt || true
```

- **Expect:** `none exit=0`. `default equals none` and `standard equals none`: `standard` is the level that applies with no `[guidance]` table, and the flag spells it `default`. `notes exit=0`, then `1`, `1` and `built-in text first and whole`: the built-in text comes first and stays whole, and the notes follow under one `## Project notes` heading. `topic exit=0` and `0`: a named topic prints no notes. `link exit=0`, then `1` and `0`: a notes file that is a link is ignored with the notice `prime-override-symlink`, and no notes appear. `validate exit=0`, `add exit=0`, `trust exit=0`. `plugin notes exit=0`, then `1`, `1` and `built-in text first and whole`. `plugin topic exit=0` and `0`.
- **Expect (negative):** no step asserts a paragraph of the guidance. No run writes a file, and a refused notes file does not change the built-in text.
- **Trace:** `docs/contract/config.md` line 290 (`guidance.level` defaults to `standard`), `docs/contract/threat-model.md` lines 492-499 (`.slopvac/PRIME.md`), `docs/contract/plugins.md` lines 28-36 (plugin `prime` snippets).

## Success criteria

- SC1: Every command of S1 to S5 and S16 exits 0, except the refusals that their Expects name (S2 `unknown`, S3 `bad`, S4 `bad`), which exit 2. No command writes a file in the project, and the 8 topics of S2 each print a heading.
- SC2: S3 gives 3 distinct sizes in the order minimal, default, full, and the flag beats the config.
- SC3: S8 gives 7 of 7 harnesses whose files equal the `--list` row, and 2 of 2 `--agent` installs add the reviewer file.
- SC4: S7, S9 and S10 leave the text of the user outside the managed block byte for byte as it was.
- SC5: S12 gives 3 of 3 automatic review types for the three revisions and keeps each of the 3 explicit types it is given. S13 gives 4 of 4 refusals with exit 2, and its plan with the same model on both sides exits 0 with a notice.
- SC6: Only S14 calls a hosted model provider, once per release with an approved budget. S19 gives 6 of 6 runs with the documented result against a scripted local provider, and 0 runs reach a model host.
- SC7: S17 gives 7 of 7 setup documents whose `exit` equals the exit code and whose file states match the Expect. S18 gives 5 of 5 refusals with exit 2 and no file written.
- SC8: S20 plans 0 files, refuses the workflow file without `--allow-path` with 0 files written, writes both with it and removes both. S21 gives the same bytes for no `[guidance]` table, `level = "standard"` and `--level default`, and the notes follow the built-in text under their own heading.

## Known gaps

- G1: `review` without `--dry-run` against a hosted model is never run in a forecast run (S14). S19 covers the provider path with a scripted local provider, the `[review]` settings and the model notices. Unconfirmed.
- G2: The text of the guidance is checked by headings, counts and sizes. The accuracy of each sentence against the behaviour of the binary is not covered. Unconfirmed.
- G3: `setup` with a symlinked steering file or a read-only directory, and `init --harness` (J06), are not covered. S19 and S20 run the spawn with the offline guard (S20) or with every proxy variable set to a closed port (S19), not under `"$DENY"`. The wrapper no longer changes directory owners on Linux (bead `slopvac-8l4.23.201`), so the next run can move them under `"$DENY"`; that rerun has not happened. Unconfirmed.
- G4: The documents give no exit code for `claims` or `review` with a file that does not exist. S13 and S15 assert exit 2 only. Unconfirmed.
- G6: The level names differ: the flag takes `minimal`, `default` and `full`, and `docs/contract/config.md` names the config value `standard`. S3 uses `full` and `minimal`, which both sides accept. Whether `default` and `standard` are one level is open. Unconfirmed.
- G7: S12 runs `--type update` and `--type rewrite` on a small wording change only. The documents do not say when `--type update` is too light for a change, so a refusal of `update` is not covered. Unconfirmed.
- G8: A listed recipe that claims `pi` takes the bare name `slopvac setup pi`: the command then plans through the recipe and, by default, prints the plan and changes no file (`--apply` carries out its file changes), and `slopvac setup agents` selects the built-in files. S8 and the harness list run only the built-in `pi`, which writes the files of `agents`. The recipe case needs a trusted recipe plugin that claims `pi` and is not covered here. Unconfirmed (PR #1702).
- G5: Resolved by S21: the notes of `.slopvac/PRIME.md` and the plugin notes are covered, and no step asserts a paragraph of them.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
- **Δ2** 2026-12-22 · S6, S8, S11, +S17, +S18 · behavior-change
  `setup --format json` prints the `setup-output` document (mode, harnesses, and each file with its state). `setup <plugin>:<harness>` runs a plugin recipe that `[hooks] recipes` lists, with `--apply`, `--allow-path` and `--diff`. Those options are refused for a built-in harness, and an unknown harness name is `setup-usage`.
  Evidence: PR #1611 (setup safety for plugin recipes), #1618 (setup apply, `--format json`), `docs/contract/policies.md` line 435, `docs/contract/config.md` section 1.3.4 · by: coder agent (intent-gated)
- **Δ3** 2026-12-24 · S14 · behavior-change
  S14 runs a live-provider review from a new project when the run has the budget and a provider plugin. Each starts from a reset directory and asserts on the exit code and structured fields.
  Evidence: review of PR #1650 · by: journey-scribe (intent-gated)
