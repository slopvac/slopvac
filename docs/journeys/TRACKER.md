# Journey findings

## JV-0001 -- The density gate does not fail a run: `--max-per-100-words` has no effect

<!-- journey-finding
journey: J02
step: S9
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T08-08Z
triage: suspected-regression
severity: P2
-->

status: open

**Summary.** With `--min-score 0 --max-per-100-words 1`, a file with 6 warnings in 30 words passes with exit 0, and the output is the same with `--max-per-100-words 1000`. The run record shows both. The config threshold `max_total_per_100_words` was not run in a journey step, so this finding covers the flag only.

**Repro.** Replay step J02/S9 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: Exit 1, `w.md: FAIL` and a gate reason that names the density limit. Observed: `w.md: PASS score 40.0` and exit 0 for limit 1 and for limit 1000.

**Evidence.** `docs/journeys/J02-lint/runs/2026-12-13T08-08Z.md`, section S9.

**Triage rationale.** Intent evidence: `docs/reference/cli.md:41` (`--max-per-100-words`: fail above this severity-weighted density). Product finding.

## JV-0002 -- `--diff-base` and `--diff-working-tree` answer `command-not-wired`

<!-- journey-finding
journey: J02
step: S11
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T08-08Z
triage: suspected-regression
severity: P2
-->

status: open

**Summary.** Both flags appear in `slopvac lint --help` and `docs/reference/cli.md`. Each run exits 2 with `error[command-not-wired]`: S11 for `--diff-base`, S12 for `--diff-working-tree`.

**Repro.** Replay step J02/S11 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: Findings scoped to the added lines (S11) or to staged, unstaged and untracked changes (S12). Observed: `error[command-not-wired]` and exit 2 in both steps.

**Evidence.** `docs/journeys/J02-lint/runs/2026-12-13T08-08Z.md`, section S11.

**Triage rationale.** Known product gap. `docs/contract/compat/dispositions.toml:30-31` marks both rows `preserve`. `pending` in `docs/contract/compat/pending.toml` means the conformance tests are missing, not that the behavior is exempt. The maintainer decides whether 3.0.0 ships the flags or drops them from the help.

## JV-0003 -- `--verbose` changes no output in `text` or `pretty`

<!-- journey-finding
journey: J02
step: S14
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T08-08Z
triage: suspected-regression
severity: P3
-->

status: open

**Summary.** On a new clean file, `cmp` reports the output of `lint --verbose` as the same bytes as the output of `lint`, in `text` and in `pretty`. Both runs exit 0, no run prints a finding row, and no `ai-residue` line appears. Other formats were not run in a step.

**Repro.** Replay step J02/S14 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: `--verbose` output that differs from the default output and names categories with no findings, such as `ai-residue`. Observed: `text: same bytes`, `pretty: same bytes` and 0 matches for `ai-residue`.

**Evidence.** `docs/journeys/J02-lint/runs/2026-12-13T08-08Z.md`, section S14.

**Triage rationale.** Intent evidence: `docs/reference/cli.md:46` (`--verbose`: show categories with no findings). Product finding for `text` and `pretty`.

## JV-0004 -- `rules --genre consumer` omits the `diagram` category that recommends `consumer`

<!-- journey-finding
journey: J04
step: S8
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T08-08Z
triage: suspected-regression
severity: P3
-->

status: open

**Summary.** `rules --md` lists `Diagram labels (diagram), recommended for: consumer`. The step compares the categories of `rules --genre consumer` with that listing and prints `consumer MISMATCH`. The `--include-excluded` count equals the plain count (230 and 230).

**Repro.** Replay step J04/S8 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: Every category that the Markdown listing recommends for `consumer`, `diagram` included. Observed: The category set of `rules --genre consumer` lacks `diagram`.

**Evidence.** `docs/journeys/J04-explain-rules-genre-validate/runs/2026-12-13T08-08Z.md`, section S8.

**Triage rationale.** Intent evidence: `docs/reference/rules.md:675` recommends `diagram` for `consumer`, and `docs/contract/rules.md:216-217` says `recommended_for` filters `slopvac rules --genre`. Product finding.

