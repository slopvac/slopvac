# Rule accuracy labels

Hand judgments of rule findings on the committed human eval corpus. One file per rule, named `<category>.<rule>.jsonl`. These are single-annotator labels: one person judged each finding once, with no second annotator and no model judge.

## Format

Each line is one finding:

- `rule`, `document` (manifest id), `line`, `text`: the finding.
- `verdict`: `tp` when the matched text narrates a change to the documented artifact in a document body, `fp` otherwise.
- `silenced_by_change_note_gate`: true when the rule's `change-note` context gate removes the finding.
- `note`: the reason.

## Rubric

A finding is `tp` when the text tells the reader what the artifact was before, for example a rename or a refactor. It is `fp` when the word describes runtime state ("previously bound"), the reader's earlier step, a person's history, or a changelog page whose purpose is to narrate deltas.

## Sample

`docs-discipline.history-narration`: every finding (38) on the 219 Markdown documents of the committed corpus, from a run of the engine without the gate. The sample is exhaustive, so it has no seed. Reproduce it with `python -m evals run` and an engine built without the gate.

## ste-procedural.condition-after-command

Rows add `genre`, `contexts` (the context tags the engine reported on the finding) and `kept_after_change` (true when the finding still appears after the pattern was tightened and the rule skipped the `change-note` context). The change added no findings, so no row needed a new label.

- Sample: every finding of the rule, ungated, on the committed `human` and `stated-llm` corpus documents (diagram, JSON and INI formats excluded). That is 188 findings, so no sampling applies and the sample needs no seed. The engine was the release build of the Rust engine at the commit that added these files.
- Rubric: `tp` when the sentence is an instruction to the reader and its trailing `if`, `when`, `once`, `unless`, `after` or `before` clause is a condition or ordering of the action, so that moving the clause first reads naturally. `fp` when the sentence describes a change (a changelog or pull request line), describes how the software behaves rather than telling the reader what to do, starts with "Note that", uses the clause as an object or purpose ("select when you want"), or is not an instruction.
- Labels do not depend on the context tags, so the same file scores any gate.

| Slice | Findings | True | Precision |
| --- | --- | --- | --- |
| Before: ungated | 188 | 32 | 17.0% |
| Before: tagged `procedure` | 7 | 2 | 28.6% |
| Before: not tagged `change-note` | 76 | 22 | 28.9% |
| After: tightened pattern, skips `change-note` | 51 | 22 | 43.1% |
| After: tagged `procedure` | 6 | 2 | 33.3% |

Recall against the 32 labeled true positives is 22 of 32 (69%) after the change, and 10 true positives are lost. Gating on `only: [procedure]` instead would keep 2 of 32 (6%).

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

At the human rate the LLM side would show 0.14 findings, so its zero cannot tell the two apart. The rule stays a warning at the strict tier.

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
