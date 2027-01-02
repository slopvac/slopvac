# Eval corpus

This directory holds the Slopvac eval corpus: a manifest, a fetch script, generators, and the permissively licensed documents.

## Contents

`manifest.json` has one record per document. Each record lists the `id`, `genre`, `origin`, `format`, `license` (SPDX), `date`, `source`, `sha256`, and whether the text is `committed`.

Origin classes:

- `human`: public text from before November 2022. The source pins a commit, or a pull request number.
- `stated-llm`: answers that the publisher labels with the producing model. The source names the model.
- `seeded-defect`: a human document with rule-flagged sentences inserted. The source lists each rule and line.
- `clean-control`: the same document with the clean counterpart of each inserted sentence.
- `rewrite-pair`: a human document with planted fact edits (dropped sentence, changed number, flipped modal, swapped identifier). The source lists each edit.
- `model-twin`: slots for text that a model writes from a human outline. The first round recorded 288 twins, 96 parents for each of `anthropic`, `openai` and `mistral`. The twin texts stay in the eval cache and out of git.

Human genres: product, reference, tutorials, changelogs, readmes, decision records (`adrs`), prs, commits, ui-strings, code-comments, diagrams, vendor-docs. Stated-LLM text uses the genre `assistant-answers`.

`vendor-docs` holds product documentation from cloud and software vendors, such as AWS, Azure and Auth0. It measures false positives on product names, and `labels/rule-accuracy/README.md` reports them. It is not one of the genres that `build_derived` seeds from, so adding vendor documents leaves the derived documents unchanged.

The repository commits each document with a permissive licence and at most 32 KiB under `corpus/` with the suffix `.corpus`, so prose gates skip them. `NOTICE` credits each repository. Other documents, such as GPL and AGPL text, stay out of the repository and are downloaded to a cache.

The repository also commits CC-BY-SA-4.0 text, but only in `vendor-docs` files (`corpuslib.may_commit`). AWS publishes its guides under that licence. Each such file stays under CC-BY-SA-4.0 as a whole. The ShareAlike term binds only those files, as `NOTICE` states.

Vendor documentation puts its prose under one licence and the code samples in it under another. Its records carry an SPDX expression such as `CC-BY-4.0 AND MIT`, and each term must be committable on its own. `NOTICE` ends with the licence texts and notices that the committed licences require.

## Provenance

A record may carry an optional `provenance` object. It is part of the manifest digest that results and the baseline use, so changing a licence revision, licence basis or date source invalidates them. The digest leaves out `public_checked_at`, which only says when a check ran.

- `date_source` says where `date` comes from. `commit.committer.date` is the committer date of the commit that the record pins: the content revision for files and JSON fields, or the commit itself for commit messages. `pull_request.created_at` is the day the pull request was opened. A pull request has no pinned revision, because the text is the title and body that the API returned at curation time. The date therefore does not exclude a later edit of the body.
- `license_revision` is the commit at which the licence was read. For files it must equal `source.commit`. Curation asks the licence API at that commit and never falls back to the licence at the branch head. A repository with no licence at that commit has no licence unless `sources.toml` sets one, and then `license_basis` says so.

A repository entry may carry `public` and `public_checked_at`. Curation checks that the repository is public before it reads any commit or file, and refuses the source otherwise. The check date goes into the manifest. Records written before these fields existed stay valid. Curating again fills in `license_revision`, `license_basis` and the public check, because only the GitHub API can answer them.

## Fetch

```sh
python -m evals.fetch                          # download what is not committed
python -m evals.fetch --all                    # also re-download committed documents
python -m evals.fetch --only genre=diagrams    # filter by field (glob), repeatable
```

The default cache is `evals/.cache`. Set `SLOPVAC_EVALS_CACHE` or pass `--cache` to move it. Set `GITHUB_TOKEN` to avoid the anonymous API rate limit.

The script checks every committed file against the manifest. It discards a download whose SHA-256 differs and exits 1. Only the standard library is required.

## Regenerate

Maintainers run these steps in order. The first needs the network and a GitHub token.

```sh
python -m evals.curate                         # sources.toml -> manifest.json and corpus/
python -m evals.curate --only 'vendor-docs'    # only sources whose name holds the text
python -m evals.build_derived --materialise    # defects, controls, rewrite pairs, twin slots
python -m evals.notice                         # NOTICE
```

`curate` pins each repository to its last commit before 2022-11-01 and seeds each choice from the source. With `--only`, it merges the selected sources into the existing manifest. Other records, their files and their repositories stay as they are. A new record replaces an old one with the same id. A record that the selected sources stop producing stays until a full run.

A `files` source may set `contains`, a regular expression that each file's text must match. The pattern joins the seed, so a filtered source draws in its own order.

A source with `trunc_bytes` keeps a file's first lines up to that size and records them as `lines` (`[first, last]`, 1-based) in the manifest. A JSON source that is one flat object may also set `close_json = true`. The slice then ends after its last complete entry. Curation drops that entry's trailing comma and adds the closing brace, so the text parses, and the manifest records `close_json: true` next to `lines` so that `fetch` cuts the same text. It adds no other text. A slice that still does not parse, such as one that ends inside a nested object, stops curation.

`build_derived` is a pure function of the committed documents, the defect bank, and a fixed seed. The test suite regenerates it and compares hashes.

## Model twins

A twin goes through these steps. No step calls a model on its own:

1. `python -m evals.twins outline` derives an outline from the human parent. The manifest pins the outline hash. The outline copies no plain word of the parent. Its only parent text is topic anchors:
   - code spans of up to 3 words;
   - identifier-shaped tokens such as `cmd/compile`, `riscv64`, `lazy_static`, `FastAPI` or `--reload`;
   - numbers.

   The outline kind depends on the genre:
   - Markdown and most genres: each heading becomes a placeholder such as `[level 2 heading 3]`, with a word budget and the anchors of its section. Commit messages, pull requests and reStructuredText without a Markdown heading form one section. A commit or pull request subject's component prefix, such as `cmd/compile:`, is an anchor. A `mermaid-markdown` outline also names the type and line count of each Mermaid diagram, but none of its labels.
   - `code-comments`: the language and the identifier-shaped declared names in order. For each comment it gives the kind, the line and word counts, the code spans it mentions and the declaration that follows it.
   - `ui-strings`: the file format, the string count, the words per string and the placeholders. Each group lists its string count and its identifier-shaped keys. A group name part that is not an identifier shows as an ordinal label such as `<group 2>`. The outline counts the other keys but does not show them.
2. `python -m evals.twins generate --family anthropic --provider-cmd '<cmd>' --max-invocations <N>` sends the prompt and outline to a command that reads stdin and writes the document to stdout. `--limit` caps the slots one run writes.
3. `python -m evals.twins record --model <name>` hashes the results into the manifest and marks the slots `generated`.

`generate` writes a `.binding.json` sidecar next to each twin, with the outline hash and prompt version it came from. A later `generate` writes a twin again when its binding does not match the slot, and reserves that call like any other. `record` refuses to run when any cached twin has a binding that does not match, and stops before any write. `generate` unwraps an output that arrives inside one code fence, and a cached twin in that state counts as stale. `python -m evals.twins unwrap [--family <name>]` repairs cached fenced twins without a provider call.

The `.binding.json` sidecar is a harness-internal cache file, with no contract.

`twins generate` needs `--max-invocations`, a hard cap on provider calls that uses the same ledger as `label judge`. The harness writes each call to `twins/<family>.ledger.jsonl` in the cache before it runs the provider. A resume counts earlier calls as spent, failed calls included. At the cap, the command exits 2 and keeps the twins it wrote. If twins of the family or the ledger lock exist without the ledger, the command refuses to run.

Twin parents come from all 12 human genres, up to 8 for each genre, 96 in all. Each parent is a committed human document of at most 4,000 words, and its outline has at least one topic anchor that is not a generic word such as `style`, `tests` or `misc`. The draw skips a candidate without one and takes the next in its seeded order. The `diagrams` parents are Mermaid documents, because a model cannot write draw.io XML from an outline. Each parent has a slot for `anthropic`, `openai` and `mistral`, so the manifest holds 288 slots.

The 24 parents of the first twin draw keep their place and their `anthropic` and `openai` slot ids. The twin draw has its own version, `twin_generator` in the manifest's `derived` block. A change to the twin draw therefore leaves the seeded documents, controls and rewrite pairs byte-identical.

Twins stay in the cache, because model output licences differ.

## Seeded variants

Every finding rule gets at least 10 seeded cases, each with its clean control. A finding rule is a defect-bank rule that the eval configuration can emit. `UNEMITTABLE_RULES` in `build_derived` lists the four vocabulary rules, each with its reason, and a test checks that list against the bank. The runner passes the Python run no `--config`, so that run has no blocklist. The vocabulary rules share one blocklist sweep, and only its owner reports (`vocabulary-sweep-shared` in `docs/contract/policies.md`).

The checked-in eval configuration gives every document the same settings, so it has one owner per sweep, and a 3.x run with it scores one of them at most. `evals/eval.toml` turns on that owner, `ste-words.word-outside-controlled-vocabulary`, with the blocklist `evals/eval-blocklist.toml`. That list is a smoke test that scores no case: its words are non-approved STE verbs that the corpus does not use, and a test checks that no committed human document holds one. The only seeded case of the owner plants "utilize", and human documents in the corpus use that word, so a list that scored the case would flag human prose.

Some finding rules score zero recall in a default CLI eval on purpose. `BASELINE_DISABLED_RULES` in `build_derived` is one table of rule, run and reason, and it covers only the two default CLI evals: the Python reference run and the 3.x binary run. The Python run cannot emit five rules: `prose-craft.latinisms`, `prose-inclusive.ableist`, `prose-inclusive.exclusive`, `ste-practices.gendered-or-exclusionary-language` and `ste-practices.latin-abbreviation`. Slopvac 2.x ships them off in every profile (`docs/contract/compat/profiles/mapping.json`), and the default run stages away from the repository and runs without a config file, so it uses the default profile. The 2.x CLI can take `--config`, and the harness refuses an explicit 3.x config (`evals/runner.py`).

