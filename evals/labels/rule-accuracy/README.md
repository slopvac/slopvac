# Rule accuracy labels

Hand judgments of rule findings on the committed human eval corpus. One file per rule, named `<category>.<rule>.jsonl`. The labels are single-annotator labels: one person judged each finding once, with no second annotator and no model judge.

## Format

Each line is one finding. Every file has these fields:

- `rule`, `document` (manifest id), `line`, `text`: the finding.
- `verdict`: `tp` for a true positive and `fp` for a false positive, as the rubric of that rule defines them.

Most files also give `note`, the reason for the verdict. The section of each file names the other fields that its rows add.

## docs-discipline.history-narration

Rows add `silenced_by_change_note_gate`, true when the rule's `change-note` context gate removes the finding.

Rubric: a finding is `tp` when the text tells the reader what the artifact was before, for example a rename or a refactor. It is `fp` when the word describes runtime state ("previously bound"), the reader's earlier step, a person's history, or a changelog page whose purpose is to narrate deltas.

Sample: every finding (38) on the 219 Markdown documents of the committed corpus, from a run of the engine without the gate. The sample is exhaustive, so it has no seed. Reproduce it with `python -m evals run` and an engine built without the gate.

## ste-procedural.condition-after-command

Rows add `genre`, `contexts` (the context tags the engine reported on the finding) and `kept_after_change` (true when the finding still appears after the pattern was tightened and the rule skipped the `change-note` context). The change added no findings, so no row needed a new label.

- Sample: every finding of the rule, ungated, on the committed `human` and `stated-llm` corpus documents (diagram, JSON and INI formats excluded). The rule has 188 findings there, so no sampling applies and the sample needs no seed. The engine was the release build of the Rust engine at the commit that added these files.
- Rubric: `tp` when the sentence is an instruction to the reader, and its trailing `if`, `when`, `once`, `unless`, `after` or `before` clause is a condition or ordering of the action. Moving such a clause first reads naturally. `fp` when the sentence describes a change (a changelog or pull request line), or describes how the software behaves rather than telling the reader what to do. It is also `fp` when the sentence starts with "Note that", uses the clause as an object or purpose ("select when you want"), or is not an instruction.
- Labels do not depend on the context tags, so the same file scores any gate.

| Slice | Findings | True | Precision |
| --- | --- | --- | --- |
| Before: ungated | 188 | 32 | 17.0% |
| Before: tagged `procedure` | 7 | 2 | 28.6% |
| Before: not tagged `change-note` | 76 | 22 | 28.9% |
| After: tightened pattern, skips `change-note` | 51 | 22 | 43.1% |
| After: tagged `procedure` | 6 | 2 | 33.3% |

Recall against the 32 labeled true positives is 22 of 32 (69%) after the change, and 10 true positives are lost. Gating on `only: [procedure]` instead would keep 2 of 32 (6%).

## Vendor docs: proper-name false positives

These rows judge every finding of six rules on the 41 documents of the `vendor-docs` genre. One agent judged each finding once. No second annotator and no model judge took part. The six rules:

- `prose-inflation.business-jargon` and `prose-inflation.slop-lexicon`
- `orwell.unsupported-evaluative` and `prose-discipline.marketing-lexicon`
- `prose-promotion.promotional-verbs` and `prose-promotion.strategy-buzzwords`

Rows add three fields:

- `vendor`: the vendor whose docs hold the finding, for example `azure`.
- `stratum`: `random` or `purposive`, as the sample below defines.
- `fp_kind`: on `fp` rows only. The value `proper-name` marks a word inside a product or feature name, including a service tier. The value `other` marks any other false positive.

### Sample

The engine was a release build of a development revision before 3.0.0, and each row records the finding that it judged. The runner in `evals.runner` staged the documents. The sample holds every finding, so it needs no seed.

The random stratum has 31 documents from the `vendor-docs:` sources in `evals/sources.toml`. Those sources prefer overview and concept pages.

