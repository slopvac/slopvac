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

status: fixed

**Summary.** With `--min-score 0 --max-per-100-words 1`, a file with 6 warnings in 30 words passes with exit 0, and the output is the same with `--max-per-100-words 1000`. The run record shows both. The config threshold `max_total_per_100_words` was not run in a journey step, so this finding covers the flag only.

**Repro.** Replay step J02/S9 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: Exit 1, `w.md: FAIL` and a gate reason that names the density limit. Observed: `w.md: PASS score 40.0` and exit 0 for limit 1 and for limit 1000.

**Evidence.** `docs/journeys/J02-lint/runs/2026-12-13T08-08Z.md`, section S9.

**Triage rationale.** Intent evidence: `docs/reference/cli.md:41` (`--max-per-100-words`: fail above this severity-weighted density). Product finding.

**Fixed.** #1262 (`32a4face`) documents the 60-word floor of `--max-per-100-words`, and the step fixture `w.md` now has 60 words. The rc6 fixture had 30 words, under the floor, so it had no density. On `slopvac==3.0.0rc10`, J02/S9 fails the gate at limit 1 and passes at limit 1000 and for the 59-word file (`J02-lint/runs/2026-12-22T19-24Z.md`, section S9).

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

status: fixed

**Summary.** Both flags appear in `slopvac lint --help` and `docs/reference/cli.md`. Each run exits 2 with `error[command-not-wired]`: S11 for `--diff-base`, S12 for `--diff-working-tree`.

**Repro.** Replay step J02/S11 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: Findings scoped to the added lines (S11) or to staged, unstaged and untracked changes (S12). Observed: `error[command-not-wired]` and exit 2 in both steps.

**Evidence.** `docs/journeys/J02-lint/runs/2026-12-13T08-08Z.md`, section S11.

**Triage rationale.** Known product gap. `docs/contract/compat/dispositions.toml:30-31` marks both rows `preserve`. `pending` in `docs/contract/compat/pending.toml` means the conformance tests are missing, not that the behavior is exempt. The maintainer decides whether 3.0.0 ships the flags or drops them from the help.

**Fixed.** #1199 (`1c63736ee1`) wires both flags to the engine. A rehearsal on a wheel built from `main` at `46dc7f6a18` passes J02 S11 and S12: findings fall only on the added or changed lines, and lint exits 1, as the steps expect. Recheck it on the first published candidate that contains `1c63736ee1`. `3.0.0rc6` does not.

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

status: fixed

**Summary.** On a new clean file, `cmp` reports the output of `lint --verbose` as the same bytes as the output of `lint`, in `text` and in `pretty`. Both runs exit 0, no run prints a finding row, and no `ai-residue` line appears. Other formats were not run in a step.

**Repro.** Replay step J02/S14 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: `--verbose` output that differs from the default output and names categories with no findings, such as `ai-residue`. Observed: `text: same bytes`, `pretty: same bytes` and 0 matches for `ai-residue`.

**Evidence.** `docs/journeys/J02-lint/runs/2026-12-13T08-08Z.md`, section S14.

**Triage rationale.** Intent evidence: `docs/reference/cli.md:46` (`--verbose`: show categories with no findings). Product finding for `text` and `pretty`.

**Fixed.** #1266 (`9513f4bb`) makes `--verbose` list the categories with no findings. On `slopvac==3.0.0rc10`, J02/S14 gives different bytes in `text` and `pretty`, and the verbose outputs name `ai-residue` (`J02-lint/runs/2026-12-22T19-24Z.md`, section S14).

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

status: fixed

**Summary.** `rules --md` lists `Diagram labels (diagram), recommended for: consumer`. The step compares the categories of `rules --genre consumer` with that listing and prints `consumer MISMATCH`. The `--include-excluded` count equals the plain count (230 and 230).

**Repro.** Replay step J04/S8 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: Every category that the Markdown listing recommends for `consumer`, `diagram` included. Observed: The category set of `rules --genre consumer` lacks `diagram`.

