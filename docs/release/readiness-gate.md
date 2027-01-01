# Release-readiness gate

`scripts/release_gate.py` runs the checklist for the 3.0.0 release (bead `slopvac-8l4.13.9`) and prints one row of evidence per item. A candidate is promoted to stable only when the script exits 0 in full mode, the default.

```sh
python3 scripts/release_gate.py --candidate TAG                    # Markdown table
python3 scripts/release_gate.py --candidate TAG --json             # machine-readable
python3 scripts/release_gate.py --candidate TAG --evidence PATH    # other evidence file
python3 scripts/release_gate.py --commands-only                    # pinned commands only
python3 scripts/release_gate.py --candidate TAG --tag TAG2         # TAG2 is rc/vX.Y.Z-rc.N or vX.Y.Z
```

`--tag` selects the compatibility checks for a tag. `--candidate TAG` names the `rc/vX.Y.Z-rc.N` tag of the final candidate. Full mode needs it: without it the `release-validation` approval is tied to no commit, so the run cannot pass. It exits 2 if no item fails. `--commands-only` skips that item.

| Exit | Meaning |
| --- | --- |
| 0 | All items passed. |
| 1 | At least one item failed. |
| 2 | A tool such as `bd`, `cargo`, or `cargo-nextest` is missing, or the tracker output is empty or malformed, so an item could not run. Exit 2 is never a pass. Without `--candidate`, the `release-validation` item is incomplete, so a full run with no other failure exits 2 (see [Recorded approvals](#recorded-approvals)). |

## Command items in the release jobs

`--commands-only` runs the six pinned commands (`compat-preserve-python`, `conformance-sdk`, `conformance-contract`, `perf-budgets`, `perf-installed-binary` and `landing-real`) and three rows that run in both modes. The `suites-configured` row checks that each command equals its trusted argv, the `compat-pending` row checks the pending preserve rows against the tag (see [The tag of a run](#the-tag-of-a-run)), and the `docs-released` row reads the install docs (see [Install docs on a stable release](#install-docs-on-a-stable-release)). It reads the same `scripts/release-gate.toml` as full mode and skips the tracker and the evidence file. The exit codes are those of full mode: 1 when an item failed, else 2 when an item could not run, else 0. A failed item and an incomplete item together exit 1.

The reusable workflow `.github/workflows/release-gate.yml` runs this mode in the job "Release gate (command items)":

- It runs on `ubuntu-24.04` with `contents: read`, no secrets and no environment. One step lifts the AppArmor limit on unprivileged user namespaces, because the `landing-real` item runs the docs scenarios in a network namespace (`unshare -rn`).
- `release-build.yml` calls it in the merge queue entry of every 3.x release PR, with the tag that the entry's `.release-please-manifest.json` names, before the tag exists. A failure fails `ci-gate`, so the release PR does not merge and nothing is tagged. `publish-pypi.yml` runs no gate on the tag: its publishing jobs need `verified`, the fetch of that entry's build, which exists only when the entry's run succeeded.
- `release.yml` calls it on pushes of gated 3.x tags, and never on a pull request. It passes `peer-workflow: publish-pypi.yml`, so its call runs none of the gate's jobs, and a stable tag runs the command items once. Its one job, "Release gate (peer run)", waits for the gate, axe and TypeScript SDK referee jobs of the `publish-pypi.yml` run of the same push, and fails unless all three succeeded.
- The same workflow has a second job, "HTML report accessibility", which calls `.github/workflows/a11y.yml`. It runs axe-core on the HTML report snapshots in the light and the dark scheme, for row H1 of the policies.md section 4 table. It needs Node and a browser, so it runs as a job and not as a command item. Its result is part of the `release-gate` result: a failed axe run stops all jobs that need the gate. On a stable tag, the peer workflow check (`check-peer-gate`) also requires the peer run's axe job to have succeeded, and it refuses a finished peer run that has none. A change to `a11y.yml` or `tests/a11y/` also triggers the pull request run; a report change runs the HTML snapshots and the `a11y` job in pull request CI instead.
- A pull request that changes `.github/workflows/release-gate.yml`, `scripts/release_gate.py`, `scripts/release-gate.toml`, `.github/workflows/a11y.yml`, `tests/a11y/` or the gate's tests also runs the workflow on its own trigger. The job runs once the pull request is marked ready for review, and on each push after that. The run checks out the pull request's head and runs the same command items, with the same permissions and one concurrency group per pull request. A change to the gate is therefore tested before it merges.
- Each release call passes its tag as the workflow's required `tag` input, and the job hands it to the script as `--tag`. The pull request run has no tag, so its compatibility items report as on a release candidate.
- A call with a tag also passes `--nightly-repo`, which adds the `nightly-green` item. It judges the latest full-suite `nightly.yml` run on `main`, titled `Nightly (full suite)`, and the latest completed daily run started by its schedule when that one is newer. A full-suite run reruns every daily job, so it supersedes an older daily run, and a daily pass does not clear a failure that only the whole suite shows. The daily run query filters on `event=schedule`, so it skips a manual dispatch. The full-suite run is either the weekly scheduled one or a manual dispatch on `main` with the `scope` input set to `full`, whichever is newer. The run list carries no dispatch inputs, so the gate reads the scope from the title: `nightly.yml` sets its `run-name` to `Nightly (full suite)` for the Monday schedule and for `scope: full`, and to `Nightly` otherwise. A second query, filtered on `event=workflow_dispatch`, lists the dispatched runs. A full-suite run counts only when its `head_sha` is an ancestor of the release commit, the checkout's `HEAD`, and its `created_at` is at most 7 days old. The gate job checks out the whole history so that git can answer the ancestor question. A newer run that misses either condition is skipped, and the newest run that meets both is judged. With no such run among the latest 30 scheduled and 30 dispatched runs, the item is incomplete and names why each full-suite run did not count. Each judged run must have succeeded, or each of its failed jobs needs an entry in `scripts/nightly-waivers.toml` that names that run id, the job, a bead and a reason. A waiver for another run does not count. On a release candidate the item is advisory: a failed or incomplete result passes with its status and evidence, because the release build's own `heavy` run tests that commit. A stable release still fails on it. The item reads all pages of the jobs of the run attempt that completed, so a rerun that starts later does not change the list. A reply it cannot read whole, or one whose job total changes between pages, is incomplete, exit 2. The pull request run passes no tag and skips the item.
- A call with a tag also passes `--release-repo`, which adds the `latest-release` item. GitHub's `releases/latest` must be a published stable app release, `vX.Y.Z`. A plugin, SDK or candidate release there fails the item, with the command that marks the newest `vX.Y.Z` as latest. An unreadable reply is incomplete, exit 2. The nightly runs the same check, `scripts/release/latest_release.py`, as its `latest-release` job. The pull request run passes no tag and skips the item.
- Every 3.x job that signs, publishes, uploads, attests, hosts or announces waits for it, so an exit of 1 or 2 stops them.

The comparison with 2.x is a comparison with recorded data. The 2.x package is gone from the tree, so no run starts it. One check reads 2.x results: the frozen preserve check, `tests/contract/test_preserve_behavior_frozen_2x.py`, compares `migrate --preserve-behavior` with `tests/contract/fixtures/profile_mapping_2x.json`, which was recorded at the 2.x oracle commit `f95e45165649e29dd876e60520425b60b53c73b4`. The golden suite holds no 2.x data: it pins the 3.0 output as snapshots. To record the preserve fixture again, check out the commit in a worktree (see `tests/golden/v3/README.md`).

- On a stable tag, `release.yml`'s gate job and its provenance job wait for the release gate of `publish-pypi.yml` for the same push, so a gate that fails there stops the publishing jobs of both workflows.

Full mode stays the promotion check. Before a candidate is promoted to stable, the maintainer checks out the candidate tag and runs `python3 scripts/release_gate.py --candidate rc/vX.Y.Z-rc.N`, which adds two groups of items to the command items:

- the tracker items `release-beads`, `no-stubs` and `soft-blocked`, which need `bd`;
- all recorded approvals in `release-evidence.toml`: the security review, the four signed-artifact triples, the policies doc, the accessibility pass and the release validation (see [Recorded approvals](#recorded-approvals)).

## Items

| Item | How it is checked |
| --- | --- |
| All `release:3.0.0` beads closed | `bd list --label release:3.0.0` returns nothing, except the ids in `allowed_open` in `scripts/release-gate.toml`. |
| Zero open `stub` beads | `bd list --label stub` returns nothing. |
| No open `soft-blocked` bead with an open swap bead | For each open `soft-blocked` bead, no open `stub` bead links to it or names it, and it names no open `stub` bead. |
| Compatibility matrix preserve rows (Python tests) | `compat-preserve-python` |
| No compatibility preserve row pending | `compat-pending`: on a stable tag, `docs/contract/compat/pending.toml` lists no row. See [The tag of a run](#the-tag-of-a-run). |
| Python SDK conformance test | `conformance-sdk` |
| Contract tests (schemas, positions, lint report, matrix) | `conformance-contract` |
| Performance budgets (Rust) | `perf-budgets` |
| Installed binary budgets | `perf-installed-binary` |
| Landing page from the core plugin and a real landing-scenario run | `landing-real` |
| Every mandatory suite is configured | `release-gate.toml` lists all six commands, each equal to its trusted argv (see [Pinned runners](#pinned-runners)). |
| User install docs pin no prerelease | `docs-released`, see [Install docs on a stable release](#install-docs-on-a-stable-release). |
| Recorded approvals | One passing record for each approval in the evidence file (see [Recorded approvals](#recorded-approvals)). |

The tracker queries need `bd list --json` to print a JSON array whose records carry `id`, `status`, and `labels`. Empty output, a non-array, or a record without those keys makes the item incomplete (exit 2), never a pass.

On Linux, `perf-installed-binary` needs a C compiler on `PATH` as `cc`. The harness builds `scripts/perf/maxrss.c`, a small parent process, so the peak RSS it reads belongs to the binary and not to the Python interpreter. Without `cc` the harness exits 3, and the gate reports the item as incomplete. A target that cannot start (a missing or non-executable file, or one the kernel rejects, such as a script with no interpreter line) wins over a missing `cc`: the harness launches the target once, exits 2, and the gate fails the item.

The Rust suites the gate once ran (golden, accuracy, compatibility preserve rows, conformance, HTML report snapshots and migration end-to-end) run in `heavy.yml` in the merge queue entry of every release PR. `release-build.yml` starts that job beside the gate, not after it. Its `heavy-suites` job reads the `ci` and `nightly` JUnit reports of each of heavy's two linux-x64 partitions. It fails when one of the four reports is missing, and unless each of those six suites passed at least one test (`scripts/ci/heavy_suites.py`). A suite whose tests were all deleted or renamed therefore blocks the release PR, as an empty gate item did. A `heavy_` or `nightly_` prefix on a name segment picks the test's tier in `.config/nextest.toml`, and a test renamed that way still counts for its suite.

Before its command items, the gate job runs `scripts/generated.py` on the release tree and fails on any difference.

## Pinned runners

Each item runs one trusted command. The `run` array of its entry in `scripts/release-gate.toml` must equal the argv in `TRUSTED_COMMANDS` in `scripts/release_gate.py`, word for word. The script rejects another executable, a changed filter or flag, an extra command, and a non-string id. It never runs a rejected command, and it runs all accepted commands from the repository root.

A module filter selects the tests whose name starts with a module path. The crates `slopvac`, `slopvac-engine` and `slopvac-plugins` link their integration tests into one `it` binary, which names each test after its former file first, such as `stdin::compat::preserve::invalid_utf8_names_stdin_and_the_first_bad_byte`. So the filter allows one leading module before the path, `test(/^([a-z0-9_]+::)?<path>/)`, and names no binary, because nextest refuses a `binary()` that matches none. In the tests of origin/main and of this layout it selects the same tests as the old `test(/^<path>/)`, mapped through the rename. The `perf-budgets` row uses this form with its own path.

| Item id | Command | State on main |
| --- | --- | --- |
| `compat-preserve-python` | `python3 -m pytest -q -m compat` | Runs the Python tests that carry the `compat` marker, which names the preserve rows the test proves. On a stable tag the run also writes a JUnit report, and the item passes only when at least one compat test ran and passed. A skipped test does not count. Before a stable tag, a run that selects no test passes, and so does one that skips every test. |
| `conformance-sdk` | `python3 -m pytest -q -m conformance packages/slopvac-plugin/tests` | Runs the SDK's Python tests that carry the `conformance` marker, which names the policies section 4 row each proves (V9: the SDK example plugin passes the conformance suite). The run names the SDK's test directory, so a marked test elsewhere, such as C5 under `tests/contract`, cannot stand in for V9. The item fails when no test carries the marker and when a marked test is skipped, on every tag. |
| `conformance-contract` | `python3 -m pytest -q tests/contract` | Runs on main. |
| `perf-budgets` | `cargo nextest run --workspace --no-tests=fail -E 'test(/^([a-z0-9_]+::)?perf_budget::/)'` | Runs the tests in `mod perf_budget` of `crates/slopvac/tests/it/perf_budget.rs` one at a time. Nextest builds a debug binary for them. Each test compares two runs of that binary and sets no absolute number. See [Performance budget tests](#performance-budget-tests). |
| `perf-installed-binary` | `python3 scripts/perf/binary_bench.py run --binary target/release/slopvac --budgets scripts/perf/binary-budgets.toml --enforce` | Measures the release binary that the job builds. No measured number fails it. It fails when a scenario's command exits with a code that the scenario does not accept, because that scenario then has no measurement. It also fails when the scenario file holds no scenario. A missing binary exits 2, which the gate reports as failed. A budgets file that breaks the schema exits 2 as well. A measuring program that cannot be built or started exits 3, which the gate reports as incomplete. A peak RSS over its reference gets a note. See [Installed binary budgets](#installed-binary-budgets). |
| `landing-real` | `python3 -m pytest -q -m landing_real tests/docs/test_landing.py` | Runs the three `landing_real` tests of `tests/docs/test_landing.py`. They share one module-scoped page that is built from the checkout's rule listing, the generated facts and one real replay of the `landing` scenario. They assert that the page's sentence and its rewrite are the scenario's text with exit codes 1 and 0. They assert that the tune section opens with the catalog's rule and category counts, and that the hero lede names the facts' language count. They also assert that the install line is `uv tool install slopvac`, rendered in the page's `install` element with its copy button. A plain `pytest` run leaves these tests out (`addopts` in `pyproject.toml`). The release-gate workflow runs this item on a release call and on a pull request that changes one of the files in the workflow's `paths` list, such as `scripts/release-gate.toml`. Other pull requests skip it. The site build on any pull request generates the page and stops when the run differs from its fixture. |

`compat_matrix.py` writes each preserve row's Test cell from both tags. A row with neither reads `pending`. `docs/contract/compat/pending.toml` lists the pending rows, each with its owner bead. A repository test keeps the list equal to the matrix.

The nextest items pass `--no-tests=fail`, so a suite with no tests fails instead of passing with zero tests. Run the script where `python3` has the dev dependencies, for example `uv sync --locked --extra dev --all-packages` followed by `uv run --no-sync python scripts/release_gate.py --candidate rc/vX.Y.Z-rc.N`. The `--all-packages` sync builds the Python SDK's native module, which the Python pytest items import, and `--no-sync` keeps that install.

## The tag of a run

`--tag` names the tag the run is for. The tag forms are the ones the release workflows parse, through `tag_kind` in `scripts/release_provenance.py`. Three items read the tag:

- `compat-pending` reads `docs/contract/compat/pending.toml`.
- `docs-released` is enforced on a stable tag (see [Install docs on a stable release](#install-docs-on-a-stable-release)).
- `compat-preserve-python` runs the Python preserve tests. A failing test fails on every tag. On a stable tag the run also needs a readable JUnit report, so a pytest run that succeeds without one fails. Only a run that selects no test, and a run in which no test passed, otherwise depend on the tag.

| Tag | `compat-pending` | `compat-preserve-python` selects no test, or no test passed |
| --- | --- | --- |
| Release candidate, `rc/vX.Y.Z-rc.N` | Passes, and lists each pending row with its owner bead. | Passes. A run that selects no test, and a run that skips every test, pass. |
| Stable, `vX.Y.Z` | Fails while any row is pending. | Fails. A run that selects no test (pytest exit 5) fails before the report is read. A run that selects tests but passes none fails when the report shows them skipped, and the evidence gives the skipped count. |
| No `--tag` | Passes as on a release candidate, and says that the run has no tag. | Passes. A run that selects no test, and a run that skips every test, pass. |
| Any other tag | Incomplete. | Fails. |

A missing or unreadable `pending.toml`, a top-level key other than `row` (a misspelled `rows`, say), or an entry without a string `id` and `owner`, makes `compat-pending` incomplete on every tag. The compatibility matrix test, `tests/contract/test_compat_matrix.py`, reads the list with the same reader, so a list that makes `compat-pending` incomplete fails that test too. An incomplete item makes the run exit 2 unless another item fails. On a tag of neither form, the run therefore exits 2 only once `compat-preserve-python` passes, which needs a compat-tagged Python test that the report shows as passed. Until then, including when every compat test is skipped, `compat-preserve-python` fails and the run exits 1.

## Installed binary budgets

`scripts/perf/binary-budgets.toml` holds one peak RSS reference for each scenario of `perf-installed-binary`. No measured number fails the item. A run with `--budgets` prints a note on standard error for each of these:

- a peak RSS over its reference, as `note: over the peak RSS reference: <scenario>: peak_rss_kb <value> > <reference>`;
- a measured scenario with no entry in the file;
- an entry that a run of all scenarios did not measure.

With `--budgets` and `--enforce`, the run exits 1 when a scenario has no measurement, or when a run of all scenarios measured none. Each such failure prints a `run failed:` line. A scenario has no measurement when its command or a setup step exits with a code that is not accepted.

Each run measures and reports these values:

- **Peak RSS** shows the fixed cost of starting a command: the binary code it touches and the rule set-up. In the measured scenarios that cost does not grow with the input. The README scenarios, the largest inputs, show a cost that starts to grow with it.
- **Output bytes** show a command that prints more: a diagnostic printed twice, a notice on every run, or a JSON listing that grew. The count is the bytes of the command's standard output and standard error in one more run of each scenario after the timed runs. The harness sends both streams to one temporary file and counts its bytes, so it holds none of the output in memory. That run does not go through `scripts/perf/maxrss.c`, which sends the output of the timed runs to `/dev/null`.
- **Bytes read and written** come from one more run per scenario on Linux. It goes through `scripts/perf/maxrss.c --io`, which reads its own `/proc/self/io` before the fork and after the wait, with no ptrace. The kernel adds the counters of each child a process waited for to its own, so the figure covers the command and its descendants, as `read` and `write` calls saw them. The report shows `n/a` on macOS, and also when the I/O run fails, exits with a code the scenario does not accept, or has not ended after 60 seconds. At that deadline the harness kills the run's process group. Such a run fails nothing, and a note on stderr gives the reason.

The binary size has no budget (owner decision, 2026-12-30). Each run still reports it below the table and in the JSON result.

A peak RSS reference is 1.25 times its base, rounded up to a multiple of 1024 KiB. The base is the worse of two measured runs of 20 runs after 3 warm-up runs, on the runner of the release-gate job (`ubuntu-24.04`).

Peak RSS differs between Linux and macOS, so only the reference runner sets that base. The budgets file names the build, the run and the date of each base. The harness fixes what the output bytes depend on:

- Each measured command gets only `PATH` and `TMPDIR` from the harness's environment. The harness sets all other variables it sees: `HOME` and the four `XDG_*_HOME` directories in a scratch directory of the scenario, `LANG=C`, `NO_COLOR=1` and `SLOPVAC_NO_UPDATE_CHECK=1`. No other variable of the shell or the CI job reaches the command. `SLOPVAC_LOG`, `COLUMNS`, `GITHUB_ACTIONS` and the user's trust and cache settings then leave the count unchanged. So does `LD_DEBUG`, which makes the loader print to standard error before slopvac starts. `SLOPVAC_OFFLINE` stays unset, because `slopvac review` refuses to run offline; each setup step passes `--offline` itself.
- A scenario runs in the repository root, or in its copied project. slopvac prints its input relative to that directory.

The output of one binary on one input is then the same from run to run, from host to host, and from a shell to a CI job.

A reference may go down in any change. To raise one, measure again, apply the same rule and say in the pull request why the cost rose. A reference holds the measured cost and does not approve it: a command that uses more memory or prints more than it needs stays a defect.

The harness bounds each command it starts. The job stays the outer bound: the `release-gate` job of `.github/workflows/release-gate.yml`, which runs the `perf-installed-binary` item, sets `timeout-minutes: 90`. The deadlines of the harness:

- A measured run, a setup step and the `cc` build of the shim each get 120 s, and the version probe gets 30 s. When one of these deadlines passes, the harness kills the command's process group and the bench fails. A `cc` build that times out is a tooling failure: the harness then runs `<target> --version` once, with 5 s, and exits 3 only if that command succeeds, else 2.
- The report-only I/O run gets 60 s. When that deadline passes, the harness kills the run's process group and the scenario reports `io_unavailable`. Its other measurements stand, and the bench does not fail.
- When the shim cannot be built or started, the harness runs `<target> --version` once, with 5 s, so that a target that cannot start exits 2 and a broken tool exits 3. This check starts the target binary, not the shim.

The harness checks the budgets file before it measures, with or without `--enforce`. A file that it cannot read or that breaks the schema exits 2. Each scenario entry holds `peak_rss_kb`, a finite number above zero. Any other key, such as `output_bytes`, `median_ms`, `p95_ms` or `binary_size_bytes`, is an unknown key.

Each run prints a table of the output bytes, the peak RSS, and the median and p95 time of each scenario on standard error. In a GitHub Actions job it adds the table to the job summary, and the JSON result keeps the times. The harness opens the summary path without blocking and writes only to a regular file. A path that it cannot open, or that is not a regular file, gets a note on standard error and does not change the exit code. A FIFO with no reader and a directory are such paths. The gate captures the item's output, so the table reaches the release-gate job through the job summary. The trend of the times lives in the artifacts of the nightly `rust-perf.yml` run, which measures the release binary the same way. On `ubuntu-24.04` that run passes `--budgets` and `--enforce`, so it prints the notes and fails on a scenario with no measurement. On the other platforms it records the numbers without `--budgets` or `--enforce`.

## Performance budget tests

The `perf-budgets` item runs the tests in `mod perf_budget` of `crates/slopvac/tests/it/perf_budget.rs`. They guard how the cost of a lint grows with its input, which the fixed scenarios of `perf-installed-binary` do not show.

- Each test lints an input, then the same input repeated 8 times, in a fresh project. One test lints Markdown from `scripts/perf/fixtures/readme.md`, and one lints the comments of `scripts/perf/fixtures/comments/example.py` with `--mode code-comments`.
- Each cost is the median of 3 runs after one warm-up run. The wall time of the large input is at most 16 times that of the small input. A cost that grows linearly with the input gives at most 8. Rust performance run 46698996168 measured 4.71 for Markdown and 5.79 for comments on `ubuntu-latest`. A lint whose cost grows with the square of the input would give about 34 and 44 on these inputs, so the test fails on it. The fixed start-up cost of each run lowers the ratio, so a small quadratic part next to a large linear part can stay under the bound. The peak RSS of the large input is at most 1.5 times that of the small input.
- The tests run the debug binary that nextest builds. They compare two runs of the same binary and set no absolute number. The installed-binary budgets in `scripts/perf/binary-budgets.toml` set no time either.
- Each run goes through the shim in `scripts/perf/maxrss.c`, so the tests need a C compiler on `PATH` as `cc`, on Linux and on macOS. Without `cc` they fail. The shim reads the peak RSS of the binary alone. `ru_maxrss` is in bytes on macOS and in KiB on Linux, and the tests convert it.
- `.config/nextest.toml` runs the tests one at a time with all CPUs, in the default profile of the gate and in the `perf` profile of the nightly job. The `ci` profile of the pull request jobs leaves them out.
- A lint that exits with a code other than 0 or 1 fails the test.

## Recorded approvals

A person gives these approvals, so the script reads them from `scripts/release-evidence.toml`. The lead creates and fills that file from the template `scripts/release-evidence.toml.example`, and the filled file is never committed: `.gitignore` lists it. A missing file fails all items below.

| Item id | Approval | Bead |
| --- | --- | --- |
| `security-review` | Security review sign-off for the plugin host, trust store, OCI client, and extraction | `slopvac-8l4.9.11` |
| `signed-artifacts-<triple>` | Signed installed artifacts, one item for each of the four distribution targets: `aarch64-apple-darwin`, `aarch64-unknown-linux-gnu`, `x86_64-unknown-linux-gnu`, `x86_64-unknown-linux-musl` | `slopvac-8l4.13.3` |
| `policies-doc` | `docs/contract/policies.md` approved | `slopvac-8l4.2.12` |
| `accessibility-manual-pass` | Manual keyboard and screen-reader pass that policies section 2.3 requires | `slopvac-8l4.12.2` |
| `release-validation` | Release validation campaign approved on the final candidate. It also takes the `candidate` key. | `slopvac-8l4.23.7` |

### Security review sign-off

The `security-review` record is an independent review of [threat-model.md](../contract/threat-model.md). Its evidence must show each of the following, or the owner does not set it to `pass` and the release does not ship:

1. Each threat in threat-model.md section 6 has a built control or an accepted residual risk, and a passing test.
2. The signature statement format of threat-model.md section 5.1 is fixed and matches the verifier.
3. The key authority of threat-model.md section 5.2 holds against a rebuilt index in a live test (TM-22).
4. The open decisions are settled in threat-model.md: the Python environment verification cost (Y5) and the revocation staleness window (R3). The signature layer media types are fixed in section 5.1.
5. Every row with the status `pending` has a schedule, and a dropped item has a recorded reason.
6. R1 is visible in user-facing text.

A record that lacks any of these is not sufficient for the release. Two examples: a record with no live TM-22 run, and a record that leaves a `pending` row without a schedule or a reason.

The GitHub Action contract and the published pre-commit hook contract have no record of their own. The `action-contract` job of `test.yml` and `tests/test_pre_commit_hooks.py` check them on every change that touches them, and the `release-validation` campaign covers them on the final candidate.

Migration end-to-end results come from the `migration_e2e::` tests of the release build's `heavy` run, not from the evidence file.

## Fill the evidence file

Fill the file for the final candidate of 3.0.0, before the full gate run of step 7 in [Promote to stable](candidates.md#promote-to-stable):

1. Copy `scripts/release-evidence.toml.example` to `scripts/release-evidence.toml`. Each item in the template is `pending` and names its source, so an item that nobody fills in fails the gate.
2. Dispatch the candidate smoke test on the final candidate tag, on `main`:

   ```sh
   gh workflow run release-candidate-smoke.yml --ref main -f tag=rc/v3.0.0-rc.N
   ```

   `.github/workflows/release-candidate-smoke.yml` downloads every archive, sha256 file and wheel of the GitHub prerelease and verifies its minisign signature against `keys/slopvac-release.pub`, with the trusted comment that names the file and the version. On each of the four targets it then unpacks the archive and installs the wheel (the musl wheel in Alpine), and runs `slopvac --version` and one `slopvac lint --format json`. The archive's binary must already be executable; the job does not repair its mode. The lint report must be valid against `schemas/v3/lint-report.schema.json`. Its summary must count the findings of its one document. Once all four targets pass, its last job writes the four `signed-artifacts-<triple>` records, with the run and the release as evidence and the tag and its commit as `candidate_tag` and `candidate`. It shows them in the run summary and uploads them as the `signed-artifacts-evidence` artifact. A run in which any target fails writes no record, and so does a run dispatched on any ref but `main`: its first step fails.
3. Check that the run is that workflow, dispatched on `main`, and that it succeeded. The command must print `Release candidate smoke test`, `main`, `workflow_dispatch` and `success`:

   ```sh
   gh run view RUN_ID --json workflowName,headBranch,event,conclusion --jq '.workflowName, .headBranch, .event, .conclusion'
   ```

4. Replace the four `signed-artifacts-<triple>` items of the file with the records of that run:

   ```sh
   gh run download RUN_ID -n signed-artifacts-evidence -D "$(mktemp -d)"
   ```

5. Leave every other item to the owner, who signs it off: `security-review`, `policies-doc`, `accessibility-manual-pass` and `release-validation`. Only the owner sets one of them to `pass`, with the evidence link, their alias as `approver` and the date. For `release-validation` they also set `candidate` to the full commit SHA of the final candidate tag.
6. Run the full gate with `--candidate`, as step 7 shows.

The smoke run reads releases with the workflow's `GITHUB_TOKEN` and uses no secret and no environment. A smoke run on an earlier candidate is no evidence for the final one. Each record names the tag it tested as `candidate_tag` and the commit that tag peels to as `candidate`. The full gate fails a record whose tag is not `--candidate` or whose commit is not that tag's commit (see [Recorded approvals](#recorded-approvals)).

## Install docs on a stable release

The stable tree is the final candidate's tree with only the version changed, so the docs a user installs from must describe the stable release before the final candidate is cut. The `docs-released` item reads these files:

- `README.md`, `crates/slopvac/PYPI.md` and `action.yml`
- `docs/ci/*.md`, `docs/hooks.md`, `docs/migrate-2-to-3.md` and all files under `docs/guides/`
- `plugins/*/README.md` and `packages/*/README.md`

It looks for these matches, in any case:

- An `X.Y.Z` prerelease version anywhere in the text. This covers the PEP 440 form (`3.0.0rc9`, `3.0.0c14`, `3.0.0.rc14`, `3.1.0b1`, `3.1.0alpha1`, `3.1.0.dev3`, and the same with `-` or `_`) and the SemVer form (`3.0.0-rc.14`, `3.1.0-beta.1`), also before a full stop or a comma.
- A Slopvac install pin whose version is a prerelease in that installer's grammar. The pip, pipx and uv specifiers (`slopvac==3.1rc1`, `slopvac[lsp]>=3.1b2`) use PEP 440. `cargo install slopvac --version 3.1.0-nightly.1` uses SemVer. A `slopvac@VERSION` pin counts under either grammar.
- The words "release candidate".

Each match is listed as `path:line`.

- On a stable `vX.Y.Z` tag, in both modes, a match fails the item.
- In full mode with `--candidate`, the promotion check, a match fails the item as well.
- Any other run, such as an `rc/vX.Y.Z-rc.N` tag or a pull request run, lists the matches and passes.

When the item is enforced, it reads the files tracked in the commit of the selected tag: `--candidate` in full mode, else the stable `--tag`. It does not read the working tree, so the result is the same with or without a local edit or a deleted file. Unless a match already failed it, the item is incomplete in these cases:

- The selected tag does not resolve.
- A file cannot be read as UTF-8.
- A file is a symlink or lies under one. The item does not follow the link, in any run.
- A pattern of the list above matches no tracked file.

A run that is not enforced reads the working tree. The file list is `DOCS_SURFACES` in `scripts/release_gate.py`.

Record each approval as one table:

```toml
[[item]]
id = "security-review"
status = "pass"
evidence = ["https://github.com/slopvac/slopvac/issues/123"]
approver = "alias"
date = 2026-11-14
```

An item passes only when `status` is `pass`, `evidence` holds at least one link and all links start with `https://`, `approver` is not empty, and `date` is a TOML date. The script rejects unknown keys, unknown item ids, and duplicate items, and reports them in an `evidence-file` row.

The script parses `release-gate.toml`, the evidence file and `pending.toml` from their bytes, as UTF-8. A bare carriage return, which TOML forbids, is therefore refused and not read as a line break. An evidence file that is missing, is not UTF-8 or does not parse fails all approvals.

`release-validation` takes one more key, `candidate`, the full 40-hex commit SHA of the final candidate. The four `signed-artifacts-<triple>` records take `candidate` and `candidate_tag`, the `rc/vX.Y.Z-rc.N` tag that the smoke run tested. Every other item rejects both as unknown keys. Each of these five items passes only when all of these hold:

- The record passes the checks above, and `candidate` is a 40-hex SHA. A `signed-artifacts-<triple>` record also has an `rc/vX.Y.Z-rc.N` tag as `candidate_tag`.
- `--candidate rc/vX.Y.Z-rc.N` names the candidate tag of the promotion, a `candidate_tag` is that tag, and `candidate` equals the commit of that tag (an annotated tag is peeled to its commit).
- The checkout's `HEAD` is that commit.

Another `candidate_tag`, a `candidate` that is not the tag's commit, or a `HEAD` on another commit fails the item. Without `--candidate`, with a value that is not an `rc/vX.Y.Z-rc.N` tag, or with a tag that does not resolve, the item is incomplete and the run exits 2 unless another item failed. `--commands-only` skips these items, so the release jobs never pass `--candidate`.

## The accuracy ratchet

The accuracy ratchet (the `accuracy::` tests, which the release build's `heavy` run and `accuracy.yml` run) is not an absolute bar. It passes while no rule got worse than the committed baseline beyond sampling noise. A rule worse than the baseline beyond the noise is a regression, and the ratchet fails. A rule better than it beyond the noise passes, and the run prints a `stale` line that names the rule and the rate. Recording the baseline again with `task accuracy-baseline` is optional. Until it is recorded, the ratchet still compares against the committed baseline, so a later drop passes unless the rule falls below the old value beyond the noise. A rule that was weak when the baseline was recorded stays weak and passes. These stay stable-release blockers that the ratchet does not cover:

- The 65% precision floor.
- Precision for rules beyond the two hand-labelled sets. It needs the labels from `slopvac-8l4.15.27` and the maintainer review in `slopvac-8l4.15.32`.

The test file is `crates/slopvac-engine/tests/it/accuracy.rs`. It lints committed files in process with the core rules and needs no uv or Vale:

- `evals/corpus` documents give findings on human text, as a rate over their word count.
- `evals/defect-bank.json` gives recall on its `bad` texts and false positives on its `good` texts.
- `evals/labels/rule-accuracy` measures precision for those labelled rules, and folds their true positives into recall.

Each corpus document is parsed by the file kind of its upstream `source.path`, as `lint` parses it: `.rst` through docutils, source files as comments, `.mdx` as MDX and `.html` as HTML. Other documents are Markdown. The ratchet therefore needs a Python interpreter with the docutils that `crates/slopvac-engine/tests/fixtures/rst/requirements-docutils.pip` pins, named by an absolute path outside the checkout in `SLOPVAC_RST_CONVERTER`. The harness does not search `PATH` for one. Without it the item fails with `rst-converter-missing`, so a baseline never rests on Markdown parses of RST text. The release gate workflow installs it with `.github/actions/pinned-docutils`; `evals/README.md` shows the local setup.

The comparison follows `evals/gate.py` with one difference: the noise bound is the Wilson interval alone, with no bootstrap. A rate on fewer than 10 cases is listed as uncertain and never fails. Precision is gated only for a rule with at least 20 adjudicated true positives. A rule or metric that the baseline measured and the run does not is a regression. A baseline from another `evals/manifest.json` is an error. So is a baseline with no rules or no human-text words, and a run in which no stored rate had enough cases to be gated. Only stored rates count toward the check that something was gated. A rule that the baseline lacks is held to zero false positives on its clean controls, as in `gate.py`. The test reads only git-tracked input files and rule files. A failure names each rule, metric, baseline value and current value. The run uses one split, because the defect bank has no documents to split.

After an intended change to a rule, the corpus or the labels, record the baseline again from a clean checkout and commit it by itself:

```sh
task accuracy-baseline
```

The recipe refuses a dirty tree and writes `evals/baselines/rust.json` with the commit it ran at and the manifest hash. It needs `SLOPVAC_RST_CONVERTER` as the check does. Say in the pull request why the baseline moved.

## Test name convention

Release jobs and the policies checks find these suites by module path prefix. An epic that owns a suite names its tests to match:

- `golden::` for golden corpus tests.
- `accuracy::` for the precision and recall ratchet.
- `compat::preserve` for compatibility matrix rows with the `preserve` disposition.
- `conformance::` for the tests described in `docs/contract/*.md`. Put them in a `mod conformance { ... }` block in the test file, which gives the test the path prefix. A test that covers a row of the policies.md section 4 table carries the doc line `/// Conformance: <ID>`, with several IDs separated by commas when one test serves several rows. `tests/contract/test_policies_section4_rows.py` reads the row IDs from the table. It fails when a row has no marked test and is not on its ungated list, or when an ungated row carries a marker. It also fails when a marker names an ID that the table lacks, or when a marked test sits outside the module.
- `migration_e2e::` for migration end-to-end tests on fixture repositories.
- `perf_budget::` for budget measurements. These tests run the installed CLI.

Changing the `perf_budget::` prefix means changing its entry in `scripts/release-gate.toml` and `TRUSTED_COMMANDS` in `scripts/release_gate.py` together.