| Vendor | Random | Purposive |
| --- | --- | --- |
| AWS (S3 and EKS Best Practices) | 6 | 0 |
| Azure | 5 | 2 |
| Google Cloud | 5 | 0 |
| Auth0 | 5 | 3 |
| Cloudflare | 5 | 1 |
| Dynamics 365 Business Central | 5 | 4 |

The purposive stratum has 10 documents from the `vendor-docs purposive:` sources. Each source reads the repository, pin and prefix of the random source for its vendor. Filename filters differ: Azure broadens its `must` filter to overview, introduction and concept files, and neither Azure source sets `skip`; Auth0, Cloudflare and Dynamics keep the random source's `skip` and drop `must`. A source keeps only files that match its `contains` pattern. The pattern finds a run of two or more capitalized tokens with a capitalized word from a selected keyword list. The list covers words from the six rules but not every word of their lexicons. A third Azure match was already in the random stratum, so it counts there. No file in the AWS S3 or Google Cloud pools matched.

The purposive stratum favors proper-name false positives by design. Its precision is not a population estimate. Every finding in its documents has a label, not only the name hits. So the table also shows that a name exemption could lose true positives.

### Rubric

A finding is `tp` when the matched word does what the rule targets in running prose. Examples are a promotional adjective in a product pitch, or `Leverage Cloud Shell` for "use". It is `fp` with `fp_kind: proper-name` when the word belongs to a name. A coined tier name that sells, such as the Auth0 support tier with that label, stays `proper-name`. Its note then says that the name itself sells. A named page, wizard, feature or program counts as a name too, so link text with an article title, a page heading and the name of a setup guide are `proper-name`. The tax term `value-added tax` in running prose is `fp_kind: other`.

Three calls were close:

- `when architecting a VPC` is `tp`, as the jargon for "designing".
- Lower-case `mission-critical applications` is `tp`. It is the listed jargon, not the Azure product name.
- `first-class support for ASP.NET` is `tp`, as sales copy for native support.

### Baseline

A cell with no findings shows `n/a`. The rule `strategy-buzzwords` had no finding.

Per rule:

| Rule | Stratum | Findings | TP | FP proper-name | FP other | Precision |
| --- | --- | --- | --- | --- | --- | --- |
| `business-jargon` | random | 1 | 1 | 0 | 0 | 100% (1/1) |
| `business-jargon` | purposive | 12 | 2 | 8 | 2 | 17% (2/12) |
| `business-jargon` | combined | 13 | 3 | 8 | 2 | 23% (3/13) |
| `slop-lexicon` | random | 7 | 7 | 0 | 0 | 100% (7/7) |
| `slop-lexicon` | purposive | 4 | 4 | 0 | 0 | 100% (4/4) |
| `slop-lexicon` | combined | 11 | 11 | 0 | 0 | 100% (11/11) |
| `unsupported-evaluative` | random | 2 | 2 | 0 | 0 | 100% (2/2) |
| `unsupported-evaluative` | purposive | 2 | 2 | 0 | 0 | 100% (2/2) |
| `unsupported-evaluative` | combined | 4 | 4 | 0 | 0 | 100% (4/4) |
| `marketing-lexicon` | random | 2 | 2 | 0 | 0 | 100% (2/2) |
| `marketing-lexicon` | purposive | 8 | 0 | 8 | 0 | 0% (0/8) |
| `marketing-lexicon` | combined | 10 | 2 | 8 | 0 | 20% (2/10) |
| `promotional-verbs` | random | 0 | 0 | 0 | 0 | n/a |
| `promotional-verbs` | purposive | 1 | 1 | 0 | 0 | 100% (1/1) |
| `promotional-verbs` | combined | 1 | 1 | 0 | 0 | 100% (1/1) |
| `strategy-buzzwords` | combined | 0 | 0 | 0 | 0 | n/a |