**Evidence.** `docs/journeys/J04-explain-rules-genre-validate/runs/2026-12-13T08-08Z.md`, section S8.

**Triage rationale.** Intent evidence: `docs/reference/rules.md:675` recommends `diagram` for `consumer`, and `docs/contract/rules.md:216-217` says `recommended_for` filters `slopvac rules --genre`. Product finding.

**Fixed.** #1265 (`568527dc`) makes `rules --genre` list the categories that ship off, `diagram` among them. On `slopvac==3.0.0rc10`, J04/S8 matches the categories of `consumer`, `reference` and `informal` with their `recommended_for` (`J04-explain-rules-genre-validate/runs/2026-12-22T19-24Z.md`, section S8).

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

status: fixed

**Summary.** `rules --genre` prints `0 rule(s) in 0 category(ies)` for `ui-copy`, `agent-instructions`, `tutorial`, `how-to`, `reference-page` and `explanation`. Step S9 passes, because it asserts the output form and exit 0 only. The empty lists are an open question, recorded as Known gap G5 of J04.

**Repro.** Replay step J04/S9 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: The documents do not say that every genre has a recommended category. Observed: Six genres print `0 rule(s)` and exit 0.

**Evidence.** `docs/journeys/J04-explain-rules-genre-validate/runs/2026-12-13T08-08Z.md`, section S9.

**Triage rationale.** Product question. `docs/reference/cli.md:75` says only "Only rules in categories recommended for this genre". A maintainer decides whether an empty list is intended.

**Fixed.** #1306 (`ac0d24cf`) makes `rules --genre` inherit the recommendations of the genres a genre extends. On `slopvac==3.0.0rc10`, J04/S9 lists rules for 11 of the 12 shipped genres, and `ui-copy` lists none because no shipped category names it (`J04-explain-rules-genre-validate/runs/2026-12-22T19-24Z.md`, section S9).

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

status: fixed

**Summary.** `validate docs/fm-badgenre.md`, whose front matter sets `genre: nosuchgenre`, prints `checked 1 file(s): 0 problem(s)` and exits 0. The inline `genre=` directive was not run in a journey step, so this finding covers front matter only.

**Repro.** Replay step J04/S13 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: `config-invalid-value`, as `lint` reports for the same file. Observed: `checked 1 file(s): 0 problem(s)`, exit 0.

**Evidence.** `docs/journeys/J04-explain-rules-genre-validate/runs/2026-12-13T08-08Z.md`, section S13.

**Triage rationale.** Intent evidence: `docs/reference/cli.md:333` (`validate` checks front matter), and `docs/contract/config.md:199` (a genre that no layer registers is an error with `config-invalid-value`). Product finding.

**Fixed.** #1264 (`ab18beaf`) makes `validate` refuse a genre that no layer registers. On `slopvac==3.0.0rc10`, J04/S13 exits 1 with `config-invalid-value` for `docs/fm-badgenre.md` (`J04-explain-rules-genre-validate/runs/2026-12-22T19-24Z.md`, section S13).

## JV-0007 -- `plugins add` of a path plugin with an executable command exits 2 with `sync-failed`, and the config keeps no entry

<!-- journey-finding
journey: J08
step: S11
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T11-37Z
triage: suspected-regression
severity: P2
-->

status: open

unconfirmed: the step S11 is retired, so the only evidence is the earlier run, in the git history.

**Summary.** Unconfirmed. In the earlier run, a code plugin in a project directory, with a `run` script of mode 0755, was valid (`plugins validate` exited 0), but `plugins add demo-code --source plug/demo-code` exited 2 with `error[sync-failed]: details are withheld because they can name paths outside the project`. The step checked only the config, which kept no `demo-code` entry. It checked no lock, no lock entry and no other state, so the finding claims nothing about them. The step S12 of the same run added a different plugin (`demo-trust`, a different id and path, with a script of mode 0644), and that add exited 0. The cause is unknown: the error withholds its detail. `plugins add` refreshes the OCI revocations over the network when the run is online (`crates/slopvac-plugins/src/sync/mod.rs:907-909`), so S11 is retired and not run again (G15 of J08).

