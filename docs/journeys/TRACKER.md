# Journey findings

## JV-0001 -- The density gate does not fail a run: `--max-per-100-words` has no effect

<!-- journey-finding
journey: J02
step: S9
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T07-53Z
triage: suspected-regression
severity: P2
-->

status: open

**Summary.** With `--min-score 0 --max-per-100-words 1`, a file with 6 warnings in 30 words passes with exit 0, and the output is the same with `--max-per-100-words 1000`. The run record shows both. The config threshold `max_total_per_100_words` was not run in a journey step, so this finding covers the flag only.

**Repro.** Replay step J02/S9 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: Exit 1, `w.md: FAIL` and a gate reason that names the density limit. Observed: `w.md: PASS score 40.0` and exit 0 for limit 1 and for limit 1000.

**Evidence.** `docs/journeys/J02-lint/runs/2026-12-13T07-53Z.md`, section S9.

**Triage rationale.** Intent evidence: `docs/reference/cli.md:41` (`--max-per-100-words`: fail above this severity-weighted density). Product finding.

## JV-0002 -- `--diff-base` and `--diff-working-tree` answer `command-not-wired`

<!-- journey-finding
journey: J02
step: S11
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T07-53Z
triage: suspected-regression
severity: P2
-->

status: open

**Summary.** Both flags appear in `slopvac lint --help` and `docs/reference/cli.md`. Each run exits 2 with `error[command-not-wired]`: S11 for `--diff-base`, S12 for `--diff-working-tree`.

**Repro.** Replay step J02/S11 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: Findings scoped to the added lines (S11) or to staged, unstaged and untracked changes (S12). Observed: `error[command-not-wired]` and exit 2 in both steps.

**Evidence.** `docs/journeys/J02-lint/runs/2026-12-13T07-53Z.md`, section S11.

**Triage rationale.** Known product gap. `docs/contract/compat/dispositions.toml:30-31` marks both rows `preserve`. `pending` in `docs/contract/compat/pending.toml` means the conformance tests are missing, not that the behavior is exempt. The maintainer decides whether 3.0.0 ships the flags or drops them from the help.

## JV-0003 -- `--verbose` changes no output in `text` or `pretty`

<!-- journey-finding
journey: J02
step: S14
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T07-53Z
triage: suspected-regression
severity: P3
-->

status: open

**Summary.** On a new clean file, `cmp` reports the output of `lint --verbose` as the same bytes as the output of `lint`, in `text` and in `pretty`. Both runs exit 0, no run prints a finding row, and no `ai-residue` line appears. Other formats were not run in a step.

**Repro.** Replay step J02/S14 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: `--verbose` output that differs from the default output and names categories with no findings, such as `ai-residue`. Observed: `text: same bytes`, `pretty: same bytes` and 0 matches for `ai-residue`.

**Evidence.** `docs/journeys/J02-lint/runs/2026-12-13T07-53Z.md`, section S14.

**Triage rationale.** Intent evidence: `docs/reference/cli.md:46` (`--verbose`: show categories with no findings). Product finding for `text` and `pretty`.

## JV-0004 -- `rules --genre consumer` omits the `diagram` category that recommends `consumer`

<!-- journey-finding
journey: J04
step: S8
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T07-53Z
triage: suspected-regression
severity: P3
-->

status: open

**Summary.** `rules --md` lists `Diagram labels (diagram), recommended for: consumer`. The step compares the categories of `rules --genre consumer` with that listing and prints `consumer MISMATCH`. The `--include-excluded` count equals the plain count (230 and 230).

**Repro.** Replay step J04/S8 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: Every category that the Markdown listing recommends for `consumer`, `diagram` included. Observed: The category set of `rules --genre consumer` lacks `diagram`.

**Evidence.** `docs/journeys/J04-explain-rules-genre-validate/runs/2026-12-13T07-53Z.md`, section S8.

**Triage rationale.** Intent evidence: `docs/reference/rules.md:675` recommends `diagram` for `consumer`, and `docs/contract/rules.md:216-217` says `recommended_for` filters `slopvac rules --genre`. Product finding.

## JV-0005 -- Six of the 11 shipped genres list no rule under `rules --genre`

<!-- journey-finding
journey: J04
step: S9
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T07-53Z
triage: product-question
severity: P3
flag: product-decision
-->

status: open

**Summary.** `rules --genre` prints `0 rule(s) in 0 category(ies)` for `ui-copy`, `agent-instructions`, `tutorial`, `how-to`, `reference-page` and `explanation`. Step S9 passes, because it asserts the output form and exit 0 only. The empty lists are an open question, recorded as Known gap G5 of J04.

**Repro.** Replay step J04/S9 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: The documents do not say that every genre has a recommended category. Observed: Six genres print `0 rule(s)` and exit 0.

**Evidence.** `docs/journeys/J04-explain-rules-genre-validate/runs/2026-12-13T07-53Z.md`, section S9.

**Triage rationale.** Product question. `docs/reference/cli.md:75` says only "Only rules in categories recommended for this genre". A maintainer decides whether an empty list is intended.

## JV-0006 -- `validate` accepts a front matter genre that no layer registers

<!-- journey-finding
journey: J04
step: S13
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T07-53Z
triage: suspected-regression
severity: P3
-->

status: open

**Summary.** `validate docs/fm-badgenre.md`, whose front matter sets `genre: nosuchgenre`, prints `checked 1 file(s): 0 problem(s)` and exits 0. The inline `genre=` directive was not run in a journey step, so this finding covers front matter only.

**Repro.** Replay step J04/S13 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: `config-invalid-value`, as `lint` reports for the same file. Observed: `checked 1 file(s): 0 problem(s)`, exit 0.

**Evidence.** `docs/journeys/J04-explain-rules-genre-validate/runs/2026-12-13T07-53Z.md`, section S13.

**Triage rationale.** Intent evidence: `docs/reference/cli.md:333` (`validate` checks front matter), and `docs/contract/config.md:199` (a genre that no layer registers is an error with `config-invalid-value`). Product finding.