The 3.x run cannot emit the 12 rules of the STE categories, including the last two of those five. The STE categories ship off (`STE_CATEGORIES` in `crates/slopvac-config/src/resolve.rs`), the eval stages away from the repository config, and `evals/eval.toml` enables only diagrams and the vocabulary sweep owner. The eval measures the default configuration, so it does not turn the STE categories on. The other three rules of the five are emitted by 3.x.

The scorer has no eligibility hook, so a listed rule still counts its seeded cases as misses in that run. Read a zero recall on a listed rule in that run as "not emitted", not as a rule defect. Tests derive both columns from data: the Python column from the profile mapping and the Python baseline, and the 3.x column from `STE_CATEGORIES` and `evals/eval.toml`, with no Cargo build. The table does not describe the Rust release ratchet (see Rust ratchet).

The ratchet lints in process and scores defect-bank texts and adjudicated labels, not these generated seeded documents (`crates/slopvac-engine/tests/it/accuracy.rs`). Its `evals/baselines/rust.json` records hits for `ste-practices.gendered-or-exclusionary-language` and `ste-practices.latin-abbreviation`, but from that bank, not from seeded variants. The two rules are disabled in both default CLI runs. They keep their seeded variants for runs that explicitly enable the rules, and no default run or ratchet scores those variants. The other rules keep their seeded cases because one of the two CLI runs can still score them.

The first draw gave 70 seeded documents, and they stay as they are. `build_derived` draws more variants under new seed keys, with ids such as `seeded.m1.<parent>` and `control.m1.<parent>`, and it records `generator_version` in their source. The Python run skips rst only when its converter (docutils) is not installed, and the manifest builder assumes it is not. Variants therefore come only from Markdown parents, and the floor counts only the formats that run reads. Each round picks the rules that are still short first and stops once every finding rule has 10. Tests read the manifest and fail if any finding rule falls under 10, over all formats and over the Python baseline's formats.

Seeded recall, control false-positive rate and, in `scoring` only, labelled precision resample root parents, not documents: a human document, its variants, controls and pairs form one cluster (`splits.root_id`). `ab` has no precision statistic. Raw case counts stay per case.

## Tests

```sh
uv run pytest tests/test_evals_manifest.py
```

The tests need no network. They validate the schema, committed hashes, attribution, and the generator output.

## Run the evals

The harness lints the corpus with an engine, stores the findings, and scores them. An engine is any command that accepts `lint <paths> --format json`. The default is `slopvac`, the 3.x binary on `PATH`. `python` names the retired Python reference: every command refuses it with exit 2.

```sh
task eval-run ENGINE=slopvac OUT=evals/.cache/results/a.json       # tier 1: run an engine
task eval-score RESULTS=evals/.cache/results/a.json SPLIT=holdout     # tier 2: offline re-score
task eval-ab A=a.json B=b.json                              # paired A/B between two runs
```

The runner stages each document in a temporary directory with the right extension (`.md`, `.rst`, `.txt`, or a source suffix linted with `--mode code-comments`) and runs the engine from there. Committed `.corpus` files and the repository's own config therefore never reach the engine. A format the engine cannot read, such as diagrams in the Python reference, goes to `skipped` in the results with a reason. A run that exits 2 but prints a report keeps its findings, and the results record the unchecked entries per document.

The runner reads committed documents first, then derived documents in `cache/docs`, then model twins in `cache/twins`. Run `python -m evals.fetch` and `python -m evals.build_derived --materialise` to fill the cache. The default run selects the model twins with status `generated`, which is all 288 of them. Their texts live only in the cache.

The runner stages documents in manifest order, so a plain `task eval-run` reports the generated twins whose text is missing from the cache and skips them. A full run needs the recorded twin cache: restore it into `cache/twins`. `python -m evals.twins generate` cannot help, because it fills only `pending` slots, and the skipped twins are `generated`.

A fresh checkout runs the subset it has text for with `uv run python -m evals run --available --out evals/.cache/results/a.json`, the form that `task eval-ratchet` uses. No CI job runs it: the 2.x ratchet is by hand only. Without `--available`, a generated twin whose text is missing from `cache/twins` is skipped with one stderr warning that names the count and the first ids. The count covers only twins that `--only` selects and the engine can read, and `--available` prints no warning. A full run needs the original twin cache.

`python -m evals.twins generate` gives each provider call 900 seconds by default (`--timeout`), which covers the `opencode_model` credential wait, one credential export and the model call. A call that times out is a failed invocation: the ledger records it, the command kills the provider's whole process group so no child keeps running, and `generate` exits 2.

