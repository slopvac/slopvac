---
section: guides
order: 65
label: Diagram rule thresholds
---

# Diagram rule thresholds and supported syntax

The `diagram.*` rules are experimental and ship on. They check the fences of the diagram types in [What each extractor reads](#what-each-extractor-reads). A fence of another type, such as Mermaid `pie` or PlantUML `@startmindmap`, is skipped: it adds the info notice `extract-unsupported`, and the run stays complete and can exit 0. To disable one rule, set it to `off` under `[rules]`, as [Configure slopvac](configuration.md#turn-rules-and-categories-on-or-off) shows. Turning the whole `core:diagram` category off leaves no checker for a diagram, so each fence adds a `diagram-unchecked` entry, whatever its type, and the run is incomplete and exits 2. This page lists the numbers each deterministic check uses and the syntax each extractor reads. The checks live in `crates/slopvac-diagrams/src/signals.rs`, and the [rule reference](../reference/rules.md#diagram-labels-corediagram) gives each rule's severity and fix.

## Thresholds

The block below is rendered from the rule data. A test in `signals.rs` fails when the block and the code differ, so change the code and copy the block from the test's failure message.

<!-- generated:diagram-thresholds begin: the test the_thresholds_guide_matches_the_rule_data in crates/slopvac-diagrams/src/signals.rs renders this block from the rule data -->
A word is a run of text between whitespace, `<` and `>`. A token with no letter or digit is not a word. A line break separates two words and counts as none: a newline, an HTML `<br>` tag, and in PlantUML the literal `\n`.

| Rule | Reads | Fires when |
|---|---|---|
| `diagram.label-run-on` | Node, edge and group labels | The label has 7 words or more. |
| `diagram.label-title-plus-gloss` | Node and group labels | The label has 5 to 6 words. A label of 7 or more is a run-on and is not checked for a gloss. The label splits at its first separator into a name of 1 to 4 words and a gloss. The gloss has 2 words or more, and holds a comma or has 3 words or more. |
| `diagram.note-long` | Notes | The note has 6 words or more. |
| `diagram.meta-reference` | Prose beside a diagram | A phrase points at the diagram, in one of the shapes of the meta reference item in the next list. |
| `diagram.prose-restates-labels` | Prose beside a diagram | The diagram has 3 node or group labels or more and the prose has 40 words or more. At least 60% of the labels must have 60% of their content words in the prose. |

Details that change the count:

- A code token holds `` ` ``, `()` or `::`, or has `/`, `_` or `.` between two parts that each hold a letter or digit. A node, edge, group or note label with a code token is skipped by the label checks. A gathered multi-line block, such as a note over several lines, is the exception. In such a block, the words between the two line breaks around the token are not counted, and the title-plus-gloss check does not run.
- The title-plus-gloss separators are a line break, `:`, `-` with a space on each side, an en dash with a space on each side, `/` with a space on each side or `(`. The earliest one wins. A line break counts only when the text after the first break is not all capitalised words, so a stacked list of component names is not a gloss. Any lowercase word after the break, on any line, makes it a gloss. Edge labels are not read by this rule.
- A meta reference needs a complete phrase. The nouns are diagram, flowchart, figure, chart and graph. The phrases are:
  - "the" or "this", a noun, then above, below, shows, illustrates or depicts;
  - "see", "the" or "this", then a noun that ends the phrase;
  - "as", then "shown", "illustrated" or "depicted", then "in", "the" or "this" and a noun;
  - "in", "the" or "this", a noun, then above or below.
- The restatement check uses the nearest paragraph before and after the diagram. It reports once, on the first paragraph. It measures overlap only, which is why it is a suggestion.
<!-- generated:diagram-thresholds end -->

The thresholds come from the spike `slopvac-8l4.10.1`: 37 usable human Mermaid blocks, 82 draw.io files and 61 LLM Mermaid diagrams, with 60 diagrams labelled by one annotator. On those 60, precision (recall) was 0.78 (0.88) for `diagram.label-run-on`, 1.00 (0.38) for `diagram.note-long`, 1.00 (0.05) for `diagram.meta-reference` and 1.00 (0.67) for `diagram.prose-restates-labels`. `diagram.label-title-plus-gloss` was not measured alone. The sample is small and has one annotator, so every rule stays experimental. The module documentation of `crates/slopvac-diagrams/src/signals.rs` records the same figures.

## What each extractor reads

| Format | Read | Not read |
|---|---|---|
| Mermaid | Flowchart or graph, sequence, class, state and ER diagrams. A state note or an `accDescr { … }` block over several lines is one label. | Other diagram types. A label that spans lines in any other place. A node with no shape, which renders its id. |
| PlantUML | `@startuml` diagrams: sequence, class, state, activity and the component family. | Other `@start` types, such as mindmap and gantt. Usecase shorthand such as `(Login)` and `:Actor:`. |
| draw.io | Plain XML, compressed pages, `.drawio.svg` and `.drawio.png`. A label with entities or HTML is read as converted text. | A DOCTYPE with an internal subset, which is malformed. |
| Excalidraw | `.excalidraw` JSON scenes and `.excalidraw.png`. Text bound to an arrow is an edge label, text bound to another shape is a node label, and free text is a text box. Frame names are groups. | Deleted elements. |

The table lists what each extractor reads, which is not the same as what the diagram rules check. The diagram rules check only fenced Mermaid and PlantUML blocks in a document; they do not check a standalone diagram file. A PNG is read only when it embeds a draw.io, Excalidraw or PlantUML source in a text chunk. Slopvac lints the extracted label text as prose under the ordinary Markdown rules, so no `diagram.*` rule checks the embedded source and the source adds no `diagram-unchecked` entry, whatever the `diagram` category says. A fenced Mermaid or PlantUML block inside a label is the one case the diagram rules read, because it is Markdown in that prose. See [Lint binary inputs](binary-inputs.md) for the PNG limits and status codes.
