# Journey findings

## JV-0001 -- The density gate never fails: `--max-per-100-words` and `max_total_per_100_words`

<!-- journey-finding
journey: J02
step: S9
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T07-30Z
triage: suspected-regression
severity: P2
-->

status: open

**Summary.** With `--min-score 0 --max-per-100-words 1`, a file with 6 warnings in 30 words (weighted density about 10 per 100 words) passes with exit 0. The same holds for limit 0.1 on `docs/a.md` and for the config threshold. The JSON `per_100_words` of the document is 0.0 although the summary shows 20.0.

**Repro.** Replay step J02/S9 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: Exit 1 and a gate reason that names the density limit. Observed: `w.md: PASS score 40.0`, exit 0, gate reasons empty.

**Evidence.** `docs/journeys/J02-lint/runs/2026-12-13T07-30Z.md`, section S9.

**Triage rationale.** Help text: "Fail above this severity-weighted density". `docs/contract/profiles.md` section 2 gives `max_total_per_100_words` 3.0 at `normal`, so the default gate is also inactive. No merged change states that the gate was removed.

## JV-0002 -- `--diff-base` and `--diff-working-tree` answer `command-not-wired`

<!-- journey-finding
journey: J02
step: S11
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T07-30Z
triage: product-question
severity: P2
flag: product-decision
-->

status: open

**Summary.** Both flags appear in `slopvac lint --help` and `docs/reference/cli.md`. Each run exits 2 with `error[command-not-wired]`. J02/S12 shows the same for `--diff-working-tree`.

**Repro.** Replay step J02/S11 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: Findings scoped to added lines (S11) or to staged, unstaged and untracked changes (S12). Observed: `error[command-not-wired]` with the text that the flag is not available in this build yet, exit 2.

**Evidence.** `docs/journeys/J02-lint/runs/2026-12-13T07-30Z.md`, section S11.

**Triage rationale.** `docs/contract/compat/dispositions.toml` marks both rows `preserve` and `docs/contract/compat/pending.toml` lists them as pending, so the gap may be known. A maintainer decides: ship them in 3.0.0, or remove them from the help and the reference.

## JV-0003 -- `--verbose` changes no output in any format

<!-- journey-finding
journey: J02
step: S14
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T07-30Z
triage: suspected-regression
severity: P3
-->

status: open

**Summary.** `lint docs/b.md` and `lint docs/b.md --verbose` print the same 7 lines in `text` and in `pretty`, and the 12 formats give identical bytes.

**Repro.** Replay step J02/S14 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: More lines, with categories that have no findings, such as `ai-residue`. Observed: Identical output, 0 matches for `ai-residue`.

**Evidence.** `docs/journeys/J02-lint/runs/2026-12-13T07-30Z.md`, section S14.

**Triage rationale.** Help text: "Show categories with no findings". `docs/contract/compat/dispositions.toml` row `opt:lint:--verbose` (preserve).

## JV-0004 -- `rules --genre consumer` omits the `diagram` category that recommends `consumer`

<!-- journey-finding
journey: J04
step: S8
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T07-30Z
triage: suspected-regression
severity: P3
-->

status: open

**Summary.** `rules --md` lists `Diagram labels (diagram), recommended for: consumer`. `rules --genre consumer` lists 26 categories, and `--include-excluded` lists the same 26. `rules --category diagram --genre consumer` prints `0 rule(s)`.

**Repro.** Replay step J04/S8 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: The 27 categories that the Markdown listing recommends for `consumer`. Observed: 26 categories, without `diagram`.

**Evidence.** `docs/journeys/J04-explain-rules-genre-validate/runs/2026-12-13T07-30Z.md`, section S8.

**Triage rationale.** `docs/contract/rules.md`: "A category's `recommended_for` is only a filter of `slopvac rules --genre`." No shipped rule restricts `applies_to.genres`.

## JV-0005 -- Six of the 11 shipped genres list no rule under `rules --genre`

<!-- journey-finding
journey: J04
step: S9
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T07-30Z
triage: product-question
severity: P3
flag: product-decision
-->

status: open

**Summary.** `rules --genre` prints `0 rule(s) in 0 category(ies)` for `ui-copy`, `agent-instructions`, `tutorial`, `how-to`, `reference-page` and `explanation`, because no category recommends them. `lint` resolves those genres.

**Repro.** Replay step J04/S9 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: At least one rule for each shipped genre. Observed: 0 rules for 6 genres, with exit 0.

**Evidence.** `docs/journeys/J04-explain-rules-genre-validate/runs/2026-12-13T07-30Z.md`, section S9.

**Triage rationale.** `docs/reference/cli.md` says only "Only rules in categories recommended for this genre". The evidence does not say that every genre needs a recommended category, so this is a product decision.

## JV-0006 -- `validate` accepts a genre that no layer registers

<!-- journey-finding
journey: J04
step: S13
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T07-30Z
triage: suspected-regression
severity: P3
-->

status: open

**Summary.** `validate` on a document whose front matter sets `genre: nosuchgenre`, or whose inline directive sets `genre=nogenre`, prints `0 problem(s)` and exits 0. `lint` on the same file exits 2 with `config-invalid-value`.

**Repro.** Replay step J04/S13 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: `validate` reports `config-invalid-value` for the genre. Observed: `checked 1 file(s): 0 problem(s)`, exit 0.

**Evidence.** `docs/journeys/J04-explain-rules-genre-validate/runs/2026-12-13T07-30Z.md`, section S13.

**Triage rationale.** `slopvac validate --help` says it checks front matter and inline directives. `docs/contract/config.md` section 3 makes an unknown genre an error that `lint` reports.