**Repro.** None in the journey: the step S11 is retired. The evidence is the earlier record only.

**Expected vs observed.** Expected: exit 0, one `[[plugins]]` entry and a notice to run `plugins trust`. A directory plugin keeps the modes of its source, and its digest covers them. Observed: exit 2, `sync-failed`, `config lacks demo-code`.

**Evidence.** The earlier run record `docs/journeys/J08-plugins/runs/2026-12-13T11-37Z.md`, section S11, at commit `bf612c931c` (removed from the tree with the retirement of S11).

**Triage rationale.** Intent evidence: `docs/contract/plugins.md` section 2 ("A git or directory plugin keeps the modes of its source. The digest of a git plugin covers them, and so does the trust hash of a code plugin from either source") and section 8 (`plugins add` writes one `[[plugins]]` entry); `docs/contract/plugins.md:44` and `:149` say that `plugins add` of a valid path plugin succeeds. The earlier run disagrees with both, as far as the step checked it: the config. A maintainer reproduces it before it is treated as a regression.

**Recheck 2026-12-22.** Not reproduced offline. Step J08/S27, which replaces the retired S11 and runs under `"$DENY"` with `SLOPVAC_OFFLINE=1`, adds a code plugin whose command has mode 0755 with exit 0 and a `code` lock entry, on `3.0.0rc10` and on a local build of origin/main `dc1da624` (`docs/journeys/J08-plugins/runs/2026-12-22T19-40Z.md`, section S27). The earlier run was online, where `plugins add` refreshes the revocation list first, so the finding stays open until an online run or a maintainer confirms the cause.


## JV-0008 -- The help of `plugins trust` says that the command refuses

<!-- journey-finding
journey: J08
step: S12a
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T12-44Z
triage: suspected-regression
severity: P3
-->

status: fixed

unconfirmed: the claim that the command records trust rests on the retired step S12, which is in the git history only.

**Summary.** `slopvac plugins trust --help` and `docs/reference/cli.md` said "This build cannot load plugin files yet, so it refuses." Step J08/S12a showed that text in the rc6 run (`grep -c refuses` printed `1`). The generated reference and the registry were fixed in `3afa42f3`. The earlier run of the retired step S12 showed the opposite for one plugin: `plugins trust demo-trust` exited 0, printed the content hash and recorded one trust record. That plugin had a different plugin id (`demo-trust`) and path (`plug/demo-trust`) from the plugin of S11, and a different mode of its script (0644). S12 added the plugin with `plugins add`, so it is retired (G16 of J08) and the behaviour claim is unconfirmed.

**Repro.** Replay step J08/S12a of the journey against `slopvac==3.0.0rc6`. The step shows the help text only.

**Expected vs observed.** Expected: a help text that describes recording trust for the content hash of a code plugin. Observed: the first help line ends with the sentence about refusing, and `grep -c refuses` prints `1`.

**Evidence.** The record `docs/journeys/J08-plugins/runs/2026-12-13T12-44Z.md`, section S12a, at commit `dc1da624` (removed from the tree with the retirement of S12a). For the behaviour: the earlier record `docs/journeys/J08-plugins/runs/2026-12-13T11-37Z.md`, section S12, at commit `bf612c931c`.

**Triage rationale.** Intent evidence: `docs/contract/plugins.md` section 8 (`plugins trust` records trust for the trust hash of a code plugin). The help text disagrees with it. Product finding on the help text: `docs/reference/cli.md:512` carries the same sentence. The reference page is generated from it, so one fix covers both.

**Fixed.** #1277 (`3afa42f3`, in `rc/v3.0.0-rc.7` and later) corrects the help of `plugins trust` to match the contract. On `3.0.0rc10` the help no longer says that the command refuses, and on 3.0 the command takes data plugins too (#1608). Step S12a is retired, because a help text is wording; J08/S22 checks the trust record instead.