## JV-0005 -- Six of the 11 shipped genres list no rule under `rules --genre`

<!-- journey-finding
journey: J04
step: S9
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T08-08Z
triage: product-question
severity: P3
flag: product-decision
-->

status: open

**Summary.** `rules --genre` prints `0 rule(s) in 0 category(ies)` for `ui-copy`, `agent-instructions`, `tutorial`, `how-to`, `reference-page` and `explanation`. Step S9 passes, because it asserts the output form and exit 0 only. The empty lists are an open question, recorded as Known gap G5 of J04.

**Repro.** Replay step J04/S9 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: The documents do not say that every genre has a recommended category. Observed: Six genres print `0 rule(s)` and exit 0.

**Evidence.** `docs/journeys/J04-explain-rules-genre-validate/runs/2026-12-13T08-08Z.md`, section S9.

**Triage rationale.** Product question. `docs/reference/cli.md:75` says only "Only rules in categories recommended for this genre". A maintainer decides whether an empty list is intended.

## JV-0006 -- `validate` accepts a front matter genre that no layer registers

<!-- journey-finding
journey: J04
step: S13
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T08-08Z
triage: suspected-regression
severity: P3
-->

status: open

**Summary.** `validate docs/fm-badgenre.md`, whose front matter sets `genre: nosuchgenre`, prints `checked 1 file(s): 0 problem(s)` and exits 0. The inline `genre=` directive was not run in a journey step, so this finding covers front matter only.

**Repro.** Replay step J04/S13 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: `config-invalid-value`, as `lint` reports for the same file. Observed: `checked 1 file(s): 0 problem(s)`, exit 0.

**Evidence.** `docs/journeys/J04-explain-rules-genre-validate/runs/2026-12-13T08-08Z.md`, section S13.

**Triage rationale.** Intent evidence: `docs/reference/cli.md:333` (`validate` checks front matter), and `docs/contract/config.md:199` (a genre that no layer registers is an error with `config-invalid-value`). Product finding.

## JV-0007 -- `plugins add` of a path plugin with an executable command exits 2 with `sync-failed` and writes nothing

<!-- journey-finding
journey: J08
step: S11
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T11-05Z
triage: suspected-regression
severity: P2
-->

status: open

**Summary.** A code plugin in a project directory, with a `run` script of mode 0755, is valid (`plugins validate` exits 0), but `plugins add demo-code --source plug/demo-code` exits 2 with `error[sync-failed]: details are withheld because they can name paths outside the project`. The config and the lock keep no entry. The same plugin with a script of mode 0644 is added and locked (J08/S12). A plugin that was locked with mode 0644 and then given mode 0755 makes `plugins status` and `plugins sync` fail the same way.

**Repro.** Replay step J08/S11 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: exit 0, one `[[plugins]]` entry, one lock entry and a notice to run `plugins trust`. A directory plugin keeps the modes of its source, and its digest covers them. Observed: exit 2, `sync-failed`, `config lacks demo-code`.

**Evidence.** `docs/journeys/J08-plugins/runs/2026-12-13T11-05Z.md`, section S11.

**Triage rationale.** Intent evidence: `docs/contract/plugins.md` section 2 ("A git or directory plugin keeps the modes of its source, which its digest covers") and section 8 (the install failure of `plugins add` keeps the config and lock entries that it wrote). Both disagree with the observed state. The cause is unknown: the error withholds its detail. Product finding.

## JV-0008 -- The help of `plugins trust` says that the command refuses, and it records trust

<!-- journey-finding
journey: J08
step: S12a
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T11-05Z
triage: suspected-regression
severity: P3
-->

status: open

**Summary.** `slopvac plugins trust --help` and `docs/reference/cli.md` say "This build cannot load plugin files yet, so it refuses." Step J08/S12 shows the opposite: `plugins trust demo-trust` exits 0, prints the content hash and records one trust record.

