# Testing the Rust workspace

This page sets the conventions for tests in `crates/`. Behaviour tests go through the public interface. A refactor leaves them alone. Delete a test when the behaviour it covers is removed.

Worked examples of each tool live in [`crates/slopvac/tests/it/testing_toolkit.rs`](../crates/slopvac/tests/it/testing_toolkit.rs).

## Choose the tool

| Need | Tool | Where |
|---|---|---|
| Run tests | `cargo nextest run` | Everywhere. The CI profiles are listed under [Test profiles](#test-profiles). |
| Doctests | `cargo test --doc` | nextest does not run them. |
| Command-line behaviour | snapbox | `crates/<crate>/tests/*.rs`, driving the built binary. |
| Large or structured output | insta | Beside the test, in `snapshots/`. |
| Same behaviour, different data | rstest | Name each case with `#[case::name]`. |
| An invariant over any input | proptest | Parsers, config merge, span arithmetic. |

## Test profiles

- Pull requests run `--profile ci-pr`, narrowed to the tests their change can affect. A selection of three crates or fewer runs in one leg, and a larger one in six shards. The profile leaves out the tests whose name has a segment that starts with `heavy_` or `nightly_` (`.config/nextest.toml`).
- The merge queue runs `--profile ci` in six shards. It runs the `heavy_` tests and leaves out the `nightly_` tests.
- Each shard builds its tests from the warm rust-cache that `Rust cache warm-up` saves on `main`.
- Nightly and each release candidate run `.github/workflows/heavy.yml`, which invokes nextest twice on each leg: `--profile ci`, then `--profile nightly`, the `nightly_` tests. `linux-x64` runs the whole suite. The other platform legs run their [OS surface](#os-surface) on the daily nightly runs. Monday's nightly run and a release candidate run the whole suite there, so they run both tiers on all legs. On a whole-suite leg, a `nightly` selection with no test fails the leg.
- The coverage workflow (`.github/workflows/rust-coverage.yml`) runs both profiles, the stress test left out, and writes one report.
- None of `ci-pr`, `ci` and `nightly` runs `slopvac-plugin-node::conformance`, the TypeScript SDK referee, because those runners install no Bun. The `ts-referee` profile runs it in `.github/workflows/ts-sdk-referee.yml`, nightly and in the release gate.
- `runner_start::stress` in `slopvac-plugins`, the run copy's stress test of about a minute, is in the `nightly` profile only. It runs in heavy.yml nightly and on each release candidate. Run it by hand with `cargo nextest run -p slopvac-plugins --profile nightly -E 'test(/^runner_start::stress::/)'`.
- None of the three runs `slopvac::validation_plugins`, the validation plugins of `examples/validation-plugins`. `.github/workflows/validation-plugins.yml` runs the `vp-pr` profile on a pull request and the `vp` profile nightly.

## Rules

- One behaviour per test. Work out expected values apart from the code under test.
- Parametrize cases that differ only in data. Do not copy a test for each input.
- Use the lowest level that catches the fault. Unit tests sit next to the code; the binary is tested from `tests/`.
- Never edit a snapshot or an expected value just to pass. Read the diff, decide which side is wrong, then change that side.
- Do not snapshot text that changes from one edit to the next, such as timestamps or absolute paths. Redact it first.

## OS surface

`linux-x64` runs the whole suite. Each other platform leg runs only the tests of the code that behaves differently there, plus a build of those targets for its platform. [`scripts/ci/os_surface.py`](../scripts/ci/os_surface.py) holds the units; test.yml's `rust-os` job and heavy.yml read it. Print a leg's selection with `python3 scripts/ci/os_surface.py args macos-arm64`.

| Leg | Unit | Tests | Why it differs there |
|---|---|---|---|
| `macos-arm64` | `slopvac-plugins` | all | Process control (pidfd, `/proc`, subreaper, rlimits), the run copy and extraction branch on `target_os`. Most macOS-only CI failures were here: `extract::single_read_tests`, `runner_start`, `sync`. |
| `macos-arm64` | `slopvac-fs` | all | ACLs: the extended ACL on macOS, the POSIX ACL attributes on Linux. |
| `macos-arm64` | `slopvac-engine` | unit tests, `fix_file`, `diagram_eval_example`, `private_dir` | The commit's ACL checks branch on `target_os`. `fix_file` holds macOS-only cases; the FIFO refusal of `diagram_eval_example` failed on macOS only. |
| `macos-arm64` | `slopvac-update` | all | The update lock reads `/proc/locks` on Linux only; the release target depends on the platform. |
| `macos-arm64` | `slopvac-pcre2` | all | The vendored C library and its JIT, which maps memory differently on Apple silicon. |
| `macos-arm64` | `slopvac-agents` | `setup_safety`, only the deep-project tests `a_deep_project_with_a_short_root_still_removes_with_an_outside_peer` and `a_deep_project_with_a_short_root_removes_with_a_looping_peer` | macOS has its own path limit and resolves symlinks differently, which a Linux run cannot prove. |
| `macos-arm64` | `slopvac-migrate` | `extends_bounds` | The file system ignores case, so an `extends` spelled in another case resolves. |
| `macos-arm64` | `slopvac` | unit tests, `open`, `format_shorthands`, `plugins_author` | The opener (`open` or `xdg-open`) and the umask probe of `plugins new`. |
| `linux-arm64` | `slopvac-pcre2` | all | PCRE2's JIT has its own aarch64 code generator. |
| `linux-arm64` | `slopvac-comments` | all | The tree-sitter grammars are C, where `char` is unsigned on aarch64 Linux. |
| `linux-arm64`, `linux-x64-musl` | `slopvac`, `slopvac-rules` | `golden`, `core_rules`, `engine::jit_parity_tests` | The rules end to end on the platform's regex engine: the aarch64 JIT, or the interpreter on musl. A change to `slopvac-engine` runs these legs too, because these tests run the engine. |
| `linux-x64-musl` | `slopvac-plugins` | all | Process spawning and descriptor limits go through musl's libc; `launcher` and `binary_extract` failed on musl only. |
| `linux-x64-musl` | `slopvac-pcre2` | all | PCRE2 builds without its JIT on musl. |
| `linux-x64-musl` | `slopvac-update` | all | A static build picks the musl release archive. |

`linux-arm64-musl` runs the units of `linux-arm64` and `linux-x64-musl` together.

Read and dropped: `cfg(unix)` code that calls the same POSIX interface on Linux and macOS (`slopvac-agents` apart from that test, `slopvac-styles`, `slopvac-plugin`, `slopvac-plugin-loader`, `slopvac-migrate`'s symlinks), `slopvac-lsp` (one Linux-only test of non-UTF-8 names), Windows-only code (`slopvac-config`, `slopvac-update`'s Windows paths; 3.0 has no Windows leg), and tests that a `target_os` condition skips. The cdylibs `slopvac-plugin-py` and `slopvac-plugin-node` build per platform in wheels.yml and the SDK workflows. `tests/test_ci_os_surface.py` fails when a crate whose sources name a target OS, libc or architecture is in no leg and not listed in `NOT_OS_SURFACE`.

When a leg runs:

| Event | `linux-arm64`, `linux-x64-musl` | `macos-arm64`, `linux-arm64-musl` |
|---|---|---|
| Pull request | When a changed file is in its units, a known input of its tests, a root config file, a lockfile, a workflow or an unclassified path | Never |
| Merge queue | The same rule | `linux-arm64-musl`: the same rule. `macos-arm64`: never |
| Nightly | Always, the OS surface | Always, the OS surface |
| Release candidate | Always, the whole suite | Always, the whole suite |

On a pull request or in the merge queue, the changed files are the diff from the base that `scripts/ci/diff_base.py` resolves, plus the files deleted since it. In the queue they also include every path of the entry's own diff from the entry ahead (`merge_group.base_sha`). When a base is unknown or git cannot diff it, every Linux leg the event allows runs, whatever the change touches: both legs on a pull request, all three in the merge queue.

The `macos-arm64` leg runs in `heavy.yml` only: nightly and on release candidates, which require it. Before merge, macOS-only code is linted, not tested: the macOS cross-check of `Rust build checks` runs clippy with `-D warnings` for `aarch64-apple-darwin`.

`Rust macOS cross-check` and `Rust musl build` still build the affected crates for those targets on each Rust change (`RUST_AFFECTED`: the whole workspace when the scope is all, as in the merge queue), because a change to a crate can break code that builds for those targets alone. The macOS cross-check runs clippy, so a lint that only macOS code trips fails before merge.

## Conformance tests

A conformance test's name starts with `conformance::`, or with `<file module>::conformance::` in a crate that links its integration tests into one `it` binary, where each former test file is a module. The `heavy` run of a release candidate executes them on each shipped target. Put a test that checks a row of the [policies.md](contract/policies.md#4-conformance-tests) section 4 table, or a published conformance corpus, inside a `mod conformance { ... }` block in its test file. Begin the block with `use super::*;` when it needs the helpers of the file. Keep `mod` declarations of support files, such as `mod support;`, outside the block, because an inline module looks for its files in another directory.

Mark each row test with the doc line `/// Conformance: <ID>`, for example `/// Conformance: N11`. One test can name more than one row: `/// Conformance: N11, N17`. A pytest, `tests/contract/test_policies_section4_rows.py`, reads the row IDs from the table. It fails in these cases:

- A row has no marked test and is not on the pytest's ungated list.
- An ungated row carries a marker.
- A marker names an ID that the table lacks.
- A marked test is outside the module.

Each ungated entry names the row, a one-line reason and a bead. A marker counts only on a runnable test whose `cfg` the pytest can read and that holds on Linux (`unix`, `test` or `target_os = "linux"`), so a `not(...)`, `all(...)` or `any(...)` condition does not count.

The H1 row also has an axe-core run, which a Rust test cannot do. The reusable workflow `.github/workflows/a11y.yml`, called by the `a11y` job of `test.yml` and by `release-gate.yml`, runs `node tests/a11y/check-report.mjs` in the Playwright image pinned by digest. The script loads the two reviewed HTML report snapshots in Chromium, with the network blocked, in the light and the dark scheme, and fails on any axe-core violation.

To run it locally, install the pinned dependencies with `npm ci --prefix tests/a11y` and the browser with `npx --prefix tests/a11y playwright install chromium`. The job first runs the script on `tests/a11y/fixtures/missing-alt.html` and requires exit 1, so a script that cannot fail fails the job.

The marker belongs to the item just below its block of doc comments and attributes, and that item must be the test function. Keep the marker and the `#[test]` in one block with no blank line, and no other item between them. The pytest reads all the attributes of the block, including those above the marker, so an `#[ignore]` or a `cfg` there stops the marker from counting. Put marked tests in a top-level `crates/<crate>/tests/<name>.rs` file that uses the default test harness. A marker in a subdirectory of `tests/`, in a target with `harness = false`, or in a crate with `autotests = false` does not count, and the pytest reports it with the reason.

## Temporary directories

A test that creates files gets its directory from `tempfile` and holds the guard until the test ends. Do not call `into_path()`, `keep()` or `mem::forget`, do not bind the guard to `_`, and do not store it in a `static`, which is never dropped. A directory that the test processes share, such as an empty working directory, has one fixed name under the temp directory.

The plugin extractor seals the trees it installs, with directories at `0555` and files at `0444`. `TempDir` ignores the error when it cannot delete inside a sealed directory, so the whole directory stays in the temp directory. A test in `slopvac-plugins` that installs, extracts or syncs a tree takes its directory from `support::scratch()` in `tests/support/mod.rs`. That wrapper restores owner access first and then deletes the tree.

A test that removes permissions from a directory restores them with a drop guard, so the guard runs when the test panics and `TempDir` can delete the tree.

Some leaks stay. A test that a timeout, `SIGKILL` or a full disk ends never runs `Drop`. Point `TMPDIR` at a directory that the runner creates for each run and removes afterwards, so these leftovers do not collect in `/tmp`. When a run passes, its `TMPDIR` should hold no `.tmp*` entry.

## Snapshots

Review pending snapshots with `cargo insta review`, or accept them with `cargo insta accept`. When the `CI` variable is set, insta treats a missing or different snapshot as a failure and writes no snapshot file. Commit the `.snap` files.

The `--help` snapshot in `testing_toolkit.rs` changes whenever the command tree changes. The change that edits the CLI updates the snapshot in the same pull request.

## Property tests

proptest saves failing cases to a `<test file>.proptest-regressions` file next to an integration test, for example `crates/slopvac/tests/cli.proptest-regressions`. For a test inside `src/`, it uses a `proptest-regressions/` directory. Commit these files so a fixed bug stays fixed. Keep generators small: a property that needs thousands of cases to find a fault belongs in the nightly fuzzing job instead.

## Fuzzing

The `fuzz/` crate holds cargo-fuzz targets for the boundaries that read untrusted input: `config_load` and `parse_document` (Markdown, MDX and HTML), and `lint_document` and `fix_document` (the core rules over any text). Each target must not panic on any input, and some assert a property: `fix_document` checks that a safe fix is idempotent and edits only inside its finding. The crate is excluded from the workspace, so `cargo test --workspace` never compiles it. `cargo fuzz` needs the nightly toolchain, and the unit tests of the crate do not. The `plan` job of `rust-fuzz.yml` runs `cargo test --locked --manifest-path fuzz/Cargo.toml --lib` on the pinned toolchain before any campaign starts. [fuzz/README.md](../fuzz/README.md) describes the seeds, the budgets and how to add a target.

```sh
task fuzz TARGET=config_load SECONDS=120   # target, then seconds (default 60)
```

The scheduled workflow `rust-fuzz.yml` runs each target for 5 minutes each night and uploads crashing inputs as artifacts. Reproduce one with `cargo +nightly fuzz run <target> <artifact>`. Fix the bug, then add a regression test that uses the minimised input, and add the input to `fuzz/seeds/<target>/`.

## Mutation testing

`task mutants` runs cargo-mutants, which changes the code and reports changes that no test catches. Pass a crate name to limit the run: `task mutants PACKAGE=slopvac-text`. Settings live in `.cargo/mutants.toml`.

A full run takes hours, so `mutation.yml` runs it weekly and on demand through the shared mutation workflow. Pull requests run no mutation testing, and the weekly run gates nothing. It lists at most 50 surviving mutants, with the total, in the job summary and the `results` output. The workflow uploads no `mutants.out` artifact, so run `task mutants` locally for the full output. Each survivor is behaviour a test should pin down.

## Benchmarks

`task bench` runs the divan benchmarks in `crates/slopvac-engine/benches/lint.rs`, in a release build. Pass divan options after the recipe name, for example `task bench -- lint_markdown`. The workflow `.github/workflows/codspeed.yml` uploads the same benchmarks to CodSpeed on pushes to `main`, on release candidates and every night; pull requests run no benchmarks. Every run uses the CPU simulation instrument and adds Memory (a dispatch runs it even when `macro_test` is false). All of them run on a hosted x64 runner.

Locally the benches use plain `divan`. CodSpeed builds them with `--features codspeed`, which swaps in `codspeed-divan-compat`, a crate that keeps the divan API. The swap is a feature of each crate with a bench, not a dependency of every build, because the compat crate turns on clap's `wrap_help` and would change the `slopvac --help` output.

CodSpeed reports a change in the check **CodSpeed Performance Analysis** on the commit it measured. The check is report-only: no benchmark asserts a time, and no ruleset requires the check.

- `lint_markdown` lints `scripts/perf/fixtures/clean.md` and `scripts/perf/fixtures/readme.md` with the core rules at the `normal` profile. The engine is built before the timed loop, so the numbers hold the lint alone.
- `build_core_engine` compiles the core rules and builds the engine. The bench reads the category files before the timer starts, because the binary compiles them in.
- `diagram_restatement` lints a document of 25, 100 or 400 paragraphs that each restate the labels of the diagram after them, with the diagram pack only. It measures the check that compares prose with diagram labels (`core:diagram.prose-restates-labels`), not repeated sentences.
- `lexical_rules` lints a text built from the `bad` examples of the core `tokens`, `pattern` and `substitution` rules, once or twice over. Lexical rules match a word or phrase list or a pattern. The bench builds the text from the category files, so a new rule joins it.
- `accuracy_subset` lints the first committed document of each genre of the eval corpus that is at most 10 KB, one after the other. The documents come from `evals/manifest.json`, the corpus the accuracy ratchet reads.

Every engine bench builds its engine with the `normal` profile and the `reference` genre, all set in the bench file and not taken from the defaults. A change of a default then moves no number.

`crates/slopvac-agents/benches/claims.rs` holds `repeated_sentences` and `near_repeated_sentences`. They call `slopvac_agents::claims::compare`, the claim comparison of `slopvac review`, on 50, 200 or 500 sentences per side, with an identical copy or a copy that changes one word in each sentence. The strings are built before the timer starts. Run them with `cargo bench -p slopvac-agents --bench claims`; the benchmark sits in `slopvac-agents`, because `slopvac-agents` already depends on `slopvac-engine`.

`crates/slopvac/benches/plugin_host.rs` holds two wall-time benchmarks, each with a `walltime-justified:` comment that names the cost the simulation can't see. `review_with_plugin` runs `slopvac review` against the trusted provider plugin of `scripts/perf/fixtures/plugin`, so it starts a subprocess. `lint_corpus_directory` runs `slopvac lint docs` over 60 copies of the README fixture, so it reads files and lints them on parallel threads. CodSpeed runs them only in walltime mode, on a Gen 1 macro runner (arm64). The workflow runs them on the nightly schedule, on a release-candidate tag, and on a manual dispatch with `macro_test` set (`gen: gen2` picks the x64 runner). To measure a branch, dispatch the workflow on it. Run them locally with `cargo bench -p slopvac --bench plugin_host`. They need `/usr/bin/python3`.

The `exec` job benchmarks the shipped binary as a program. It builds `slopvac` with the `codspeed` profile, which has the release settings and keeps the symbols. It then runs the `exec` entries of `codspeed.yml` at the repository root: `--version`, `rules`, `explain` and the lint of the clean fixture.

Each run measures them under simulation and Memory. Each command must exit 0, which is why the lint of the README fixture, which has findings, isn't one. A push to `main`, the nightly run and a release candidate run all the benchmarks.

The `exec` entries spend most of their time in system calls, which the simulation leaves out, so CodSpeed also measures them in walltime mode on a Gen 1 macro runner (arm64). Walltime runs on the nightly schedule, on a release-candidate tag and on a manual dispatch with `macro_test` set (`gen: gen2` picks the x64 runner). A push to `main` does not start it.

The `plan` job (`scripts/ci/codspeed_plan.py`) keeps a pull request mode, unused while the workflow has no `pull_request` trigger, that builds and runs only the benchmarks a diff can move, on small cases. It reads the changed paths and the dependency edges of the workspace crates. It selects the small lint fixture (`lint_markdown` on `clean.md`), the 50-sentence claims cases and the `exec` entries that the diff reaches, and it cuts `codspeed.yml` to those entries before the exec run. A shared crate, the lockfile, the toolchain or the workflow selects all families. A change under a crate's `tests/` selects nothing, because only `cargo test` compiles it. A change to a benchmark file selects only the family that owns it, and a change to the walltime bench selects none of the simulation families.

The bench builds the core rule set from the category files in `crates/slopvac-plugin-loader/core/categories`, as the binary does. The bench target shares the crate's dev-dependencies, so it is built with the work-counter features that some tests turn on. Updating the counters adds overhead to the lint path. A bench number measures the engine in-process with those counters on. Compare bench numbers with each other, on one machine. The numbers for the installed binary come from `scripts/perf/binary_bench.py` and `scripts/perf/binary-budgets.toml` (see [the readiness gate](release/readiness-gate.md#installed-binary-budgets)).

## Dependencies

Declare test tools once under `[workspace.dependencies]` and use `.workspace = true` in a crate's `[dev-dependencies]`. `cargo shear` fails on an unused one.

## Coverage

Install `cargo-llvm-cov` 0.9.4 with `cargo install --locked cargo-llvm-cov@0.9.4`. Add the LLVM tools with `rustup component add llvm-tools-preview`. Then run `task coverage`.

The recipe runs the nextest suite under instrumentation. It writes `target/llvm-cov/lcov.info` and prints a per-file summary. Run `cargo llvm-cov nextest --workspace --html` for an HTML report at `target/llvm-cov/html/index.html`. Run doctests separately with `cargo test --doc`.

The `Rust coverage` workflow runs weekly and on demand. It uploads the lcov file as the `rust-coverage-lcov` artifact. It sets no threshold, so a pull request never waits on coverage.