## JV-0009 -- `plugins build` in the directory of a locked path plugin makes `plugins sync` fail with `digest-mismatch`

<!-- journey-finding
journey: J08
step: S16a
journey_version: 1
commit: bdb1f31afc95a14bf20aab9b41da6621937d3c71
run: 2026-12-13T11-37Z
triage: product-question
severity: P2
flag: product-decision
-->

status: open

unconfirmed: the step S16a is retired, so the only evidence is the earlier run, in the git history.

**Summary.** Unconfirmed. In the earlier run, after `plugins build plug/demo-data ...` wrote `plug/demo-data/target/plugin/`, `plugins sync` of the project that locked `plug/demo-data` as a path source exited 2 with `digest-mismatch`. The digest of the directory appeared to include `target/`. `plugins validate` and `plugins build` pass over `target`. After `rm -rf plug/demo-data/target` the sync exited 0. The step asserted no outcome for that sync. `plugins sync` refreshes the OCI revocations over the network when the run is online (`crates/slopvac-plugins/src/sync/mod.rs:907-909`), so S16a is retired and not run again (G8 of J08).

**Repro.** None in the journey: the step S16a is retired. The evidence is the earlier record only.

**Expected vs observed.** Whether the digest of a path source should pass over `target`, as the file listing of `validate` and `build` does, is the question. Observed in the earlier run: `plugins sync` exited 2 with `digest-mismatch`, and the exit was 0 again after `target/` was removed.

**Evidence.** The earlier run record `docs/journeys/J08-plugins/runs/2026-12-13T11-37Z.md`, section S16a, at commit `bf612c931c` (removed from the tree with the retirement of S16a).

**Triage rationale.** `docs/contract/plugins.md` section 8 states the pass-over rule for `plugins validate` and `plugins build` only. Section 7 does not say which files the digest of a path source covers. A plugin author who builds in the working tree of a plugin that the same project locks may get a mismatch. A maintainer decides whether the digest passes over `target` too.

**Recheck 2026-12-22.** Reproduced with egress denied: on `3.0.0rc10` and on a local build of origin/main `dc1da624`, `plugins build` of a locked path plugin in place, then `"$DENY" slopvac plugins sync`, exits 2 with `digest-mismatch`. No step asserts it, because the expected answer is the product decision (J08 G8).

**Recheck 2026-12-25.** #1776 answers the product question: the lock pins the path of a project directory and holds no digest for it, so `plugins sync` no longer hashes a path plugin against the lock, and a build in place no longer fails it. A code plugin needs `plugins trust` again after the build. Close this entry once #1776 merges.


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

unconfirmed: the only evidence is the earlier run, made with inherited credentials.

**Summary.** Unconfirmed. In the earlier run, with the network on and the revocation list cached, `plugins search terms` exited 2 with the notice `index-fetch-failed: index slopvac could not be fetched, read or recorded in its cache`, and `--json` gave 0 listings and the same notice code. That run inherited the registry credentials of its environment, and the notice does not say why the fetch failed. The cause is unknown, and publication of the default index is unproven. The step S18 is retired and is not run again (G7 of J08).

**Repro.** None in the journey: the step S18 is retired. The evidence is the earlier record only, which is in the git history of this branch.

**Expected vs observed.** Expected: exit 0 and the listings of the first-party index. Observed: exit 2, `index-fetch-failed`, 0 listings.

**Evidence.** The earlier run record `docs/journeys/J08-plugins/runs/2026-12-13T11-05Z.md`, section S18, at commit `5049ac60fb` (removed from the tree with the retirement of S18).

