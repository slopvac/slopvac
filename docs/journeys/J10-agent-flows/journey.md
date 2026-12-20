---
id: J10
title: Guide an agent through writing and review
version: 1
status: draft
last_reviewed: 2026-12-13
actors: [agent]
surfaces: [prime, setup, review, claims, onboard]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/reference/cli.md, docs/contract/policies.md, docs/contract/config.md, docs/guides/choosing-review-models.md, CHANGELOG.md]
---

## Goal

An agent reads slopvac guidance, installs project steering for its harness, and plans a review of a revision. Done means each command prints or writes the documented output for each topic, level, harness and review type, each refusal exits 2 with its code, and no step calls a model provider.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$VENV` and `$SLOPVAC` from that recipe.
- P2: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh` in the checkout under test. The steps source it. It defines `sv_run LABEL OUT CMD...`, which runs `CMD` with standard output and standard error in the file `OUT`, prints `LABEL exit=N` (`exit=N` for an empty label) and never stops the `set -e` session. A step filters `OUT` after it, so a pipe never hides the exit status of the CLI.
- P3: Steps S1 to S16 run in order, each in a directory under `$JROOT/work/j10`. The project `p` holds a `slopvac.toml` with `schema_version = 3`, and the project `rv` holds an old and a new version of a short document and a long one. This block creates both:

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

- P4: The review type and claims steps (S12, S13, S15) make no model call. S14 does not run: it needs a paid model provider.