A provider that exits 0 with output that is not valid UTF-8 is a failed invocation too: `generate` reports `provider output was not valid UTF-8` and exits 2. On resume, either failed call counts against `--max-invocations`, as [Model twins](#model-twins) describes. `python -m evals.opencode_model` exits 2 when it has neither an AWS profile nor a region, before it starts any child, and exits 1 for a failed model call.

The evals tooling is Python contributor tooling outside the Rust message registry, so its user-facing strings are exempt from the registry literals rule and stay as Python literals.

### Differential check

`python -m evals differential` runs the 3.x engine over the corpus and the golden inputs and checks three properties that no score shows. The harness makes no model call and no network call.

```sh
python -m evals differential --engine ./slopvac --cache evals/.cache \
  --config evals/eval.toml --out evals/.cache/results/differential.json
```

The options:

- `--engine` names the `slopvac` command. The 3.x engine is the only one that supports the check.
- `--cache` is the corpus cache, as for `run`. The environment variable `SLOPVAC_EVALS_CACHE` also sets it.
- `--config` passes a 3.x config to the corpus documents. A golden input runs without it. Code-comment linting does not run the vocabulary sweep owner that `evals/eval.toml` enables, and a rule enabled by name that does not run makes the run incomplete. So with a config, `run` and `differential` lint code documents with `--disable` for each rule in `COMMENT_UNRUN_RULES` (`evals/runner.py`), and prose keeps the rule.
- `--timeout` is the number of seconds for one engine call. It must be finite and above zero, and the default is 300.
- `--out` names the report.

The inputs are the documents that `run` selects, staged by the same `runner.stage_documents` with the same engine arguments, and every input of `tests/golden/v3/inputs.toml`. Fix checks run on copies in a scratch directory, so no repository, cache or golden file changes.

The checks, for each input:

- Fix idempotence. `lint --fix` runs twice on a copy, and the second run must change nothing. In `code-comments` mode the first run must change nothing either.
- Format agreement. `json`, `text`, `sarif`, `rdjsonl`, `codeclimate`, `junit`, `checkstyle` and `github` report the same rule, line, column and severity. A format compares the fields it carries, in its own column unit (`docs/contract/positions.md`).
- No panic. Exit code 101, a signal or a panic message on standard error is a crash finding.

Before the harness keeps a row, it validates each report against its contract:

- The `json` report must match `schemas/v3/lint-report.schema.json`.
- The `sarif` report must match the pinned SARIF 2.1.0 schema, `crates/slopvac-report/tests/fixtures/sarif-schema-2.1.0.json`. The validator class comes from the `$schema` of that file, which names JSON Schema version 4. The check covers the whole document, so SARIF can fail on a field that the comparison does not read, such as a `ruleIndex` of `1.0`. The check also enforces the three `format` values of that schema, `date-time`, `uri` and `uri-reference`, with standard-library checks. A `date-time` needs a time zone in range, and a leap second is allowed. A `uri` needs a scheme, and every `%` in a URI must start a two-digit hex escape.
- The other formats must carry the fields that their reference pages require.

A report that fails is an engine error, never an empty finding list. A schema error names its location by array index and by property name that the schema defines. A map key from the report, such as a key under `artifacts[0].hashes`, shows as `<key>`. A rule id must be qualified, as `schemas/v3/common.schema.json` defines it.

The exit codes:

- 0: every check holds.
- 1: a check failed, and the run is complete.
- 2: the run is incomplete. Exit 2 wins over 1.

Exit 2 has these causes:

- An engine error, a timeout, or an engine exit of 2 on any fix or format run.
- An engine that does not start. The report then names the engine path and the error class.
- A failed batch that no crash finding explains. The harness reruns a failed batch one input at a time. A rerun that crashes adds a crash finding, but it never lowers a batch that exited 2, timed out or exited in another way.
- A skipped input that is not in `ALLOWED_SKIPS` in `differential.py`, or a selection with no input.
- A `--timeout` that is not finite and above zero.

The coverage limits:

- Severity is compared for every format. A reader maps the words of its format back to the JSON words with the table in `docs/contract/lint-report.md`, "Finding severity in other formats". A word outside that table is an engine error (exit 2).
- `sarif` and `rdjsonl` omit the column of a finding that has no span and no origin, as `docs/contract/positions.md` ("A finding without a span") describes. One spanless row excuses one missing column, and the report counts them per format as `spanless_column_omitted` (slopvac-8l4.23.50).
- The engine runs unconfined in a scratch directory. Engine writes outside scratch are tracked in slopvac-8l4.23.32.

The report has `schema` 1. It is written for the release gate and holds no corpus text: ids, rule ids and positions only. No JSON Schema file describes it, because no other evals output has one and the report is not a shipped contract. The keys:

| Key | Content |
| --- | --- |
| `schema` | The report version, 1. |
| `engine` | `name` and `command`. |
| `engine_error` | `path` and `error` when the engine did not start, else null. |
| `config` | `name` and `sha256` of the config, and `blocklists`, or null. |
| `formats` | For each format: `unit`, `severity_compared` and `documentation`. |
| `coverage_gaps` | `spanless_column_omitted` and `engine_unconfined`. |
| `summary` | `inputs`, `fix`, `formats`, `crashes`, `errors`, `batch_failures`, `batch_failures_unexplained`, `skipped`, `skipped_undocumented`, `failed_checks` and `exit`. |
| `batches` | Each failed batch: `stage`, `exit`, `inputs`, `crashed` and `attributed`. |
| `skipped` | For each skipped id: `reason` and `documented`. |
| `corpus`, `golden` | For each input: `fix`, `formats`, `crashes` and `errors`. |

### UI strings

The Rust engine reads no JSON or INI, so the runner lints `ui-strings` documents on their string values. `evals/strings.py` takes each JSON string value or INI value, never a key, section name or syntax, and writes one paragraph per value to a staged `.txt` file. Placeholders such as `{count}` and `%s` stay in place. The runner maps each finding back to the line where its value starts in the corpus file, so `line` and `end_line` refer to the source. An INI file may open with keys before its first section. A document that does not parse is skipped with the reason `not valid JSON` or `not valid INI`. The Python reference still skips both formats. The results file records `staging.ui_strings_extractor`, the extractor version. Scorecards and baselines carry it when a run lints JSON or INI, and `ab` and `gate` exit 2 when the two sides differ.

### Coverage record

A threshold holds only on a complete scan, so the results file records what the engine did not check. It uses results schema 2. `score` and `ab` still read schema 1 files, which lack the fields below.

- Each document keeps `unchecked`, the count of its unchecked entries, and `unchecked_entries`, a list of `{"code", "rules"}` objects in report order. `rules` is the sorted `data.rules` of the entry, or an empty list. The runner drops the entry message.
- `batches` lists one object per engine call: `kind` (`prose`, `code` or `strings`), `exit` (the engine's exit status), `documents` (the sorted document ids) and `notices`. Each notice is `{"code", "level", "document", "kind"}`. `document` is the manifest id that `data.document` names, or `null` when the notice names no staged document. `kind` is `data.kind`, or `null`.
- A root `extract-unsupported` notice skips content and adds no unchecked entry, so the run still exits 0. Read it from `batches[].notices`.
- `config` is `null`, or `{"name", "sha256", "blocklists"}` for the file that `--config` passed. `blocklists` lists `{"name", "sha256"}` for each file in the config's `terms.blocklists`, in config order, with the name as the config gives it. The runner resolves the `--config` path once, passes that canonical path to lint and reads each list beside it. It supports only a self-contained config with no per-path blocklists. It refuses a config that uses `extends`, sets `terms.blocklists` in an override or a genre table, or names a list that is not a file beside it. A config it cannot read, cannot parse or whose tables have the wrong shape makes the run exit 2. It reads the digests before the first batch and after the last, and fails the run when they differ. `evals check` refuses a results file whose `config` record differs from the file of that name in `evals/` and its lists at the time of the check. It does not check the comparison inputs (`--previous`), which may be historical.

The runner records batch membership from the files it submitted, and rejects a report row for another batch or a duplicate row. It stores only the documented notice fields. `evals run` exits 2 on any of these:

- a notice or unchecked entry with a code that is not kebab-case or a level other than `info` or `warning`
- a `notices` value that is not an array, or a notice with a malformed field
- a `kind` that is not a diagram format or a relative container member name (no leading `/`, `\` or `~`, no `\`, drive prefix, `..` segment or control character, at most 256 characters)
- an unchecked entry whose `data.rules` holds anything but rule ids (`core:<category>.<rule>`, `<pack>:<category>.<rule>` or the unqualified `<category>.<rule>`) An unchecked entry with no `data.rules` names no rules.

`score` and `gate` map the `core:` prefix away from finding and label rule ids. A document whose findings spell one rule both ways, `core:x` and `x`, makes `score`, `baseline` and `gate` exit 2, because the stored rows cannot tell a repeat from an alias. A label set that gives one item conflicting verdicts under `core:x` and `x` makes them exit 2.

The manifest digest does not cover these fields, so a schema 2 file passes the same corpus check as a schema 1 file.

`evals/eval.toml` sets the `diagram` category to `warning`, the level the eval baselines were recorded at. It also turns on `ste-words.word-outside-controlled-vocabulary` with the smoke-test blocklist `evals/eval-blocklist.toml` (see Seeded variants). Pass it to the 3.x engine:

```sh
python -m evals run --engine ./target/release/slopvac --config evals/eval.toml --out rust.json
```

The Python reference is retired, and `evals run --engine python` exits 2 before any engine run. Its results are the recorded baselines under `evals/baselines/`; the 2.x oracle commit `f95e45165649e29dd876e60520425b60b53c73b4` runs it (tag alias `slopvac-2x-oracle-final`).

### Results

A results file holds the engine name, command and version, the manifest hash, and the findings per document (rule, line, severity). The offline tier needs only that file and the manifest, so CI can re-score stored outputs without a Vale install or an engine build.

### Scorecard

`score` reports, for each rule and for a split (`all`, `tuning` or `holdout`):

- `recall`: seeded defects and adjudicated true positives. Seeded defects, and the controls below, count where the rule fires within one line. An adjudicated positive joins by item occurrence. The finding has the item's id, or the same document, rule, line and text with an equal column. For an item without a column, it is the only finding with that document, rule, line and text. One finding never stands for two items, and an ambiguous match counts as a miss. `seeded_recall` and `adjudicated_recall` show the two parts. An adjudicated positive that the engine does not report counts as a miss. Pass `--labels evals/labels/labels.jsonl` to include them.
- `precision`: adjudicated findings labelled true over all labelled findings, with `--labels`.
- `control_fpr`: clean-control sentences where the rule fires within one line.
- `human_per_100_words`: findings on pre-2022 human text, a floor on false positives.
- `llm_per_100_words`: findings on `stated-llm` and `model-twin` text, the rate at which the rule fires on LLM writing. `llm_findings` is the count. A twin counts once it has been generated and run.

Pooled recall, seeded recall, adjudicated recall, control false-positive rate and labelled precision carry a Wilson interval and a bootstrap interval. The bootstrap interval is present when `--resamples` is above 0 and null otherwise. `human_per_100_words` and `llm_per_100_words` are plain ratios with no interval. Seeded recall, control false-positive rate and labelled precision resample root parents. Findings in one document, and in the variants derived from it, are correlated, so the root parent is the unit of resampling.

`score` and `ab` refuse results recorded against a different manifest (exit 2), and `ab` refuses arms that cover different documents.

### Splits

A document lands in `holdout` or `tuning` by a hash of its root parent, about 20% holdout. Seeded documents, controls, rewrite pairs and twins follow their parent, so no held-out text reaches rule tuning.

### A/B

`ab` resamples root parents once and scores both arms on each draw. The interval is for B minus A. It lists a rule as a regression when the interval for recall falls below zero, or the interval for control false positives or human findings rises above zero.

## Labels

Precision needs a trustworthy answer to "was this finding right?". The labelling workflow produces those answers without trusting one model.

```sh
python -m evals label sample results.json                 # pick findings, balanced across documents
python -m evals label sample results.json --origins human,stated-llm,model-twin
python -m evals label judge --family anthropic --model <name> --provider-cmd '<cmd>' --max-invocations <N>
python -m evals label judge --family openai --model <name> --provider-cmd '<cmd>' --max-invocations <N>
python -m evals label merge --spot-pending-ok            # labels, disputes, stats; plain merge exits 2 while spot checks are pending
python -m evals label judge --family xai --model <name> --provider-cmd '<cmd>' --max-invocations <N> \
  --items evals/labels/disputes.jsonl                     # the tie-break judge, on the disputes only
python -m evals label merge --tiebreak xai --spot-pending-ok
python -m evals label worksheet --tiebreak xai --out review.csv  # pass the merge options again
python -m evals label import-worksheet review.csv --reviewer <you>
python -m evals label resolve <item> tp --reviewer <you> --reason '<why>'
python -m evals label merge --tiebreak xai --spot-pending-ok   # fold the human verdicts in before scoring
python -m evals score results.json --labels evals/labels/labels.jsonl
```

`label judge` also takes these options:

- `--timeout` is the number of seconds one provider call may run. It must be finite and above zero, and the default is 900, the harness limit that `evals.procs.OUTER_TIMEOUT` sets. The default leaves room for the model adapter's credential refresh, which can wait up to 330 s. A call past it is killed with everything it started, and counts as a failed call.
- `--workers` is the number of provider calls that run at once, from 1 to 32. The default is 1. One thread writes the judgments file, and the ceiling in `--max-invocations` still holds. After a hard error no new call starts, and the calls already running finish and are recorded.

A provider call that exits non-zero or times out is written as a row with `"status": "failed"` and `"error"` set to `timeout`, `provider-exit` or `credential`. The row has no verdict and no message text. A pair gets 3 calls in all, counted across runs from its failed rows. After the third failure the pair is skipped: `judge` lists it on stderr and exits 0, and `merge` and `worksheet` see the pair as missing. A `credential` failure is a provider command that exits 77 (`evals.procs.CREDENTIAL_EXIT`); `evals.opencode_model` does so when it cannot resolve credentials or they stay short-lived after its wait. It is recorded and stops the run with exit 2, and no worker reserves a call after it. Each failed call is written before the pair is retried, and Ctrl-C kills the running provider groups and stops all retries, so a resumed run repeats no charged call. Any other error stops the run with exit 2 too. Each call, including a failed one, is charged to the ledger first.

`label judge` needs `os.waitid`, like model runs (see the Python 3.13 note on macOS below). Without it the command exits 2 before it opens the ledger or starts a provider call. After a provider exit, `judge` prints the first 300 characters of the redacted provider stderr to its own stderr. Those characters stay out of the JSONL.

`label sample` reads `human` and `stated-llm` text by default. `--origins` takes a comma-separated list of `human`, `stated-llm` and `model-twin`. An item id is the first 12 hex digits of a SHA-256 over a JSON array of the document, the unqualified rule, the line and the matched text. A finding therefore keeps its id when other findings appear on its line. Only a repeat of the same text on the same line adds the finding's `column`. Rank is never part of an id, so removing or reordering sibling findings changes no id.

The runner keeps `column` (and `end_column` when the engine reports one) in each stored finding, and `label sample` copies `column` into the item. A repeat in a report without a column has no id: `label sample` exits 2 and names it. A judge prompt for an item with a `column` names the occurrence by line and column. Sampling skips ids already in `items.jsonl`, so a later round with more origins adds only new findings and never renames a labelled one.

`score --labels` joins labels to findings by item occurrence (the id, or the same document, rule, line, text and column; `label sample` skips findings by the same rule), so two findings on one line keep their own verdicts. `label sample`, `label judge` and `label merge` exit 2, naming the ids, when `items.jsonl` holds a duplicate id; nothing is written. `label sample` also exits 2, naming the ids and writing nothing, when the new batch repeats an id or reuses one in `items.jsonl`.

`evals/labels/id-map.jsonl` records the one-time move from the old ids, which hashed only document, rule and line. It is evals data, not a product schema. Each row is `{"old": <old id>, "new": [<new ids>], "status": "remapped" | "ambiguous"}`, one row per old id, grouped by status (all `remapped` rows, then the `ambiguous` ones) and sorted by old id within each group.

A `remapped` row (2517) has one new id: the stored labels, revisions, disputes and judgments were rewritten to it without a new judgment. An `ambiguous` row (20 old ids) had two or more findings share one id, so the old verdicts cannot be assigned. Sixteen of them list the new ids of findings with different text (39 items). Four (9 items) hold the same text more than once on a line, and the legacy items carry no column, so their `new` list is empty. `id-map.jsonl` is static: the four old ids are in the map with empty `new` lists, so the map records none of their nine items. `label resample` on a report that has columns selects exactly those findings and records the mapping, and their archived labels stay in `archive/`. `python -m evals label resample results.json` re-samples exactly those findings.

For each of the four old ids it takes the repeats of one text on the archived document, rule and line, whatever their origin and without the per-rule quota. It appends them to `items.jsonl` as new items with a `column`. It records each old id with its new ids in `resampled.jsonl`, rows `{"old": <old id>, "new": [<new ids>]}` sorted by old id. It exits 2 and writes nothing when the report lacks the document, a repeat has no column, or the report holds another number of repeats than the archive holds items. A rerun adds nothing. `--dry-run` prints the new item count and stops before any write. Judge the new items as usual; the archived labels are not reused.

`resampled.jsonl` is evals data, kept in Python with the rest of this tool. It does not use the Rust message registry or a TypeSpec schema, which cover product output only. It has one line per old id, `{"old": <old id>, "new": [<new ids>]}`, and is append only: a rerun validates the recorded lines, writes nothing when they match, and exits 2 rather than remap a recorded old id.

It also exits 2 and writes nothing when a recorded row is not an object with a string `old` and a list of string ids `new`, even under `--dry-run`. `label resample` also exits 2 and writes nothing when `--dir` lacks `id-map.jsonl` or `archive/labels.jsonl`, when an unresolved old id has no archived label, or when two repeats share one column.

It writes `items.jsonl` and `resampled.jsonl` to temporary files and renames both only when both are complete. Each temporary file and each backup has a unique name that the command creates exclusively beside its target. The command deletes only the files it created, so an existing `items.jsonl.bak` or `.tmp` file stays.

If the second rename fails, it restores the first file from a backup, so a failure leaves both files as they were. A finding already stored in `items.jsonl` under another id (the same document, rule, line, text and column) keeps its item and is not added again. The comparison with `resampled.jsonl` ignores row order and the order of new ids.

`revisions.jsonl` is evals data in the same way, with no TypeSpec schema or message registry, which cover product output only. Each line has `item`, `from`, `to`, `source` and `date`; a human label also has `reviewer` and `reason`. A label that a merge drops adds a removal row, `{"item", "from": <old label>, "to": null, "source": "removed", "from_source": <earlier source or null>, "date"}`. The removal row is the only row with `to` null and `from_source`.

The old labels, revisions and disputes of the ambiguous ids (48 labels, 48 revisions and 4 disputes) are kept unchanged, under their old ids, in `evals/labels/archive/{labels,revisions,disputes}.jsonl`. Scoring, `merge` and `score --labels` never read the archive. The raw judgments of those ids (196 rows) stay in `judgments/<family>.jsonl` under the old ids; `merge` ignores them because no item has that id.

`label worksheet` writes both review queues to one CSV, without needing a clean `label merge`. Disputes come first, then rows sort by rule and document, and items with a human verdict are left out.

Fill the `verdict` column with `tp` or `fp` and give a `reason`. `label import-worksheet` records the filled rows in `human.jsonl` and skips blank verdicts. On a bad row it writes nothing and exits 2 with the row number. Importing a file again adds no duplicates. Cells that start with `=`, `+`, `-`, `@`, a tab or a carriage return get a leading quote so a spreadsheet does not run them as formulas. The import removes that quote.

`label worksheet` takes the merge options `--tiebreak`, `--primary`, `--spot-cap` and `--rules-dir`. Pass the values you gave `label merge`, so both draw the same queues. With `--tiebreak`, the worksheet holds no disputes.

Files live in `evals/labels/`:

| File | Content |
| --- | --- |
| `items.jsonl` | Sampled findings, frozen once chosen. |
| `id-map.jsonl` | Every old item id with its new ids and a `remapped` or `ambiguous` status. |
| `resampled.jsonl` | The new ids that `label resample` gave each old id the migration could not map. |
| `archive/` | Pre-migration labels, revisions and disputes of the ambiguous old ids, unchanged and unscored. |
| `judgments/<family>.jsonl` | One verdict per item and option order. |
| `human.jsonl` | Human verdicts with reviewer, reason and date. Append only; the last row wins. |
| `labels.jsonl` | The current label per item and its source: `judges`, `tiebreak` or `human`. |
| `disputes.jsonl` | Items the primary families did not settle and no human resolved. With `--tiebreak`, each row also holds the tie-break verdict. |
| `spot-check.json` | Automatic and tie-break labels that a human should re-check: at most `--spot-cap`, 120 by default. |
| `revisions.jsonl` | Every label change: previous label, new label, source, reviewer and reason. A label that disappears gets the source `removed`, with its earlier source in `from_source`. |
| `stats.json` | Agreement (Cohen's kappa), unstable judgments, positives per rule, uncertain items per rule, spot-check size and pending count, and the judged families that merge ignored. |

How a label forms:

1. Sampling skips seeded documents, whose inserted sentences are positive by construction. It takes up to 40 findings per rule, one document at a time, so no document dominates.
2. Each judge sees every item twice, with the "rule is right" and "rule is wrong" options in swapped positions. A family whose two answers differ, or are both "unsure", is `unstable`.
3. The item gets an automatic label only when both primary families are stable and agree. Everything else lands in `disputes.jsonl`. Agreement, kappa and the unstable count use only the verdicts of the primary families.
4. With `--tiebreak <family>`, a dispute with a stable tie-break verdict gets that label, with the source `tiebreak`. A dispute without one stays uncertain. It is neither a label nor a dispute for a human, and `stats.json` counts it per rule. The primary families are `anthropic` and `openai`, with or without `--tiebreak`, and `--primary A,B` names two others. `merge` exits 2 and writes nothing when the tie-break family is a primary family or `--primary` names other than two families. Judgments from a family that is neither a primary nor the `--tiebreak` family are ignored, in `merge` and `worksheet` alike, and `stats.json` names that family under `ignored_families`. So a new tie-break family replaces the earlier one entirely: none of the earlier judge's verdicts labels an item. A merge without `--tiebreak` ignores every tie-break judgment and sends the disputes back to a human.
5. A human verdict always wins, over automatic and tie-break labels alike. Spot-check the drawn labels, and without a tie-break, resolve every dispute.

A judge command reads the prompt on stdin and writes the answer on stdout. Ask the lead before you run a paid provider.

Judge provenance:

- **Exact model id.** Pass `--model` exactly as the harness reports it, for example `amazon-bedrock/global.anthropic.claude-sonnet-5-5`. Each judgment records that string, and each automatic label in `labels.jsonl` carries a `models` object that maps family to id. No step shortens it.
- **Dry count.** `label sample --dry-run` prints the new item count per rule and the total, stops before any write, and calls no model.
- **Family check.** The two-family rule only holds if each family is real. `--family` is a claim, and the model id is the evidence. `judge` and `merge` read the vendor out of the model id (for example `claude`, `gpt`, `gemini`, `llama`). They exit 2 when the id names a different vendor, more than one vendor, or none that the table knows. `merge` repeats the check on the recorded rows, so an edited judgment file cannot slip through.
- **Resume keys.** A judgment counts as done only for the same item, option order, model and prompt version. A run with another model or prompt version asks every question again and appends to the same file.
- **Old checkpoints.** Rows without a model or prompt version, or with another prompt version, are unusable. `merge` ignores them and prints how many. Nothing migrates them, because their model is unknown. Run `judge` again. When a family holds rows from more than one model, `merge` uses only the model of the newest row, and failed rows count when it picks that model. A replacement model that has only failed calls therefore leaves the family with no verdicts.
- **Spot-check.** `merge` draws the spot check from the automatic and tie-break labels, at most `--spot-cap` items (default 120). It orders the rules by how close their precision in those labels is to the floor of the rule's shipped severity, then takes items round-robin across the rules in that order. The floors are 0.90 for `error`, 0.80 for `warning` and 0.65 for `suggestion`. `PRECISION_FLOORS` in `evals/labelling.py` holds them. The severity comes from the rule packs built into the binary: the core categories, the diagram pack and the terms pack. The rule YAML under `--rules-dir` adds rules that only the Python engine ships. A `core:` rule id counts as its unqualified id. A rule with no known severity goes last. The order within a rule is a seeded hash of the item id. Human verdicts play no part in the draw, so it does not change when a human resolves an item.
- **Pending spot checks.** `merge` writes `spot-check.json` first. It also writes `disputes.jsonl`, which the tie-break judge reads. If any listed item has no human verdict, it exits 2 and writes no labels, stats or revisions. Record each with `label resolve`, then merge again. `--spot-pending-ok` writes everything anyway, and `stats.json` records `spot_pending`, the count still waiting, so a final check can refuse them. A label set made only of human verdicts, such as the hand-judged sets under `evals/labels/rule-accuracy/`, has no automatic labels and needs no spot-check. `score` and `gate` never check it.

A rule needs 20 adjudicated true positives before the precision gate trusts it. The gate counts the adjudicated labels passed with `--labels`, not the positives the engine detects. It lists the precision of a rule below that count as uncertain and never fails it. It reports a rule with findings on LLM text and too few labels as inadequate coverage. With no labels the gate reports "precision not measured" and does not pass when the baseline holds precision. `stats.json` lists the count per rule.

## Ratchet

The ratchet stops a rule change from making a rule worse. `evals/baselines/python.json` holds the counts per rule and split: recall, precision, false positives on clean controls, and findings on human text. The baseline records no local paths. The committed baseline comes from the last 2.x release, `slopvac==2.18.1` with `docutils==0.21.2`, so rst is linted. The file lists the 1,411 document ids it scored in `documents`. It is recorded data: no task in this tree rewrites it, because this tree cannot run the 2.x engine. To record it again after a corpus change, check out the 2.x oracle commit `f95e45165649e29dd876e60520425b60b53c73b4` in a worktree (the `slopvac-2x-oracle-final` tag is an alias for it, created when the 2.x package was retired). There, run `uv run --no-project --with slopvac==2.18.1 --with docutils==0.21.2 --with pyyaml python -m evals run --engine python --skip-format json --skip-format ini --skip-format drawio --cache <cache> --out results.json`, then `python -m evals baseline results.json --out evals/baselines/python.json`. The cache was complete, so the run does not use `--available`. Copy only the baseline back.

```sh
task eval-ratchet            # build this checkout's slopvac, compare with the 2.x baseline, report only
task eval-ratchet ENGINE=target/release/slopvac    # use another binary of this checkout's version
task -x eval-ratchet MODE=enforce    # exit 1 on a regression (plain `task` reports 201)
```

A rule regresses when its current estimate is worse than the baseline estimate by more than noise:

- For recall and precision, the upper end of the current interval is below the baseline rate.
- For the control false-positive rate, the lower end is above it.
- For findings on human text, the current count exceeds the baseline count, scaled by word count, by more than two Poisson standard deviations plus one.

The interval is the wider of the Wilson interval and the root-parent bootstrap interval. A rate on fewer than 10 cases is listed and never gated. A rule that disappears from the scorecard is a regression.

Tuning and holdout are compared separately against their own baselines. Tune rules against `tuning`. Use `holdout` to check that a gain generalises.

The 2.x ratchet runs by hand only: no CI job scores it. Run it locally with `task eval-ratchet`, which builds `target/debug/slopvac` (or takes `ENGINE=<path>`), refuses a binary whose `--version` is not this checkout's, builds the derived cache and then runs the commands below, or by hand:

```sh
uv run python -m evals.build_derived --materialise --cache evals/.cache
uv run python -m evals run --engine slopvac --available --cache evals/.cache --out evals/.cache/results/latest.json
uv run python -m evals gate evals/.cache/results/latest.json --baseline evals/baselines/python.json --mode report   # or --mode enforce to fail
```

Report mode is the default and prints the table. `task -x eval-ratchet MODE=enforce` (exit 1; plain `task` reports 201) or `--mode enforce` fails the run on a regression. The repository variable `SLOPVAC_EVALS_GATE` no longer has an effect in CI. Rule accuracy in CI is guarded by the Rust ratchet below: `crates/slopvac-engine/tests/it/accuracy.rs` against `evals/baselines/rust.json`, run by `task accuracy-baseline` to record it and `cargo nextest run -p slopvac-engine --test it -E 'test(/^accuracy::/)'` to check it. The `ci-pr` and `ci` nextest profiles (`.config/nextest.toml`) exclude `accuracy::no_rule_regressed_against_the_baseline`, so the Rust test shards do not run it. A separate required job runs it: `accuracy` in `test.yml` (steps in `accuracy.yml`), on a pull request or merge group that changes a path in the `accuracy` class of `.github/ci-paths.yml`. `accuracy.yml` also runs on every push to `main`. A manual dispatch of `test.yml`, the nightly run and every release candidate run it too, in the heavy tier or in `accuracy.yml`. The run is deterministic for a given engine and corpus, and a baseline from another manifest is rejected with exit 2. After a corpus or label change, rebuild the baseline in the same pull request and say why.

### Rust ratchet

The release gate runs a second ratchet in Rust, with no uv or Vale: `crates/slopvac-engine/tests/it/accuracy.rs`, the `accuracy::` tests. It lints the committed corpus, `defect-bank.json` and `labels/rule-accuracy` in process with the core rules and compares per-rule counts with `evals/baselines/rust.json`. The file records the commit and the SHA-256 of `manifest.json` it came from.

It reads the corpus's `.rst` entries through docutils, as `lint` does, so it needs a Python interpreter with the docutils that `crates/slopvac-engine/tests/fixtures/rst/requirements-docutils.pip` pins. Name that interpreter in `SLOPVAC_RST_CONVERTER`, by an absolute path outside the checkout. The harness does not search `PATH` for one. Without it, both the check and `task accuracy-baseline` fail with `rst-converter-missing` and name the document. CI installs it with `.github/actions/pinned-docutils`. To set it up locally:

```sh
python3 -m venv "$HOME/.cache/slopvac-rst"
"$HOME/.cache/slopvac-rst/bin/python" -m pip install --require-hashes \
  -r crates/slopvac-engine/tests/fixtures/rst/requirements-docutils.pip
export SLOPVAC_RST_CONVERTER="$HOME/.cache/slopvac-rst/bin/python"
```

It applies the rules above with these differences:

- The noise bound is the Wilson interval alone. The Rust workspace has no random-number crate, so it has no bootstrap.
- It has one split. Defect-bank entries are single texts, and the seeded documents are not committed.
- Recall counts each `bad` text in the bank and each adjudicated true positive. A rule must fire anywhere in a bank text, or within one line of a label.
- A false positive is a rule that fires on a `good` text.
- A rule the baseline lacks, or holds without a false-positive rate, is held to zero false positives on its clean controls, as `gate.py` does. That fallback does not count toward the check that at least one stored rate with 10 or more cases was gated.
- It reads only files that git tracks in `corpus`, `labels/rule-accuracy` and the core rule directory, so a stray file cannot change a count.
- Precision is gated for a rule with at least 20 adjudicated true positives, which is one rule.
- A corpus document runs as `lint` runs a file under the core defaults. Its upstream `source.path` is its path for genre detection, its own `slopvac:` front matter or inline directive declares its genre, and the levels of the genre apply. The file kind of that path picks the parser, as `lint` picks it: `.rst` through docutils, source files as comments, `.mdx` as MDX and `.html` as HTML. Three limits remain. Pathless entries and files with no `lint` kind are parsed as Markdown. Front-matter names are not checked against the catalogue. Project `[[genres]]` assignments and rule overrides do not apply.
- A defect-bank snippet runs at one fixed genre, `reference`: it has no genre of its own, and a detected genre would silence the rule it tests. Those fixed settings do not give every rule a gated recall sample.

```sh
cargo nextest run -p slopvac-engine --test it -E 'test(/^accuracy::/)'   # check against the baseline
task accuracy-baseline                                # record it again, from a clean checkout
```

## Rule baseline

`scripts/evals/rule_baseline.py` records how often each rule of one installed `slopvac` fires. It lints the committed `human` and `stated-llm` documents, and the repo docs at one revision under that revision's `slopvac.toml`. It also turns on the Simplified Technical English rules in its `OPT_IN_RULES`, which are off by default. For each rule and side it writes the findings, the findings per 1,000 words, the documents hit and a fixed-seed sample of findings to label: up to 20 by default, or the count that `--sample` gives, from 1 to 1,000. It also writes the rule list of the installed binary. Set `SLOPVAC_RST_CONVERTER` as in the Rust ratchet.

```sh
uv run python scripts/evals/rule_baseline.py record --slopvac <venv>/bin/slopvac --docs-ref <commit> --out before
# install the other version, then
uv run python scripts/evals/rule_baseline.py record --slopvac <venv>/bin/slopvac --docs-ref <commit> --out after
uv run python scripts/evals/rule_baseline.py compare before/baseline.json after/baseline.json --out delta
```

`--slopvac` names the installed binary itself, not a version manager's shim. With mise, pass the path that `mise which slopvac` prints. `--out` names a directory that is new or empty, and a run publishes both of its files there or neither.

Give both `record` runs the same checkout and the same `--docs-ref`. `compare.md` opens with a warning when the documents of a side differ.

`record` exits 2 and writes nothing when a run is not complete. Each lint report and the rule list must match the schemas in `schemas/v3` of the checkout, and the repo lint must report each Markdown target that the config does not exclude. The one permitted gap is the comment rules that cannot run on the code-comments documents. An older release that leaves any other document partly unchecked gets no record.

Two runs report the same finding when its file, source line text, column and match agree, so a line inserted above a finding does not make it new or lost. A document-wide finding, on line 1 with no match, has no source line, so its file, column and empty match identify it. `compare` counts the new and lost findings and the severity changes over all findings, shows up to the `--sample` count of examples of each (20 by default), and lists the rules that the second version added or removed.

## Release-validation check

`evals check` applies the thresholds of the release-validation design (`docs/design/0003-release-validation.md`, part 1) to one run. The numbers live in `evals/thresholds.json`, with a `schema_version`. A test pins each number to the design table.

```sh
python -m evals claims --engine <venv>/bin/slopvac --out claims.json
python -m evals check results.json --labels evals/labels/labels.jsonl --claims claims.json \
    --baseline evals/baselines/python.json --previous previous-results.json [--final]
```

`claims` runs `slopvac claims` on each rewrite pair. It is offline and calls no model. It also records the engine's name, command and version and the rule list of `slopvac rules --format json`. The check lists an edit when `claims` reports a changed claim whose original sentence is the planted one, or a dropped sentence with that text.

The check reads stored results, not a scorecard, because coverage needs the unchecked entries, skipped documents, root notices and batch exit statuses. All four of `--labels`, `--claims`, `--baseline` and `--previous` are required. The claims file must carry the same engine name, command, version and binary SHA-256 as the results, and a missing digest exits 2.

The check validates each file before it scores: batches, label rows (`tp` or `fp`), the baseline splits and every claims report (path and field in the message). Rule metadata needs a valid `ai_signal`, no duplicate ids, and a severity for every rule found in any stored finding. The rule list in the claims file gives each rule's shipped severity and `ai_signal`, and a finding rule with no severity there ends the check with exit 2.

The 2.x ratchet (`gate.compare`) runs on the documents that the baseline and the run both scored. `evals baseline` stores the scored ids in `documents`, a baseline without them exits 2, and the labels are filtered the same way. The report lists the formats the baseline did not score (JSON, INI and draw.io, `runner.PYTHON_UNSUPPORTED`) and any document missing from its cache under "not ratcheted against 2.x", with their document counts. Every other rule still applies to them on the candidate. The baseline's extractor stamp is compared on that population. The check exits:

- 2 when an input is missing or malformed or the run is incomplete. Coverage runs first, and an incomplete run gets no threshold verdict. The same exit covers missing or empty labels, and `--final` while a spot-check item has no valid human verdict, or while `labels.jsonl` does not carry its latest one, which asks for `label merge` (`spot-check.json` and `human.jsonl` sit beside the labels file; a row needs a `tp` or `fp` label and a reviewer).
- 1 when any rule fails.
- 0 when every gated rule passes.

Before it compares, the check validates the results, baseline and label inputs against the schema files in `evals/schemas/` (`results`, `baseline` and `labels`). An artifact that breaks its schema exits 2 with an `EvidenceError` that names the file, the field and the schema. A baseline count with `hits` above `n` exits 2 in the same way. A results file that is not a JSON object at all is not covered yet. These schemas are internal to the harness and are not part of the published contract.

The allow-list in `thresholds.json` is the one place that excuses an unchecked entry, and the check has no option to replace it. It permits `comment-rules-not-run` for the `code-comments` documents, with the 14 rule ids that a run of the `3.0.0-rc.6` engine reported, and nothing else: no skip reason and no root notice. A rate on fewer than 10 cases is listed as uncertain and never fails. Twin detection counts measured pairs, so ten pairs with no findings are a measured zero delta and fail. The report gives the paired delta and its parent-bootstrap interval for `strong`, `weak` and `none` rules, and gates only the first two.

The report has one row per rule and check, with pass, fail or uncertain and the reason. The twin deltas come from `evals/pairs.py`, a 1,000-resample bootstrap over root parents. Weights for the severity-weighted density are 1.0, 0.5 and 0.1 for `error`, `warning` and `suggestion`, as in the engine's score.

## LLM-written diagram set

`corpus/diagrams` holds human diagrams, so it only bounds false positives of the diagram rules. `diagrams-llm/` holds 53 diagrams that an LLM wrote, with the prose around them, for recall and precision. It has 28 Mermaid and 14 PlantUML diagrams in Markdown, and 11 draw.io files.

| File | Content |
| --- | --- |
| `diagrams-llm/manifest.json` | Provenance (author model, date, instruction, limits), the sha256 of each sample and its format. |
| `diagrams-llm/labels.json` | The hand labels. A label names a rule and text that the finding should contain. A sample with no label is a clean negative. |
| `diagrams-llm/samples/*.corpus` | The samples. The suffix keeps prose gates off them, and the runner stages them as `.md` or `.drawio`. |

The author model wrote the samples in one session and labelled each one from the rule definitions in `crates/slopvac-diagrams/plugin/diagram.json`, never from rule output. No model API was called. The author knew the thresholds, so recall is probably higher than on unprompted model output. The negatives are clean diagrams, boundary cases such as six words against seven, and prose that names every label but adds limits and reasons. draw.io files have no prose, so the two prose rules have no draw.io positives.

```sh
task eval-diagrams                    # build the diagram_eval example of slopvac-engine, run it, score it
task eval-diagrams -- --details          # list each miss and false positive
task eval-diagrams -- --findings f.json  # score stored engine output without an engine
```

The runner reads the findings of `crates/slopvac-engine/examples/diagram_eval.rs`, which lints each file with the diagram pack. It reports recall (labels found over labels) and precision (correct findings over findings) per rule, each with a Wilson interval. Within one sample and rule, labels and findings pair one to one (a maximum matching), so one finding never credits two labels and repeated findings for one label count as false positives. `tests/fixtures/diagram_eval_output.json` records the adapter output for one sample per format; set `SLOPVAC_EVALS_LIVE_ENGINE=1` to check it against a live build.

### Results

Measured on 2026-11-16 after the engine counted every `<br>` form as a line break. Measured again on 2026-12-11 after `diagram.prose-restates-labels` became a suggestion with an overlap message (bead `slopvac-8l4.10.25`), with the same numbers. The eval counts findings, and neither the severity nor the message changes which findings fire.

| Rule | Labels | Recall | Findings | Precision |
| --- | --- | --- | --- | --- |
| `diagram.label-run-on` | 10 | 1.00 (0.72-1.00) | 10 | 1.00 (0.72-1.00) |
| `diagram.label-title-plus-gloss` | 14 | 0.71 (0.45-0.88) | 10 | 1.00 (0.72-1.00) |
| `diagram.note-long` | 5 | 1.00 (0.57-1.00) | 5 | 1.00 (0.57-1.00) |
| `diagram.meta-reference` | 6 | 1.00 (0.61-1.00) | 6 | 1.00 (0.61-1.00) |
| `diagram.prose-restates-labels` | 4 | 1.00 (0.51-1.00) | 6 | 0.67 (0.30-0.90) |

The misses and false positives show the following:

- Title-cased glosses after a line break cost gloss recall. The exemption for a list of names, such as `Istio Sidecar<br/>Envoy Pilot Proxy`, also skips `Ingest Service<br/>Validates Incoming Events`. Four labels are missed for this reason (two in a Mermaid sample, one each in a PlantUML and a draw.io sample), and without them recall is 10 of 10. The exemption still keeps the list of names quiet in two negative samples. A title-cased gloss after a colon is found.
- `diagram.prose-restates-labels` fires on both hard negatives, where the prose names every label but adds a limit, a reason and a failure mode. It checks token overlap only, so it cannot tell a walk-through from prose that adds information. The rule is therefore a suggestion, and its message asks the writer to check that the text adds what the diagram cannot show. The engine tests in `crates/slopvac-engine/tests/it/skip_diagrams.rs` lint both hard negatives and expect that suggestion.

Each count is small, so every interval is wide. Treat the table as a sanity check on the severities, not a ranking.

## Model evals

These evals compare models on the three review types: `mechanical`, `update` and `rewrite`. Their results feed the dated recommendation table in prime and the docs. Until a better oracle exists, a mechanical or update review counts as finding the damage when its quote lies inside the damaged sentence. A review that quotes the whole damaged sentence but describes only the stated change still passes.

Model runs need Python 3.13 or later on macOS. The harness waits for a model command without reaping it, so it can still kill the command's process group safely, and macOS lacks `os.waitid` before 3.13. On an older Python the run stops with a message before it reserves or spawns anything.

```sh
python -m evals models plan --models models.json            # count the calls and input size
python -m evals models run --models models.json --confirm-calls <N> --max-invocations <M>
python -m evals models summarize evals/results/models/<date>.json [<more>.json ...]
python -m evals models cost evals/results/models/<date>.json --prices evals/prices.json
python -m evals models recommend evals/results/models/<date>.json [<more>.json ...] --out crates/slopvac-agents/data/model-evals.json
python -m evals models rescore evals/results/models/<date>.json --out <new results>.json [--tasks <tasks>.json]
```

`models run` scores each answer with the 3.x Rust engine, which reads the answer from stdin and never writes it to a file. Build it once with `cargo build --release -p slopvac`. With no `--engine`, the run uses `target/release/slopvac` in this checkout and stops before any model call if that file is missing. Pass `--engine <command>` to use another build, for example `--engine ./target/release/slopvac`.

The harness resolves the command to an absolute path once and accepts it only when `--version` prints a first line that starts with `slopvac 3.`. The Python reference (`python`), an older release and any other command are refused, because they can stage the answer in a file.

The scorer version (`15.24`) names this engine and the fact oracle below. Two 3.x builds can fire different findings, so the run also records an engine fingerprint: the first `--version` line and the sha256 of the resolved binary. Before the first model call, the journal gets a `kind: "scorer"` line with the scorer version and the fingerprint, and the results file carries the fingerprint as `engine`. A resume refuses a journal of another scorer version or fingerprint, and a nonempty journal without that line, before any call. `summarize` refuses results files of different fingerprints. In each case, start with a fresh `--out` path.

`models recommend` writes the file that `slopvac-agents` embeds. It takes one or more results files. Files of one task set are joined as `summarize` joins them, and each review type takes its rows from the newest reviewer runs of that type. Only reviewer jobs (task, model, repeat) count, so a file of author runs alone changes no type. The files of one task set are read newest first, and each job is taken only from the newest file that ran it. A file that a newer one partly reran still gives its other jobs, and none of its jobs return from an older file. Two files of one date that ran the same job are refused. The file records each type's own `dates`, and `rescored` (from `--rescored DATE`) when every file behind the type was rescored. `--separated TYPE:HIGHER>LOWER` (repeatable) records a reviewer pair whose gap a paired resample put outside noise; the generator checks it against the rows, and the page and prime name only those gaps as evidence. The header date is the newest of all. Without `--publish` the file has status `pending-reevaluation` and no rows, so a results file whose scorer is under review publishes no ranking. With `--publish` it writes the reviewer rows with status `published` (schema version 3). A row's success rate, tasks and runs are matched: per review type, they count only the candidates that every reviewer of that type reviewed, with repeats of a task averaged first. A candidate that only some reviewers saw, such as a rewrite only other families may review, counts for none of them. An easy candidate of one reviewer's own pool therefore cannot lift that reviewer above another. When the reviewers of a type share no candidate, each of its rows has `comparable: false` and a null `success_rate`, and `slopvac-agents` ranks none of them. Regenerate `docs/model-recommendations.md` afterwards with `SLOPVAC_BLESS=1 cargo nextest run -p slopvac-agents --test models`. A test in `tests/test_evals_models.py` fails when the embedded file differs from the generator output.

To add one model to an earlier run, append it to `models.json` and pass `--only-model <name>` and `--candidates-from <earlier journal>` to `plan` and `run`, with a fresh `--out`. The run makes only the calls that model adds: its answers, the other models' reviews of its rewrites, and its reviews of their rewrites. Earlier results keep only output hashes, so the other models' rewrites come from the earlier run's journal. The journal keeps the reviewed pool the same one the earlier reviewers saw. The harness only reads that journal, and a missing candidate stops the run before any call.

The earlier journal must carry the same scorer version and engine fingerprint as this run, so build the same engine binary first. A journal of another scorer version or fingerprint, or one without a `kind: "scorer"` line, stops the run before any call, because its results could not be summarized with the new ones. `summarize` takes more than one results file of one task set, such as the earlier run and the new one, and ranks all models together.

It refuses files with a different task-set hash, prompt version or repeat count, and files that share a run, or that carry different scorer versions (a file without a `scorer_version` counts as legacy). The run also refuses a frozen journal that is the output, journal, ledger or lock, and a model the frozen journal already ran.

To run only some tasks, pass `--task TYPE:ROLE` to `plan` and `run`, once per pair, for example `--task mechanical:reviewer --task update:reviewer`. The type is `mechanical`, `update` or `rewrite` and the role is `author` or `reviewer`. Any other value stops the command before any call. `rewrite:reviewer` selects the planted rewrite reviews, and a selected rewrite author task still brings its authored reviews. `plan` and the results file name the pairs as `task_filter`. The task-set hash covers only the selected tasks, so `summarize` does not join such a file with a full run. `run` with `--task` needs `--out` and exits 2 without it, so a filtered run never reuses a full run's dated output. The journal records the selected pairs, and a resume into an output of another task set, a full run's included, exits 2 before any call.

`models.json` names each model with a `family`, a `tier` and a `command` that reads the prompt on stdin and writes the answer on stdout. The committed `evals/models.json` calls Bedrock models through `python -m evals.opencode_model`, which runs `opencode run` with a bare agent (no tools, one-line prompt) in an empty directory. The adapter resolves the AWS profile with `aws configure export-credentials` (set `AWS_PROFILE` and `AWS_REGION`, or pass `--aws-profile` and `--aws-region`; with neither a profile nor a region the adapter refuses before it starts OpenCode), then starts OpenCode with an empty `HOME`, its own XDG directories and an allow-listed environment.

The adapter re-exports credentials on every attempt. If they have under 10 minutes left, it waits up to 330 seconds for the CLI to hand out fresh ones, inside the same attempt, and then gives up. Your OpenCode config, plugins, rules and auth never load, and OpenCode finds no AWS profile files. On a timeout the harness kills the whole process group, including OpenCode and its children.

Nothing in the harness calls a provider itself. `plan` prints the number of calls and a rough input size. `run` refuses to start until `--confirm-calls` equals that number, so the person who pays approves it first. A journal without a ledger is refused, because its spent calls are unknown: start with a fresh `--out` path. Ask the lead before you run a paid provider. When the credential process fails or times out, the adapter tries it again after 30 s and after a further 60 s, within its 330 s credential wait, before it fails the call. It skips a pause that would not end inside that wait.

`--max-invocations` is an invocation ceiling, not a dollar ceiling. It is a hard cap on spawned model commands, retries included. Tokens per invocation vary, and OpenCode may retry internally inside a single invocation, so an invocation can spend more than another. The harness writes and syncs a reservation to `<out>.ledger.jsonl` before it starts each process. A crash cannot hide a spawn. A lock on the ledger stops a second run from starting on the same ceiling. On resume, every earlier reservation counts as spent.

Each finished call goes to a journal next to the output (`<out>.journal.jsonl`) as it completes. The journal holds redacted copies of the model responses, so git still ignores it; the results file stores only output hashes. The harness scores each answer as the model wrote it and stores only a redacted copy, so nothing is rewritten before scoring. The OpenCode adapter writes only a redacted copy to its stdout. The harness opens a pipe for each call and names its descriptor in `SLOPVAC_ORIGINAL_FD`. The adapter writes the answer as written to that pipe, and the harness scores it in memory. A custom model command may do the same; without it, the harness scores stdout.

Redaction removes credential values only, under a numbered policy (`procs.REDACTION_POLICY`, now 2). Policy 1 covers a fixed list of field names such as `token`, `accessToken`, `password` and `Authorization`, AWS access key ids and private-key blocks. Policy 2 adds the following:

- vendor-prefixed keys (GitHub, GitLab, Slack, OpenAI-style `sk-`, Stripe, Google `AIza`, npm and JWTs)
- the whole value of an `Authorization` or `Proxy-Authorization` header, with any scheme and the indented lines it wraps onto
- a `Bearer` value outside a header on the same line as its scheme (16 characters with a digit, or 24, counted without a final period)
- a random-looking value after a name that ends in `key`, `token`, `secret` or `password` before `=` or `:`

Under policy 2, a credential field whose value is a whole JSON object, with nothing after it in the field, becomes the JSON string `"<redacted>"`. The document stays valid JSON, and no part of the object survives. Any other value that starts with `{`, such as a bare `API_KEY={...` or an object followed by more text, is redacted as policy 1 does. A second pass over redacted text leaves it unchanged.

Text outside such a context is never judged by its shape, so Base64 fixtures, hex digests (any case), paths and a `## Bearer` heading stay. A path after `Bearer` (one that starts with `./`, `../`, `/` or `~/`, or has a `/` and a file extension) stays too, and a sentence keeps its final period.

Every journal line names its `redaction_policy`; a line without one was written before policies and uses policy 1. A resume replays a finished job with the policy its own line names, so its review prompts, job ids and stored scores stay and no paid call repeats. A job that runs now, on a new or a resumed journal, is redacted with the current policy, and its line says so. A journal with a line that names an unknown policy, or a policy that is not an integer (such as `true`), is refused.

A journal line whose copy changed says `credential_suspected: true`. Because the copy can lose text that a score read, the journal also keeps the computed score as a `kind: "score"` line with the scorer version. A replay reuses that score, so it matches the fresh run, and it asks no model again: the review prompts of a rewrite are built from the redacted copy in both runs. A resume never rescores: a journal of another scorer version or engine is refused. To score an earlier run with the current scorers, use `models rescore` (below).

If a lint leaves rules unchecked (for example a rule the engine cannot run), the author run is unscored: its row carries `score: null` and an `unscored` reason, and the summary leaves it out. Ctrl-C cancels pending calls and kills running model process groups. Rerun the same command to resume: the journal supplies finished jobs by a stable id, failed jobs are asked again, and attempts already spent count against the ceiling. `--workers` sets the thread count.

Token usage travels on a side channel, so it never mixes with the answer. The adapter writes the answer alone to stdout. After it, the adapter writes one last line to stderr: `slopvac-usage`, a space and a JSON object with `input`, `output`, `reasoning`, `cache_read` and `cache_write`. The object holds only the fields OpenCode reported. The adapter reads them from the `part.tokens` field of each `step_finish` event in `opencode run --format json` and sums the steps. The harness takes the last such line and drops it from error text. A custom model command opts in by printing the same line. Each journal entry and each results row carries a `usage` object, or `null` when the command reported none. `label judge` reads the same line from its provider command.

Where `usage` is recorded:

- `models run`: on each journal entry and each results row. Its ledger `finish` entries always have `usage: null`, for a successful attempt as well as a failed one. Read model usage from the journal or the results.
- `label judge`, successful call: on the judgment row, and on its `finish` entry in `judgments/<family>.ledger.jsonl`.
- `label judge`, failed call: the command failed, so the judgment row has `"status": "failed"` and no verdict, and carries no usage. The `finish` entry has status `failed` and holds the usage the command reported before it exited. The error text leaves the usage line out.

The harness accepts a usage report only on the last nonempty stderr line. `usage` is `null` when that line is missing or malformed. The harness then records no usage and the call goes on. These lines are malformed:

- invalid JSON;
- JSON nested past the parser recursion limit;
- a counter past Python's integer-conversion limit.

From a valid JSON object, the parser keeps each of `input`, `output`, `reasoning`, `cache_read` and `cache_write` that holds a non-negative integer, not a boolean. It drops every other field, so one bad counter does not discard the good ones. The usage is `null` only when nothing valid remains. Older judgments and ledgers lack the field and still load. Each journal entry also names its `model`. Every ledger `reserve` and `finish` entry carries a `model` field too. Ledgers and journals from older runs lack these fields, and they still load and resume.

`models cost` takes a results file or a `.journal.jsonl` and prints tokens and an estimated cost per model. `evals/prices.json` holds the list prices in USD per million input and output tokens, with their source, and optional `cache_read` and `cache_write` prices per model. The estimate bills input tokens at the input price, output plus reasoning tokens at the output price, and cache tokens at their cache price. A model with cache usage but no price for that kind of cache token is marked incomplete, so its cost is a lower bound. The shipped list has no cache prices yet, because the Bedrock pricing page does not show them for these models in a verifiable form. Add them when you can check them against the source. The report is marked `"complete": false` when any invocation has no usage, a model has no price, or cache tokens have no cache price.

Cost counts executions, not score rows. Each journal line is one execution. A Ctrl-C keeps the ledger reservations but writes no journal line, so the cost report adds every reservation that no journal line covers as an invocation with no usage. Such an invocation makes the report incomplete. `models cost` on a journal reads the sibling `.ledger.jsonl` for this, and a results file carries the same entries in `executions`. A resumed or superseded job has more than one line. Examples are a failed job that ran again, a call cut off by the ceiling between retries, and a review of a candidate that the author later replaced.

Two tasks that share a prompt share one execution, so it backs two rows. The results file therefore embeds an `executions` section copied from the journal, and `models cost` reads that section, so the results file and the journal give the same numbers. A results file written before that section existed falls back to one execution per row. The fallback undercounts superseded work, so use the journal for such a run.

Tasks come from the corpus:

| Task | Role | Source | Success |
| --- | --- | --- | --- |
| mechanical | author | A seeded sentence and its rule | The rule does not fire on the output and no fact is lost. |
| update | author | A planted number change | The new number appears, the old one is gone, nothing else moves. |
| rewrite | author | A prose paragraph | No fact is lost and findings per word do not rise. |
| mechanical | reviewer, planted | A seeded passage with one fact damaged | The reviewer quotes the planted edit with at most one false alarm. |
| update | reviewer, planted | A paragraph with the stated number change made and one other fact damaged | The reviewer quotes the planted edit and leaves the stated change out, with at most one false alarm. |
| rewrite | reviewer, planted | A rewrite pair with planted damage | The reviewer quotes every planted edit with at most one false alarm. |
| rewrite | reviewer, authored | A rewrite by a model of another family | The reviewer names every fact the fact oracle finds lost. |

Mechanical and update planted tasks damage a fact with the same four edit kinds as the rewrite pairs (drop, number, negation, entity). The damage never lands on the flagged sentence or on a sentence that holds the stated change. The mechanical candidate keeps the flagged sentence as written, because the reviewer checks facts only. The builder picks a damage sentence that no stated-change sentence resembles, and drops the task when none fits; it logs how many tasks it dropped and why. A finding counts as finding the damage when it matches the damaged sentence as the original or the candidate has it. A finding that matches only a stated-change sentence is neither a find nor a false alarm.

Reviewer scores are detection by quotation, and the results and summary rows carry the label `detection by quotation`. A finding counts only when all of these hold: its quote is in the passage, it locates the planted or lost change, and its `problem` text does not deny the change.

The denial check is a short phrase list, such as "is preserved", "no change", "unchanged" and "still says". For a lost structured fact of an authored review, the `problem` must also name what changed. For a quantity's bound it names a bound word ("min", "at least", "upper", "swapped", "limit"). For a unit it names the unit, and for a scope it names the operator ("not", "never", "must", "negation").

Quoting "min 10, max 5" names both numbers, but "missing a citation" does not find the swapped limits. The bound, unit and operator checks are word lists too. They do not judge whether the diagnosis is right, so a reply that names the right bound and explains the wrong cause still counts. Treat the score as a detection measure until a better oracle exists.

Results and each run row record a `scorer_version`. A row without one inherits the file's header, and a file with no header is legacy: its summary rows are labelled `legacy (pre-15.17)`, not with the metric names above. A row that disagrees with its header, or rows that disagree with each other, make the summary stop with exit 2. Rerun legacy rows with a fresh `--out` path: their journal has no scorer identity, so a resume refuses it.

The reviewer is always of a different family from the author. The harness derives the family from the model id, not from the `family` in `models.json`:

1. It takes the `id` field, else the `--model` argument of `command`, else `name`.
2. It strips a provider route such as `amazon-bedrock/` and a region such as `global.`.
3. It looks up the vendor segment (`anthropic.`, `openai.`) or the model-name prefix (`claude-`, `gpt-`) in a table in `evals/models.py`.

`load_models` refuses a `models.json` whose declared family contradicts the id. A model whose id the table does not know has an unknown family. The harness treats it as the same family as every other model in authored pairs only: it reviews no other model's rewrite, and no model reviews its rewrites. It still runs its planted reviews, which no model wrote. `plan` and the results file list the pairs left out (`excluded_review_pairs`, `review_pairs.excluded`) and the models of unknown family.

All rewrites of a run form one candidate pool. The harness fixes it before the first review and records it in the results as `candidate_pool`. Each candidate names its task, author, repeat, output hash, lost-fact count and reviewers. Every reviewer reviews the whole pool except the rewrites of its own family, so two reviewers see different parts of it. The summary's `matched` section compares each pair of reviewers on only the candidates both reviewed:

- `with_losses`: the shared candidates with a lost fact.
- `a_found_all`, `b_found_all`: how many of those each reviewer found in full.
- `a_false_alarms`, `b_false_alarms`: false alarms over all shared candidates.

Reviewer rows also carry `recall` and `false_alarms_per_review` next to the success rate. False alarms count on every review, a review of a candidate with nothing lost included. Success and recall leave those reviews out.

Every task repeats at least three times. The summary averages repeats within a task, then resamples tasks for a 95% interval, and ranks models per review type and role.

Fact preservation has two layers, and author rows carry the label `lexical and structured fact retention` as `metric`. `evals/facts.py` compares numbers, code spans, identifiers and polarity words (must, not, never, only) between the source and the output as multisets. `evals/meaning.py` adds structured facts and calls no model:

- a number with its unit and bound, such as "min 5", "at least 30 s" or a range "between 2 and 5";
- a negation or modal (not, never, must, should, may, always) with the word it applies to;
- a named entity.

Swapped limits ("min 5, max 10" becoming "min 10, max 5") and a moved negation ("never skip the check; always run it" becoming "always skip the check; never run it") fail. The oracle matches words. Both checks first read numbers written as words as digits, so "at least three" keeps "at least 3"; "one" turns into 1 only after a bound or before a unit, since it is often a pronoun. An adverb ending in "-ly" between an operator and its word is passed over, so "do not automatically restart" keeps "do not restart automatically". A paraphrase that moves an operator away from its word, such as "skipping is never allowed", reads as a loss. A rewrite whose output equals the input, after whitespace is normalised, fails rewrite success, because echoing the input keeps every fact.

The results file records the date, the prompt version, the task-set hash, the models and one row per run with an output hash. An authored review row also records `candidate_sha256`, the hash of the rewrite it reviewed. `summarize` of merged files therefore matches reviews on the same rewrite, never on a task and repeat that two runs share. A review whose rewrite hash is unknown, from an older file whose author row is in another file, is matched with nothing. The model text itself is not stored.

### Rescore an archived run

`models rescore <results.json or journal.jsonl> --out <new results>` scores an earlier run again with the current scorers and asks no model. It reads the results file and the journal beside it (`<run>.json` and `<run>.journal.jsonl`), and writes only `--out`, which may not name an input. It takes every answer, a failed call's too, from the journal's archived raw answers and ignores the journal's stored scores and scorer line. The output carries this scorer version (`15.24`), the archived spend as `invocations` and `executions`, and a `rescored_from` section with the old scorer version and the journal's sha256.

Reviews follow the current family rule, so an archived same-family review is left unscored. A job with no archived answer stops the rescore with exit 2 and the job it lacks, before any model call. The stored answers are the journal's copies, so a credential that redaction removed is not in them.

An `--only-model` run also needs `--candidates-from <earlier journal>`. The task set must hash to the run's `tasks_sha256`. Without `--tasks`, it is built from the corpus with the run's `task_filter`. The corpus has changed since the 2026-11 runs, so build their task set at the commit of the run and pass it as a JSON list:

```sh
git archive <run commit> evals tests/fixtures/rules-2x | tar -x -C <dir>
cd <dir> && python -c 'import json; from pathlib import Path; from evals import corpuslib as lib, labelling, models; from evals.__main__ import DEFAULT_RULES_DIR; print(json.dumps(models.build_tasks(lib.load_manifest(), lib.DEFAULT_CACHE, notes=labelling.rule_notes(Path(DEFAULT_RULES_DIR)))))' > tasks.json
```

A planted review task of such an older set has no `passage` field; the rescore reads it from the task's prompt.

The documents a task set reads must be in the cache: at that commit, run `python -m evals.fetch --cache <cache>` and `python -m evals.build_derived --materialise --cache <cache>` first, and pass the same cache to `build_tasks`. Neither calls a model.

### Rewrite reviewer results, rescored 2026-12-21

The 2026-11-14 run and the 2026-11-17 `gpt-6-luna` run were rescored with scorer `15.24` and engine `slopvac 3.0.0-rc.8`. The rescore asked no model. The raw answers came from their archived journals (`2026-11-14.journal.jsonl`, sha256 `96476d30...`, and `2026-11-17-luna.journal.jsonl`, sha256 `0bbc24ae...`), which the results files record under `rescored_from` and which stay out of this repository. The task set was rebuilt at 359a644c and hashes to the runs' `tasks_sha256`, `6c1f5cd2...`.

```sh
python -m evals models rescore <dir>/2026-11-14.json --tasks <tasks>.json --out evals/results/models/2026-12-21-rewrite-rescore.json
python -m evals models rescore <dir>/2026-11-17-luna.json --tasks <tasks>.json --candidates-from <dir>/2026-11-14.journal.jsonl --out evals/results/models/2026-12-21-luna-rewrite-rescore.json
```

The two files join into one pool. Every reviewer skips its own family's rewrites, so the candidates all four reviewers reviewed are the planted ones: 11 tasks with 3 repeats. The matched rates are the published rows.

| Model | Success rate (11 tasks, 33 runs) | Comparable |
| --- | --- | --- |
| `gpt-6.1-sol` | 0.82 | yes |
| `claude-sonnet-5-5` | 0.70 | yes |
| `gpt-6-luna` | 0.58 | yes |
| `claude-haiku-5-5` | 0.45 | yes |

A paired resample of the 11 task means (10,000 draws) puts only the `gpt-6.1-sol` lead over `gpt-6-luna`, 0.24 (95% interval 0.03-0.45), outside zero. The 95% intervals of the other five pairs span zero, so the order of the others is not settled. The rows measure planted damage only, not each reviewer on other models' real rewrites. `mistral-large-3` was not in these runs. The mechanical and update rows still use scorer `15.19` from the 2026-12-20 run.

### Mechanical and update reviewer results, 2026-12-20

`evals/results/models/2026-12-20-mech-update.json` holds only the planted mechanical and update reviewer tasks (`--task mechanical:reviewer --task update:reviewer`). It covers 5 mechanical and 7 update tasks, 5 models and 3 repeats, and no call failed. Scorer `15.19`, engine `slopvac 3.0.0-rc.6`. The rate is detection by quotation, averaged over repeats per task, with a 95% interval from resampling tasks.

| Model | Mechanical (5 tasks) | Update (7 tasks) |
| --- | --- | --- |
| `claude-sonnet-5-5` | 1.00 (1.00-1.00) | 0.95 (0.86-1.00) |
| `claude-haiku-5-5` | 1.00 (1.00-1.00) | 1.00 (1.00-1.00) |
| `gpt-6.1-sol` | 1.00 (1.00-1.00) | 1.00 (1.00-1.00) |
| `gpt-6-luna` | 1.00 (1.00-1.00) | 1.00 (1.00-1.00) |
| `mistral-large-3` | 0.87 (0.60-1.00) | 1.00 (1.00-1.00) |

Nearly every model finds every planted edit, so these tasks do not yet separate the models. Harder damage would. With 5 and 7 tasks, an interval of 1.00-1.00 only says no resample held a miss, not that the model never misses. The mechanical and update rows are published in `crates/slopvac-agents/data/model-evals.json`, with the rewrite rows above, generated with:

```sh
python -m evals models recommend evals/results/models/2026-12-20-mech-update.json evals/results/models/2026-12-21-rewrite-rescore.json evals/results/models/2026-12-21-luna-rewrite-rescore.json --out crates/slopvac-agents/data/model-evals.json --publish --rescored 2026-12-21 --separated 'rewrite:gpt-6.1-sol>gpt-6-luna'
```

Without `--publish` the same command writes status `pending-reevaluation` and no rows.