**Triage rationale.** Intent evidence: `docs/contract/plugin-index.md` (the default index is the signed OCI artifact `oci://ghcr.io/slopvac/plugin-index`, and `plugins search` reads it). The release process publishes it after a first-party plugin release. A maintainer decides whether 3.0.0 ships with the index published, or whether `plugins search` should report an unpublished default index differently. The cause (an unpublished artifact, a credential input, a token or a client fault) is not confirmed, so the finding claims no token denial.

## JV-0011 -- The diagram rules report nothing on the source inside a PNG

<!-- journey-finding
journey: J12
step: S10
journey_version: 1
commit: cd10c4e23765d11608732f7e618280953569981d
run: 2026-12-13T17-42Z
triage: product-question
severity: P3
flag: product-decision
-->

status: open

**Summary.** With `categories.diagram = "warning"`, `core:diagram.label-run-on` and `core:diagram.note-long` report nothing on the labels of a PNG that embeds a draw.io, Excalidraw or PlantUML source. The same rule reports the same 12-word label in a fenced Mermaid block (J12/S2) and in a PlantUML fence (J12/S3). The run has exit 0, no finding and no `diagram-unchecked` entry.

**Repro.** Replay step J12/S10 of the journey as recorded at commit `cd10c4e23765d11608732f7e618280953569981d` (the step text has since been rewritten) against `slopvac==3.0.0rc6`. It lints `png/long.drawio.png` with `on.toml` and expects a `core:diagram.label-run-on` line.

**Expected vs observed.** Expected: `F core:diagram.label-run-on 1:1` for each of the three PNG sources. Observed: `long.drawio.png exit=0`, an empty report. A direct run of `long.excalidraw.png` and `long.png` gave the same empty reports.

**Evidence.** `docs/journeys/J12-diagrams/runs/2026-12-13T17-42Z.md`, section S10.

**Triage rationale.** Product question. `docs/guides/binary-inputs.md` promises that slopvac lints the extracted prose of a binary input, and `docs/reference/rules.md` (Diagram labels) says the diagram rules run on Excalidraw and draw.io sources. The engine reads the extracted PNG segments as Markdown, not as diagram sources, so the two readings disagree and neither is clearly right. `docs/contract/policies.md` makes a stand-alone diagram file `input-unsupported` (G4 of J12). A maintainer decides whether the PNG sources are in scope for the diagram rules. The step stays failing until then.

**Recheck 2026-12-22.** Unchanged on `3.0.0rc10`: J12/S10 reports prose findings and no `core:diagram.` finding for the three PNG sources (`docs/journeys/J12-diagrams/runs/2026-12-22T19-40Z.md`, section S10).


## JV-0012 -- `prime --rules-dir` and `doctor --binary` answer `usage`, not `removed-option`

<!-- journey-finding
journey: J14
step: S7
journey_version: 1
commit: cd10c4e23765d11608732f7e618280953569981d
run: 2026-12-13T17-42Z
triage: suspected-regression
severity: P3
-->

status: fixed

**Summary.** Ten of the 12 removed 2.x options exit 2 with `error[removed-option]` and a message that names the replacement. `slopvac prime --rules-dir x` and `slopvac doctor --binary x` exit 2 with `error[usage]: unexpected argument` and no pointer to the replacement.

**Repro.** Replay step J14/S7 of the journey against `slopvac==3.0.0rc6`.

**Expected vs observed.** Expected: `error[removed-option]` for every option in the table of section 6 of the migration guide. Observed: `error[usage]` for `prime --rules-dir` and `doctor --binary`. The exit code (2) is right.

**Evidence.** `docs/journeys/J14-migrate-2x/runs/2026-12-13T17-42Z.md`, section S7.

**Triage rationale.** Intent evidence: `docs/migrate-2-to-3.md` section 6 lists `--rules-dir` on `prime` and `doctor --binary` as removed surfaces, and `docs/contract/policies.md` (general codes) assigns `removed-option` to a 2.x option that 3.0 removed, with a message that points to what replaces it.

