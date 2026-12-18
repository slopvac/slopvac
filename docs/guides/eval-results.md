# Evaluate slopvac and choose models

The `evals/` directory holds the corpus, the scoring code and the model comparisons. This guide says what exists, what it measures and what has no published result yet. The full procedure is in [`evals/README.md`](../../evals/README.md).

## What the evals measure

| Eval | Question | Command |
| --- | --- | --- |
| Rule scorecard | For each rule: recall on seeded defects, precision on labeled findings, false positives on clean controls, and findings per 100 words of human and LLM text. | `just eval-run`, then `just eval-score` |
| A/B | Does a change to the engine or a rule make any rule worse? | `just eval-ab a.json b.json` |
| Differential | Do all report formats agree, does `--fix` settle, and does the engine never panic? No model call. | `python -m evals differential --engine ./slopvac` |
| Diagram rules | Recall and precision of the `diagram.*` rules on diagrams that an LLM wrote. | `just eval-diagrams` |
| Model evals | Which models rewrite and review prose without losing facts? | `python -m evals models ...` |

The corpus text is mostly not committed. Run `python -m evals.fetch` and `python -m evals.build_derived --materialise` to fill the cache. On a fresh checkout, `uv run python -m evals run --available` scores the subset that has text.

A score is a rate with an interval. Seeded recall and control false positives resample root parents, because a document and its variants are correlated. Treat a rate with a wide interval as a rough check and not a ranking.

## Results that exist

The diagram eval has measured results, listed in the "LLM-written diagram set" section of the evals README with their dates. They cover 53 samples and 39 labels, and every interval is wide. `diagram.label-title-plus-gloss` has the lowest recall, 0.71, because an exemption for lists of names also skips a title-cased gloss after a line break.

## Results that do not exist yet

The reviewer model table is empty. `crates/slopvac-agents/data/model-evals.json` has status `pending-reevaluation` and no rows, and [model-recommendations.md](../model-recommendations.md) says so. The reviewer score is detection by quotation: a finding counts when its quote lies in the changed passage and its text does not deny the change. That measure does not judge whether the diagnosis is right, so no ranking is published until a better scorer is in place.

## Choose models now

- Use a reviewer from a different model family than the author. [Choosing models for review](choosing-review-models.md) says where to set each model, and what slopvac checks when the two match.
- Do not pick a reviewer from a published ranking. None exists.
- Run your own comparison when the choice matters: `python -m evals models plan` prints the number of model calls and a rough input size, and `run` refuses to start until `--confirm-calls` equals that number. It spends money on a provider, so get approval first.
- `python -m evals models cost` prints token counts and an estimated cost from `evals/prices.json`. The estimate is marked incomplete when usage or a price is missing.

## Publishing a result

`python -m evals models recommend --out crates/slopvac-agents/data/model-evals.json --publish` writes the rows. Then regenerate the recommendations page with `SLOPVAC_BLESS=1 cargo nextest run -p slopvac-agents --test models`. A test fails when the committed file differs from the generator output.