**Repro.** Replay step J08/S12a of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: a help text that describes recording trust for the content hash of a code plugin. Observed: the first help line ends with the sentence about refusing, and `grep -c refuses` prints `1`.

**Evidence.** `docs/journeys/J08-plugins/runs/2026-12-13T11-05Z.md`, sections S12 and S12a.

**Triage rationale.** Intent evidence: `docs/contract/plugins.md` section 8 (`plugins trust` records trust for the trust hash of a code plugin). The help text is stale. The reference page is generated from it, so one fix covers both.

## JV-0009 -- `plugins build` in the directory of a locked path plugin makes `plugins sync` fail with `digest-mismatch`

<!-- journey-finding
journey: J08
step: S16a
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T11-05Z
triage: product-question
severity: P2
flag: product-decision
-->

status: open

**Summary.** After `plugins build plug/demo-data ...` writes `plug/demo-data/target/plugin/`, `plugins sync` of the project that locks `plug/demo-data` as a path source exits 2 with `digest-mismatch`. The digest of the directory includes `target/`. `plugins validate` and `plugins build` pass over `target`. After `rm -rf plug/demo-data/target` the sync exits 0.

**Repro.** Replay step J08/S16a of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: the output of a build counts for nothing, as the contract says for the file listing of `validate` and `build`. Observed: the lock digest of the path source counts it.

**Evidence.** `docs/journeys/J08-plugins/runs/2026-12-13T11-05Z.md`, section S16a.

**Triage rationale.** `docs/contract/plugins.md` section 8 states the pass-over rule for `plugins validate` and `plugins build` only. Section 7 does not say which files the digest of a path source covers. A plugin author who builds in the working tree of a plugin that the same project locks gets a mismatch. A maintainer decides whether the digest passes over `target` too.

## JV-0010 -- `plugins search` cannot read the default index `slopvac`

<!-- journey-finding
journey: J08
step: S18
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T11-05Z
triage: product-question
severity: P2
flag: product-decision
-->

status: open

**Summary.** With the network on and the revocation list cached, `plugins search terms` exits 2 with the notice `index-fetch-failed: index slopvac could not be fetched, read or recorded in its cache`, and `--json` gives 0 listings and the same notice code. The anonymous pull token for `ghcr.io/slopvac/plugin-index` is denied, so the default index may not be published yet. Without a revocation list the same call exits 2 with `index-revocations-unavailable`.

**Repro.** Replay step J08/S18 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: exit 0 and the listings of the first-party index. Observed: exit 2, `index-fetch-failed`, 0 listings.

**Evidence.** `docs/journeys/J08-plugins/runs/2026-12-13T11-05Z.md`, section S18.

**Triage rationale.** Intent evidence: `docs/contract/plugin-index.md` (the default index is the signed OCI artifact `oci://ghcr.io/slopvac/plugin-index`, and `plugins search` reads it). The release process publishes it after a first-party plugin release. A maintainer decides whether 3.0.0 ships with the index published, or whether `plugins search` should report an unpublished default index differently. The cause (an unpublished artifact, a missing token or a client fault) is not confirmed.

## JV-0011 -- `exit` without `shutdown` ends the language server with exit 1 and no error

<!-- journey-finding
journey: J09
step: S10
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T11-05Z
triage: product-question
severity: P3
flag: product-decision
-->

status: open

**Summary.** After `initialize` and `initialized`, an `exit` notification with no `shutdown` ends `slopvac lsp` with exit code 1 and an empty standard error.

**Repro.** Replay step J09/S10 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected, by the reading of `docs/contract/policies.md`: exit 2 with `error[lsp-protocol-error]`, because the client breaks the shutdown sequence. Observed: `server-exit=1` and `stderr (empty)`.

**Evidence.** `docs/journeys/J09-lsp/runs/2026-12-13T11-05Z.md`, section S10.

**Triage rationale.** The LSP specification asks a server to exit with code 1 after `exit` without `shutdown`. `policies.md` lists "breaks the `shutdown` sequence" under `lsp-protocol-error` and does not name this case. Neither reading is clearly right. A maintainer decides. Recorded as G3 of J09.