`orwell.unsupported-evaluative` merged into `prose-inflation.slop-lexicon` (owner rule review 2026-12-25). Its four rows are the same findings, word for word, as four rows of `prose-inflation.slop-lexicon.jsonl`, so the survivor's rows carry that evidence. `orwell.unsupported-evaluative.jsonl` stays as the record of the retired rule. The accuracy gate still reads it, so the baseline keeps a recall row of 0 of 4 for the retired id. No finding can raise that row or make it regress.

Per vendor:

| Vendor | Stratum | Findings | TP | FP proper-name | FP other | Precision |
| --- | --- | --- | --- | --- | --- | --- |
| `aws` | random | 1 | 1 | 0 | 0 | 100% (1/1) |
| `aws` | purposive | 0 | 0 | 0 | 0 | n/a (no source) |
| `azure` | random | 8 | 8 | 0 | 0 | 100% (8/8) |
| `azure` | purposive | 2 | 2 | 0 | 0 | 100% (2/2) |
| `azure` | combined | 10 | 10 | 0 | 0 | 100% (10/10) |
| `google-cloud` | random | 0 | 0 | 0 | 0 | n/a |
| `google-cloud` | purposive | 0 | 0 | 0 | 0 | n/a (no source) |
| `auth0` | random | 0 | 0 | 0 | 0 | n/a |
| `auth0` | purposive | 11 | 3 | 8 | 0 | 27% (3/11) |
| `auth0` | combined | 11 | 3 | 8 | 0 | 27% (3/11) |
| `cloudflare` | random | 2 | 2 | 0 | 0 | 100% (2/2) |
| `cloudflare` | purposive | 4 | 4 | 0 | 0 | 100% (4/4) |
| `cloudflare` | combined | 6 | 6 | 0 | 0 | 100% (6/6) |
| `dynamics-365-business-central` | random | 1 | 1 | 0 | 0 | 100% (1/1) |
| `dynamics-365-business-central` | purposive | 10 | 0 | 8 | 2 | 0% (0/10) |
| `dynamics-365-business-central` | combined | 11 | 1 | 8 | 2 | 9% (1/11) |
| all | random | 12 | 12 | 0 | 0 | 100% (12/12) |
| all | purposive | 27 | 9 | 16 | 2 | 33% (9/27) |
| all | combined | 39 | 21 | 16 | 2 | 54% (21/39) |

The random stratum has no false positive. In the purposive stratum, `marketing-lexicon` gives 8 proper-name false positives, all on the Auth0 support tier. The `business-jargon` rule gives the other 10 false positives, all on the tax term. Of those, 8 sit in Business Central page titles, link text and a setup guide name, so they are `proper-name`, and 2 sit in running prose. The Azure `Well-Architected Framework` does not fire, because `business-jargon` skips that name. No cell holds more than 13 findings. Treat the numbers as a first baseline, not as rates.

### The proper-noun exception