- P5: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 — Read the base guidance {#S1}

- **Do:** print the base guide in a project, and list the directory afterwards.

```sh
. "$JLIB"
cd "$JROOT/work/j10/p"
sv_run "" o.txt "$SLOPVAC" prime; head -3 o.txt
grep -c '^## ' o.txt
ls -A | tr '\n' ' '; echo
```

- **Expect:** the run prints `exit=0`. The first line of the guide is `# Slopvac agent guidance`, and the third line names the binary version `3.0.0-rc.N` and tells the reader to run `slopvac prime` again after compaction. The guide has at least `2` second-level sections. The directory holds `.git o.txt slopvac.toml` and nothing else: `o.txt` is the output file of the step.
- **Expect (negative):** `prime` writes no file and creates no `.slopvac` directory.
- **Trace:** `docs/reference/cli.md` (`slopvac prime`: print guidance for agents, one topic at a time), `docs/contract/policies.md` section 1 (`prime` reads local files only).

### S2 — Read each topic {#S2}

- **Do:** print each of the eight topics, then an unknown topic.

```sh
. "$JLIB"
cd "$JROOT/work/j10/p"
for t in write review report diagrams configure migrate setup rules; do
  sv_run "$t" o.txt "$SLOPVAC" prime "$t"; head -1 o.txt; wc -l < o.txt | tr -d ' '
done
sv_run "unknown" o.txt "$SLOPVAC" prime nosuch; head -2 o.txt
```

- **Expect:** each topic prints `<topic> exit=0` and a first line that is a Markdown heading (one `#` and a space) that names the topic: `# Prime: write`, `# Prime: review`, `# Prime: report`, `# Prime: diagrams`, `# Prime: configure`, `# Prime: setup` and `# Prime: rules`, and for `migrate` a heading that holds `Migrate`. Each topic holds more than `5` lines. `unknown exit=2` with `error[usage]`, and the second line lists the eight topics as the possible values.
- **Trace:** `docs/reference/cli.md` (`slopvac prime`), `slopvac prime --help` (the eight topics).

### S3 — Choose the detail level {#S3}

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

### S4 — Read the review steps for each type {#S4}

- **Do:** print the review topic with no type, then once for each type.

```sh
. "$JLIB"
cd "$JROOT/work/j10/p"
sv_run "none" rt-none.txt "$SLOPVAC" prime review
grep -c 'Steps for' rt-none.txt || true
for t in mechanical update rewrite; do
  sv_run "$t" o.txt "$SLOPVAC" prime review --type "$t"; grep '^## Steps for' o.txt
done
sv_run "bad" o.txt "$SLOPVAC" prime review --type nosuch; head -1 o.txt
```

- **Expect:** `none exit=0`, and the run without a type prints no `Steps for` heading, and the count is `0`: it prints the type picker. Each typed run prints `<type> exit=0` and the heading `## Steps for <type>` with the type that it was given. `bad exit=2` with `error[usage]`.
- **Trace:** `docs/reference/cli.md` (`slopvac prime`: `--type` is the review type, for the review topic), `slopvac prime review` (the three types and "Run `slopvac prime review --type <type>` for the steps of one type").

### S5 — Let the report topic follow the recorded consent {#S5}

- **Do:** print the report topic with the consent unset, with it on, and with it off again. Print it with a config that turns the report guidance off.

```sh
. "$JLIB"
cd "$JROOT/work/j10/p"
sv_run "unset" rc-unset.txt "$SLOPVAC" prime report; unset_rc=$sv_rc
sv_run "on" o.txt "$SLOPVAC" report consent on; cat o.txt
sv_run "prime-on" rc-on.txt "$SLOPVAC" prime report
grep -c -i 'unattended' rc-unset.txt || true
grep -c -i 'unattended' rc-on.txt
sv_run "off" o.txt "$SLOPVAC" report consent off; cat o.txt
sv_run "prime-off" rc-off.txt "$SLOPVAC" prime report; prime_rc=$sv_rc
[ "$unset_rc" = 0 ] && [ "$prime_rc" = 0 ] && cmp rc-unset.txt rc-off.txt && echo "off reads as unset"
printf 'schema_version = 3\n[guidance]\nreport = "off"\n' > repoff.toml
sv_run "disabled" o.txt "$SLOPVAC" prime report --config repoff.toml; cat o.txt
```

- **Expect:** the count for the unset consent is `0`, and the count for the consent on is at least `1`: the unattended steps show only on a release candidate with the consent on. `unset`, `on`, `prime-on`, `off` and `prime-off` each exit 0. `off reads as unset` prints only when both runs exited 0 and their bytes are equal. `disabled exit=0` and one line that says that `prime report` is disabled by `[guidance] report = "off"`.
- **Expect (negative):** `prime report` leaves the consent record as it was: after the last `consent off`, the record still says off.
- **Trace:** `docs/contract/policies.md` section 1.5 (`slopvac prime report` reads the record to choose its text and shows the unattended steps only on a release candidate with the consent on; a record that is unset or off gives the text for a user who has not opted in), `docs/contract/config.md` (`guidance.report`).

### S6 — List the harnesses {#S6}

- **Do:** list the harnesses that `setup` supports.

```sh
. "$JLIB"
cd "$JROOT/work/j10/p"
sv_run "" o.txt "$SLOPVAC" setup --list; cat o.txt
awk '{print $1}' o.txt | tr '\n' ' '; echo
ls -A | tr '\n' ' '; echo
```

- **Expect:** the run exits 0 and prints one row for each of `agents`, `codex`, `omp`, `kiro`, `claude` and `opencode`, in that order, with the files that the harness uses. The rows for `claude` and `opencode` name a reviewer agent file under an `agents/` directory. The listing of the directory holds no `AGENTS.md`, `CLAUDE.md` or `.agents`: `--list` writes nothing.
- **Trace:** `docs/reference/cli.md` (`slopvac setup`: `--list` lists the supported harnesses), `slopvac prime setup` (the six harnesses).

### S7 — Install steering into a project {#S7}

- **Do:** write an `AGENTS.md` with a line of your own, run `setup agents`, check it, run it again, and switch to the minimal block.

```sh
. "$JLIB"
J="$JROOT/work/j10"; rm -rf "$J/s7"; mkdir "$J/s7"; cd "$J/s7"; git init -q
printf '# My project\n\nKeep this line.\n' > AGENTS.md
sv_run "setup" o.txt "$SLOPVAC" setup agents; cat o.txt
grep -c 'slopvac:begin' AGENTS.md; grep -c 'slopvac:end' AGENTS.md; grep -c 'Keep this line' AGENTS.md
wc -c < AGENTS.md | tr -d ' '
sv_run "check" o.txt "$SLOPVAC" setup agents --check; cat o.txt
sv_run "again" o.txt "$SLOPVAC" setup agents; cat o.txt
sv_run "minimal" o.txt "$SLOPVAC" setup agents --block minimal; cat o.txt
wc -c < AGENTS.md | tr -d ' '
find . -type f -not -path './.git/*' -not -name o.txt | sort
```

- **Expect:** `setup exit=0` and the two files `./AGENTS.md` and `./.agents/skills/slopvac-prose/SKILL.md` reported as updated. `AGENTS.md` holds one begin marker, one end marker and your line. `check exit=0` with both files `current`. `again exit=0` with both files `unchanged`. After `--block minimal` the size of `AGENTS.md` is smaller than after the first run. The file list is `./.agents/skills/slopvac-prose/SKILL.md` and `./AGENTS.md`.
- **Expect (negative):** the installer does not touch the text outside the managed block, and `--check` writes no file.
- **Trace:** `docs/reference/cli.md` (`slopvac setup`: `--check`, `--block`), `slopvac prime setup` (`--check`: exit 0 is current), `docs/contract/policies.md` (setup writes only the managed files).

### S8 — Install the files of each harness {#S8}

- **Do:** for each harness, set up a new project, install it and compare the files that exist with the files that `--list` names for it. Install the reviewer agent for `claude` and `opencode` and skip the skill for `codex`.

```sh
. "$JLIB"
J="$JROOT/work/j10"
sv_run "list" "$J/list.txt" "$SLOPVAC" setup --list; list_rc=$sv_rc
for h in agents codex omp kiro claude opencode; do
  rm -rf "$J/h-$h"; mkdir "$J/h-$h"; cd "$J/h-$h"; git init -q
  sv_run "$h" o.txt "$SLOPVAC" setup "$h"; run_rc=$sv_rc
  find . -type f -not -path './.git/*' -not -name o.txt | sort > "$J/got.txt"
  awk -v h="$h" '$1 == h { for (i = 2; i <= NF; i++) print $i }' "$J/list.txt" | grep -v '/agents/' | sort > "$J/want.txt"
  [ "$list_rc" = 0 ] && [ "$run_rc" = 0 ] && cmp "$J/got.txt" "$J/want.txt" > /dev/null && echo "$h: files match the list" || echo "$h: FILES DIFFER"
done
for h in claude opencode; do
  cd "$J/h-$h"
  sv_run "$h-agent" o.txt "$SLOPVAC" setup "$h" --agent; run_rc=$sv_rc
  find . -type f -not -path './.git/*' -not -name o.txt | sort > "$J/got.txt"
  awk -v h="$h" '$1 == h { for (i = 2; i <= NF; i++) print $i }' "$J/list.txt" | sort > "$J/want.txt"
  [ "$list_rc" = 0 ] && [ "$run_rc" = 0 ] && cmp "$J/got.txt" "$J/want.txt" > /dev/null && echo "$h: agent file added" || echo "$h: AGENT FILES DIFFER"
done
rm -rf "$J/h-noskill"; mkdir "$J/h-noskill"; cd "$J/h-noskill"; git init -q
sv_run "noskill" o.txt "$SLOPVAC" setup codex --no-skill; cat o.txt
find . -type f -not -path './.git/*' -not -name o.txt | sort
```

- **Expect:** `list exit=0`. Each of the six first runs prints `<harness> exit=0` and `<harness>: files match the list`: the files of a harness, without the reviewer agent, are the files that `--list` names for it. The two `--agent` runs exit 0 and print `claude: agent file added` and `opencode: agent file added`. `noskill exit=0` and the only file is `./AGENTS.md`.
- **Expect (negative):** an install without `--agent` writes no reviewer agent file, and `--no-skill` writes no skill.
- **Trace:** `docs/reference/cli.md` (`slopvac setup`: `--list`, `--agent`: install the reviewer agent file, `--no-skill`), `slopvac prime setup`.

### S9 — Check for stale and malformed steering {#S9}

- **Do:** edit the managed block by hand and check, then repair it with `setup`. Delete the end marker and check, then run `setup` again.

```sh
. "$JLIB"
cd "$JROOT/work/j10/s7"
sv_run "before" o.txt "$SLOPVAC" setup agents --block minimal --check; head -1 o.txt
cp AGENTS.md pre-edit.md && sed -i.bak 's/follow it\./Edited by hand./' AGENTS.md && rm AGENTS.md.bak || exit 1
edit_rc=0
cmp -s AGENTS.md pre-edit.md || edit_rc=$?
[ "$edit_rc" = 1 ] && echo "edit changed the file" || { echo "EDIT PROVED NOTHING (cmp status $edit_rc)"; exit 1; }
sv_run "stale" o.txt "$SLOPVAC" setup agents --block minimal --check; cat o.txt
sv_run "repair" o.txt "$SLOPVAC" setup agents --block minimal; head -1 o.txt
sv_run "current" o.txt "$SLOPVAC" setup agents --block minimal --check; head -1 o.txt
sed -i.bak '/slopvac:end/d' AGENTS.md; rm AGENTS.md.bak
cp AGENTS.md before.md
sv_run "malformed" o.txt "$SLOPVAC" setup agents --block minimal --check; cat o.txt
sv_run "refused" o.txt "$SLOPVAC" setup agents --block minimal; refused_rc=$sv_rc; head -1 o.txt
[ "$refused_rc" = 2 ] && cmp AGENTS.md before.md && echo "file unchanged"
```

- **Expect:** `before exit=0` and `edit changed the file` (when the edit runs but `cmp` reports no change or an error, the step prints `EDIT PROVED NOTHING (cmp status N)` and stops; when the copy or the edit itself fails, for example because `AGENTS.md` is missing, `set -eu` stops the step before the comparison and that message does not print). `stale exit=1` with `stale ./AGENTS.md`. `repair exit=0` and `current exit=0`. `malformed exit=2` with `malformed ./AGENTS.md`. `refused exit=2` with `error[steering-malformed]`, and `file unchanged`.
- **Expect (negative):** `setup` does not repair a malformed block by itself: it refuses and leaves the file as it was.
- **Trace:** `slopvac prime setup` (`--check`: exit 0 is current, 1 is missing or stale, 2 is malformed; repair a malformed file by hand).

### S10 — Remove the steering {#S10}

- **Do:** restore a clean project with your own line, install, and remove. Remove it a second time.

```sh
. "$JLIB"
J="$JROOT/work/j10"; rm -rf "$J/s10"; mkdir "$J/s10"; cd "$J/s10"; git init -q
printf '# My project\n\nKeep this line.\n' > AGENTS.md; cp AGENTS.md orig.md
sv_run "install" o.txt "$SLOPVAC" setup agents
sv_run "remove" o.txt "$SLOPVAC" setup agents --remove; remove_rc=$sv_rc; cat o.txt
[ "$remove_rc" = 0 ] && cmp AGENTS.md orig.md && echo "your text is back"
test -e .agents/skills/slopvac-prose/SKILL.md && echo "SKILL REMAINS" || echo "skill removed"
sv_run "again" o.txt "$SLOPVAC" setup agents --remove; head -1 o.txt
sv_run "check" o.txt "$SLOPVAC" setup agents --check; cat o.txt
```

- **Expect:** `install exit=0`. `remove exit=0` with both files reported as removed, `your text is back` and `skill removed`. `again exit=0`. `check exit=1` with both files `missing`.
- **Expect (negative):** `--remove` deletes nothing outside the managed block and the skill.
- **Trace:** `docs/reference/cli.md` (`slopvac setup`: `--remove` removes the managed block, skill and reviewer agent).

### S11 — Refuse invalid setup calls {#S11}

- **Do:** run setup with no harness, an unknown harness, a reviewer model without `--agent`, and a reviewer model that is not valid for the harness. Compare the files before and after.

```sh
. "$JLIB"
J="$JROOT/work/j10"; rm -rf "$J/s11"; mkdir "$J/s11"; cd "$J/s11"; git init -q
sv_run "none" o.txt "$SLOPVAC" setup; head -1 o.txt
sv_run "unknown" o.txt "$SLOPVAC" setup nosuch; head -1 o.txt
sv_run "nomodel" o.txt "$SLOPVAC" setup claude --reviewer-model sonnet; head -1 o.txt
sv_run "badmodel" o.txt "$SLOPVAC" setup claude --agent --reviewer-model foo-model; head -1 o.txt
find . -type f -not -path './.git/*' -not -name o.txt | wc -l | tr -d ' '
```

- **Expect:** each run exits 2. `none` prints `error[setup-usage]`, `unknown` and `nomodel` print `error[usage]`, and `badmodel` prints `error[setup-reviewer-model-format]`. The last count is `0`.
- **Expect (negative):** no refused call writes a file.
- **Trace:** `docs/reference/cli.md` (`slopvac setup`: `<HARNESS>` is required unless `--list` is used; `--reviewer-model`).

### S12 — Plan a review {#S12}

- **Do:** plan the review of three revisions with `--dry-run`: a small change in wording, a change that alters a fact, and a change that rewrites most of a short document. Read the review type and the reason of each.

```sh
. "$JLIB"
cd "$JROOT/work/j10/rv"
for f in big-word big-fact; do
  sv_run "$f" o.txt "$SLOPVAC" review $f.md --original big-old.md --dry-run
  grep -E '"(schema_version|review_type|reason)"' o.txt
done
sv_run "short" o.txt "$SLOPVAC" review new.md --original old.md --dry-run
grep -E '"(review_type|reason)"' o.txt
"$VENV/bin/python" -c 'import json; d=json.load(open("o.txt")); print(sorted(d), d["payload"]["kind"], [i["role"] for i in d["payload"]["items"]], d["request"]["task"])'
sv_run "typed" o.txt "$SLOPVAC" review big-word.md --original big-old.md --type mechanical --dry-run
grep -E '"(review_type|reason)"' o.txt
for t in update rewrite; do
  sv_run "$t" o.txt "$SLOPVAC" review big-word.md --original big-old.md --type $t --dry-run
  grep -E '"(review_type|reason)"' o.txt
done
sv_run "reference" o.txt "$SLOPVAC" review big-word.md --original big-old.md --genre reference --dry-run
grep -E '"(review_type|reason)"' o.txt
sv_run "extra" o.txt "$SLOPVAC" review big-fact.md --original big-old.md --dry-run --extra 2 --scope-approved
grep -E '"(required|extra_budget)"' o.txt
ls -A | tr '\n' ' '; echo
```

- **Expect:** each run exits 0 and prints `"schema_version": 3` where it filters for it. `big-word` has `"review_type": "mechanical"`, with a reason that the change rewords sentences and changes no literal, negation or fact. `big-fact` has `"review_type": "update"`, with a reason that a changed sentence changes a literal or negation. `short` has `"review_type": "rewrite"`, because the change touches half of the document or more, and its payload kind is `document` with the roles `original_document` and `revised_document`, and the task is `rewrite`. `typed` keeps `mechanical` with the reason `chosen with --type`. The runs `update` and `rewrite` on the same wording change exit 0 and keep the type that `--type` named, with the same reason: a type heavier than the change needs is never refused, because only a type that is "too light" gives `review-type-ineligible` (S13). `reference` has `"review_type": "update"`: a genre with contract weight never runs as `mechanical`, and the reason says that the genre carries contract claims. The required checks are `4` and the extra budget is `7` for `big-fact`: 5 plus half of 4. The listing holds `.git big-fact.md big-old.md big-word.md new.md o.txt old.md slopvac.toml`, and no file that a review wrote.
- **Expect (negative):** a dry run writes no file and calls no provider.
- **Trace:** `docs/reference/cli.md` (`slopvac review`: `--type` auto picks from the change; `--dry-run` prints the exact payload and calls no provider), `slopvac prime review` (the three types; a genre with contract weight never runs as `mechanical`; the scope rule: 5 checks plus half the required checks, rounded up), `docs/contract/policies.md` (`review --dry-run` prints the exact payload).

### S13 — Refuse a review plan that does not hold {#S13}

- **Do:** ask for a type that is too light for the change, a scope above the budget, a revision with no original, a file that does not exist and a same-model pair.

```sh
. "$JLIB"
cd "$JROOT/work/j10/rv"
sv_run "light" o.txt "$SLOPVAC" review big-fact.md --original big-old.md --type mechanical --dry-run; head -1 o.txt
sv_run "scope" o.txt "$SLOPVAC" review big-fact.md --original big-old.md --dry-run --extra 9; head -1 o.txt
sv_run "noorig" o.txt "$SLOPVAC" review new.md --dry-run; head -2 o.txt
sv_run "missing" o.txt "$SLOPVAC" review missing.md --original old.md --dry-run; head -1 o.txt
sv_run "same" o.txt "$SLOPVAC" review big-fact.md --original big-old.md --dry-run --reviewer-model m1 --author-model m1; grep -c 'review-model-same' o.txt
```

- **Expect:** `light exit=2` with `error[review-type-ineligible]`. `scope exit=2` with `error[review-scope-approval]`, which says that the review would add 9 checks beyond the 4 changed claims and that the budget is 7. `noorig exit=2` with `error[usage]`. `missing exit=2`. `same exit=0` and the count is `1`: the plan carries the notice `review-model-same`.
- **Trace:** `slopvac prime review` (scope: ask above the budget, then rerun with `--scope-approved`; "A match adds the notice `review-model-same`"), `docs/reference/cli.md` (`slopvac review`).

### S14 — Run a review with a provider {#S14}

- **Do:** this step does not run. `review` without `--dry-run` calls a model provider, and the campaign makes no paid call.
- **Expect:** none. The step is `blocked` with triage `environment` and the reason "paid model call, outside the S3 brief". The refusal of a run without a provider stays a Known gap (G1), because its only protection from the network would be the offline guard.
- **Trace:** `slopvac prime review` (a model provider is a plugin that runs only after `slopvac plugins trust` and a `[review] provider` entry).

### S15 — List the claims that a revision changed {#S15}

- **Do:** list the claims of a revised document in text and in JSON, and compare a document with itself. List a document that drops a sentence.

```sh
. "$JLIB"
cd "$JROOT/work/j10/rv"
sv_run "text" o.txt "$SLOPVAC" claims new.md --original old.md --format text; cat o.txt
sv_run "json" o.txt "$SLOPVAC" claims new.md --original old.md
"$VENV/bin/python" -c 'import json; d=json.load(open("o.txt")); print(d["schema_version"], d["summary"], [c["change"] for c in d["claims"]])'
sv_run "same" o.txt "$SLOPVAC" claims old.md --original old.md --format text; cat o.txt | wc -l | tr -d ' '
printf '# Cache\n\nThe cache holds 10 entries.\n\nSet `size` to change the limit.\n' > drop.md
sv_run "drop" o.txt "$SLOPVAC" claims drop.md --original old.md --format text; grep -c '^dropped' o.txt
sv_run "noorig" o.txt "$SLOPVAC" claims new.md; head -1 o.txt
sv_run "missing" o.txt "$SLOPVAC" claims missing.md --original old.md; head -1 o.txt
```

- **Expect:** `text exit=0` and the lines `changed line 3: The cache holds 20 entries.` with `removed number 10` and `added number 20`, a second `changed` line for the eviction sentence, and `added line 5` with the added code `ttl` and the number `60`. `json exit=0` and the Python line starts with `3`, gives the summary `changed` as `2`, `added` as `1`, `dropped` as `0`, and lists `['changed', 'changed', 'added']`. The run for the same document exits 0 and prints `0` lines after its status line. `drop exit=0` and the count of `dropped` lines is `1`. `noorig exit=2` with `error[usage]`, and `missing exit=2`.
- **Expect (negative):** `claims` writes no file and makes no network call.
- **Trace:** `docs/reference/cli.md` (`slopvac claims`: list the claims a revision changed, added or dropped; `--format` json or text), `docs/contract/policies.md` section 1 (`claims` reads local files only).

### S16 — Read the onboarding text {#S16}

- **Do:** snapshot the project directory (every path with the SHA-256 of its content), print the onboarding text, snapshot again, run it a second time and snapshot a third time.

```sh
. "$JLIB"
cd "$JROOT/work/j10/p"
snap() { find . -type f -exec shasum -a 256 {} + | sort -k 2 > "../$1"; }
snap snap0.txt
sv_run "" ../onboard.txt "$SLOPVAC" onboard; first_rc=$sv_rc; cat ../onboard.txt
snap snap1.txt
sv_run "again" ../onboard.txt "$SLOPVAC" onboard; again_rc=$sv_rc
snap snap2.txt
[ "$first_rc" = 0 ] && [ "$again_rc" = 0 ] && cmp ../snap0.txt ../snap1.txt && cmp ../snap1.txt ../snap2.txt && echo "no file written"
```

- **Expect:** the run exits 0. The text names `slopvac init`, `slopvac setup --list`, `slopvac setup <harness>` and `slopvac prime`, and the heading `# Slopvac agent setup`. `again exit=0`. The last line is `no file written`, which the step prints only when both runs exit 0 and the three snapshots (paths and content hashes) are identical: neither run creates, changes or removes a file, including `slopvac.toml`. The step writes its own output and snapshots outside the project directory, so that they are not part of the comparison.
- **Expect (negative):** `onboard` writes no file.
- **Trace:** `docs/reference/cli.md` (`slopvac onboard`: print the agent onboarding text).

## Success criteria

- SC1: Every command of S1 to S5 and S16 exits 0, except the refusals that their Expects name (S2 `unknown`, S3 `bad`, S4 `bad`), which exit 2. No command writes a file in the project, and the 8 topics of S2 each print a heading.
- SC2: S3 gives 3 distinct sizes in the order minimal, default, full, and the flag beats the config.
- SC3: S8 gives 6 of 6 harnesses whose files equal the `--list` row, and 2 of 2 `--agent` installs add the reviewer file.
- SC4: S7, S9 and S10 leave the text of the user outside the managed block byte for byte as it was.
- SC5: S12 gives 3 of 3 automatic review types for the three revisions and keeps each of the 3 explicit types it is given. S13 gives 4 of 4 refusals with exit 2, and its plan with the same model on both sides exits 0 with a notice.
- SC6: No step calls a model provider: S14 is the only step that would, and it is `blocked`.

## Known gaps

- G1: `review` without `--dry-run` is never run (S14): it needs a paid model provider, and its refusal without a provider has only the offline guard as protection. The `[review] provider` settings, the provider plugins and `review-model-unchecked` notices are open. Unconfirmed.
- G2: The text of the guidance is checked by headings, counts and sizes. The accuracy of each sentence against the behaviour of the binary is not covered. Unconfirmed.
- G3: `setup` with a symlinked steering file or a read-only directory, the `--root` option, and `init --harness` (J06) are not covered. Unconfirmed.
- G4: The documents give no exit code for `claims` or `review` with a file that does not exist. S13 and S15 assert exit 2 only. Unconfirmed.
- G6: The level names differ: the flag takes `minimal`, `default` and `full`, and `docs/contract/config.md` names the config value `standard`. S3 uses `full` and `minimal`, which both sides accept. Whether `default` and `standard` are one level is open. Unconfirmed.
- G7: S12 runs `--type update` and `--type rewrite` on a small wording change only. The documents do not say when `--type update` is too light for a change, so a refusal of `update` is not covered. Unconfirmed.
- G5: `prime` topics for plugin notes (`## Plugin notes`, `.slopvac/PRIME.md`) need a synced plugin or a notes file. Unconfirmed.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
