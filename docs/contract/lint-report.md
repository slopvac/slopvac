# Lint report schema

`slopvac lint --format json` writes one report that validates against
[`schemas/v3/lint-report.schema.json`](../../schemas/v3/lint-report.schema.json).
This page states what the schema cannot: where each 2.x key
went, and the rules a consumer relies on. Field descriptions live in the schema.

## Read a report

An integer field of a report, such as a line, a column or a count, follows the [whole-number rule](README.md#whole-numbers): a reader takes `3.0` as `3`.

- `schema_version` is 3. Lint JSON jumps from 1 to 3, so no report carries 2.
- JSON escapes: all JSON that slopvac writes through its shared writer spells some code points as lowercase `\uXXXX` escapes. The writer covers `lint --format json`, `codeclimate`, `rdjsonl` and `sarif`, `lint --explain-config --format json`, and the JSON of `rules`, `explain`, `doctor` and the `plugins` commands. The escaped code points are the C1 controls (U+0080 to U+009F), U+061C, U+200E, U+200F, U+2028, U+2029, U+202A to U+202E and U+2066 to U+2069. The C0 controls, the quote and the backslash are escaped as JSON requires. The text outside those characters is written as is. A JSON parser reads back the exact string, and a terminal or editor shows the escape instead of its effect. SARIF also keeps its percent-encoded artifact URIs, and a locator keeps its `%XX` form (see [Locator](#locator)).
- `plugin_scores` is an optional field of a document in the 3.0.0 schema, present only when the config routes a scorer. It lists one entry per scorer with `hook` and `status`, plus `score` when one was accepted and `min` when one is set. The status is `scored`, `below-min`, `missing` or `failed`. A reader that does not use scorers may skip the field, but a failed gate or an exit 2 can come from it, as follows. A `failed` status makes the run exit 2. A `missing` status makes it exit 2 only when `min` is set. A `below-min` status makes it exit 1, or 2 when the run is incomplete. A file read in segments, through a binary extractor or an `extractor` hook, is scored once. The scorer reads the segment texts in reading order, joined by a blank line, with each finding's span in that text. A file read with no text is scored on empty text, so a `min` can fail it. A file whose extraction failed is not scored.
- Consumers must branch on `notices[].code` and `unchecked[].code`, never on the message
  text. A code keeps its meaning for the whole 3.x line. Codes are kebab-case.
- Extractors share four codes: `extract-unsupported`, `extract-malformed`, `extract-budget`
  and `extract-output-invalid`. Unsupported content inside a supported input, such as a
  Mermaid `gitGraph` block or a PlantUML mind map, is a root `notices` entry with the code
  `extract-unsupported` and level `info`. The notice leaves the run complete and does not by
  itself change the exit status: a run that is otherwise complete and passing exits 0. Malformed
  content (`extract-malformed`) and content over a limit (`extract-budget`) are `unchecked`
  entries at level `warning`. They make the run incomplete and exit 2.
- An unknown diagram type in a recognized fence, such as `gitGraph` or `@startmindmap`, is
  unsupported. A broken diagram of a type slopvac reads, such as an unclosed `@startuml`
  block or Mermaid front matter that never closes, is `extract-malformed`.
- A diagram that no diagram rule reads, such as a `mermaid` fence in a run with no diagram rule on, is an `unchecked` entry with the code `diagram-unchecked` at level `warning`. The run is incomplete and exits 2. A fence with the info string `drawio` is a code block, not a diagram. The diagram rules ship on at each rule's level, so by default a diagram fence is read and adds no `diagram-unchecked`. A `categories` entry of `off` turns off the diagram signal rules, the rules that read the fence, and the fence is then `diagram-unchecked` as this item says. It does not turn off the three diagram judgement rules, since a category level never reaches a judgement rule (profiles.md, section 1, "Judgement rules"); a `rules` entry of `off` does. A fence that an active diagram rule reads adds no `diagram-unchecked`.
- Content that slopvac skips counts toward no score and no gate. The report shows that it
  was skipped, through the `extract-unsupported` notice.
- Three cases exit 2 although the input may be valid. A whole input that the user names in a
  format `lint` does not read is `input-unsupported`: EPUB, PDF, an SVG file (a plain `.svg`
  or a `.drawio.svg`) and a standalone diagram file such as `.drawio` or `.mmd`. An encrypted
  or password-protected container is an error. A PNG whose name promises source but holds
  none, `.drawio.png` or `.excalidraw.png`, is `binary-no-source` in `unchecked`. A plain
  PNG with no source is not an error. It is an info notice `binary-no-source` and does not
  by itself change the exit status.
- `extract-output-invalid` belongs to first-party extractors only. The result of a failed
  third-party plugin is `plugin-output-invalid`.
- `slopvac_version` names the tool build. It does not signal a schema change.
- Binary extraction adds root notices. Skipped content inside a binary document is an
  `info` notice `extract-unsupported`, never an `unchecked` entry, and it does not change the
  exit code. Every machine output format carries it, as section Root notices in other
  formats says. The language server lints no binary container, so it shows no
  `extract-unsupported`: it shows one `lsp-binary-unchecked` warning on the document.
  [plugin-protocol.md section 5.5.4](plugin-protocol.md#554-outcomes)
  defines it and the other binary codes.
- The schema is strict, because it is the producer contract. Slopvac writes only reports
  that validate, and its own tests check that. A consumer must ignore unknown fields, as
  [the field policy](policies.md) requires, so a later 3.x release can add keys. Keys that
  start with `x-` are reserved for extensions and have no meaning.
- Minor releases add keys and codes only. A removal or a type change waits for 4.0.
- `line`, `column`, `end_line` and `end_column` are the display position. `span` is the
  byte range, from [`Span`](../../schemas/v3/common.schema.json#/$defs/Span). A finding
  with no source range, such as a document-wide metric, omits `span`, `end_line` and
  `end_column` together. A metric that measures a sentence or a paragraph reports the span
  of that unit, with its text in `matched_text`. The noun-stack metric reports the
  byte range of the longest stack inside the sentence.
  When such a finding also has no origin, it has column 1 in `json`, and other formats follow
  [the rule for a finding without a span](positions.md#a-finding-without-a-span). A
  binary-extracted finding follows the [binary-host rules](positions.md#binary-hosts).
- `fix.edits` hold [`Edit`](../../schemas/v3/common.schema.json#/$defs/Edit) values.
  Their byte ranges address the original text and never overlap.
- `gate` is the verdict for one document under its profile. Exit codes still come from
  the run: 0 passes, 1 means that a gate failed, 2 means that the run was incomplete.
- The document `score` and the `max_total_per_100_words`, `max_errors` and
  `max_warnings` gates count the findings of the categories that have a positive weight.
  The findings of a category with weight 0 stay in the report and count toward none of
  them. When no category has a positive weight, all findings count, as in 2.x, so the
  gates fail closed.
- A document of fewer than 60 words has no density, as in 2.x. The `max_total_per_100_words`
  gate and the category density budgets never fail it, and its score counts findings, not
  density. The other gates still apply. For a document under 60 words, each `per_100_words`
  value in that document record is 0 and no density budget applies.
- `summary.passed` is the verdict for the run. It is true only when the run is complete
  and every document passed its gate, so it is true exactly when `lint` exits 0. An
  incomplete run, which exits 2, reports `false`, also when it linted no document.
  With `--out`, the saved file records the verdict of the lint run. If slopvac then fails
  to print the line that names the file, the run exits 2, and the file keeps its verdict.
- With `--fix`, slopvac writes the safe fixes to each file first and then lints the file
  as it is after the write. The report describes the fixed file, and the findings that
  remain decide exit 0 or 1. A file that the fix refuses to write, such as a file outside
  the project root, stays unchanged and does not appear in `documents`. The report
  carries a `warning` notice with the refusal code, such as `fix-outside-root`, and the
  file's path, and the run exits 2.
- In code-comments mode, `--fix` edits comment text only, and only in Go when the build
  links the Go grammar. A comment in any other language gets no fix, Rust included:
  slopvac checks a fixed file by reading it again with the same lexer, so a lexer that is
  not total cannot catch its own errors, and the Rust lexer is not total. A Go comment fix
  applies only when each of its edits:
  - stays inside one run of comment text and writes some text: a deletion is never
    offered or applied;
  - does not start at the first character of a comment's text, or of a paragraph of a
    group of `//` lines, so the first word of a comment keeps its form;
  - writes no line break, `/*` or `*/`, and makes or removes no `/*` or `*/` with the
    character on each side of the edit;
  - has no quote character (`'`, `"` or a backtick) right before or right after it,
    because a comment can quote text that the code beside it matches: `'newer version'`
    keeps its words. A quote further from the edit does not hold it back;
  - writes over no `or newer` or `or older`, in any case, because a number before it need
    not be a version: `shard 2 or older backups` keeps its words. A fix of `newer` or
    `older` alone still applies;
  - leaves alone inline code, code blocks, links, Go toolchain directives, every comment
    group with an example output line (`Output:` or `Unordered output:`, in any case),
    every comment before the last `"C"` in Go code, which can hold a cgo preamble, and
    every comment with a generated-file marker, a line that matches
    `^// Code generated .* DO NOT EDIT\.$` as `ast.IsGenerated` reads it;
  - edits no comment line that starts with `// Code generated` and a space, before or after the fix,
    so a fix neither changes nor makes a generated-file marker.

  A fix that would make a directive or an example output line on its own is dropped, even
  when another fix on the same line would hide it. Slopvac reads the start of each comment
  line for that check from its first 256 bytes. When those bytes cannot settle where the
  line starts, as with a first word of 300 characters, every fix on that line is dropped
  with no notice. The other lines of the file keep their fixes.
  Slopvac reads the fixed file again and checks that the comments keep their places and
  shape, that the code bytes match, and that no directive, example output line or
  generated-file marker is new or changed. A fix that fails is dropped. When a file holds
  a NUL or a carriage return outside a CRLF, when the Go grammar finds an error in it,
  such as an unclosed string, or when the checks pass their budget, no comment fix of the
  file applies and the file keeps all its bytes. `--fix` then reports one
  `fix-comment-unverified` notice at level `info` for it. The Go grammar is looser than
  the compiler: it accepts a statement at the top level, and reads an unclosed `/*` after
  an operand as a division, so a file that does not compile but parses still gets its
  fixes.
- A report carries only fixes that `--fix` would apply one at a time. Each reported fix
  is eligible on its own, not a promise that all of them apply together: when the edits
  of two reported fixes overlap, `--fix` applies the first one in report order and skips
  the other.
- In code-comments mode, a core rule keeps its fix only when this list names it. Every
  other core finding reports with no fix, because its replacement can change what a
  comment says about code. A fix from a plugin pack applies.
  <!-- comment-fix-allowlist -->
  - `core:prose-craft.versions`
  - `core:terms.casing`
- `--out` with `--fix` takes the report. Slopvac still writes the fixes to the files in
  place.
- `--out` must name a file apart from every lint input. When `--out` names a file that a
  target reaches, by any path to it, such as `./a.md`, `missing/../a.md`, a symlink or a
  hard link, the run exits 2 with `out-names-input`, with or without `--fix`. Standard input
  redirected from the file counts too. Slopvac refuses before it writes anything: no fix and
  no report, so the input stays unchanged. A path that the command line names is refused
  even when the config does not load or the run rejects the file. With `--format json`,
  stdout carries the incomplete report with the refusal as its notice, and the `--out` file
  is not written. An `--out` file that does not exist yet names no input. Take an `--out`
  path that slopvac cannot examine for a reason other than a missing file, such as a
  directory it may not search or a path under a regular file. It stops the run with exit 2
  and `output-failed`, before any file is linted or fixed. A failed probe of an operand, of
  standard input or of a discovered input stops the run with `input-unreadable`. Only a
  missing file, or a glob operand with a name over the limit, defers an operand: the report
  compares it after discovery.
- `--fix` with `--stdin` is a usage error (`usage`). The run exits 2 with empty stdout and
  leaves the files as they were.

## New in v3

These keys have no 2.x counterpart.

- Root: `notices`, replacing `notes`.
- Document: `genre` with its `reasons`, `contexts_seen`, `config_sources`
  ([`ConfigSource`](../../schemas/v3/common.schema.json#/$defs/ConfigSource)) and `gate`.
- Finding: `plugin`, `span`, `end_line`, `contexts`, `fix` and `provenance`
  ([`RuleProvenance`](../../schemas/v3/common.schema.json#/$defs/RuleProvenance)),
  the optional `origin` (see [Finding origin](#finding-origin)) and the optional `why`,
  which repeats the rule's `why` ([rules.md](rules.md#what-and-why)) and is absent when
  the rule states none.
- Finding `help_url`, optional: the rule's documentation page, the address that SARIF
  reports as `helpUri`. A finding of a rule in the built-in plugin `core` carries it. A
  finding of another plugin's rule does not, and a build with no docs address omits it.
  A rule id has one link in the JSON report and in SARIF: the category of the rule's first
  finding in the report decides it. A stored report that repeats an id in another category
  still gets one address in those two formats, the one SARIF gives as `helpUri`. The
  `rdjsonl` format builds its link for each finding from that finding's own category, so a
  stored report with a repeated id can show two addresses there.
  Adding it is an additive change within schema 3.

## Notice data

A notice may carry `data`, a JSON object whose values may be any JSON value, nested objects and arrays included. A notice with no details
omits it. Each notice code documents its own keys, and a consumer must ignore keys it does not know. For each code in the tables below, the schema declares the documented keys and their types. For any other code, the schema does not constrain the keys.

These codes list rule ids in `data.rules`, an array of strings in sorted order:

- `rule-kind-not-implemented`
- `rule-style-not-implemented`
- `comment-rules-not-run`
- `comment-rule-named-not-run`
- `cases-rule-unchecked`

`extract-unsupported` has these keys:

| Key | Meaning |
| --- | --- |
| `data.document` | The path of the document that holds the skipped content, as shown in the report. |
| `data.kind` | What was skipped. For skipped diagram content, the format of the diagram, such as `mermaid`, `plantuml`, `excalidraw`, `drawio`, `drawio-svg` or `drawio-png`. For content that a binary extractor skipped inside a container, the name of the container member, such as `word/embeddings/oleObject1.bin`. |

`diagram-unchecked` has these keys:

| Key | Meaning |
| --- | --- |
| `data.kind` | The format of the diagram, with the diagram formats that `extract-unsupported` lists, and never a part name. |
| `data.line` | The one-based line of the opening fence. Absent for a diagram file. |

`input-unsupported` as an `unchecked` entry of a document has this key:

| Key | Meaning |
| --- | --- |
| `data.format` | The format of the whole input, which no extractor reads. It is a format id from [plugin-protocol.md, section 5.5.1](plugin-protocol.md#format-ids), such as `docx` or `drawio-png`. Slopvac does not read `epub` and `pdf`, so they are values too. |

The same code as a root notice marks a named input that no reader takes, such as `book.zip`. That notice carries no `data`.

`review-model-same` and `review-model-reported-mismatch` locate a model. A notice carries no `path` and no document text. The keys of each code:

| Key | Codes | Meaning |
| --- | --- | --- |
| `data.author` | `review-model-same` | The author model name. |
| `data.author_source` | `review-model-same` | Where the author model came from: `flag`, `config` or `none`. |
| `data.reviewer` | `review-model-same` | The reviewer model name that matches the author. |
| `data.reviewer_source` | `review-model-same` | Where the reviewer model came from: `flag`, `config`, `provider` or `reported`. |
| `data.requested` | `review-model-reported-mismatch` | The reviewer model the review asked for. |
| `data.requested_source` | `review-model-reported-mismatch` | Where the requested model came from: `flag` or `config`. |
| `data.reported` | `review-model-reported-mismatch` | The model the provider reports. |
| `data.items` | `review-model-same`, `review-model-reported-mismatch` | The payload items the reported model covers, as an array of `{role, line}`. Present when `reviewer_source` is `reported`, and always on the mismatch notice. |

A model name the provider reports is carried in `data.reported`, and in `data.reviewer` when `reviewer_source` is `reported`, in its single-line escaped form, so the value never spans lines.

An `items` entry has the `role` of the payload item (`changed`, `added`, `dropped`, `original_document` or `revised_document`) and its `line`. The line sits in the revision, except for `dropped` and `original_document`, which sit in the original. `items` has at least one entry.

`extract-budget` has these keys:

| Key | Meaning |
| --- | --- |
| `data.budget` | Name of the cap that stopped extraction. |
| `data.limit` | The integer limit, in the unit of that cap. |

`data.budget` takes one of these values:

| Value | Unit of `data.limit` |
| --- | --- |
| `segments` | Count of segments. |
| `part` | Unicode code points. |
| `locator` | Unicode code points. |
| `text` | UTF-8 bytes of extracted text. |
| `in-flight` | Bytes. |
| `fragments` | Count of extracted fragments. |
| `retained-bytes` | Bytes of fragment locations and converted text. |
| `inflated-bytes` | Bytes inflated from the compressed draw.io pages of one file. A page over the limit reports this name, also when the draw.io file is embedded in a PNG. |
| `xml-nodes` | Count of XML nodes in one draw.io file, or in all XML parts inspected during extraction of one OOXML or ODF container. |
| `xml-attributes` | Count of attributes on one XML element, in a draw.io file or in one OOXML or ODF part. |
| `xml-namespaces` | Count of namespace declarations in one OOXML or ODF part. |
| `xml-depth` | Levels of element nesting in one OOXML or ODF part. |
| `xml-bytes` | Bytes of one OOXML or ODF XML part. |
| `input` | Bytes of the OOXML or ODF input file. |
| `zip-entries` | Count of ZIP entries in the central directory. |
| `zip-directory` | Bytes of the ZIP central directory. |
| `entry` | Bytes read from one ZIP entry. |
| `container` | Bytes read from all entries of one OOXML or ODF package. |
| `zip-ratio` | The largest ratio of inflated to compressed bytes of one ZIP entry, as n for n to 1. |
| `png-chunks` | Count of chunks in one PNG. |
| `png-chunk` | Data bytes of one PNG text chunk. |
| `png-inflated` | Bytes inflated from the compressed PNG text chunks of one file, including an Excalidraw scene compressed inside a chunk. |
| `deadline` | A cooperative budget, in milliseconds, for one document of a first-party extractor. The extractor checks it before each part of an OOXML or ODF container that detection or extraction reads, and stops at the first check after it passes. One part can run past it, so it is not a wall-clock cap. |

The names from `fragments` to `deadline` come from the native extractors, and [threat-model.md, section 5.6](threat-model.md#56-limits-for-binary-containers) lists the limits.

The plugin wire budgets of binary extraction are `segments`, `part`, `locator`, `text` and `in-flight`; the [`BinaryBudget`](../../schemas/v3/plugin-protocol.schema.json#/$defs/BinaryBudget) enum in the plugin protocol schema lists them. A frame overflow is not a budget breach: it is the protocol error `message-too-large`.

The list of budget names can grow in a later 3.x release, so a consumer must handle a
name it does not know. The plugin protocol's error `data` for the same code uses the
same keys.

`config-budget-exceeded` has these keys:

| Key | Meaning |
| --- | --- |
| `data.budget` | Name of the config cap that the load passed: `extends-depth`, `extends-files`, `extends-bytes`, `extends-applied-bytes`, `file-blocks`, `index-extra`, `plugin-sets` or `plugin-hosts`. |
| `data.limit` | The integer limit, in the unit of that cap. |
| `data.path` | The config file at which the budget tripped, relative to the root, or `<external>/<file name>` outside it (policies.md, sections 1.7 and 1.9). Never an absolute path. For the `extends-*` budgets it is the file whose `extends` entry passed the limit; for `extends-depth` that is the last file accepted, because its own entry would nest too deep. For `file-blocks` and `index-extra` it is the file that holds the entries. For `plugin-sets` it is the config of the first input left out. |

`context-budget-exceeded` has the same three keys. `data.budget` names a document budget from policies.md, section 1.9, such as `tags`, and `data.limit` is in the unit that section gives for it. `data.path` is the document as the report shows it.

`rules-budget-exceeded` has the same three keys. Its `data.budget` names a plugin budget from policies.md, section 1.9. The budgets `plugin-files`, `plugin-entries`, `plugin-bytes` and `rule-entries` count one plugin. The budgets `plugin-run-bytes`, `plugin-run-rules` and `plugin-run-pattern-bytes` count every plugin of every config of the run. A plugin that two configs load counts once for each, and the built-in core counts once for the run. The JIT allowance is shared too, and a pattern past it runs on the interpreter instead of being refused. Its `data.limit` is in the unit that section gives for the budget. Its `data.path` is the directory of the plugin whose load crossed the budget, or for `rule-entries` the rule file. The path is relative to the root, or `<external>/<name>` outside it, such as a plugin in the store. The built-in core has no directory, so its refusal can leave out `data.path`.

The budget keys appear wherever the code appears: on a notice, on an `unchecked` entry and on an error. They are not only notice data. At present, the rule loader fills them on its error, and the report carries them for `config-budget-exceeded`.

`config-unknown-rule` is a `warning` notice. It does not make the run incomplete and does not change its exit status. A config layer named a rule id that no rule has. This notice covers a rule that 3.0 removed. The notice has one entry for each place that names the id. Its `path` is the config file, relative to the root, or `<external>/<file name>` outside it. The notice has these keys:

| Key | Meaning |
| --- | --- |
| `data.rule` | The id as the config wrote it, qualified or bare. |
| `data.line` | The one-based line of the key. Absent without a line. |
| `data.column` | The one-based column of the key. Absent without a column. |

`config-renamed-rule` is an `info` notice. It does not make the run incomplete and does not change its exit status. A config layer, a front-matter `rules` entry, an `slopvac-allow` directive, a `--disable` or `--category` value or an `explain` argument named a rule id that 3.0 renamed, and slopvac read it as the new id. The renamed ids are those of the three rules merged into another rule (policies.md, section 3.6): `core:ste-practices.word-sense-incorrect`, now `core:ste-words.word-used-outside-permitted-sense`, `core:ste-verbs.nominalized-action`, now `core:prose-inflation.nominalized-verb`, and `core:orwell.unsupported-evaluative`, now `core:prose-inflation.slop-lexicon`. An `slopvac-allow` directive that names a merged rule's old id also keeps accepting that rule's reasons: `quantified`, `defined-term-of-art` and `identifier` for `core:orwell.unsupported-evaluative`, and `api-name` and `code-span` for `core:ste-verbs.nominalized-action`. The notice has one entry for each place that names the old id. A config that several inputs share reports each key once per run. Its `path` is the config file or document, shown as for `config-unknown-rule`. A flag has no path, line or column. A table that spells the rule more than one way keeps one winner, and each loser's notice says that it was not applied. The notice has these keys:

| Key | Meaning |
| --- | --- |
| `data.rule` | The old id as it was written, qualified or bare. |
| `data.renamed_to` | The qualified id that slopvac read it as. |
| `data.line` | The one-based line of the key. Absent without a line. |
| `data.column` | The one-based column of the key. Absent without a column. |

A notice whose code this section does not list may still carry `data`. A consumer reads only the keys it knows and ignores the rest.

## Human formats

`text`, `pretty` and `full` are for people. None has a schema.

- `text` is the stable flat form. It opens with the run's lead: the verdict, then the counts of documents, errors, warnings, suggestions, notices and words. A second line gives the share of the warning budget that the findings use, such as `7% of the warning budget`. The share is the density that the gate compares with `thresholds.max_total_per_100_words`, as a percent of that budget, rounded to the nearest whole percent only at the end. That density counts each error as 1 and each warning as 0.5, in the categories with a weight above 0; suggestions count nothing. A document that passes the budget therefore never shows more than 100%. The run's lead applies the same computation to the whole run: the documents' weighted counts added together, per 100 of the run's words. The budget comes from `--max-per-100-words`, else from a config layer or the genre, else from the profile, and every profile gives one ([profiles.md](profiles.md), section 2). The second line shows the score and the findings per 100 words instead for a budget of 0 or a text of fewer than 60 words. The run's lead shows the share only when every document has the same budget. A report read back from JSON has no budget, so its text shows the score. Each document follows with the same two lines under its path, then one line per finding, `path:line:column severity rule-id message`, then its checks that did not run and its gate reasons. The run's notices end the output. The notice count includes the notices of level `info`, those of each document and those of the run. A document of fewer than 60 words shows `-` as its density. The text layout changes no `json` field. The text has no color and no padding, so its bytes depend only on the report and on `--verbose`. A program that reads human output reads `text`. `lint` prints it when stdout is not a terminal, and with `--format text`. With `--out` or `--open` and neither `--format` nor a shorthand, `lint` writes `html` instead, on a terminal or not.
- `pretty` is for a person at a terminal, and its layout is not stable: it may change in any release. It groups the findings under one header per document, which can wrap. It colors them when color is on ([policies, sections 2.1 and 2.2](policies.md#21-plain-and-no-color-output)). `lint` prints it on a terminal when the command names no format and neither `--out` nor `--open`.
- `full` is `pretty` with the source line of each finding quoted under a caret that marks the span, and its layout is not stable either. A finding that has no span or no source text prints as its `pretty` row. So does a finding whose line has a character the snippet renderer measures differently, or whose snippet would be wider than the terminal. `lint` prints it only with `--format full`; it has no shorthand.

A report that a built-in format writes with `--out` never has color or terminal padding, because a file is not a terminal. A reporter plugin (`--format plugin:<plugin>:<hook>`) is the one raw path: its `--out` file holds the plugin's `output` byte for byte, and standard output holds the `report: <path>` line (see [the reporter hook](plugin-protocol.md#52-semantics-that-every-hook-shares)).

A reporter run has two more guarantees. `--open` with a plugin format is a usage error that exits 2 before `lint` reads or fixes any input, so a refused command writes no file, `--fix` included. A timeout, an invalid result or a dead plugin exits 2 with the plugin's code, leaves standard output empty, and creates no `--out` file or changes an existing one.

With `--verbose`, `text`, `pretty` and `full` print a category table for each document, after its findings and the checks that did not run and before its gate reasons. The table has one row for each entry in the document's `categories` array, sorted by category name, with the findings, errors, warnings, findings per 100 words and score of that category. A category with no findings gets a row too.

A document of fewer than 60 words has no density, so its rows show `-` in place of the findings per 100 words. A document that the run skipped or did not finish prints the rows its `categories` array holds, and none when the array is empty. Without `--verbose` no row prints and the output does not change. `json`, `sarif` and the other machine formats do not change. In 2.x `--verbose` listed the zero rows in one table for the whole run, and the 3.x human formats have no such table, so the rows are per document.

## Finding severity in other formats

A finding has one of three severities: `error`, `warning` and `suggestion`. Each format maps them to its own vocabulary. The mapping is fixed, so a consumer that reads two formats sees the same ranking. The `Where` column names the place that carries the value.

| Format | `error` | `warning` | `suggestion` | Where |
| --- | --- | --- | --- | --- |
| `json` | `error` | `warning` | `suggestion` | `severity` of the finding. |
| `text` | `error` | `warning` | `suggestion` | The word right after the location in the finding line. |
| `sarif` | `error` | `warning` | `note` | `level` of the result. |
| `rdjsonl` | `ERROR` | `WARNING` | `INFO` | `severity` of the diagnostic. |
| `codeclimate` | `major` | `minor` | `info` | `severity` of the issue. |
| `junit` | `error` | `warning` | `suggestion` | The word right after the location in the test case's `system-out`. The case passes at any severity; only the document's `gate` case fails. |
| `checkstyle` | `error` | `warning` | `info` | `severity` of the `<error>`. |
| `github` | `error` | `warning` | `notice` | The workflow command name, as in `::error`. |

The `pretty`, `full`, `markdown` and `html` formats print the words of the `text` row.

## Root notices in other formats

Each format maps a root notice to its lowest severity, or to an informational form, with its code and its level. A `warning` notice takes the next level up. A notice is advisory. What a notice does to the outcome of a run:

- The CLI exit code does not change.
- The JUnit test case for a notice always passes, so a notice adds no failure.
- In SARIF, a `warning` notice sets `invocations[0].executionSuccessful` to `false`. An `info` notice leaves it unchanged.

A refused run, such as a config past a budget (`config-budget-exceeded`), exits 2 and writes its error on standard error. Its report carries the refusal as a `warning` notice with the refusal's code, because `warning` is the highest notice level, and `summary.passed` is `false`. A consumer reads the outcome from `summary.passed` and the exit code, not from the notice level.

A refused config writes its diagnostics on standard error as a lint run lays them out: each `-->` pointer and `help:` line on a line of its own, and a second diagnostic on the next line. Its notice carries the same parts on one line, because a text report prints a notice as one line. The pointer follows the message after a space, and a semicolon followed by a space joins each `help:` and each further diagnostic. An example: ``…accepted value --> slopvac.toml:2:11; help: use one of `strict`, `normal`, `relaxed` ``. The decoded `message` of the JSON notice holds no newline either, and its `path` names the config file.

A notice that names a file appears in all the formats below. A notice that names no file, such as `directory-entries-skipped`, appears only in `json`, `sarif`, `junit`, `markdown`, `html`, `text`, `pretty` and `full`. Rdjsonl, `codeclimate` and `checkstyle` leave it out, because each of those formats places an entry in a file. The reviewdog fork path (docs/ci/github-action.md) reads only the `rdjsonl` report, so it carries findings and the notices that name a file.

| Format | Where the notice goes | Level `info` / `warning` |
| --- | --- | --- |
| `json` | The root `notices` array. | `info` / `warning` |
| `sarif` | A `toolExecutionNotifications` entry. `descriptor.id` is the code. The entry has no location, so the path shows only where the message text names it. | `note` / `warning` |
| `rdjsonl` | One diagnostic after the findings, for a notice that names a file. `code.value` is the code, and `location` is line 1, column 1 of the path. | `INFO` / `WARNING` |
| `codeclimate` | One issue after the findings, for a notice that names a file. `check_name` is the code, and the location is line 1 of the path. | `info` / `minor` |
| `junit` | A test case in a `slopvac` suite after the documents. The class name is the path, or `.` when the notice names no file. The case name is the code and the ordinal of the notice among the notices with that code and class name, from 1, such as `extract-unsupported 2`. `system-out` holds the level, the code and the message. | in `system-out` |
| `checkstyle` | An `<error>` in a `<file>` named for the path, after the documents, with no line, for a notice that names a file. `source` is the code. | `info` / `warning` |
| `markdown`, `html` | A line in the notices list, with the level, the code and the message. | in the line |

The text, pretty and full formats print each notice as `notice[<code>]: <message>`. The `github` format prints one annotation for each `extract-unsupported` notice that names a file, after the findings: `::notice` for every level, with `file` set to the path, `line=1` and `title` set to the code. It prints no other notice.

## Finding origin

A container document, such as a Word file or a draw.io diagram, is linted as a list of
extracted text segments. `origin` names the segment that holds a match. It is optional
and absent for plain text files.

| Key | Meaning |
| --- | --- |
| `locator` | Percent-escaped address of the segment in the container. |
| `label` | Display name for people. Never an identity. |
| `segment` | Segment id, unique within the document. |
| `range` | Match range as UTF-8 byte offsets into the segment text, `[start, end)`. |
| `kind` | Optional. What the locator names: `resource` for a container part, `element` for an XML element. The set is closed. Absent when the extractor gives no kind. |

`range` uses the closed `SegmentRange` shape, not the common `Span`. A `Span` addresses
the original file bytes, and a segment range does not. `SegmentRange` takes no `x-` keys.
`start` is at most `end`, and both fall on code point boundaries of the segment text.
`matched_text` equals the segment text inside `range`.

### Positions of a finding with an origin

- `line`, `column`, `end_line` and `end_column` count in the segment text, not in the
  container. They follow the rules in [positions](positions.md) with the segment text as
  the file.
- `span` is optional. When present it is the physical byte range in the container, and
  it can be wider than the match, for example the whole entry when the container
  compresses it. A consumer must not read it as the match. The existing rule still ties
  `span` to `end_line` and `end_column`.
- A finding with an origin carries no `fix`. The schema rejects a finding that has both,
  and the `slopvac-model` type refuses to decode or serialize one. An edit addresses
  container bytes, which the linter cannot rewrite. See
  [Binary hosts](positions.md#binary-hosts).

### Locator

- A locator is opaque. A consumer compares two locators byte for byte after JSON
  decoding, and treats each as a whole string without parsing, normalizing or case-folding.
- Escaping: these characters are written as `%XX` for each of their UTF-8 bytes, with
  uppercase hex: `%`, controls (U+0000 to U+001F, U+007F to U+009F), U+2028, U+2029,
  bidirectional marks (U+061C, U+200E, U+200F) and bidirectional overrides (U+202A to U+202E,
  U+2066 to U+2069). Every other character,
  including `/`, `#`, `[`, `]`, `@` and non-ASCII text, appears as is. A `%` in a locator
  is always the start of a `%XX` escape, so the schema rejects `%zz` and `%0a`.
- Length: at most 3072 code points of the escaped form. A binary extractor sends at most
  1024 characters, and the host checks the two limits in this order. First, at most 1024
  characters as sent. Second, the escaped length at most 3072, else the document fails with
  `extract-budget` and `data.budget` `locator` (see [plugin-protocol.md section
  5.5.5](plugin-protocol.md#555-limits)). A percent sign or an ASCII control character
  escapes to 3 characters and U+2028 to 9, so a locator within the first limit can still
  breach the second. A producer that needs more shortens the path by using a stable id the
  format provides, and never truncates.
- Uniqueness: within one document, a `locator` identifies one `segment` and a `segment`
  has one `locator`. Findings in the same segment share both and differ in `range`. Each pair of
  segments has distinct locators and distinct ids. JSON Schema cannot check this across findings, so the
  producer validator enforces it, and a consumer may rely on it.
- The `label` holds at most 256 code points, with the same forbidden characters but no
  escaping. A segment id matches `^[A-Za-z0-9][A-Za-z0-9._-]{0,63}(?![\s\S])`.

### Stability

Take the same container bytes, the same extractor and the same `schema_version`. A
document then yields the same segments, with the same locators, segment ids and ranges,
on every run and platform and in any order of work.

A producer prefers an id that the format stores, such as a Word `w14:paraId`, over a
position. The locator grammar of a format is frozen for the whole 3.x line. A change
waits for 4.0.

A locator can differ between two versions of the container. An example is a paragraph
inserted before a position-based locator.

### SARIF

[positions.md](positions.md#binary-hosts) is the authority for the rendered forms. A SARIF
result for a finding with an origin gets:

- `locations[0].physicalLocation.artifactLocation.uri` for the container file, with no
  `region`. A region would claim a position in the artifact bytes, and the segment-local
  line and column are not one.
- `locations[0].logicalLocations[0].fullyQualifiedName` set to the escaped `locator`,
  and `name` set to `label`. Its `kind` is the origin's `kind`: `resource` for a container
  part and `element` only for an XML element. When the origin carries no kind, it is
  `resource`.
- `locations[0].properties["slopvac/local"]` holding the local start and end as a pair
  of `LineCol` values under `start` and `end`, plus `"unit": "code-point"` and
  `"base": 1`. SARIF omits `end` when the finding has no extent, as in
  [positions](positions.md#binary-hosts). Lines and columns are 1-based, and the column counts Unicode code points
  from the segment line start, as in [positions](positions.md#binary-hosts). They are not
  UTF-16 code units, whatever `columnKind` a SARIF region would use.
- `message.text` repeating the text form `path!locator:line:col`. The renderer encodes
  `%` as `%25` and `!` as `%21` in the path and in the locator. A reader takes `line` and
  `col` from the right, splits the rest at the first `!`, then decodes both parts.

The `segment` id and the byte `range` stay in the JSON report. GitHub code scanning can
show no line annotation for these alerts, because the location has no region.

### Fingerprints

A fingerprint for a finding with an origin hashes the document path, the rule id,
`locator`, the start and end of `range`, and the normalized `matched_text`. Normalizing
replaces each run of Unicode whitespace with one space and removes the space at either
end. The fingerprint leaves out `span` and every position in
the container. Moving a segment inside the container, or recompressing it, keeps the
fingerprint, and editing the segment text before the match changes `range` and the
fingerprint, as it does for plain text. A finding without an origin keeps its own inputs:
the document path, the rule id, the start line and column, and the message.

`contexts` names the text context a match sits in. Comment text in a source file carries
the tag `code-comment`, singular like `prose` and `code-span`. The input mode
`code-comments` is a different thing: it selects the input surface (`--mode`, and a rule's
`applies_to.modes` in [`rule.schema.json`](../../schemas/v3/rule.schema.json)). The mode keeps
its plural spelling because it is a CLI and config value. The two spellings differ on
purpose, and no code maps one to the other.

## 2.x key dispositions

A 2.x key is `preserve`d, `rename`d or `remove`d. 3.0 has no deprecation window and no
compatibility mode, so a renamed or removed key is gone at release. Run
`tests/contract/test_lint_report_2x_keys.py` to check that this table matches the 2.x
models in `slopvac.report` and `slopvac.model`.

| 2.x key | Fate | v3 |
| --- | --- | --- |
| `LintReport.schema_version` | preserve | The value moves from 1 to 3. A reader that pins 1 rejects a v3 report, which is intended. |
| `LintReport.version` | rename | Becomes `slopvac_version`, so no one reads it as a schema version. |
| `LintReport.summary` | preserve | Unchanged. |
| `LintReport.documents` | preserve | Unchanged. |
| `LintReport.notes` | rename | Becomes `notices`. Each entry changes from a string to a Notice with a stable `code`. The key is always present, where 2.x omitted `notes` when empty. |
| `RunSummary.documents` | preserve | Unchanged. |
| `RunSummary.words` | preserve | Unchanged. |
| `RunSummary.findings` | preserve | Unchanged. |
| `RunSummary.errors` | preserve | Unchanged. |
| `RunSummary.warnings` | preserve | Unchanged. |
| `RunSummary.suggestions` | preserve | Unchanged. |
| `RunSummary.per_100_words` | preserve | Unchanged. |
| `RunSummary.score` | preserve | Unchanged. |
| `RunSummary.passed` | preserve | Unchanged. |
| `RunSummary.categories` | preserve | Unchanged. |
| `RunSummary.ai_register` | preserve | Unchanged. |
| `RunSummary.prose` | preserve | Unchanged. |
| `CategorySummary.category` | preserve | The value is the bare id for a `core` category and `<plugin>:<category>` for a category of another plugin, such as `acme:style`. |
| `CategorySummary.findings` | preserve | Unchanged. |
| `CategorySummary.errors` | preserve | Unchanged. |
| `CategorySummary.warnings` | preserve | Unchanged. |
| `CategorySummary.suggestions` | preserve | Unchanged. |
| `CategorySummary.per_100_words` | preserve | Unchanged. |
| `CategorySummary.score` | preserve | Unchanged. |
| `DocumentScore.path` | preserve | Unchanged. |
| `DocumentScore.profile` | preserve | Unchanged. |
| `DocumentScore.words` | preserve | Unchanged. |
| `DocumentScore.sentences` | preserve | Unchanged. |
| `DocumentScore.paragraphs` | preserve | Unchanged. |
| `DocumentScore.findings` | preserve | Unchanged. |
| `DocumentScore.categories` | preserve | Unchanged. |
| `DocumentScore.total_findings` | preserve | Unchanged. |
| `DocumentScore.errors` | preserve | Unchanged. |
| `DocumentScore.warnings` | preserve | Unchanged. |
| `DocumentScore.suggestions` | preserve | Unchanged. |
| `DocumentScore.per_100_words` | preserve | Unchanged. |
| `DocumentScore.score` | preserve | Unchanged. |
| `DocumentScore.ai_register` | preserve | Unchanged. |
| `DocumentScore.prose` | preserve | Unchanged. |
| `DocumentScore.passed` | rename | Becomes `gate.passed`. |
| `DocumentScore.failure_reasons` | rename | Becomes `gate.reasons`. A failed gate lists at least one reason. A passed gate lists none. |
| `DocumentScore.unchecked` | preserve | Same key. Entries change from strings to Notices with a stable `code`. |
| `CategoryScore.category` | preserve | The value is the bare id for a `core` category and `<plugin>:<category>` for a category of another plugin, such as `acme:style`. `budget` stays nullable. |
| `CategoryScore.findings` | preserve | Unchanged. `budget` stays nullable. |
| `CategoryScore.errors` | preserve | Unchanged. `budget` stays nullable. |
| `CategoryScore.warnings` | preserve | Unchanged. `budget` stays nullable. |
| `CategoryScore.suggestions` | preserve | Unchanged. `budget` stays nullable. |
| `CategoryScore.per_100_words` | preserve | Unchanged. `budget` stays nullable. |
| `CategoryScore.gating_per_100_words` | preserve | Unchanged. `budget` stays nullable. |
| `CategoryScore.budget` | preserve | Unchanged. `budget` stays nullable. |
| `CategoryScore.score` | preserve | Unchanged. `budget` stays nullable. |
| `CategoryScore.over_budget` | preserve | Unchanged. `budget` stays nullable. |
| `Finding.path` | remove | Redundant with the owning document's `path`. A consumer that needs it reads the parent document. |
| `Finding.line` | preserve | Same keys. `column` and `end_column` now follow the position rules in [positions.md](positions.md). `end_column` is present only with `span`. |
| `Finding.column` | preserve | Same keys. `column` and `end_column` now follow the position rules in [positions.md](positions.md). `end_column` is present only with `span`. |
| `Finding.end_column` | preserve | Same keys. `column` and `end_column` now follow the position rules in [positions.md](positions.md). `end_column` is present only with `span`. |
| `Finding.rule_id` | preserve | Same key. The value uses the form `<plugin>:<id>`, such as `core:orwell.not-un`. 2.x emitted `<category>.<id>`. |
| `Finding.category` | preserve | The value is the bare id for a `core` category and `<plugin>:<category>` for a category of another plugin, such as `acme:style`. |
| `Finding.severity` | preserve | Unchanged. |
| `Finding.message` | preserve | Unchanged. |
| `Finding.ai_signal` | preserve | Unchanged. |
| `Finding.matched_text` | preserve | Unchanged. |
| `Finding.replacement` | rename | Becomes `fix.edits`, a list of byte-range edits instead of one replacement string. |
| `Finding.ste_ref` | remove | Rule metadata, not finding data. `slopvac explain` prints it, and `provenance` names the plugin and source. |
| `Finding.orwell_ref` | remove | Rule metadata, not finding data. `slopvac explain` prints it, and `provenance` names the plugin and source. |
| `AiRegisterSummary.findings` | preserve | Unchanged. |
| `AiRegisterSummary.errors` | preserve | Unchanged. |
| `AiRegisterSummary.warnings` | preserve | Unchanged. |
| `AiRegisterSummary.per_100_words` | preserve | Unchanged. |

## Consumers to migrate

These 2.x readers and writers use the old keys and must move to the 3.0 keys.

- The SARIF builder in `report.py`.
- `html.py`.
- The annotation output in `pipeline.py`.

## Conformance

`schemas/v3/conformance/lint-report/` holds the corpus. `valid/multi-document.json` is a
realistic three-document report. Each file under `invalid/` fails at the pointer named in
`cases.toml`. The corpus is the snapshot: schemas generated from the Rust types must
accept and reject the same files.
