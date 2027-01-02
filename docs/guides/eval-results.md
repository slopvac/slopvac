---
section: concepts
order: 20
---

# Evaluate slopvac and choose models

The evals measure how well slopvac's rules work and how well different models rewrite and review prose. Use them to check a change before it merges, and to choose models with evidence rather than guesswork. The `evals/` directory holds the corpus, the scoring code and the model comparisons, and [`evals/README.md`](../../evals/README.md) gives the full procedure.

## What the evals measure

Each eval answers one question, and each has its own command. The table lists them:

| Eval | Question | Command |
| --- | --- | --- |
| Rule baseline | How often does each rule of one installed `slopvac` fire, and what changed between two versions? | `uv run python scripts/evals/rule_baseline.py record`, then `compare` (see the [evals README](../../evals/README.md#rule-baseline)) |
| Rule scorecard | For each rule: recall on seeded defects, precision on labeled findings, false positives on clean controls, and findings per 100 words of human and LLM text. | `task eval-run OUT=results.json` (the engine is `slopvac` on `PATH`, or set `ENGINE`), or `python -m evals run --available --out results.json` on a partial cache, then `python -m evals score results.json --labels evals/labels/labels.jsonl`; without `--labels` the score has no adjudicated precision |
| A/B | Does a change to the engine or a rule make any rule worse? | `task eval-ab A=a.json B=b.json` (two stored results of `eval-run`) |
| Differential | Do eight report formats agree on the findings (severity is compared for JSON and text only), does `--fix` settle, and does the engine never panic? No model call. | `python -m evals differential --engine slopvac --out differential.json` (a 3.x `slopvac` on `PATH`, or the path of a build such as `target/release/slopvac`) |
| Diagram rules | Recall and precision of the `diagram.*` rules on diagrams that an LLM wrote. | `task eval-diagrams` |
| Model evals | Which models rewrite and review prose without losing facts? | `python -m evals models plan\|run\|summarize\|cost\|recommend\|rescore` |

Most of the corpus text is not committed to the repository, so you fill a local cache before most evals can run. Run `python -m evals.fetch` and `python -m evals.build_derived --materialise` to fill it. On a fresh checkout, `uv run python -m evals run --available --out results.json` scores the subset of documents that already has text.

The differential eval writes its report to the file that `--out` names, and it takes the slopvac binary to test as `--engine`. Its result has limits that matter when you read it:

- A pass does not verify severity in six of the formats (`sarif`, `rdjsonl`, `codeclimate`, `junit`, `checkstyle` and `github`). `evals/differential.py` marks them "severity not compared".
- The command exits 0 when every check passes, 1 when a check fails and 2 when the run is incomplete. Treat exit 2 as no result.
- A skipped document that is not in the cache counts as an undocumented skip, so a run on a partial cache exits 2.

Recall, precision and false-positive rates each come with an interval, because the corpus is a sample. The findings per 100 words come without one. For seeded recall and for false positives on controls, the resampling draws root parents, because a document and its variants are correlated. A rate with a wide interval is a rough check, not a ranking.

## Results that exist

So far, the diagram eval has measured results. The "LLM-written diagram set" section of the evals README lists them with their dates. They cover 53 samples and 39 labels, and the intervals are wide. `diagram.label-title-plus-gloss` has the lowest recall, 0.71, because an exemption for lists of names also skips a title-cased gloss after a line break.

## Reviewer model results

The reviewer model evals have published results for all three review types: mechanical, update and rewrite.

The mechanical and update results come from the 2026-12-20 run (`evals/results/models/2026-12-20-mech-update.json`). It measured five models on the planted mechanical and update reviewer tasks: 5 and 7 tasks, with 3 repeats each. The run measured detection by quotation. A finding counts when its quote lies in the changed passage and its text does not deny the change. That measure does not judge whether the diagnosis is right. Nearly every model scored 1.00 on both task types, so the run does not separate them, and the intervals on 5 and 7 tasks are rough. `crates/slopvac-agents/data/model-evals.json` holds those ten rows and the four rewrite rows below, with status `published`, and [model-recommendations.md](../model-recommendations.md) lists them. The file dates each review type separately: mechanical and update on 2026-12-20, and rewrite on 2026-11-14 and 2026-11-17 (the `gpt-6-luna` run), rescored on 2026-12-21.

The rewrite results come from the 2026-11-14 run and the 2026-11-17 `gpt-6-luna` run, which were rescored on 2026-12-21 with scorer `15.24` (`evals/results/models/2026-12-21-rewrite-rescore.json` and `2026-12-21-luna-rewrite-rescore.json`). The rescore used `models rescore`, which replayed the archived raw answers through the current scorers and asked no model. The rows count only the candidates that all four reviewers reviewed: 11 planted rewrite tasks with 3 repeats each. A review passes when it quotes every planted edit with at most one false alarm.

| Model | Success rate | Comparable |
| --- | --- | --- |
| `gpt-6.1-sol` | 0.82 | yes |
| `claude-sonnet-5-5` | 0.70 | yes |
| `gpt-6-luna` | 0.58 | yes |
| `claude-haiku-5-5` | 0.45 | yes |

On 11 tasks, all but one of these gaps are noise. A paired resample of the 11 tasks puts only the lead of `gpt-6.1-sol` over `gpt-6-luna` (0.24) outside zero, and only just. The 95% interval of every other pair spans zero. The shared set holds no authored rewrite, because each reviewer skips the rewrites of its own family. `mistral-large-3` was not in those runs, so it has no rewrite row.

## Choose models now

Until more results exist, these points help you choose:

- Use a reviewer from a different model family than the author. [Choosing models for review](choosing-review-models.md) says where to set each model, and what slopvac checks when the two match.
- Do not treat the published mechanical and update rows as a ranking. Nearly all models scored 1.00 on them, so they do not separate the models. The rewrite rows rank `gpt-6.1-sol` first, but on 11 tasks only its lead over `gpt-6-luna` is clear of noise.
- Run your own comparison when the choice matters. A comparison spends money on a provider, so get approval first. Run the steps in order, each with its inputs:

  1. `python -m evals models plan --models evals/models.json`
  2. `python -m evals models run --models evals/models.json --engine slopvac --confirm-calls <N> --max-invocations <M> --out models-result.json`
  3. `python -m evals models cost models-result.json`

  `--engine` names the 3.x slopvac that scores the answers. Without it, `run` uses `target/release/slopvac` of the checkout and refuses to start when that build is missing. In `evals/models.json`, each model has a `family`, a `tier` and a `command` that reads the prompt on stdin. `plan` needs the corpus cache from [What the evals measure](#what-the-evals-measure), and it exits 2 with a fetch hint when documents are missing. It prints `total_calls`, which is 1,560 for the committed `evals/models.json` after `evals.fetch` and `build_derived`. `run` refuses to start until `--confirm-calls` equals `total_calls`, so you approve the size of the plan. The flag does not count what the run spends: a call in the plan that fails can be retried, so the number of model commands that run, and the cost, can be higher. `--max-invocations` is required too: it is a hard cap on spawned model commands, retries included, across resumes. It caps invocations, not dollars.
- `models rescore` scores an earlier run again from its archived journal with the current scorers, and asks no model, so it spends nothing on a provider. See "Rescoring an archived run" in `evals/README.md`.
- `models cost` takes a results file or a `.journal.jsonl` file, and prints the tokens and an estimated cost from `evals/prices.json`. The estimate is marked incomplete when usage or a price is missing. The command rejects the output of `eval-run`, which is a different kind of file.

## Publish a result

When a run is ready to publish, pass the full set of results files that the recommendations rest on to `python -m evals models recommend`, not only the new run. The command writes only the rows of the files you name; it does not read the committed file. Without `--publish` it writes a file with no rows, marked as pending re-evaluation, so pass `--publish` on both runs below. Quote each `--separated` value, because the shell reads an unquoted `>` as a redirection. Replace the placeholders with your results files and the rescore date, and the example pair with the pairs your resample separates:

1. Preview: `python -m evals models recommend <results>... --publish --rescored <DATE> --separated 'rewrite:gpt-6.1-sol>gpt-6-luna' --out preview.json`.
2. Compare `preview.json` with `crates/slopvac-agents/data/model-evals.json`.
3. Write the committed file with the same arguments: `python -m evals models recommend <results>... --publish --rescored <DATE> --separated 'rewrite:gpt-6.1-sol>gpt-6-luna' --out crates/slopvac-agents/data/model-evals.json`.

`--rescored DATE` records the rescore date; leave it out when no file was rescored. `--separated TYPE:HIGHER>LOWER` records a gap that a paired resample separates, and it can repeat. The rate of each row counts only the candidates that all reviewers of its review type reviewed. A row whose reviewers share no candidate is marked `comparable: false` and is not ranked.

Then regenerate the recommendations page with `SLOPVAC_BLESS=1 cargo nextest run -p slopvac-agents --test it models::`. A test fails when the committed file differs from the output of the generator, so a page that drifts from the data fails the test suite.
