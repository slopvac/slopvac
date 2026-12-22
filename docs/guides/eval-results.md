# Evaluate slopvac and choose models

The `evals/` directory holds the corpus, the scoring code and the model comparisons. This guide says what exists, what it measures and what has no published result yet. The full procedure is in [`evals/README.md`](../../evals/README.md).

## What the evals measure

| Eval | Question | Command |
| --- | --- | --- |
| Rule scorecard | For each rule: recall on seeded defects, precision on labeled findings, false positives on clean controls, and findings per 100 words of human and LLM text. | `task eval-run ENGINE=python OUT=results.json`, or `python -m evals run --available --out results.json` on a partial cache, then `python -m evals score results.json --labels evals/labels/labels.jsonl`; without `--labels` the score has no adjudicated precision |
| A/B | Does a change to the engine or a rule make any rule worse? | `task eval-ab A=a.json B=b.json` (two stored results of `eval-run`) |
| Differential | Do eight report formats agree on the findings (severity is compared for JSON and text only), does `--fix` settle, and does the engine never panic? No model call. | `python -m evals differential --engine ./slopvac --out differential.json` |
| Diagram rules | Recall and precision of the `diagram.*` rules on diagrams that an LLM wrote. | `task eval-diagrams` |
| Model evals | Which models rewrite and review prose without losing facts? | `python -m evals models plan\|run\|summarize\|cost\|recommend\|rescore` |

The corpus text is mostly not committed. Run `python -m evals.fetch` and `python -m evals.build_derived --materialise` to fill the cache. On a fresh checkout, `uv run python -m evals run --available --out results.json` scores the subset that has text.

`differential` writes its report to `--out` and takes a slopvac binary as `--engine`. A pass does not verify severity in the other six formats (`sarif`, `rdjsonl`, `codeclimate`, `junit`, `checkstyle`, `github`); `evals/differential.py` marks them "severity not compared". It exits 0 when every check passes, 1 when a check fails and 2 when the run is incomplete. A skipped document that is not in the cache counts as an undocumented skip, so a run on a partial cache exits 2. On this checkout, `evals.fetch` could download only 13 of 1,505 documents, and the differential run on the debug binary exited 2 with 605 inputs checked, 952 skipped and 126 errors. Treat exit 2 as no result. The run takes more than 10 minutes.

A score is a rate with an interval. Seeded recall and control false positives resample root parents, because a document and its variants are correlated. Treat a rate with a wide interval as a rough check and not a ranking.

## Results that exist

The diagram eval has measured results, listed in the "LLM-written diagram set" section of the evals README with their dates. They cover 53 samples and 39 labels, and every interval is wide. `diagram.label-title-plus-gloss` has the lowest recall, 0.71, because an exemption for lists of names also skips a title-cased gloss after a line break.

## Reviewer model results

Published: the 2026-12-20 run (`evals/results/models/2026-12-20-mech-update.json`) measured five models on the planted mechanical and update reviewer tasks, 5 and 7 tasks with 3 repeats each. It measured detection by quotation: a finding counts when its quote lies in the changed passage and its text does not deny the change. That measure does not judge whether the diagnosis is right. Nearly every model scored 1.00 on both task types, so the run does not separate them, and the intervals on 5 and 7 tasks are rough. `crates/slopvac-agents/data/model-evals.json` holds those ten rows and the four rewrite rows below, with status `published`, and [model-recommendations.md](../model-recommendations.md) lists them. The file dates each review type apart: mechanical and update 2026-12-20, rewrite 2026-11-14 and 2026-11-17 (the `gpt-6-luna` run), rescored on 2026-12-21.

Published, rewrite: the 2026-11-14 run and the 2026-11-17 `gpt-6-luna` run were rescored on 2026-12-21 with scorer `15.24` (`evals/results/models/2026-12-21-rewrite-rescore.json` and `2026-12-21-luna-rewrite-rescore.json`). `models rescore` replayed the archived raw answers through the current scorers and asked no model. The rows count the candidates that all four reviewers reviewed: 11 planted rewrite tasks with 3 repeats each. A review passes when it quotes every planted edit with at most one false alarm.

| Model | Success rate | Comparable |
| --- | --- | --- |
| `gpt-6.1-sol` | 0.82 | yes |
| `claude-sonnet-5-5` | 0.70 | yes |
| `gpt-6-luna` | 0.58 | yes |
| `claude-haiku-5-5` | 0.45 | yes |

On 11 tasks most of these gaps are noise. A paired resample of the 11 tasks puts only the `gpt-6.1-sol` lead over `gpt-6-luna` (0.24) outside zero, and only just. Every other pair's 95% interval spans zero. The shared set holds no authored rewrite, because each reviewer skips its own family's rewrites. `mistral-large-3` was not in those runs and has no rewrite row.

## Choose models now

- Use a reviewer from a different model family than the author. [Choosing models for review](choosing-review-models.md) says where to set each model, and what slopvac checks when the two match.
- Do not treat the published mechanical and update rows as a ranking: nearly every model scored 1.00, so they do not separate the models. The rewrite rows rank `gpt-6.1-sol` first, but on 11 tasks only its lead over `gpt-6-luna` is clear of noise.
- Run your own comparison when the choice matters. It spends money on a provider, so get approval first. Each step needs inputs:

  ```sh
  python -m evals models plan --models models.json
  python -m evals models run --models models.json --confirm-calls <N> --max-invocations <M> --out models-result.json
  python -m evals models cost models-result.json
  ```

  `models.json` names each model with a `family`, a `tier` and a `command` that reads the prompt on stdin. `plan` needs the corpus cache (see above) and exits 2 with a fetch hint when documents are missing. It prints `total_calls` (1,560 for the committed `evals/models.json` after `evals.fetch` and `build_derived`). `run` refuses to start until `--confirm-calls` equals `total_calls`, and `--max-invocations` is required: a hard cap on spawned model commands, retries included, across resumes. It is an invocation ceiling, not a dollar ceiling.
- `models rescore` scores an earlier run again from its archived journal with the current scorers and asks no model. See `evals/README.md`, "Rescoring an archived run".
- `models cost` takes a results file or a `.journal.jsonl`, and prints tokens and an estimated cost from `evals/prices.json`. The estimate is marked incomplete when usage or a price is missing. It rejects the output of `eval-run`, which is a different file.

## Publishing a result

`python -m evals models recommend models-result.json --out crates/slopvac-agents/data/model-evals.json --publish` writes the rows; `--rescored DATE` and `--separated TYPE:HIGHER>LOWER` record the rescore date and the gaps a paired resample separates. Each row's rate counts only the candidates every reviewer of its review type reviewed; a row whose reviewers share none is marked `comparable: false` and is not ranked. Then regenerate the recommendations page with `SLOPVAC_BLESS=1 cargo nextest run -p slopvac-agents --test models`. A test fails when the committed file differs from the generator output.
