# Golden suite v3

This suite pins what the slopvac 3.0 binary reports for a fixed set of inputs. `crates/slopvac/tests/it/golden.rs` lints every input with the built binary and compares the output with an `insta` snapshot in `crates/slopvac/tests/it/snapshots/golden/`.

## Configurations

Each input runs at the strict, normal and relaxed profiles, in two configurations:

| Configuration | Config file | Snapshot prefix |
| --- | --- | --- |
| `legacy` | The profile and the `core:legacy-<profile>` style, which carries the 2.x category dials, rule defaults and STE tiers (`docs/contract/profiles.md`). | `legacy__<profile>__` |
| `default` | The profile alone, so the 3.0 default styles apply. | `default__<profile>__` |

## How a run works

A run copies its inputs into a scratch directory under a private home. Each input keeps its real extension, because the format comes from the extension. A corpus file ends in `.corpus`, so the run stages it as `.md`. The test runs the binary once for each group of inputs that share a surface and a format:

```sh
slopvac lint <files> --config golden.toml --format json --mode <surface>
```

The test fails when an input differs from its SHA-256 in `inputs.toml`.

## Snapshots

A document snapshot, `<config>__<profile>__<input id>.snap`, holds these keys of the report document:

- the path, profile, and the word, sentence and paragraph counts;
- the finding totals by severity, the findings per 100 words and the score;
- the gate with its reasons;
- the category scores, the unchecked notices, the AI register and the prose metrics;
- for each finding, in the report order: the rule id, category, severity, start and end line and column, byte span, matched text, message, AI signal and fix. A finding without a range or a fix leaves those keys out.

A run snapshot holds the process exit status and the run summary. `<config>__<profile>__run__<tier>__<surface>-<format>.snap` records each run of a tier. `<config>__<profile>__run__all__prose-markdown.snap` records one run over every Markdown input of every tier.

The genre, contexts, config sources, rule explanations, help links and provenance are outside the snapshots. Their tests are elsewhere.

## Run

Check every tier:

```sh
cargo insta test --check --test-runner nextest -p slopvac --test it -- golden::
```

The arguments after `--` reach nextest as test-name filters, so a nextest filterset (`-E`) there fails.

The issue samples run on pull requests. The rule examples, format samples and corpus documents are `heavy_` tests: the merge queue runs them and the `ci-pr` nextest profile (`.config/nextest.toml`) leaves them out. The stacklok pages and the all-Markdown run are `nightly_` tests, and the `nightly` profile runs them.

The RST sample needs a docutils that the adapter accepts (the 0.21 series or later). Without one, the test skips the sample and its run, unless `SLOPVAC_RST_LIVE` is set. Record with docutils 0.23.2, the version in `crates/slopvac-engine/tests/fixtures/rst/requirements-docutils.pip`, the root `pyproject.toml` dev extra and `uv.lock`. `tests/test_docutils_pin.py` keeps the three pins in step.

## Change a snapshot

A snapshot changes only with a reason. Review each change with `cargo insta review`. The pull request that changes a snapshot names the rules and inputs it touches and says why the output moved.

## Inputs

`inputs.toml` lists every input with its tier, SHA-256, surface and format. `python scripts/contract/golden.py inputs` writes it, and `tests/contract/test_golden_v3.py` fails when the committed file differs from that output.

- `rule-examples`: one document for each category, holding the `bad` and `good` examples of its rules, one paragraph each. They are recorded files; `golden.py inputs` lists them and does not regenerate them.
- `stacklok`: the permissions page before and after the rewrite (`slopvac-8l4.2.8`).
- `issues`: the regression samples for issues 252 to 257 (`slopvac-8l4.2.8`). The stacklok and issue files live under `inputs/regression/`.
- `formats`: one sample each for MDX, HTML and reStructuredText, and code comments in Python and JavaScript. The code files run with `--mode code-comments`.
- `corpus`: a subset of the committed human Markdown documents in `evals/manifest.json` (`slopvac-8l4.15.1`). The rule takes the documents with `origin` `human`, `format` `markdown` and `committed` true, at most 4096 bytes each, and leaves out the `vendor-docs` genre. It sorts them by manifest id and keeps every third one, starting with the first. The subset holds 13 documents. The suite reads them in place under `evals/corpus/`, where each file keeps the SHA-256 that the manifest pins. A change to `evals/manifest.json` that alters the subset changes `inputs.toml`, so `test_golden_v3.py` fails until `golden.py inputs` runs again.

## Recorded 2.x data

No test runs the 2.x implementation. The fixtures that record its results come from the 2.x oracle commit `f95e45165649e29dd876e60520425b60b53c73b4`, the last tree that held the 2.x package. The preserve tests compare the 3.0 binary with one of them: `tests/contract/test_preserve_behavior_frozen_2x.py` reads `tests/contract/fixtures/profile_mapping_2x.json`. To record that fixture again, check out the commit in a worktree and run its recorder there:

```sh
git worktree add --detach ../slopvac-2x-oracle f95e45165649e29dd876e60520425b60b53c73b4
cd ../slopvac-2x-oracle
uv sync --locked --all-extras --all-packages
uv run --no-sync python tests/contract/profile_mapping_2x.py
```

It rewrites the fixture in the oracle worktree. Copy the `profiles` and `scenarios` keys back, keep the committed header, and say in the pull request why the data moved.
