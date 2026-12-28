# Contributing

## Development setup

Slopvac 3.x is a Rust program. The engine and the CLI are a Cargo workspace under `crates/`. Install the pinned tools from the repository root:

```sh
mise install
```

`mise.toml` pins the Rust toolchain, cargo-nextest, `task`, the supply-chain tools, and the released 3.x `slopvac` CLI for `slopvac prime` and ad hoc runs. `rust-toolchain.toml` pins the same Rust version, so a global mise `rust` setting does not override it. Run `task --list` to see the tasks.

Python remains for two parts. They are the eval harness under `evals/` and the repository scripts and their tests under `tests/`, and the plugin SDK in `packages/slopvac-plugin`. The 2.x package is gone from the tree: it is frozen at the `v2.18.1` tag and gets no fixes. Install the Python environment with `uv sync --extra dev` and run the Python tests from the repository root:

```sh
mise exec -- uv run pytest tests packages/slopvac-plugin/tests
```

Run it through `mise exec --` so the tools resolve to the versions pinned in `mise.toml`. CI tests the same roots.

## Rust workspace

Run these from the repository root before you push:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --document-private-items --locked
cargo nextest run --workspace --no-tests=pass
cargo test --workspace --doc --locked
```

Run one crate's tests with `cargo nextest run -p <crate>`. nextest does not run doctests, so `cargo test --doc` stays in the list. Pull requests run the `ci-pr` nextest profile, which leaves out the heavy tests listed in `.config/nextest.toml`. Nightly and every release candidate run the whole suite. Rust test conventions are in [`docs/testing-rust.md`](docs/testing-rust.md). Install the snapshot reviewer with `cargo binstall cargo-insta` (or `cargo install cargo-insta --locked`) before you change a snapshot.

Requirements for every Rust change, and the checklist reviewers use, are in [`docs/engineering.md`](docs/engineering.md).

A new crate needs a `Cargo.lock` entry in `extra-files` in `release-please-config.json`, or the release PR does not bump its version. After you add or remove a crate, run `task sync-release-please` to rewrite those entries. The `task generated` check covers that script too.

`task generated` checks every committed generated file, in CI and in the pre-push hook. It regenerates each file in place and fails on any git difference. It covers these files:

- the schemas under `schemas/v3`, the reference data files and `docs/migrate-2-to-3.md`
- the Unicode tables of `slopvac-text` and `slopvac-sanitize`
- `release-please-config.json`
- the RST fixtures, the token cover fixture and the SDK models
- the Python SDK's `_core.pyi` stub, which `python3 scripts/generated.py --only py-sdk-stub` regenerates from the compiled module. Do not edit it by hand.

Run `task generated -- --write` to regenerate without the check. A generator owns its output directory, so a file that no generator writes any more shows up as a deletion.

The fixtures that record what the 2.x implementation did are not in that check: the package is gone, and the data is fixed at the 2.x oracle commit `f95e45165649e29dd876e60520425b60b53c73b4` (tag alias `slopvac-2x-oracle-final`, see `tests/golden/v3/README.md`).

A first-party plugin under `plugins/<name>/` needs its own release-please package. After you add or remove a plugin directory, run `task sync-release-please` too. The [plugin versions](docs/release/distribution.md#plugin-versions) section describes the package it generates.

## Prose checks

Run Slopvac's repository prose gate on the files you changed:

```sh
cargo run -p slopvac --target-dir target/prose -- lint <files>
```

This builds the 3.x binary from your checkout and applies the root `slopvac.toml`, which lists the first-party `terms` plugin. A state directory that has not trusted the plugin makes lint exit 2 with `plugin-untrusted`. Trust it once on your machine with `cargo run -p slopvac --target-dir target/prose -- plugins trust terms`, which builds into the same separate target directory as the gate. The plugin lock is `.slopvac/plugins.lock`. CI names the trust hash in `SLOPVAC_TRUST` instead, read from `.slopvac/ci-trust.txt`. Do not export that value locally: record trust in your own state directory. After a change under `plugins/terms`, run `python3 scripts/generated.py --write --only terms-trust`. It locks the plugin again and rewrites both files, and `scripts/generated.py` fails on stale ones. Release-please also edits that tree, so the `trust-pin` jobs of `release-please.yml` do the same on its release pull requests:

- After each run of the workflow, they regenerate both files on every open release pull request that edits `plugins/terms`. They commit to its branch only the files that differ from the head or are missing from it.
- A head that an earlier run on `main` already verified is skipped, so an unchanged release pull request is not rebuilt on every push.
- A branch that moved after selection takes no commit, and the next run picks up the new head.
- When a `trust-pin` job fails, read its log and run the workflow again with `gh workflow run release-please.yml`. A run retries only an open release pull request that the release app authored and that still edits `plugins/terms`.
- If that run fails too, run `python3 scripts/generated.py --write --only terms-trust` on the release branch and push the two files.

`task lint` with no arguments runs the same binary on the set that the prose gate of the `fast-checks` job in `test.yml` gates. The set is `README.md`, `CONTRIBUTING.md`, `SECURITY.md`, `THREAT_MODEL.md`, `AGENTS.md`, `SUPPORT.md` and the supported files under `docs/`, subject to the `slopvac.toml` exclusions. A second run lints the starter config `crates/slopvac/templates/slopvac.toml` in code-comments mode. A new doc is gated as soon as it is added. Run `task -x lint` to keep the exit status; plain `task lint` turns any failure into 201. Exit 1 means a finding failed the gate. Exit 2 means the run was incomplete or the invocation was invalid, for example a `slopvac.toml` with no `schema_version`. Exit 2 is not clean, and the prose gate fails on it. Fix the cause and rerun. Fix findings before you open a pull request.

## Rust checks

Rust CI runs rustfmt, clippy, rustdoc, nextest and doctests. The block under Rust workspace is the canonical pre-push list, and it carries the rustdoc command and flags that CI runs. A supply-chain job runs `cargo deny` for licences, bans and sources, `cargo shear` for unused dependencies, `cargo sort` for manifest order and `typos`. Advisories run nightly and report on pull requests without blocking them.

`mise install` pins the tools. `prek run --all-files` runs the same checks locally, except rustdoc, clippy, nextest and doctests, which you run from the pre-push list above. It includes `actionlint` 1.7.7 and `zizmor` 1.6.0 on the workflows and `typos` on every tracked file.

A separate workflow, `tag-roots.yml`, runs after pushes to main and weekly, and fails when any remote tag points at a commit outside this repository's history. To catch a stray tag before it leaves your machine, run `prek install -t pre-push`. The hook then refuses any push while a local tag has a different root commit, and it lists those tags by full ref name. Remove each listed tag by hand with `git update-ref --no-deref -d <ref>`, using the full ref name as listed, which works for symbolic tags and for names that start with a hyphen.

Licences: `deny.toml` allows permissive licences plus MPL-2.0. The CC BY-SA 4.0 part-of-speech model covers the model file, so add a per-crate exception for the crate that embeds it. Never add CC BY-SA to the global allow list.

## Rules

The 3.x core rules are the category files under [`crates/slopvac-plugin-loader/core/categories/`](crates/slopvac-plugin-loader/core/categories/). They are generated: `scripts/contract/convert_rules_v2_to_v3.py` writes them from the recorded 2.x YAML sources in [`tests/fixtures/rules-2x/`](tests/fixtures/rules-2x/) and the 3.x changes in `scripts/contract/v3_rule_overrides.json`. To change a rule, edit its override, never the YAML or a category file, and follow [Change a rule](crates/slopvac-rules/tests/fixtures/README.md#change-a-rule), which also records the parity corpus and the span snapshots. Add examples of text the rule should flag and text it should leave alone.

Run the rule-data tests after changing a rule or its examples:

```sh
mise exec -- uv run pytest tests/contract
```

The ruleset tests check that each lexical rule has an example, that each `bad` example matches its pattern and that no `good` example matches. For substitutions, they check that each example resolves to a replacement. The contract tests convert every rule, validate the result, and fail when the committed category files drift from the conversion.

## Stable releases and release candidates

Merge the release PR. Then run `task -x release -- X.Y.Z` to start publishing from the matching `vX.Y.Z` tag. For 3.0.0 and later, the recipe starts `publish-pypi.yml`, which publishes the binary wheels once a passed candidate has tested the same tree. The workflow waits for approval in the `pypi` environment before it publishes to PyPI.

You cut a 3.x candidate by pushing an `rc/vX.Y.Z-rc.N` tag. See [release candidates](docs/release/candidates.md).

2.x is frozen at the `v2.18.1` tag and has no publish workflow. A 2.x security fix, if one is ever needed, branches from that tag. `task release` refuses a version below 3.0.0.

Plain installs and `slopvac@latest` stay on the latest stable release. The package README lists how to opt in to a candidate.

## Contributor license agreement

Contributions to slopvac need a signed [Contributor License Agreement](CLA.md) (CLA). It is the Individual Contributor Non-Exclusive License Agreement from the Contributor Agreements 1.2 templates (Harmony), with the traditional patent license. You keep the copyright in your contribution. You grant Sjors Robroek a non-exclusive license to use, sublicense and distribute it, and a patent license.

In return, Sjors Robroek takes on two duties:

- License your contribution under licenses that the Free Software Foundation classifies as free and the Open Source Initiative approves.
- Offer material under a free and open license too, when it also has a license that is not free or not open.

The project stays under Apache-2.0. The laws of the Netherlands govern the agreement.

### Sign the CLA

Contributors sign through [CLA Assistant](https://cla-assistant.io). On your first pull request, the CLA Assistant bot posts a comment with a link. Sign at that link with your GitHub account.

You sign once for each version of the agreement. If the text changes, CLA Assistant asks you to sign again.

The `license/cla` check covers one account for each commit:

- The linked GitHub account of the commit author.
- The linked GitHub account of the committer, when the author has no linked account.

Each such account must sign. `Co-authored-by` trailers are not read, so a co-author named only in a trailer is not checked.

The text that you sign is in the [slopvac CLA Gist](https://gist.github.com/srobroek/5374c748726c6ec555de263ba96c15b4). [`CLA.md`](CLA.md) in this repository is the same text.

### Contributions from your employer

If you created the contribution as part of your job, your employer must approve the agreement first. The "How to use this Contributor Agreement" section of the CLA says so. The project has no entity agreement yet. If your employer needs one, open an issue.

### Bots

Bot accounts that the maintainer allowlists in CLA Assistant don't sign.

## Commits and pull requests

Use [Conventional Commits](https://www.conventionalcommits.org/). Release-please reads the commit message to prepare releases. Examples: `feat(rules): add a rule`, `fix: correct a rule`, and `docs: clarify setup`.

Open a pull request with a concise description and a list of checks you ran. CI must pass before merge. Maintainers squash-merge pull requests.

### Review and CI

- Review rounds happen on the local commit. Push only a reviewed head that is ready for the merge queue, so that each review cycle costs one PR CI run.
- Bundle related changes into one pull request before its first review. Never combine pull requests that are already approved, because the combination is a new head that nobody reviewed.
- While a merge-group run waits for a runner, hold review pushes.
- Re-run a cancelled required check once before you enqueue. Fix a flaky test at its cause: a job-level retry is not allowed, and a manual re-run needs a bead.

## Report a problem or propose a rule

Choose an issue form at [New issue](https://github.com/slopvac/slopvac/issues/new/choose):

The forms cover these categories:

- Bug: covers crashes, tracebacks, wrong exit codes, wrong or unstable output, or config, setup, init, Vale, cache, or prime defects.
- False positive: covers text that a rule flags as slop incorrectly.
- Missed slop: covers slop that no finding reports but an existing rule should catch. Use this form if unsure.
- Mis-tagged: covers a finding on slop with the wrong rule, severity, or span/location.
- Wrong fix: covers a correct match with a wrong message, replacement, or fix guidance. Use this form if `--fix` changes meaning or produces broken text.
- New rule: covers a writing pattern that no existing rule detects.
- Rule improvement: covers whole-rule changes to accuracy, examples, exceptions, judgment, tier, severity, genre advice, wording, or docs.
- Tool improvement: covers a change to the CLI, output, config, agent setup, or docs that is not about one rule.

Before submitting an agent report, run `slopvac prime report`. On a stable release, get the user's approval for the exact post.

Do not include paths, file names, or private data.
Do not include user names, host names, repository names, or organisation names.
Paste sample text into the report. A local file path is not enough.
Prefer a synthetic sample over text from private or proprietary sources.

Record the agent product name. Record the active model exactly as the harness reports it in its system prompt, context, or `/model` selection. Do not use model self-description or config defaults. Write N/A when the active model is unavailable.
Get the harness version from its version command. Write N/A when unavailable.
Do not infer these fields from environment variables.

### Unattended reports from release candidates

A release candidate may file a report without that approval. The user must first turn issue reporting on with `slopvac report consent on`. The agent files with `slopvac report <category> ... --gh --unattended`. That command files nothing in these cases:

- The build is a stable release.
- Reporting is off, or the project sets `guidance.report = "off"`.
- The run is in CI.
- An open issue has the same title.
- Three unattended reports went out in the last 24 hours.
- Some text still looks like a path, a name, a credential or other private data.

The rules above on paths, names, samples and agent fields apply in full. Turn reporting off with `slopvac report consent off`.