The six rules declare the `proper-noun` exception, which drops a match inside a multi-word name in running prose ([rules contract, Exceptions](../../../docs/contract/rules.md#built-in-detectors)). The same labels measure it. "Before" is the engine at the base of the change, and its 39 findings are the label rows. "After" is the engine with the exception. Both ran through `python -m evals run --available --skip-format rst`.

| Rule | Stratum | Findings before | Findings after | TP lost | FP proper-name dropped | FP other dropped | Precision before | Precision after |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `business-jargon` | purposive | 12 | 6 | 0 | 6 | 0 | 17% (2/12) | 33% (2/6) |
| `business-jargon` | combined | 13 | 7 | 0 | 6 | 0 | 23% (3/13) | 43% (3/7) |
| `marketing-lexicon` | purposive | 8 | 6 | 0 | 2 | 0 | 0% (0/8) | 0% (0/6) |
| `marketing-lexicon` | combined | 10 | 8 | 0 | 2 | 0 | 20% (2/10) | 25% (2/8) |
| all | random | 12 | 12 | 0 | 0 | 0 | 100% (12/12) | 100% (12/12) |
| all | combined | 39 | 31 | 0 | 8 | 0 | 54% (21/39) | 68% (21/31) |

The other four rules keep every finding, and so does every random-stratum cell. The exception loses no true positive, so recall of the true positives in the labels stays at 100% (21/21). The only capitalized true positives are the sentence-initial `Leverage` and `Leveraging`, which the exception does not read as names.

The exception drops 8 of the 16 proper-name false positives: 2 `Premier` uses in running prose, and 6 `Value-Added` uses in Business Central link lists and a setup guide name. It keeps the other 8. Six of those are in table cells or a heading, and one is in HTML heading markup. The last is a link list in which every title is in Title Case, so the block reads as a label. The 2 lower-case tax terms stay, as designed. Outside the vendor slice, no finding of the six rules changes on the rest of the corpus.

## ai-tells-structure.contrastive-appositive

Rows add `genre`, `origin`, `contexts` and `kept_after_change`, in the same sense as above.

- Sample: every finding of the rule on the 514 committed corpus documents, human and `stated-llm`. Each document was linted as Markdown with `slopvac lint --category core:ai-tells-structure.contrastive-appositive`, as the accuracy test reads them. The rule fired twice, so no sampling applies and the sample needs no seed.
- Rubric: `tp` when the negated half of `X does A, not B` names a foil that the reader has no reason to expect, so deleting it loses nothing. `fp` when the negation records a real limit, scope or distinction the reader needs.
- Labels do not depend on the skips, so the same file scores any variant.

| Variant | Human findings | LLM findings | True | Precision |
| --- | --- | --- | --- | --- |
| Before: requirement-word and inline-code lookahead in the pattern | 2 | 0 | 0 | 0 of 2 |
| Ungated: no lookahead, no exceptions | 2 | 0 | 0 | 0 of 2 |
| After: `requirement` context skip, `negated-antecedent` exception, requirement-word and inline-code lookahead | 2 | 0 | 0 | 0 of 2 |

| Side | Words (manifest) | Findings | Per 100 words |
| --- | --- | --- | --- |
| Human | 351,455 | 2 | 0.0006 |
| Stated LLM | 24,680 | 0 | 0 |

At the human rate the LLM side would show 0.14 findings, so its zero cannot tell the two apart. The rule stays a warning. The 2.x rule reported at the strict tier only; 3.0 ships it as a warning under every profile and in every genre. A project lowers it or turns it off under `[rules]` in `slopvac.toml`.

The pattern keeps its requirement-word lookahead (`need`, `needs`, `require`, `requires`, `required`, `must`, `should`) next to the `requirement` skip. The requirement tagger does not tag `need`, `needs` or `should`, and the 2.x engine applies no context skips, so without the lookahead both engines would report a negated requirement such as `it does not need the network`.

## ai-tells-structure.negative-guarantee-core

Rows have the same fields as the `contrastive-appositive` rows.

- Sample: every finding of the rule on the same 514 documents, linted the same way. The rule fired three times, all on human text.
- Rubric: `tp` when the sentence asserts that a component never acts, in descriptive prose, and neither it nor its paragraph says what enforces the limit or why it holds. `fp` when the sentence reports an instruction, states an identity or a modal guarantee, or explains the guarantee.
- An earlier measure on 420 documents found 0 true of 6, with a Wilson upper bound of 0.39. The baseline below is the measure on the corpus at the commit that added these files.

| Variant | Findings | True | Precision |
| --- | --- | --- | --- |
| Before | 3 | 0 | 0 of 3 |
| After: `requirement` and `enforced-invariant` context skips, no match on `never to` or `never` before a modal | 1 | 0 | 0 of 1 |

The seven `bad` examples of the rule still fire. The remaining false positive explains the guarantee in the sentence before it. A sentence tag covers only its own sentence, so no existing tagger reaches it.