**Fixed.** #1263 (`948b435f`) answers `prime --rules-dir` and `doctor --binary` with `removed-option`. The run `docs/journeys/J14-migrate-2x/runs/2026-12-22T19-20Z.md` on `slopvac==3.0.0rc10` passes J14/S7: all 12 option runs exit 2 with `error[removed-option]`.

## JV-0013 -- The GitHub prerelease of the candidate `rc/v3.0.0-rc.6` does not exist, so its archives and `.minisig` files cannot be downloaded

<!-- journey-finding
journey: J16
step: S4
journey_version: 1
commit: 8ede6b659ad028bcd5871d7ab9aff7e4c3618ff5
run: 2026-12-13T17-57Z
triage: suspected-regression
severity: P2
-->

status: fixed

fix loop: report-only

**Summary.** The archive `slopvac-aarch64-apple-darwin.tar.gz` of the candidate answers HTTP 404 at `https://github.com/slopvac/slopvac/releases/download/rc/v3.0.0-rc.6/`. The release lookup by tag (`gh api repos/slopvac/slopvac/releases/tags/rc/v3.0.0-rc.6`) answers HTTP 404 too. The `GitHub prerelease` job of the `Publish to PyPI` run 49020318539 (tag `rc/v3.0.0-rc.6`) is `skipped`, and so is the same job of the rc.5 run 48283714968 and the rc.4 run 47665088425. The cause of the skip is unverified.

**Repro.** Replay step J16/S4 of the journey against `slopvac==3.0.0rc6`. The step prints `fail: JV-0013 archive http 404`, so the minisign verification and the tampered-copy check did not run on a real asset.

**Expected vs observed.** Expected: the prerelease with the archives and a `.minisig` file for each, which verify with `keys/slopvac-release.pub`. Observed: HTTP 404 for the archive and for the tag, and a skipped `prerelease` job in the three candidate runs.

**Evidence.** `docs/journeys/J16-install-update/runs/2026-12-13T17-57Z.md`, section S4. The runs 49020318539, 48283714968 and 47665088425 of `publish-pypi.yml`. `gh release view v2.18.1` lists no assets either, so no stable release holds an archive to test minisign against.

**Triage rationale.** Intent evidence: `docs/release/candidates.md:36` (step 7: the `prerelease` job "attaches the archives, checksums, wheels and `.minisig` files to the unpublished prerelease that release-please made for the tag", then publishes it) and `docs/release/candidates.md:50` ("The GitHub prerelease also carries the archives for manual download, each with a `.minisig` file"). `.github/workflows/publish-pypi.yml:377-381` defines the job `prerelease` (`GitHub prerelease`) with the condition `needs.validate.outputs.publish == 'true' && needs.validate.outputs.stable != 'true'`. `.github/workflows/release.yml:44-46` starts only on tags of the form `v[0-9]+.[0-9]+.[0-9]+`, so it does not build candidates. The documented process promises the prerelease with minisign assets for a candidate, and no run shows it. This finding does not claim why the job was skipped.

**Fixed.** #1238 (`19222778`) publishes the GitHub prerelease for every candidate tag. The prerelease `rc/v3.0.0-rc.10` holds the archives, checksums and wheels, each with a `.minisig` file. The run `docs/journeys/J16-install-update/runs/2026-12-22T19-20Z.md` on `slopvac==3.0.0rc10` passes J16/S4 and S4a: the archive answers HTTP 200, its signature and its signed checksum verify against `keys/slopvac-release.pub`, and a tampered copy is refused.

## JV-0014 -- Under `"$DENY"` on Linux the plugin host reports `plugin-spawn-failed` and starts no hook

<!-- journey-finding
journey: J18
step: S5
journey_version: 1
commit: dc1da624a1de9e1f42cc7967017f84b28c241f58
run: 2026-12-22T19-49Z
triage: product-question
severity: P2
-->

status: fixed

