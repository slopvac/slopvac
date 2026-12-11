# 0003. Slopvac 3.0 release validation

- Status: proposed, 2026-12-11.
- Deciders: slopvac maintainers
- Tracking: epic `slopvac-8l4.23`
- Rules: [release candidates](../release/candidates.md), [readiness gate](../release/readiness-gate.md)

## Context

On 2026-12-11 the maintainer asked for an eval and fuzzing campaign as part of the `rc.14` slice. The campaign has three parts:

- Test the 3.0 candidates against human text and AI text of the same structure and topic.
- Run every scenario, user story, use case and function.
- Fuzz each input to find where it breaks.

Each round's findings go into a new slice. The rounds repeat until the exit criteria hold. The maintainer approved paid judge and labelling model runs for the evals.

The latest published candidate tag is `rc/v3.0.0-rc.5`. The slices run to `rc.14` ([0002](0002-release-candidate-slices.md), [release candidates](../release/candidates.md#planning-slices)). Work for a slice after `rc.14` needs a new slice and cut bead.

The repository already has these parts:

- An eval corpus and harness in `evals/` ([README](../../evals/README.md)): a manifest, model-twin slots, a labelling workflow, scoring with Wilson and document-bootstrap intervals, a ratchet and a paired A/B.
- Two baselines: `evals/baselines/python.json` for the 2.x Python reference engine, and `evals/baselines/rust.json` for the Rust ratchet in `crates/slopvac-engine/tests/accuracy.rs`.
- An LLM-written diagram set in `evals/diagrams-llm/`, with 53 hand-labelled samples.
- Five cargo-fuzz targets: `config_load`, `frontmatter_spans` and `parse_document` in `fuzz/`, `parse` in `crates/frontmatter-spans/fuzz`, and `extract` in `crates/slopvac-comments/fuzz`. `.github/workflows/rust-fuzz.yml` runs the three root targets on a nightly schedule, and `just fuzz` runs one target locally.
- The readiness gate (`scripts/release_gate.py`), which runs the command items and reads the recorded approvals in `scripts/release-evidence.toml`.

On 2026-12-11 the corpus and the rule set have these counts, from `evals/manifest.json` and `crates/slopvac-plugin-loader/core/categories/`:

- 791 documents. 496 are human text from before 2022-11-01 (`human_cutoff`), in 12 genres. 72 are stated-LLM answers.
- 70 seeded-defect documents with 209 inserted defects, 70 clean controls, and 11 rewrite pairs with 39 planted edits (11 drop, 11 number, 9 negation, 8 entity).
- 72 model-twin slots from 24 human parents, one slot for each of `anthropic`, `openai` and `google`. All 72 are `pending`.
- 233 core rules in 26 categories. 69 are judgement rules, which produce no finding. The 164 finding rules ship at three severities: 50 `error`, 107 `warning` and 7 `suggestion`. Their `ai_signal` is `strong` for 4, `weak` for 48 and `none` for 112. The diagram pack (`crates/slopvac-diagrams/pack/diagram.json`) adds 8 rules: 5 finding rules (4 `warning`, 1 `suggestion`) and 3 judgement rules.
- 2 built-in finding rules outside the category files, `core:terms.casing` and `core:ste-words.spelling`, both `warning`. `slopvac rules` lists 243 rules, and 171 of them are finding rules.

## Decision

Validate each 3.0 candidate in rounds, from `rc.14` on. One round runs three parts against one published candidate: the corpus eval, the scenario inventory and the fuzz campaign. The round's findings go into the next slice. The campaign ends when a round on the candidate that becomes 3.0.0 meets the exit criteria in part 4.

### 1. Corpus eval

The eval builds on the existing pipeline. The engine under test is the `slopvac` binary that the candidate's wheel installs, passed to `python -m evals run --engine <venv>/bin/slopvac`.

#### Human text and model twins

The human side is the pre-2022 corpus. The AI side is model twins: a model writes a document from the outline of a human parent (`python -m evals twins outline`, then `generate`, then `record`). The outline holds headings, word budgets, code spans and numbers, and no human sentence, so a twin and its parent share structure and topic.

The manifest has twin slots for 5 genres only (`PROSE_GENRES` in `evals/build_derived.py`). The campaign adds twin parents for every human genre, up to 8 for each genre:

| Genre | Human documents | Twin parents on 2026-12-11 | Twin parents in the campaign |
| --- | --- | --- | --- |
| `adrs` | 18 | 3 | 8 |
| `changelogs` | 17 | 0 | 8 |
| `code-comments` | 45 | 0 | 8 |
| `commits` | 72 | 0 | 8 |
| `diagrams` | 54 | 0 | 8 |
| `product` | 61 | 8 | 8 |
| `prs` | 69 | 0 | 8 |
| `readmes` | 19 | 5 | 8 |
| `reference` | 34 | 3 | 8 |
| `tutorials` | 42 | 5 | 8 |
| `ui-strings` | 24 | 0 | 8 |
| `vendor-docs` | 41 | 0 | 8 |
| Total | 496 | 24 | 96 |

- `outline_for` in `evals/textops.py` reads Markdown structure. It also serves commit messages, pull requests and reStructuredText as one section. `code-comments` and `ui-strings` need a new outline kind that lists the language or file format, the identifiers, and the count and length of the comments or strings. The `diagrams` parents are the Mermaid documents. draw.io recall stays with `evals/diagrams-llm/`.
- The 72 existing slots keep their ids. The change bumps `GENERATOR_VERSION` and rebuilds both baselines in the same pull request, because `record` changes the manifest digest that results and baselines check.
- Each slot gets one model, the frontier tier of its family. A round with three families needs 96 × 3 = 288 twins. A round with two families needs 192. The twins depend on the outline and the prompt version only, so later rounds reuse them.

`evals/models.json` lists Bedrock models of two families, `anthropic` and `openai`. The third slot family is `google`, and Bedrock offers no Gemini model. The plan renames the third slot family to a Bedrock-hosted open-weights family whose vendor is in `FAMILY_PATTERNS` (`evals/labelling.py`): `meta`, `mistral`, `deepseek` or `qwen`. The rename goes into the same generator version bump, and the model goes into `evals/models.json` and `evals/prices.json`. Twin generation can start with two families and add the third when it is chosen. Open question 1 holds the choice.

#### Seeded defects, controls and rewrite pairs

- Seeded-defect and clean-control pairs measure recall and the control false-positive rate. 81 rules have seeded cases, and only one rule has 10 or more. The campaign changes `build_derived` so that each finding rule with a defect-bank entry gets at least 10 seeded cases. It draws more seeded variants of the same parents with new seed keys.
- Rewrite pairs test the review and claims rules. `slopvac claims --original <parent> <pair>` must list each planted edit, and `slopvac review --dry-run` must put every claim that `claims` lists into its payload. No model runs for this check. The harness gets a `claims` scorer that reports recall for each edit kind. Reviewer quality stays in `python -m evals models` and is not an exit criterion of this campaign.

#### Metrics

The scorecard reports these per rule and per split (`python -m evals score`):

- `precision`: adjudicated true findings over labelled findings.
- `recall`: seeded defects and adjudicated true positives that the rule finds within one line.
- `control_fpr`: clean-control sentences where the rule fires within one line.
- `human_per_100_words`: findings per 100 words of pre-2022 human text.
- `llm_per_100_words`: findings per 100 words of stated-LLM and twin text.

The campaign adds the paired human-versus-twin delta. For a rule `r`, a family `f` and a twin `t` with human parent `p`, the pair delta is `rate_r(t) - rate_r(p)`, where a rate is findings per 100 words. The rule's delta for `f` is the mean over the family's pairs. Its 95% interval comes from 1,000 bootstrap resamples of parents, the same document-level resampling that `score` uses, so a parent and its twins always move together. A delta above zero means the rule fires more on the twin than on the human text of the same outline.

#### Labels

Precision needs labels. The judge workflow in the evals README makes them:

1. Run the candidate's engine on the corpus, as [Coverage](#coverage) requires.
2. `python -m evals label sample <results> --dry-run` prints the count of new items for each rule and in total. It writes nothing (`evals/__main__.py:283-288`). The count sets the judge ceilings in [Spend](#spend).
3. `python -m evals label sample <results>` writes the new items to `items.jsonl`. It picks up to 40 unlabelled findings for each rule, balanced across documents. Sampling reads only `human` and `stated-llm` text. The campaign adds an `--origins` option and samples `model-twin` findings too.
4. `label judge` runs once for each family, `anthropic` and `openai`, at the frontier tier, on the items in `items.jsonl`. Each judge answers every item twice, with the options in swapped order.
5. `label merge` writes the spot-check list first. It writes automatic labels where both families are stable and agree, and puts the rest in `disputes.jsonl`. While a spot-check item has no human verdict, it exits 2 and writes no labels.
6. A maintainer resolves every dispute and every spot-check item with `label worksheet` and `label import-worksheet --reviewer <maintainer>`. No model and no agent does this step. A human verdict always wins.
7. `label merge` runs again and writes `labels.jsonl`.
8. Only then do `score`, `gate` and `evals check` run, each with `--labels evals/labels/labels.jsonl`. Without labels, `gate` reports precision as not measured, and `evals check` exits 2.

Items keep their ids across rounds, so a later round labels only findings that the earlier rounds did not sample.

#### Comparisons

- Against 2.x: `python -m evals gate <results> --baseline evals/baselines/python.json --mode enforce`. The Python baseline uses unqualified rule ids such as `ai-residue.chat-leakage`, and the Rust engine reports `core:ai-residue.chat-leakage`. The gate maps the `core:` prefix away before it compares. A rule that exists only in 3.0 is held to the thresholds below and to zero clean-control false positives, as `gate.py` does for a rule the baseline lacks.
- Against the previous candidate: `python -m evals ab <rc.N-1 results> <rc.N results>` on the same manifest and documents. Both arms run the published wheels.
- The Rust ratchet (`accuracy::` tests against `evals/baselines/rust.json`) keeps running in the `evals` job of `publish-pypi.yml`.

#### Coverage

A threshold holds only on a complete scan. `score` counts the documents that carry unchecked rules in `incomplete_documents`, but it still scores their findings (`evals/scoring.py:112`, `evals/scoring.py:195`). A partial scan has fewer findings, so it can look cleaner than a full one.

- `python -m evals fetch` downloads the documents that are not committed, and `build_derived --materialise` and the twin cache supply the derived documents and twins. The round runs `evals run` with docutils installed, without `--available` and without `--skip-format`.
- The runner stores only the number of unchecked entries for each document (`evals/runner.py:266-267`). The campaign changes it to store the code of each entry.
- The runner gains a `--config` option that passes a committed `evals/eval.toml` to `lint`. The file turns on the `diagram` category, which ships off. Without it, each diagram fence adds a `diagram-unchecked` entry and the document is incomplete ([lint report](../contract/lint-report.md)).
- `evals/thresholds.json` holds two allow-sets: the unchecked codes that a document may carry, and the skip reasons that a document may have. The unchecked set holds `comment-rules-not-run`, the `info` entry for active rules that cannot run on code comments. The skip set is empty for the Rust engine.

The required documents are every manifest document of the origins `human`, `stated-llm`, `seeded-defect`, `clean-control` and `rewrite-pair`, and every generated `model-twin`. `evals check` exits 2, and the round is incomplete, when one of these holds:

- A required document has no entry in the results.
- A required document carries an unchecked code outside the allow-set.
- A required document is in `skipped` for a reason outside the allow-set.

An incomplete run gets no threshold verdict.

#### Thresholds

The thresholds depend on the shipped severity of the rule ([rules contract, Severity](../contract/rules.md#severity)). Twin detection depends on the rule's `ai_signal`. Every precision threshold is at least the 65% floor that the readiness gate lists as a stable-release blocker ([readiness gate, The accuracy ratchet](../release/readiness-gate.md#the-accuracy-ratchet)).

| Metric | `error` | `warning` | `suggestion` |
| --- | --- | --- | --- |
| Precision, point estimate, at least | 0.90 | 0.80 | 0.65 |
| Precision, lower Wilson 95% bound, at least | 0.75 | 0.60 | 0.45 |
| Seeded recall, at least | 0.90 | 0.80 | 0.70 |
| Clean-control false-positive rate, at most | 0.02 | 0.05 | 0.10 |
| Findings per 100 human words, at most | 0.05 | 0.40 | 1.00 |

| `ai_signal` | Twin detection requirement, for each family |
| --- | --- |
| `strong` | The lower bound of the paired delta interval is above zero, and `llm_per_100_words` is at least twice `human_per_100_words`. |
| `weak` | The paired delta point estimate is above zero. |
| `none` | Reported only. |

These rules apply to every threshold:

- A rate on fewer than 10 cases is uncertain. It is listed and never fails, as in the README.
- `gate` trusts precision only for a rule with 20 adjudicated true positives, and lists any other rule as uncertain. `evals check` also gates a rule that has at least 40 labels. Such a rule with fewer than 20 true positives has precision under 0.50, so it fails the floor. A rule stays uncertain only when the corpus gives it fewer than 40 findings to label.
- Seeded recall and the control rate are pooled over the rules of a severity class.
- A single rule with 10 or more cases also fails on its own numbers:
  - when the Wilson upper bound of its recall is below the class threshold;
  - when the Wilson lower bound of its control rate is above the class threshold.
- No rule regresses against the 2.x baseline or against the previous candidate, by the ratchet rules of `gate.py` and `ab.py`.
- For each family, the severity-weighted findings density is higher on the twin than on its parent for at least 70% of pairs.
- `slopvac claims` lists at least 90% of the planted edits (36 of the 39 edits in the manifest). An edit kind with 10 or more edits needs at least 0.80.

A file `evals/thresholds.json` holds these numbers, and a `python -m evals check` command applies them to a scorecard. The command exits 0 when every gated rule passes, 1 when a rule fails, and 2 when an input is missing or the run is incomplete.

#### Spend

All prices are list prices from `evals/prices.json`: $2 per million input tokens and $10 per million output tokens for the frontier tier (`claude-sonnet-5-5`, `gpt-6.1-sol`). The token counts are estimates. The third family is priced at the frontier rate as an upper bound.

Twin generation, first round:

- Calls: 96 parents × 3 families = 288.
- Tokens per call: 2,000 input (prompt and outline), 3,000 output. The campaign's parents average about 1,000 words. The output figure covers that text and any reasoning tokens.
- Cost per call: 2,000 × $2 / 10^6 + 3,000 × $10 / 10^6 = $0.004 + $0.030 = $0.034.
- Round cost: 288 × $0.034 = $9.79.
- Later rounds: $0, because the twins are reused.

Judging, first round:

- Items: `label sample --dry-run` over a run of the `3.0.0-rc.5` tree on the committed human and stated-LLM documents selects 1,986 items from 105 rules. Twin findings add more. The estimate uses 3,000 items. The hard limit is 171 finding rules × 40 = 6,840 items.
- Calls: 3,000 items × 2 option orders × 2 families = 12,000.
- Tokens per call: 1,500 input (prompt, rule and seven lines of context), 400 output.
- Cost per call: 1,500 × $2 / 10^6 + 400 × $10 / 10^6 = $0.003 + $0.004 = $0.007.
- Round cost: 12,000 × $0.007 = $84. At the hard limit: 27,360 × $0.007 = $191.52.
- Later rounds: only findings that no earlier round sampled. The estimate is 25% of the first round, 750 items: 3,000 calls and $21.

Per round: about $94 for the first round ($9.79 + $84) and about $21 for each later round. Three rounds cost about $136.

The ledgers are cumulative. `label judge` counts every `reserve` event in `judgments/<family>.ledger.jsonl` as spent, across resumes (`evals/__main__.py:325-339`, `evals/models.py:928-947`). It refuses to start when a judgments file exists without its ledger. The campaign keeps one labels directory and one ledger for each family for the whole campaign, so the items and judgments of every round stay together.

So the `--max-invocations` ceiling of a run is the `reserve` events already in that family's ledger, plus the run's estimated calls, plus 10% of those calls, rounded up:

| Run | Reservations before the run, estimated | New calls in the estimate | `--max-invocations` |
| --- | --- | --- | --- |
| `twins generate`, one family, first round | 0 | 96 | 106 |
| `label judge`, one family, round 1 | 0 | 6,000 | 6,600 |
| `label judge`, one family, round 2 | 6,000 | 1,500 | 7,650 |
| `label judge`, one family, round 3 | 7,500 | 1,500 | 9,150 |

Before each judge run, the lead counts the `reserve` events in the family's ledger and takes the new item count from `label sample --dry-run`. The ceiling comes from those two numbers. The table only estimates them. Retries spend reservations too, so the real count can be above the estimate.

`label judge` already requires `--max-invocations`. `twins generate` has only `--limit`. The campaign adds the same cumulative ledger and `--max-invocations` ceiling to it. With every run at its ceiling, the new calls cost at most $103.21 in a first round and $23.10 (3,300 × $0.007) in a later round.

### 2. Scenario validation

Each candidate already gets a functional matrix and an rc-to-rc regression diff when it is cut. The campaign extends that check and does not replace it. The matrix rows become journeys, so each round re-runs the same steps and records the result.

#### Inventory

The inventory covers every command, flag, output format, config path, plugin flow and agent flow. The sources are `README.md`, `docs/drafts/README-3.0.md`, `docs/guides/`, `docs/reference/cli.md`, `docs/contract/`, `docs/migrate-2-to-3.md`, `docs/hooks.md`, `docs/release/distribution.md` and `slopvac --help` with each command's help. Its top level:

- Global flags and exit codes: `--offline`, `--color`, `--no-color`, `NO_COLOR`, `SLOPVAC_OFFLINE`, and exits 0, 1 and 2.
- `lint` and bare paths: targets, `--stdin` with `--language`, `--mode prose` and `--mode code-comments`, `--category`, `--disable`, `--min-score`, `--max-per-100-words`, `--locale`, `--diff-base`, `--diff-working-tree`, `--fix`, `--verbose`, `--explain-config`, `--out` and `--open`.
- Output formats: `text`, `pretty`, `full`, `json`, `github`, `sarif`, `rdjsonl`, `codeclimate`, `junit`, `checkstyle`, `markdown` and `html`, and each shorthand flag.
- `explain`, `rules`, `genre` and `validate`.
- Config: the nearest `slopvac.toml`, `--config`, `extends` chains, front matter, `[[genres]]` and `[[overrides]]`, styles, profiles and the input caps of [policies 1.9](../contract/policies.md#19-input-size-caps).
- `init` and `doctor`.
- `terms`: `list`, `search`, `add`, `remove`, `check`, `suggest` and `import`.
- `plugins`: `list`, `add`, `search`, `sync`, `status`, `outdated`, `update`, `trust`, `untrust`, `pin`, `rotate`, `new`, `validate`, `test`, `build` and `publish`, with data plugins, code plugins, locks, indexes and the trust store.
- The language server: `slopvac lsp` over standard input and output.
- Agent flows: `prime` with each topic (`write`, `review`, `report`, `diagrams`, `configure`, `migrate`, `setup`, `rules`) and level, `setup` for each harness (`agents`, `codex`, `omp`, `kiro`, `claude`, `opencode`) with `--check` and `--remove`, `review` for each type, `claims` and `onboard`.
- `report` and `report consent` (`on`, `off`, `show`).
- Diagrams: Mermaid, PlantUML, Excalidraw, draw.io, `.drawio.svg` and the three PNG forms.
- Binary and office inputs: Word, PowerPoint, Excel and OpenDocument files, and PNG diagrams ([binary inputs](../guides/binary-inputs.md)).
- Migration from 2.x: each step of [the migration guide](../migrate-2-to-3.md), from finding the 2.x surfaces to verify and undo.
- Hooks and CI: pre-commit and prek, lefthook and hk ([hooks](../hooks.md)), the GitHub Action (`action.yml`), and the `integrations/` descriptors.
- Install and update: `uvx --from 'slopvac==3.0.0rcN'`, `uv tool install --prerelease allow`, `pip install --pre`, the release archives with their `.minisig` files, `completions`, `man` and `self update`.
- `reference`, the rules reference generator.

#### Journeys

The inventory uses the user-journeys format of the `journeys-guide` skill. `journey-init` scaffolds the directory, `journey-write` writes each journey, `journey-verify` runs it, and `journey-campaign` runs the whole set for a round.

- The directory is `docs/journeys/`. It holds `FORMAT.md`, `README.md`, the `journeys.py` helper, the generated `INDEX.md` and `TRACKER.md`, and one `J<nn>-<slug>/` directory for each journey with its `journey.md` and a `runs/` directory.
- `README.md` sets `reporter: local`, `fix_loop: report-only` and `runs_keep: 20`. Fixes go through beads in the next slice, not through the journey fix loop.
- Each command or area of the inventory is one journey or more. The `surfaces` field names the command or area, so `journey-verify-changed` can pick the journeys that a change touches.
- The interface profile `cli-rc-wheel` (kind `cli`) creates a scratch virtual environment and runs `uv pip install slopvac==3.0.0rcN`. It sets `HOME`, the XDG directories and `SLOPVAC_EVALS_CACHE` inside a temporary directory, and sets `SLOPVAC_OFFLINE=1` except in the network journeys. The profile `lsp-stdio` (kind `api`) drives `slopvac lsp` from the same environment with a JSON-RPC client. Every scenario runs against the published candidate wheel, never a local build.
- Each run writes `runs/<UTC timestamp>.md` with the candidate's commit, the mode, the step results and the evidence.

A journey passes when its run has `result: pass`: every step passed, and only steps listed under Known gaps, with the maintainer's confirmation, are skipped. A `blocked` run is not a pass, so the round runs it again after the environment is fixed. A failed step gets one triage from the format. A `suspected-regression` or `product-question` becomes a finding in `TRACKER.md`, and the lead files it as a bead (part 4). A `correction` changes the journey text. An `environment` failure stays in the run file only.

Candidates ship no installers and `slopvac self update` installs stable releases only ([distribution, Signatures](../release/distribution.md#signatures)). So on a candidate the self-update journey checks the `self-update-unmanaged` refusal for a wheel install, and the installer path is a Known gap. `release-smoke.yml` covers the installer after the stable tag.

### 3. Fuzzing

#### Boundaries

Each untrusted-input boundary maps to the crate and the public entry point that a target calls.

| Boundary | Crate | Entry point | Target on 2026-12-11 |
| --- | --- | --- | --- |
| Markdown, MDX and HTML | `slopvac-parse` | `parse_markdown`, `parse_mdx`, `mdx_syntax_spans`, `parse_html` | `fuzz/parse_document` |
| Front matter spans | `frontmatter-spans` | `FrontMatter::parse` | `fuzz/frontmatter_spans`, `crates/frontmatter-spans/fuzz/parse` |
| Front matter settings | `slopvac-config` | `frontmatter::read` | `fuzz/config_load` |
| Comment extraction | `slopvac-comments` | `extract_with`, `extract_lexical` | `crates/slopvac-comments/fuzz/extract` |
| Config TOML, one file | `slopvac-config` | `load` | `fuzz/config_load` |
| Config `extends` graph | `slopvac-config` | `load` over a scratch tree of config files | Needs `config_extends` |
| Rules on any text | `slopvac-engine` | `Engine::lint` | Needs `lint_document` |
| Safe fixes | `slopvac-engine` | `fix_document` | Needs `fix_document` |
| Pack and manifest | `slopvac-plugin-loader` | `LoadedPack::load` over a `MemorySource`, `Manifest::parse` | Needs `pack_load` |
| Lock file | `slopvac-plugins` | `Lockfile::parse` | Needs `lockfile` |
| Plugin index | `slopvac-plugins` | `Index::parse`, `index::verify_index` | Needs `plugin_index` |
| Trust store | `slopvac-plugins` | `trust::parse_store` | Needs `trust_store` |
| Plugin protocol messages | `slopvac-plugins` | `frame::read_frame`, `strict::parse`, the `hooks::parse_*` functions | Needs `plugin_frame` |
| Binary extractor replies | `slopvac-extract` | `validate` | Needs `extract_reply` |
| Diagram extractors | `slopvac-diagrams` | `extract` and `extract_bytes` for each `Format`, `sniff_png` | Needs `diagram_extract` |
| Office and binary containers | `slopvac-office` | `extract_with`, `parse_xml` | Needs `office_extract` |
| Terms files and imports | `slopvac-terms` | `import::parse`, `Blocklist::parse` | Needs `terms_import` |
| 2.x migration inputs | `slopvac-migrate` | `migrate_config`, `rewrite_directives` | Needs `migrate_inputs` |
| Claims of two texts | `slopvac-agents` | `claims::compare` | Needs `claims_compare` |
| Language server wire framing | `lsp-server` 0.10, the transport of `slopvac lsp` | `lsp_server::Message::read` on the fuzzed bytes, then `Server::serve` with each decoded message | Needs `lsp_wire` |
| Language server session | `slopvac-lsp` | `Server::serve` over `lsp_server::Connection::memory` | Needs `lsp_session` |
| `--stdin` | `slopvac` | `lint --stdin --language <name>` | CLI proptest, and `lint_document` for the engine |
| CLI arguments | `slopvac` | the clap command | Needs the `cli_args` proptest |

`host::check_envelope` in `slopvac-plugins` is crate-private. The `plugin_frame` target calls the public parsers, or the crate exports the function under a `fuzzing` feature. The diagram PNG walker already has property tests in `crates/slopvac-diagrams/tests/png_props.rs`.

`run` in `crates/slopvac-lsp/src/lib.rs` serves `Connection::stdio()`. Its reader thread calls `Message::read` on standard input, which parses the headers and `Content-Length` and reads the body. `Connection::memory` passes messages that are already decoded, so `lsp_session` never reaches that parser, and `lsp_wire` covers it. `lsp_wire` asserts that a `Content-Length` above the 64 MiB document cap never allocates its size, and `-malloc_limit_mb=2048` reports a larger allocation as OOM. Each round also pipes every input of the minimised `lsp_wire` corpus into the installed `slopvac lsp` binary. The binary must exit 0 or 1 within 10 seconds for each input, with no panic.

#### Properties and differential checks

A no-panic target is not a full oracle. These checks run in the targets and over the eval corpus:

- `lint --fix` is idempotent. A second fix of the fixed text leaves it as it is, and every edit lies inside the span of the finding it fixes. The `fix_document` target asserts both. Each round also runs `lint --fix` twice on a copy of every corpus document and golden input and checks that the second run changes nothing.
- The output formats agree. For each corpus document and golden input, `json`, `sarif` and `text` report the same set of rule, line, column and severity. `rdjsonl`, `codeclimate`, `junit`, `checkstyle` and `github` join the same check.
- Budgets and timeouts hold (CWE-400). The run refuses an input one byte over its cap with exit 2 and the cap's code. The caps:
  - 64 MiB for a document (`document-too-large`).
  - 1 MiB for a config file (`config-too-large`).
  - 2 MiB for a rule file.
  - 1 MiB for a lockfile and for a terms file.

  An `extends` graph over 32 levels, 256 files or 8 MiB read trips `config-budget-exceeded`.

  Office extraction holds `INPUT_BYTES` of 256 MiB, `ZIP_ENTRIES` of 10,000, a `ZIP_RATIO` of 100, `XML_DEPTH` of 256 and `XML_NODES` of 1,000,000 (`crates/slopvac-office/src/limits.rs`). Extraction stops at `EXTRACT_DEADLINE`, 30 seconds, and at `MAX_TEXT_BYTES` (32 MiB) and `MAX_SEGMENTS` (1,000,000) in `slopvac-extract`. The diagram sink stops at `MAX_FRAGMENTS` (100,000) and `MAX_RETAINED_BYTES` (16 MiB). Plugin frames stop at 16 MiB. An input under its cap finishes or refuses within 60 seconds and 2 GiB of peak RSS on the hosted runner.
- No panic. A panic, an abort or exit code 101 anywhere is a crash finding.

The `cli_args` proptest lives in `crates/slopvac/tests/`. It carries `#[ignore]`, so normal test runs skip it. The campaign runs it with `--run-ignored only` and `PROPTEST_CASES=2000`, in a `cli-args` job of the round's `rust-fuzz.yml` run on a hosted Linux runner. The laptop does not run it.

It builds argument lists from the subcommands, flags and value sets of the clap command. Each case runs the binary in an empty temporary directory, with `HOME`, the XDG directories and every cache path inside it. The generator drops any argument that starts with `/` or contains `..`.

A temporary working directory and filtered arguments do not confine a process, so each case also runs in a sandbox:

- Network: the case sets `SLOPVAC_OFFLINE=1` and runs the binary as `unshare --user --map-root-user --net -- slopvac ...`. The new network namespace has no route out. It is the namespace of the N1 conformance test (`crates/slopvac/tests/network_sandbox.rs`). The job first lifts the AppArmor restriction on user namespaces and proves that one can be built, as the network-sandbox step of `release-gate.yml` does. A case fails when `unshare` cannot build the namespace.
- Files: a sentinel tree sits beside the case directory. It holds files, a directory and a symlink that points into the case directory. The test records the path, size, mode and SHA-256 of every sentinel entry before and after each case. The job also records the checkout, except `target/`, and the runner's real home directory before and after the whole run. An added, removed or changed entry fails the case or the run. The check detects a stray write after the fact. The runner is a throwaway virtual machine, so such a write reaches no person's files.

The property: the process exits 0, 1 or 2, changes no sentinel entry, and prints no panic message. Failing cases go to the committed `.proptest-regressions` file, as [testing](../testing-rust.md#property-tests) requires.

#### Seeds

Seed corpora come from these sources:

- The eval corpus in `evals/corpus/`, and the cached derived documents and twins.
- The golden inputs in `tests/golden/v3/inputs/`.
- The crate fixtures under `crates/*/tests/fixtures/`, and the office fixtures in `crates/slopvac-office/tests/fixture/`.
- The plugin-protocol conformance corpus in `schemas/v3/conformance/plugin-protocol/`.
- The diagram samples in `evals/diagrams-llm/samples/`.

`fuzz/corpus/` is ignored by git, so the committed seeds and minimised regression inputs live in `fuzz/seeds/<target>/`. The workflow copies them into the corpus directory before a run.

#### Budgets and runners

The repository is public (`gh repo view slopvac/slopvac --json visibility`), so GitHub-hosted standard runners cost nothing. A standard Linux runner for a public repository has 4 vCPUs and 16 GB of memory ([GitHub-hosted runners](https://docs.github.com/en/actions/reference/runners/github-hosted-runners)), and a job may run for up to 6 hours ([GitHub usage limits](https://docs.github.com/en/actions/reference/limits)). The maintainer's laptop is shared and load-constrained, so it only reproduces and minimises findings, one job at a time with `CARGO_BUILD_JOBS=4`.

`rust-fuzz.yml` changes for the campaign:

- The matrix adds the new targets and the two crate-local fuzz directories.
- A `profile` input takes `nightly`, `round` or `final`. A first job reads the seconds for each target and profile from a committed `fuzz/budgets.toml` and emits the matrix, so one dispatch runs every target with its own seconds.
- A `cli-args` job runs the `cli_args` proptest in the same run.
- A `fork` input passes `-fork=<n>` to libFuzzer, and the campaign uses 4.
- `timeout-minutes` rises from 30 to 360, the hosted-runner limit. The `seconds` input stays for a manual run of the old form.
- The fuzz step passes `-rss_limit_mb=2048`, `-malloc_limit_mb=2048` and `-timeout=10`, or `-timeout=40` for the extraction targets, whose deadline is 30 seconds. At 2 GiB for each fork, a job with `-fork=4` uses at most 8 GiB of the runner's 16 GB.
- The nightly schedule keeps its default `seconds` value and sets no `fork` input.

| Targets | CPU-hours per target, each round | Wall time with 4 forks | CPU-hours per target, final round |
| --- | --- | --- | --- |
| `lint_document`, `fix_document`, `lsp_wire`, `lsp_session`, `office_extract`, `diagram_extract`, `config_extends`, `plugin_frame` | 8 | 2 hours | 16 |
| The other 13 targets | 4 | 1 hour | 8 |
| `cli_args` proptest | 2,000 cases | at most 1 hour | 2,000 cases |

A round spends 8 × 8 + 13 × 4 = 116 CPU-hours, and the final round spends 232. The longest final job runs 4 hours plus the build, under the 6-hour limit, which counts for each job. Jobs past the account's limit on concurrent jobs wait in the queue.

The workflow's concurrency group is `rust-fuzz-${{ github.ref }}` with `cancel-in-progress: true` (`.github/workflows/rust-fuzz.yml:21-23`). A second dispatch on the same tag cancels the first. So the lead starts exactly one `workflow_dispatch` on the candidate tag for each round, with `profile` set to `round`, or `final` on the last candidate. A failed job is rerun inside that run with "Re-run failed jobs". The fuzz part of a round passes only when every job of that run concluded `success`. A `failure`, `cancelled` or `skipped` job fails the part.

#### Triage

| Kind | Detected by | Reproduce | Minimise | Deduplicate by |
| --- | --- | --- | --- | --- |
| Crash | A panic, an abort or a sanitizer report | `cargo +nightly fuzz run <target> <artifact>` | `cargo +nightly fuzz tmin <target> <artifact>` | The top five frames in slopvac crates, and the panic message with numbers removed |
| Hang | libFuzzer `-timeout` | The same run with the same `-timeout` | `cargo fuzz tmin` with the same `-timeout` | The stack that libFuzzer prints at the timeout |
| OOM | `-rss_limit_mb` or `-malloc_limit_mb` | The same run with the same limits | `cargo fuzz tmin` with the same limits | The allocation stack in the report |
| Wrong output | A property or differential assertion | The target, or the CLI command from the round report | `cargo fuzz tmin`, or proptest shrinking | The assertion, the rule id and the output format |

- A crash, hang or OOM on an input within its cap is P1. So is a wrong output that edits text outside a finding span or loses text.
- A crash that only an internal call reaches, not the CLI, the language server or a plugin, is P2. So is a wrong output that leaves the text intact, such as two formats that disagree.
- Each fix lands with a regression test in the owning crate that runs the minimised input, and the input itself in `fuzz/seeds/<target>/`.

### 4. Round loop and exit criteria

One round:

1. The lead picks the candidate, starting with the `rc.14` candidate.
2. The eval runs on the candidate's wheel, in this order:
   - `evals fetch`, then `evals run` under the rules of [Coverage](#coverage).
   - `label sample --dry-run` to size the ceilings, then `label sample`, `label judge` for each family and `label merge`.
   - The maintainer's dispute and spot-check pass, then `label merge` again.
   - `score`, `gate` against the 2.x baseline and `evals check`, each with `--labels evals/labels/labels.jsonl`, and `ab --fail-on-regression` against the previous candidate's results.
3. `journey-campaign` runs every journey in `docs/journeys/` against the same wheel.
4. One `rust-fuzz.yml` dispatch at the candidate tag runs every target for its budget and the `cli_args` proptest.
5. The lead triages every result into findings. Each finding has an id (`RV<round>-<seq>`), the area (eval, scenario or fuzz), a severity, the repro and the evidence. A finding cites document ids and line numbers and quotes no corpus text. Results files stay in the evals cache, because they quote corpus text.
   - The round's records are the findings file and the scorecard summary, and they stay outside the release tree. The lead attaches both to a GitHub issue titled `Release validation: 3.0.0-rc.N <candidate SHA>`. The issue body and the round's bead record the SHA-256 of each file. A correction is a new attachment with a new hash.
   - The fuzz evidence is the round's `rust-fuzz.yml` run, named by its run id in the issue.
   - An earlier round may also commit a summary as `docs/release/validation/rc.N.md`, and its labels in `evals/labels/`, to `main` before the next candidate is cut. The final round commits nothing, because the stable tag must keep the final candidate's tree ([release candidates, Promote to stable](../release/candidates.md#promote-to-stable)).
6. The lead files each P1 and P2 finding as a bead in the next slice (`rc.15` after the `rc.14` round, then `rc.16`, and so on), with the finding id in the bead. P3 findings become beads too and may go to a later slice.
7. Fix lanes land the beads. The lead cuts the next candidate, and the next round runs on it.

Severities:

- P1: a crash, hang, data loss, unsafe edit or security-boundary failure on input that the CLI, the language server or a plugin can reach. A journey that cannot finish is P1.
- P2: wrong output, a missed eval threshold, an eval regression against 2.x or the previous candidate, or a failing journey step.
- P3: cosmetic faults and documentation gaps.

The campaign ends when all of these hold on one candidate:

- No P1 or P2 finding from the last round is open.
- Every fuzz target ran its final-round budget on that candidate, in one `rust-fuzz.yml` run whose jobs all concluded `success`, with no new crash, hang or OOM.
- The eval scan is complete: `evals check` finds every required document with no unchecked code and no skip outside the allow-sets.
- `evals check` exits 0, `gate` against the 2.x baseline and `ab` against the previous candidate list no regression, and the `accuracy::` ratchet passes.
- Every journey passes on that candidate's wheel.

The last round runs on the candidate that becomes 3.0.0. In the promotion steps of [release candidates](../release/candidates.md#promote-to-stable), that is the candidate tagged from the head of the stable release PR, whose tree the stable tag keeps. If `main` moves and the promotion needs a new candidate number, the last round runs again on that candidate.

The readiness gate gets one recorded approval, `release-validation`, in `MANDATORY_EVIDENCE` in `scripts/release_gate.py` and in the table of [Recorded approvals](../release/readiness-gate.md#recorded-approvals). A maintainer gives the approval.

- Its evidence links point at the final round's issue and at its `rust-fuzz.yml` run.
- Its record carries one more key, `candidate`, the full commit SHA of the final candidate. `release_gate.py` accepts that key for this item only.
- On a stable tag, the gate requires `candidate` to be the commit of an `rc/vX.Y.Z-rc.N` tag of the same version. That candidate's tree must pass the tree comparison of `check_stable` in `scripts/release_provenance.py` against the stable tag. So the approval covers the candidate that the promotion verifies. The campaign needs paid model runs and hours of fuzzing, so it cannot be a command item in the release jobs.

### 5. Schedule

Harness work starts now against `main`, in parallel:

- Eval harness, with tests for each change in `tests/test_evals_*.py`:
  - unchecked codes in the results, the `--config` option and `evals/eval.toml`;
  - the `core:` id mapping in `gate`;
  - the `--origins` option of `label sample`;
  - twin parents for every genre, the third family and a generator version bump;
  - the ledger and `--max-invocations` for `twins generate`;
  - at least 10 seeded cases for each rule;
  - the `claims` scorer and the paired-delta scorer;
  - `evals/thresholds.json` with `evals check`.
- Fuzz harness: the 16 new targets, `fuzz/seeds/`, `fuzz/budgets.toml`, the `rust-fuzz.yml` changes and the `cli_args` proptest with its sandbox.
- Scenario inventory: `journey-init` for `docs/journeys/`, then the journeys for the inventory, written with `journey-write`.
- Readiness gate: the `release-validation` approval with its `candidate` key.

Dependencies:

1. Twin generation needs the twin-parent change and the `twins generate` ceiling, and runs against the changed manifest.
2. Judge labelling needs the `--origins` option and the twins. Its first pass runs on an engine built from `main`, and the rounds then label only new findings.
3. The maintainer's dispute and spot-check pass needs `label merge`.
4. Fuzz rounds need the new targets and the workflow changes.
5. Round 1 needs the `rc.14` candidate published, and every item above merged into the tree that the candidate ships.
6. Each later round needs the previous round's P1 and P2 beads closed and the next candidate published.
7. The final round runs on the candidate that becomes 3.0.0, and the `release-validation` approval follows it.

## Alternatives

- Run the campaign once, on the final candidate. Rejected: a failure late in the release would have no slice to land its fix in.
- Validate scenarios on a local build. Rejected: the wheel is what users install, and a local build hides packaging faults.
- Fuzz on the maintainer's laptop. Rejected: the laptop is shared and load-constrained, and hosted runners cost nothing for a public repository.
- Use the fast tier for judging. Rejected: it costs a twentieth as much, but the labels set the precision gate, so they use the stronger tier.
- Gate only on the ratchet. Rejected: the ratchet stops regressions but holds a weak rule at its baseline, and the 65% precision floor needs absolute thresholds.

## Consequences

- The twin change rebuilds `evals/baselines/python.json` and `evals/baselines/rust.json` in the same pull request, because the manifest digest changes.
- `evals/labels/` gains the judged and human labels, and `evals/baselines/rust.json` can then gate precision for more rules.
- Each round adds a GitHub issue with its records, and run files under `docs/journeys/`. An earlier round may add a summary under `docs/release/validation/`.
- The readiness gate gains the `release-validation` approval, so a stable tag passes the gate only after a finished campaign.
- The labelling needs a maintainer's time for each round's disputes and spot checks.
- A round needs 116 CPU-hours of hosted runners, and the final round needs 232.

## Open questions

1. Which third model family replaces the `google` twin slots? Recommendation: the Bedrock-hosted open-weights family whose frontier model is available in the account's region at round 1, from `meta`, `mistral`, `deepseek` or `qwen`. Until then, round 1 runs with two families and the third slot stays `pending`.
2. How many human verdicts can the maintainer give in one round? With a 20% dispute rate, 3,000 items give about 600 disputes and 240 spot-check items. Recommendation: resolve the disputes of rules near a threshold first, and keep the rest as uncertain for that round.
3. The thresholds in part 1 are set before any labelled run. Recommendation: the maintainer confirms or adjusts them once, after round 1, and the numbers stay fixed after that.
4. The per-candidate functional matrix and rc-to-rc diff have no committed procedure. Recommendation: the journeys in `docs/journeys/` become their record.
5. Should the fast tier also generate twins, to measure both tiers of each family? It would add 288 calls and about $0.50 for each round at the fast-tier price. Recommendation: no for 3.0.0.
