---
section: guides
order: 65
label: Diagram rule thresholds
---

# Diagram rule thresholds and supported syntax

The `diagram.*` rules are experimental. This page lists the numbers each deterministic check uses and the syntax each extractor reads, so the eval figures and any threshold change have one reference. The checks live in `crates/slopvac-diagrams/src/signals.rs`.

## Thresholds

A word is a run of text between spaces, with tokens that have no letter or digit dropped. A line break (a newline, an HTML `<br>` tag, and in PlantUML the literal `\n`) separates two words and counts as none.

| Rule | Reads | Fires when | Severity |
|---|---|---|---|
| `diagram.label-run-on` | Node, edge and group labels | The label has 7 words or more. | warning |
| `diagram.label-title-plus-gloss` | Node and group labels | The label has 5 words or more. It splits at its first separator into a name of 1 to 4 words and a gloss. The gloss has 2 words or more, and holds a comma or has 3 words or more. | suggestion |
| `diagram.note-long` | Notes | The note has 6 words or more. | warning |
| `diagram.meta-reference` | Prose beside a diagram | A phrase points at the diagram, such as "the diagram below" or "as shown in the figure". | warning |
| `diagram.prose-restates-labels` | Prose beside a diagram | The diagram has 3 node or group labels or more and the prose has 40 words or more. At least 60% of the labels must have 60% of their content words in the prose. | suggestion |

Details that change the count:

- A label with a code-like token (a backtick, `()`, `::`, or a `/`, `_` or `.` between words) is skipped by the label checks, except a gathered multi-line block, where only the words between the two nearest line breaks are exempt.
- The title-plus-gloss separators are a line break, `:`, ` - `, a spaced en dash, ` / ` and `(`. The earliest one wins. A line break counts only when the second line is not all capitalised words, so a stacked list of component names is not a gloss. Edge labels are not read by this rule.
- A meta reference needs a complete phrase. The nouns are diagram, flowchart, figure, chart and graph. The phrases are:
  - "the" or "this", a noun, then above, below, shows, illustrates or depicts;
  - "see the" and a noun;
  - "as shown", "as illustrated" or "as depicted", then "in the" and a noun;
  - "in the", a noun, then above or below.
- The restatement check uses the nearest paragraph before and after the diagram. It reports once, on the first paragraph. It measures overlap only, which is why it is a suggestion.

The spike behind these numbers (`slopvac-8l4.10.1`) had 37 usable human Mermaid blocks, 82 draw.io files, 61 LLM Mermaid diagrams and 60 hand-labelled diagrams from one annotator. Precision and recall on that sample are in the module documentation of `signals.rs`.

## Supported syntax

| Format | Read | Not read |
|---|---|---|
| Mermaid | Flowchart or graph, sequence, class, state and ER diagrams. A state note or an `accDescr { … }` block over several lines is one label. | Other diagram types. A label that spans lines in any other place. A node with no shape, which renders its id. |
| PlantUML | `@startuml` diagrams: sequence, class, state, activity and the component family. | Other `@start` types, such as mindmap and gantt. Usecase shorthand such as `(Login)` and `:Actor:`. |
| draw.io | Plain XML, compressed pages, `.drawio.svg` and `.drawio.png`. A label with entities or HTML is read as converted text. | A DOCTYPE with an internal subset, which is malformed. |
| Excalidraw | `.excalidraw` JSON scenes and `.excalidraw.png`. Text bound to an arrow is an edge label, text bound to another shape is a node label, and free text is a text box. Frame names are groups. | Deleted elements. |

A PNG is read only when it embeds a draw.io, Excalidraw or PlantUML source in a text chunk. The diagram rules read the labels of fenced Mermaid and PlantUML blocks, and of those PNG sources, not a standalone diagram file. See [Lint binary inputs](binary-inputs.md) for the PNG limits and status codes.