**Resolution.** The cause was the wrapper: `unshare --map-root-user` shows root-owned directories as owned by `nobody`, so the trusted-directory check refused every path. The wrapper of `docs/journeys/README.md` now denies IP egress without a user namespace (bead `slopvac-8l4.23.201`). J11 S12 to S14 rerun under it match the unsandboxed result. The sweep before rc.11 reran, against a build of `origin/main` at `8fb4516e2`, the `"$DENY"` steps of J06 (S13), J08 (S19 to S31, S36, S37), J09 (S11 to S13, S18), J10 (S18) and J18 (S5, with the Python SDK built from the checkout). Each starts its plugin or finds `gh` as without the wrapper. J10 S19 and S20 start their plugin without `"$DENY"`: S19 sets every proxy variable to a closed port and S20 passes `--offline`. That is a substitute guard, and it does not establish sandbox containment (`docs/contract/config.md:115`). J10 S21 runs `prime` without `"$DENY"`. None of the three ran under the wrapper (`not run`: the steps have no `"$DENY"` before the call).

unconfirmed: found in the authoring check against a debug build of `origin/main`, not in a candidate run, because the candidate `3.0.0rc10` has no `[hooks]`.

**Summary.** With `hk` locked, trusted and routed, `"$DENY" "$SLOPVAC" lint t.md --format json` exits 2 and lists two `plugin-spawn-failed` entries under `unchecked`, whose messages name `hk:mark` and `hk:words`, and the plugin's start marker gets no line. The same command without `"$DENY"` passes, and `"$DENY" hk/plugin.py` starts the plugin. `"$DENY"` on Linux is `unshare --map-root-user --net`. The report gives no detail, so the cause is not known. The setup the launcher of `crates/slopvac-plugins/src/launch.rs` runs before it starts the plugin is one place to look; no test confirmed it, and the behaviour outside this setup is not known.

**Repro.** J18 P3 and S1 to S4, then S5 with `"$DENY"` before `"$SLOPVAC"`.

**Expected vs observed.** Expected: the tagger runs, `contexts_seen` holds `code` and the exit is 1, from the core findings. Observed: exit 2, two `plugin-spawn-failed` entries in `unchecked`, no plugin process.

**Evidence.** The authoring evidence of `docs/journeys/J18-plugin-hooks/runs/2026-12-22T19-49Z.md`.

**Triage rationale.** No contract says whether a plugin must start inside a user namespace without network. A maintainer decides whether this is a defect of the launcher or a supported limit, and whether the error should name the cause.

## JV-0020 -- `lint` does not read `.slopvac/terms.toml` unless `terms.files` names it

<!-- journey-finding
journey: J07
step: S13
journey_version: 1
commit: 4a18e3fb620dbde55c6b4554729f3e1e03226284
run: 2026-12-22T19-40Z
triage: product-question
severity: P2
flag: product-decision
-->

status: fixed

**Resolution.** #1644 makes `lint` read `.slopvac/terms.toml` by default. J07 S13 rerun against `origin/main` at `8fb4516e2` prints `default exit=0` and `[('core:terms.casing', 1, 22)]`.

**Summary.** `slopvac terms check` reads `.slopvac/terms.toml` by default, and `slopvac lint` does not. With the term `Zorblax` only in `.slopvac/terms.toml`, `terms check z.md` reports `zorblax -> Zorblax` and exits 1, and `lint z.md --category terms --format json` reports no finding. With `[terms] files = [".slopvac/terms.toml"]` in `slopvac.toml`, `lint` reports `core:terms.casing` at the same position. The same holds on a local build of origin/main `dc1da624`. J07/S6 did not show it, because its terms are also built in.

**Repro.** Replay step J07/S13 of the journey against `slopvac==3.0.0rc10`.

**Expected vs observed.** Expected: `default exit=0` and `[('core:terms.casing', 1, 22)]`. Observed: `default exit=0` and `[]`.

**Evidence.** `docs/journeys/J07-terms/runs/2026-12-22T19-40Z.md`, section S13. `crates/slopvac/src/lint_terms.rs:136-175`: `inputs` reads only the paths of `terms.files` and `terms.blocklists`; no code outside `crates/slopvac-terms` names `.slopvac/terms.toml`.

**Triage rationale.** `docs/contract/plugins.md` section 6 (line 119: "The project file `.slopvac/terms.toml` and the terms files from plugins and styles merge") and `README.md:130` ("Terms live in `.slopvac/terms.toml` ... A term sets the spelling that the casing rule checks") say that `lint` reads the project file. The code reads it only through `terms.files`, and no change record says which is intended. A maintainer decides whether `lint` reads the default file or the documents name `terms.files`.

## JV-0015 -- The README that the site links pins an older candidate than the one it describes

<!-- journey-finding
journey: J19
step: S2
journey_version: 1
commit: 4a18e3fb620dbde55c6b4554729f3e1e03226284
run: 2026-12-22T19-42Z
triage: suspected-regression
severity: P3
-->

status: open

**Summary.** The quick start on `https://slopvac.dev/` links the README at `rc/v3.0.0-rc.10`. Its install command is `uv tool install 'slopvac==3.0.0rc6'`, four candidates behind. The README on `main` at `dc1da624` names `3.0.0rc9` while `3.0.0rc10` is the newest wheel on PyPI. A new user who copies the command installs an older candidate than the one the site documents.

**Repro.** J19 S2.

**Expected vs observed.** Expected: the pin of the linked release, `uv tool install 'slopvac==3.0.0rc10'`. Observed: `uv tool install 'slopvac==3.0.0rc6'`.

**Evidence.** `docs/journeys/J19-docs-site/runs/2026-12-22T19-42Z.md`, section S2.

**Triage rationale.** Intent evidence: `docs/guides/quick-start.md` sends the reader to the README for installation, and the README's install table names a pinned candidate until 3.0.0. Nothing states that the pin may lag the tag, so the stale pin is a suspected regression of the release step that bumps it.

## JV-0021 -- A language server document over the 64 MiB cap ends the session instead of giving `document-too-large`

<!-- journey-finding
journey: J09
step: S16
journey_version: 2
commit: 4a18e3fb620dbde55c6b4554729f3e1e03226284
run: 2026-12-22T21-05Z
triage: product-question
severity: P3
flag: product-decision
-->

status: fixed

**Resolution.** #1644 raises the frame cap above the document cap, so the notice can fire. J09 S16 rerun against `origin/main` at `8fb4516e2` prints `big exit=0`, `diagnostics big.md count=1 codes=document-too-large` and `server-exit=0`.

**Summary.** `docs/contract/policies.md` line 220 says that the language server drops a document over 64 MiB and publishes the notice `document-too-large` instead of findings. A `didOpen` with a document of 64 MiB and one byte makes the server stop: with `eof` after the open it exits 2 with `error[lsp-io-failed]: language server input or output failed: invalid data`, and with `shutdown` the client waits 30 s for a reply and gives up (exit 3).

**Repro.** Replay step J09/S16 of the journey against `slopvac==3.0.0rc10`.

**Expected vs observed.** Expected: `diagnostics big.md` holds the notice `document-too-large`, `diagnostics small.md count=4` follows and `server-exit=0`. Observed: `big exit=3` and `error: no reply to shutdown within 30 s; the client killed the server`.

**Evidence.** `docs/journeys/J09-lsp/runs/2026-12-22T21-05Z.md`, section S16. `crates/slopvac-lsp/src/frame.rs:39-40`: `MAX_FRAME_BYTES` is `MAX_DOCUMENT_BYTES`, so the frame that carries a document over the cap is refused first, as `FrameError::TooLarge`, which is a framing error. A document of exactly the cap or less cannot fit in a frame, because the frame holds the JSON around the text. No `document-too-large` diagnostic is reachable from the wire.

**Triage rationale.** No change record names the intended behavior. Either the frame cap should leave room above the document cap, so the notice can fire, or `policies.md` should say that an oversize document ends the session. A maintainer decides. The local debug build of main was not run.
