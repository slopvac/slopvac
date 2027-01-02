# Rules and categories

This spec defines the v3 rule and category files.
The schemas are [`rule.schema.json`](../../schemas/v3/rule.schema.json) and
[`category.schema.json`](../../schemas/v3/category.schema.json).
Field descriptions live in the schemas. This page states the semantics the schemas cannot.

## Files and ids

A category file holds one category and its rules.
A plugin ships many category files.
A rule can also stand alone in its own file, which then carries `schema_version`, a [whole number](README.md#whole-numbers).
A plugin cannot ship a rule that way: put it in the `rules` array of a category file, because `provides` lists category files and no rule files ([plugins.md](plugins.md), section 2).
A file that `provides.categories` lists and that holds a bare rule fails the load with `plugin-invalid`.

A rule has a local `id` ([`LocalRuleId`](../../schemas/v3/rule.schema.json#/$defs/LocalRuleId)).
Its qualified form is [`RuleId`](../../schemas/v3/common.schema.json#/$defs/RuleId):
`<plugin>:<category>.<rule>` for a rule from a category file, for example `core:prose-craft.acronym-periods`.
The schema accepts any `<plugin>:<id>`, because a plugin can report a rule with a bare id such as `core:passive-voice`.
The plugin id comes from the plugin manifest.
Built-in rules live in the reserved plugin `core`.
The plugin and category come from the manifest and the file, so a rule file does not restate them.

Every output carries the qualified id.
Configuration accepts a short name where it is unambiguous.
An ambiguous short name is a configuration error that lists the candidates.

[`RuleProvenance`](../../schemas/v3/common.schema.json#/$defs/RuleProvenance) records which plugin supplied a rule at run time.
It appears in reports and in `slopvac rules`.
It is not the same as `citation`, which is the rule author's note on where the idea comes from.
2.x called the author's note `provenance`; the converter renames it.

## Severity

[`Severity`](../../schemas/v3/common.schema.json#/$defs/Severity) has three levels: `error`, `warning` and `suggestion`.
The three levels are the only ones in 3.0.
Slopvac has no `off` level: disabling a rule is configuration and removes the rule from the run.
A rule states its shipped level. A category cap or a profile shift can lower it.
A rule cannot raise its own level above what it ships.

A judgement rule produces no finding.
Its severity is `suggestion` when present, and it declares no `exceptions` and no `cases`.
The schema enforces all three.

## What and why

A rule may state `what`, one sentence on what it flags, and `why`, one or two sentences on what the flagged text costs the reader.
Both are optional, and a plugin rule may set them too.
A judgement rule produces no finding, so its `what` says what the reviewer checks.
The house style bans a semicolon in either field.
`scripts/ci/check_rule_text.py` enforces that ban for the rule data in this repository only, the core plugin and the validation plugins.
The loader accepts a semicolon in a plugin rule.
`slopvac explain` shows the fields in the order what, why, examples, fix.
The rule's page shows them in the same order, and the site publishes a page for core rules only.
A rule with neither field keeps its fix right after its message.
Each finding of a rule with a `why` carries it in the JSON report.
The `citation` note keeps only the source and the implementation detail.

## The `match` block

`match.kind` selects the one allowed shape. Each kind forbids the payload keys of the others.

- `tokens`: literal phrases matched at word boundaries. A token matches only the form it spells: `unlock the power of` does not match `unlocks the power of`. A rule that means every form lists each one, as the core rules do.
- `pattern`: a PCRE2 regular expression.
- `substitution`: a map from a PCRE2 pattern to its replacement.
  A replacement is written by `--fix` only when it is not empty and holds no comma (`,`), pipe (`|`)
  or opening parenthesis (`(`). Otherwise the finding reports with no fix, because the text lists
  choices or holds an instruction. This condition applies to built-in substitutions, in core and plugin packs.
  It does not apply to the edits of a plugin's fixer hook, which is configured separately and can
  take a finding that has no built-in fix.
- `metric`: a counted measurement compared with a threshold.
- `structure`: a block-level check selected by name.
- `capitalization`: a capitalization style, with words exempt from it. The schema accepts the styles `sentence`, `title`, `lower` and `upper`, and 3.0 runs only `sentence`.
- `vocabulary`: a controlled-vocabulary lookup selected by name.
- `judgement`: a question for a reviewer.

`ignore_case` and `match_all_caps` belong to `tokens`, `pattern` and `substitution`.
`ignore_case` defaults to true.
`match_all_caps` defaults to false: a match written entirely in capitals is skipped unless the rule is about the capitals.

### Part-of-speech conditions

`pos` belongs to `pattern` alone. On any other kind it is an unknown key (the core loader's `rules-unknown-key`).
It lists one or more entries, and each entry tests the Penn Treebank tag of one token of a match.
PCRE2 finds each match, and the engine reports it only when every entry passes.
The finding keeps the span of the match, so `\K`, fixes and exceptions work as they do without `pos`.

```json
"match": {
  "kind": "pattern",
  "ignore_case": false,
  "pattern": "\\b(?<only>only)\\s+(?<verb>[a-z]+s)\\b",
  "pos": [
    { "group": "verb", "tags": ["VBZ"] },
    { "group": "only", "token": "previous", "not_tags": ["MD", "VB", "VBD", "VBG", "VBN", "VBP", "VBZ"] }
  ]
}
```

An entry has these keys:

- `group` names a capture group of the pattern. The compiled pattern must define it exactly once: otherwise the rule fails to load with `rules-pos-group-unknown`.
- `tags` passes a token whose tag is in the list, and `not_tags` passes a token whose tag is not.
  An entry names exactly one of the two (the core loader's `rules-pos-test-count`).
- `token` is `previous` or `next`. Without it the entry tests the token of the group.
  With it the entry tests the nearest token before or after that token, in the same prose block.
- `skip` lists the tags passed over on the way to that token, such as `RB`, `RBR` and `RBS`.
  The tagger tags `not` as `RB`. `skip` needs `token` (the core loader's `rules-pos-skip-without-token`).

The `pos` list and each `tags`, `not_tags` and `skip` list hold at least one item and no duplicate.
A list that breaks this does not parse: a plugin rule reports `plugin-invalid` with the reason `the file does not parse`, at a line and column in the rule file.

The tags form a closed set, the schema's [`PennTag`](../../schemas/v3/rule.schema.json#/$defs/PennTag): the 51 tags the English model gives, punctuation tags included.
A rule file that names another tag does not load (the core loader's `rules-pos-tag-unknown`).

`rules-pos-group-unknown` is a code in every loader.
The other ids above are texts of the core loader's messages, which name the key, group or tag as written.
A plugin pack never shows the text of its files (policies.md, section 1.7).
So `plugins validate`, `plugins test` and `lint` report each case for a plugin rule this way, and exit as for any plugin that does not load:

| Case | Code | Where | Reason |
| --- | --- | --- | --- |
| The pattern does not define the group exactly once | `rules-pos-group-unknown` | The line of the rule's `id` | a `pos` entry names a group that the pattern does not define exactly once |
| Both or neither of `tags` and `not_tags` | `plugin-invalid` | The line and column of the rule's `pos` key | a `pos` entry names both or neither of `tags` and `not_tags`; name exactly one |
| `skip` without `token` | `plugin-invalid` | The line and column of the rule's `pos` key | a `pos` entry sets `skip` without `token` |
| A tag outside the set | `plugin-invalid` | The line and column of the rule's `pos` key | a `pos` entry names a tag that the English tagger never gives; use a Penn Treebank tag such as `NN`, `VBZ` or `JJ` |
| `pos` on another kind | `plugin-invalid` | The line and column of the `pos` key | a key is not one the schema defines |

Extension API 2 added `pos`. A plugin whose rules set it declares `slopvac_api = 2` or later; at API 1 the plugin does not load (`plugin-api-too-low`, plugins.md, section 2).

An entry reads the token whose source span equals the span of its group.
A group that covers part of a token, or more than one token, has no token, so its entry fails and the match is not reported.
An optional group that took no part in the match passes its entry.
When `token` finds no token, because the block starts or ends first or every token on the way is skipped, a `tags` entry fails and a `not_tags` entry passes.

The engine tags the prose of a document as the vocabulary rules read it, each prose block on its own.
It reads inline code as a run of `*` as wide as the code, and it leaves out code blocks, front matter and URLs.
A group in text the tagger does not read has no token.
The tagger runs at most once for each document, and only when a `pos` rule has a match in it, a vocabulary rule runs on it or a metric that reads tags runs.
The tags come from the model `crates/slopvac-pos/model/en.bin`, whose SHA-256 `crates/slopvac-pos/model/LICENSE-MODEL.md` records.
A new model changes what `pos` rules report.

The loader checks that each `bad` example of a `pos` rule matches its pattern.
It cannot tag a `good` example, so the case runner checks those, as it does for a metric.

A `metric` fires when the measured value stands in the stated `comparison` to `threshold`.
The comparison defaults to `gt`.
The 2.x engine measures these names: `sentence_words`, `clause_boundaries`, `paragraph_words`,
`enumerating_paragraph_words`, `lead_in_words`, `paragraph_sentences`, `syllables_per_word`,
`passive_ratio`, `hedge_per_100_words`, `abstraction_density`, `concrete_referents_per_paragraph`,
`paragraph_words_stdev`, `adjectives_per_noun`, `consecutive_bold_colon_bullets`,
`multiword_noun_words`, `coordinated_items`, `bold_spans_per_1000_words` and `dash_per_1000_words`.
3.0 measures these 12 names, and no others: `sentence_words`, `clause_boundaries`, `lead_in_words`,
`paragraph_sentences`, `enumerating_paragraph_words`, `multiword_noun_words`, `coordinated_items`,
`adjectives_per_noun`, `consecutive_bold_colon_bullets`, `bold_spans_per_1000_words`,
`dash_per_1000_words` and `pattern_per_1000_words`.
3.0 measures four of them on part-of-speech tags, for a plugin rule as for a core one:

- `adjectives_per_noun` counts adjectives per common noun, and is 0 in a document with fewer than 10 common nouns;
- `multiword_noun_words` is the longest run of nouns and adjectives that ends in a noun. A run holds words of letters and hyphens with white space between them. A plural common noun closes the run, and a quantifying adjective such as `multiple` or `other` is not part of it. A run of capitalised words inside a longer run counts as one word. So `cluster node pool settings page` counts 4, because `settings` closes the run;
- `coordinated_items` leaves out an item after the first that opens a clause (`and the new worker stopped`). Such an item starts with a subject and then a finite verb. The subject is a run of determiners, possessives, numbers, adjectives, nouns and pronouns that ends in a noun, pronoun or determiner, and adverbs, prepositions and subordinating conjunctions may come before it. A subject and verb later in an item, as in `a loader that it invokes`, leave the item in;
- `enumerating_paragraph_words` counts a sentence as a series with the `coordinated_items` count, so it changes with it.

A plugin cannot register a metric of its own. A rule that names another metric loads and passes `plugins validate`, but it never runs.
Such a rule applies to a prose document that the run lints when the rule is active and has either no genre restriction or a genre list that includes the document's genre.
For such a document the run reports the warning notice `rule-kind-not-implemented`, which lists the rule in `data.rules`, and the run is incomplete (exit 2).
For a document outside the rule's genres the run reports nothing about the rule.
Code-comments mode reports its own notices instead ([policies.md](policies.md), section 3.5).
A rule the user enabled by name gets a warning there. Any other active rule, on by default or turned on with its category, gets the info notice `comment-rules-not-run`, which leaves the run complete.
To count a phrase or construct of your own, use `pattern_per_1000_words`.
3.0 adds `pattern_per_1000_words`. It counts the matches of the rule's `match.pattern` in the document's markup, with code blocks, front matter, inline code and HTML comments masked, per 1,000 prose words, as `dash_per_1000_words` does.
Only this metric takes a `pattern`, and it needs one: a rule file that breaks either half does not load.
The pattern compiles as written: `(?i)` makes it ignore case.
A metric message may show `{lines}`, the lines of the counted matches: each line once, in ascending order, separated by commas. Past 20 lines it shows the first 20 and then `+N more`, where `N` counts the other lines.
A project replaces the `threshold` of a metric rule with `rule_thresholds` ([config.md](config.md), section 4).

`structure` and `vocabulary` rules carry no data of their own.
In 2.x the engine picks the check from the rule id.
In 3.0 the rule names it in `check`.

`capitalization` is new in 3.0.
2.x has no producer for it: `title-case-heading` is a `pattern` rule.
The engine runs only the `sentence` style. A rule whose `style` is `title`, `lower` or `upper` loads, but it never runs.
For a prose document that such a rule applies to, as for a `metric` rule above, the run reports the warning notice `rule-style-not-implemented`, which lists the rule in `data.rules`.
The run is then incomplete (exit 2), as [policies.md](policies.md), section 3.5, defines.
Outside the rule's genres, and in code-comments mode, the notices and exit follow the `metric` case above.

## PCRE2 patterns

Patterns use PCRE2 10.43 or later.
For a command that matches text, rule patterns run on the PCRE2 JIT where the platform has it, under the JIT match limit.
When the JIT reaches that limit or its stack cap, or the thread cannot build a JIT stack, the call runs again on the interpreter.
A plugin pattern whose JIT code would pass the run's JIT code budget runs on the interpreter, under its match limit.
A pattern that sets `(*LIMIT_DEPTH=…)` or `(*LIMIT_HEAP=…)` in its leading option verbs also runs on the interpreter, because the JIT ignores both limits.
The schema ([`Pcre2Pattern`](../../schemas/v3/rule.schema.json#/$defs/Pcre2Pattern)) enforces what a schema can.
The loader compiles every pattern and rejects the rest.

- No `\uXXXX` or `\UXXXXXXXX` escape. Rule data uses the literal character or the PCRE2 form `\x{XXXX}`, never `\u`. The schema rejects `\u` and `\U`.
  The converter does not rewrite 2.x data, because Python `regex` rejects `\x{...}`.
- A lookbehind needs a finite maximum length: use `{n,m}` instead of `+`, `*` or `{n,}` inside a lookbehind.
  Top-level alternatives may differ in length.
  A branch of variable length, such as `(?<=a{1,300})`, may match at most 255 characters. A fixed-length branch has no such cap.
  A pattern with a variable-length lookbehind runs on the interpreter, not the JIT.
- A plugin pattern may not hold a long repeat of one item inside a possessive quantifier, an atomic group or a lookaround, such as `(?=[a-z]*)`, `[a-z]*+` or `(?>[a-z]*)`.
  A long repeat is greedy or possessive, with no upper bound or one above 255.
  The match limit counts such a scan as one step, so one match could take time quadratic in the text.
  Such a pattern fails the load with `rules-pattern-unbounded-scan`.
  A repeat of `\X` or of a backreference counts as long at any count above one, because each one matches a run of any length.
  Use a bounded repeat such as `\s{1,3}`, a lazy one such as `[a-z]*?`, or move the repeat out of the group.
- A plugin pattern that uses syntax this check does not read fails the load with `rules-pattern-unchecked-syntax`.
  Write an octal character as `\o{12}` or `\012`, and a backreference above 9 as `\g{12}`.
  The check does not read this syntax:
  - The `x` or `U` option, as in `(?x)` or `(?U:…)`.
  - A subroutine call or recursion, such as `(?1)`, `(?&name)`, `(?P>name)`, `(?R)` or `\g<1>`.
  - A `(?[…])` extended class.
  - Outside a character class, a numeric escape of two or more digits that does not start with `0`, such as `\12`.
- The check reads the pattern as written and does not prove every pattern it passes costs linear time.
  It bounds the work at one start offset, not the retries across start offsets.
  An unanchored pattern such as `[a-z]*[!?]` can still take time quadratic in the text.
  A failing backreference compares its group inside one step, and a single `\X` scans its whole grapheme cluster inside one step.
- In 3.0 this load-time refusal is the only guard of a plugin rule pattern, and the gap across start offsets remains for rule patterns.
  The patterns of a terms file are metered instead: every search of a document spends one work budget (plugins.md, section 6).
- Only the core pack built into the binary is trusted and skips both checks.
  That trust comes only from the copy in the binary: files loaded from disk under the `core` id, and any pack source from outside the loader, are checked like any plugin.
- Named groups use `(?<name>...)` or `(?P<name>...)`.
- Case folding follows `ignore_case`. An inline `(?i)` or `(?i:...)` also works.

Substitution keys follow the same rules as patterns.

The `ALLOWED_WORDS` placeholder comes from the 2.x rule `title-case-heading`.
The 2.x loader replaced that text in the pattern with the words from the locale allow list.
In 3.0 a pattern declares each placeholder in `match.placeholders`.
The only source is `allowed-words`.
The loader replaces the placeholder with one noncapturing group of the allowed words, `(?:word|word)`, so the words never split the pattern around the placeholder.
It keeps single ASCII alphabetic words, which need no escape, and sorts them without regard to case.
A pattern that the words would make longer than 65,536 bytes, the PCRE2 pattern cap, is refused before it is built.
In a lint, a document whose `terms.allow` list does that is not checked and the run exits 2, and the other documents keep their results and their fixes.
Its `lint-failed` notice names the rule and ends with the cause, the text of `rules-pattern-too-long`: the length of the expanded pattern and the cap in bytes.
With no words the placeholder becomes `(?!)`, which never matches, so nothing is exempt.
Under 2.x the placeholder stayed in the pattern as literal text. The effect is the same.

## Scope, blocks and applicability

`scope` selects the text unit the rule sees: `prose`, `heading`, `sentence`, `body-sentence`,
`paragraph`, `document`, `raw` or `diagram-label`. The default is `prose`.
`prose` leaves out code fences, inline code, URLs and front matter.

`paragraph` reads each rendered prose block: paragraphs, headings, and the text inside list items and block quotes, where each paragraph of a loose item or quote is matched on its own. It skips the cells of a Markdown, MDX or reStructuredText table. Visible text in an HTML table cell is read, both in a standalone HTML file and in an HTML block inside Markdown.

`raw` reaches everything and is for formatting rules.
A `raw` rule matches one line at a time, without the line terminator. A raw pattern therefore cannot match across lines, and `$` (or `(?![\s\S])`) anchors at the end of the line.
`diagram-label` is the text of the labels and notes of a diagram, in a diagram file or in a fenced diagram block.
Only a diagram structure rule may use it.

A raw HTML block is checked as one plain paragraph. It has no containers and no element kinds, so the `heading`, `list`, `table` and `quote` exclusions do not reach inside it. Only its markup is excluded.

These parts of a Markdown or MDX file are markup, not prose:

- The `:::` directive markers.
- MDX `import` and `export` blocks.
- The `{#id}` attribute of a heading.
- An image-only paragraph, because the text of an image is not read.

### Scope of a diagram rule

A diagram structure rule reads one of two texts, and its `scope` names that text.
Each check reads one text:

| Text | `match.check` | `scope` |
| --- | --- | --- |
| Labels and notes of a diagram | `diagram-label-run-on`, `diagram-label-title-plus-gloss`, `diagram-note-long` | `diagram-label`, written in the rule |
| Prose next to a fenced diagram | `diagram-meta-reference`, `diagram-prose-restates-labels` | `prose`, written or by default |

Loading fails for a rule whose scope does not fit its check, so the engine never runs a rule on the wrong text.

The engine applies the rule's other fields to each hit, as it does for a lexical rule.
A `diagram-meta-reference` rule drops a hit in three places:

- a block that its `exclude_blocks` names
- inline code
- a sentence of another `text_type`

Any rule drops a hit whose matched text is in its `allowlist`.

A `diagram-prose-restates-labels` rule counts the words of both paragraphs next to a diagram and reports on a whole paragraph.
A block or a sentence cannot limit that count.
Loading therefore fails for such a rule that sets `exclude_blocks` or a `text_type` other than `any`, and of those filter fields only `allowlist` applies.
Its `contexts`, its exception detectors and the directives still apply, as they do for any rule.

A label is not in a prose block and is not a sentence.
A `diagram-label` rule therefore sets neither `exclude_blocks` nor a `text_type` other than `any`.

Each refusal has its own stable code, and the error names the rule:

| Code | Refused rule |
| --- | --- |
| `rules-diagram-label-scope-kind` | The scope is `diagram-label`, but the rule is no diagram label check: a lexical or metric rule, or a structure rule of another check. |
| `rules-label-check-scope` | A diagram label check with any scope but `diagram-label`, including the `prose` default. |
| `rules-prose-check-scope` | A check of the prose next to a diagram with any scope but `prose`, such as `diagram-label`. |
| `rules-diagram-label-field` | A `diagram-label` rule that sets a field a label cannot satisfy: `exclude_blocks`, or a `text_type` other than `any`. |
| `rules-restatement-field` | A `diagram-prose-restates-labels` rule that sets `exclude_blocks`, or a `text_type` other than `any`. |

The conditions in the `allOf` of `rule.schema.json` reject the same rules.
The conformance vectors are in `schemas/v3/conformance/rule`.
`valid/structure-diagram-label.json` is a label rule with the new scope.
One invalid vector covers each refusal.
The Rust test `conformance` checks that loading fails for each invalid vector with its code.

## Reference behavior

In three places this contract follows the native engine of 2.x, not the behavior of Vale. They are the procedural or descriptive `text_type`, a match that spans more than one line, and `match_all_caps`.

A metric finding does not follow 2.x, which put it at column 1 of a line. It carries the unit span: the span of the sentence or paragraph that the metric measured, with that source text as the matched text. The sentence metrics are `sentence_words`, `clause_boundaries`, `lead_in_words` and `coordinated_items`. The paragraph metrics are `paragraph_sentences` and `enumerating_paragraph_words`. `multiword_noun_words` reports the span of the longest noun stack inside the sentence, not the whole sentence. A document-wide metric (`adjectives_per_noun`, `consecutive_bold_colon_bullets`, `bold_spans_per_1000_words`, `dash_per_1000_words` and `pattern_per_1000_words`) has no unit and stays a point at column 1 of its line.

A word, and the class of a character, follow the Python reference as `slopvac-text` implements it. The reference is [`analyze.py`](https://github.com/slopvac/slopvac/blob/v2.18.1/packages/slopvac-lint/src/slopvac/analyze.py) at the `v2.18.1` tag, and [`metrics.md`](https://github.com/slopvac/slopvac/blob/v2.18.1/packages/slopvac-lint/docs/metrics.md) states the word-counting phases.

Part-of-speech tags are English and use the Penn Treebank tag set. The tagger is a Rust port of the tagger of the `prose` library, version 3.3.1.

`body-sentence` is a sentence that is not in a heading or a table.
It exists for `ste-procedural.condition-after-command`.
It equals `sentence` with `exclude_blocks: [heading, table]`, and the scope stays for that rule's sake.

`exclude_blocks` lists block kinds the rule must not look inside, on top of what the scope already leaves out.

`text_type` limits a rule to sentences of one STE text type. `any`, the default, does not limit it.

`contexts` gates the rule by context tag
([`ContextTag`](../../schemas/v3/common.schema.json#/$defs/ContextTag)).
`only` runs the rule on text that carries at least one listed tag.
`skip` silences it on text that carries any listed tag.
The tags are registered by taggers and are defined with the data plugins.
An unregistered tag is still a tag: it affects only rules that name it.

`applies_to` narrows the rule by lint `modes` and by `genres`.
An absent key means no restriction.
`genres` lists bare genre ids, so it names core genres only. A document of a plugin genre has the qualified id `<plugin>:<genre>`, which no bare entry matches, so `acme:g` never matches a bare `g`.

- `applies_to.genres` restricts the rule in `slopvac lint`, and in `slopvac rules --genre`. A rule that names other genres does not report on the document, and `rules --genre` leaves it out unless `--include-excluded` is given.
- A category's `recommended_for` is only a filter of `slopvac rules --genre`. It does not restrict lint. A genre counts as recommended when the category lists it or a genre it extends, so `how-to` inherits the category recommendations of `consumer`. In the text count and the Markdown headings, a recommended category still appears only when a rule in it survives the `applies_to` filter. JSON output filters `rules[]` the same way, but `categories[]` always lists the whole catalogue as metadata. Only the recommendation inherits: `applies_to.genres` still matches the requested genre alone, so a rule restricted to a parent genre stays out of the list for a child genre unless `--include-excluded` is given. A genre that extends no genre, such as `ui-copy`, lists only the categories that name it; in the shipped catalogue no category names it, so it lists no rule.
- `rules --genre` shows each rule at the level that the genre gives it: the `rules` levels of the genre chain apply, as `slopvac lint` applies them to a document of the genre. The listing has no document path, so it resolves the config at the empty path, and a path-scoped layer (`[[overrides]]`, `[[genres]]`) applies only when its `files` pattern matches the empty path, such as `**`. A document that a narrower `files` pattern matches can get another level in lint. A rule the genre turns `off` shows as `off`, and the review checklist (`--format md`) leaves out a judgement rule at `off` (profiles.md, "Judgement rules").
- In both, a bare entry matches a core genre only.

## Exceptions

An exception is a named, closed reason that a finding may be suppressed.
A suppression annotation must cite one by name.
"Reads better" is never an exception.

With `detector`, the engine drops the finding when the named detector holds at the match.
The detector is a built-in or a context tag of the same name (see [Context tags as detectors](#context-tags-as-detectors)).
Without `detector`, the exception legitimizes an annotation that cites it, and the finding stays until such an annotation suppresses it.
The converter from 2.x rules sets `detector` for three exception names, `quotation`, `negated-antecedent` and `proper-noun`, and leaves every other exception without one.
The 2.x engine resolves `quotation` itself and does not run `negated-antecedent` or `proper-noun`, so there those names only legitimize an annotation.

### Built-in detectors

The engine has five built-in detectors: `quotation`, `code-span`, `negated-antecedent`, `proper-noun` and `declared-term`.
A built-in name wins over a context tag of the same name.
A detector can remove a finding. A finding that it keeps has the span and the message that the rule gave it.
When a detector cannot reach a verdict, the finding stays.

`quotation` holds when the match lies inside a quotation in the text the rule matched in, with both quote marks outside the match.
A quotation is one of these runs of 1 to 200 characters on one line:

- `"…"` in straight double quotes. The opening mark follows no word character, `"` or `”`. The closing mark follows no white space and precedes no word character.
- `“…”` in curly double quotes, with no `”` inside. The opening mark follows no word character or `“`.
- `‘…’` in curly single quotes, with no `’` inside. The opening mark follows no word character or `‘`.

The marks pair from left to right.
A straight single quote does not open a quotation, because the same mark is an apostrophe.

`code-span` holds when the source span of the match lies wholly inside one of the spans that the parser records in `Document::code_spans`.
A match that overlaps a recorded span without lying wholly inside it stays.
The parser records these spans:

- In Markdown and MDX, each inline code span, backticks included. Code inside an image description is not recorded.
- In HTML, each `<code>`, `<kbd>` or `<samp>` element, tags included. The parser does not visit the children of a `<pre>` element, so a `<code>` inside `<pre>` is not recorded.

A fenced or indented code block, and an HTML `<pre>` element, is a block, not a recorded span.
The `prose` scope already leaves out inline code, so this detector matters to a rule whose scope reads inline code, such as `raw`.

`negated-antecedent` is for a contrast of the form `X does A; it does not B`.
It holds when the negated term of the match already appeared in one of the two sentences before the match.
The contrast then answers something the text has said, and is no invented foil.

The detector finds the negated term in the matched text, as follows:

1. The negated clause is the text after the first `;` or `,` of the match. A match with neither has no term.
2. The clause ends at the first `;`, `:`, `,`, em dash (U+2014), en dash (U+2013), `(`, `)`, `[`, `]`, `{` or `}` in it.
3. A word is a run of characters that are Unicode Alphabetic or Numeric (Rust's `char::is_alphanumeric`), `-` or `_`, with leading and trailing `-` and `_` removed, in lowercase. A run that is empty after the trim is discarded. Quote marks are not part of a word, so a quoted object such as `"YAML"` is the word `yaml`.
4. `not` must be one of the first three words of the clause, as in `not`, `it is not` or `it does not`. Otherwise the match has no term.
5. The words after `not` count up to the first clause opener: `and`, `because`, `but`, `if`, `or`, `so`, `than`, `that`, `unless`, `when`, `where`, `which`, `while`, `who`, `whom` or `whose`.
6. The term is the last counted word that is not a function word. The function words are `a`, `all`, `also`, `always`, `an`, `and`, `any`, `anymore`, `are`, `as`, `at`, `be`, `by`, `each`, `even`, `ever`, `every`, `for`, `from`, `here`, `his`, `her`, `in`, `into`, `is`, `it`, `its`, `itself`, `just`, `more`, `most`, `much`, `never`, `of`, `on`, `one`, `only`, `onto`, `other`, `our`, `over`, `same`, `some`, `still`, `such`, `that`, `the`, `their`, `them`, `there`, `these`, `they`, `this`, `those`, `to`, `under`, `very`, `with`, `yet` and `your`. In `not the old XML format` the term is `format`, the head of the closing phrase. A clause with no such word has no term.

Two words are the same term when their comparison keys are equal.
The key of a word drops one final `s` when the rest is at least three bytes long and does not itself end in `s`.
So `servers` matches `server` and `YAMLs` matches `yaml`, while `class` keeps its key and `bus` stays `bus`.
No other stemming applies.

The window is the two sentences before the match, split as `slopvac-text` splits sentences.
They come first from the text before the match in its own block.
When that text holds fewer than two sentences, the last sentences of the nearest earlier block that has prose supply the rest.
A sentence three or more back is not read, and neither is any block before that earlier block.
When the text the rule matched in is not projected prose, such as a `raw` line, the window comes only from that text before the match, and no earlier block is read.
The detector holds when a word of a sentence in the window has the key of the term.

`proper-noun` is for a lexicon word that is part of a product, feature or tier name, such as `Well-Architected` in `the AWS Well-Architected Framework`.
A capital is evidence of a name only where style does not require one, so the detector reads running prose only:

1. The text is the projection of the prose block that holds the match, or, when the rule's scope is `raw`, the line the rule matched in. For any other text, such as the joined text of the `document` scope, the detector does not hold.
2. In a heading the detector does not hold.
3. In a Title Case label the detector does not hold. The text is a label when every word of it, as item 4 reads words, that starts with a lower-case letter is a minor word: `a`, `an`, `and`, `as`, `at`, `but`, `by`, `for`, `from`, `in`, `into`, `nor`, `of`, `on`, `or`, `per`, `the`, `to`, `up`, `via`, `vs` or `with`. So a table cell, a list item or a link-only line such as `[Set Up Value-Added Tax](https://example.com)` is a label.
4. A word of the text is a run of Unicode alphanumeric characters and combining marks. Inline code, link destinations, URLs and HTML tags separate words and are not words. A URL starts at `http://` or `https://` and runs to the next whitespace, less any `.`, `,`, `:`, `;`, `!`, `?`, `*`, `_`, `~` or quote mark at its end and any `)` there that has no `(` in the URL. Those characters stay in the text, so the period of `See https://example.com. Leverage` ends the sentence. A word is capitalised when it has at least two characters and the first is upper case, so `Premier`, `AWS`, `GitHub` and `Auth0` are capitalised and `I` is not.
5. A run is two or more capitalised words in which each word follows the one before it after exactly one space or exactly one `-`. `AWS Well-Architected Framework` is one run of four words.
6. A word opens a sentence when it is the first word of the text. It also opens one when the text between it and the word before holds `.`, `?`, `!` or `:` followed by whitespace, after any closing quote, bracket, `*` or `_`. A word also opens a sentence when it is the first word of a line after block markers at the line's start, each after any indentation of ASCII spaces or tabs. A block marker is a `>`, or a bullet `-`, `*` or `+` followed by an ASCII space or tab. It can also be one or more ASCII digits and `.` or `)` followed by an ASCII space or tab. Any other character after the bullet or number, such as a no-break space, makes it text, not a marker. The marker is not a word, so in a `raw` line `1) Leverage Cloud Shell to deploy.` the word `Leverage` opens the sentence.
7. When the first word of a run opens a sentence, that word is left out of the run. The detector holds when the words left still number two or more and the match lies wholly between the start of the first of them and the end of the last.

So `Leverage Cloud Shell` at the start of a sentence keeps its finding, and so does a lone `Premier` or a lower-case `value-added tax`.
Title Case puffery in the middle of a sentence, such as `our Seamless Sync Engine`, reads as a name and the finding is dropped.
A declared term is the precise fix for a known name; this detector covers names that no terms file declares.

The rule corpus files `detector-code-span.json` and `detector-negated-antecedent.json` in `schemas/v3/conformance/rule/valid` hold the conformance vectors as `cases`, and the engine test `builtin_detectors` runs them.
The vectors of `proper-noun` are in `detector-proper-noun.json` and, for the `raw` scope, `detector-proper-noun-raw.json` in the same directory.

`declared-term` is for a heading that capitalises the name of a declared term, such as `Inspired by Vale`, or a public identifier, such as `RFC 9110 Semantics`.
It reads the text the rule matched in and finds the occurrences of the engine's declared terms in it, the project's terms and the built-in ones, by the same matching as the term-casing check.
It sets each occurrence aside and holds when the rest reads as sentence case: fewer than two capitalised words remain, or no word after the first is a plain `Xxxx` word.
It sets a public identifier aside the same way: one of the prefixes `ISO/IEC`, `CAPEC`, `FIPS`, `IEEE`, `ECMA`, `RFC`, `BCP`, `STD`, `ISO`, `IEC`, `CVE`, `CWE`, `PEP` or `JEP` in capitals, then spaces or tabs, or a hyphen, and a number.
With no declared term and no public identifier in the text it never holds.
The `title-case-heading` rule uses it.

### Context tags as detectors

A `detector` name that is not built in names a context tag.
The exception holds when a tag of that kind covers the match: the tag's span contains the whole source span of the match.
A match made of more than one source range needs a covering tag for each range.
The loader does not compare the name with the registered tags.
A misspelt name therefore loads, never holds, and every finding stays.

The core registers two sentence taggers, which emit three tags, that a rule can name as a detector or in `contexts`.
Each tags a whole sentence outside headings and code blocks, so its exception or `skip` holds only for a match inside that one sentence.
A match that starts in the sentence before, for example at its closing period, is not covered.

- `requirement` tags a sentence that states a requirement. The sentence has one of these:
  - A normative marker: `must`, `must not`, `require`, `requires`, `required`, `cannot`, `can't`, `can not`, `shall`, `shall not` or `should not`. The word `only` counts too, and so does `never` at the start of the sentence or right after `:` or `;`.
  - A negated imperative at its start: `do not`, `don't`, `avoid` or `never`.
  - A negated literal: `not`, `no`, `never`, `without`, `neither` or `nor`, then up to three words, then a backticked span, a command-line flag or a path. A flag is one or two dashes, a letter and at least one more letter, digit, `_` or `-`, so `--force` and `-vv` count and `-v` does not. A path starts with `/`, `./` or `../`.

  The tagger reads the sentence text of the projection, which masks inline code. In Markdown only the flag and path forms of a negated literal therefore match.
- `enforced-invariant` tags a sentence that says how a guarantee is enforced. It has an enforcement verb that neither of the two words before it negates: a form of `reject`, `refuse`, `deny`, `block`, `validate`, `enforce`, `prevent`, `require`, `drop`, `ignore`, `fail` or `error`, or `returns an error`. The negating words are `never`, `not`, `no`, `without`, `cannot`, `neither`, `nor` and any word that ends in `n't`. `error`, `errors`, `deny`, `block`, `blocks` and `drop` count only right after `will`, `would`, `can`, `could`, `may`, `might`, `must`, `shall`, `should`, `do`, `does`, `did`, `also`, `always` or `still`, so `will block path traversal` counts, and `the error message`, `a deny`, `error-prone` and `the firewall blocks the port` do not. Or it has a mechanism clause: `because`, `since`, `so that`, or `so` after a comma or a semicolon.
  A sentence also counts when the next sentence of the same paragraph has one of these and is about the same guarantee. A heading counts only when a sentence of the first paragraph of its section has one and is about the heading. A sentence is about the guarantee when it shares a content word with it (four letters or more, with plural and tense endings ignored, so `edits` and `edit` match) or refers back to it with a pronoun: `It` or `They` at its start, or `it` or `them` anywhere. A leading `This`, `That`, `These` or `Those` refers back only when it stands alone. The word after it is then an enforcement verb (not one of the noun forms above) or one of `is`, `are`, `was`, `were`, `will`, `can`, `also` and `always`. `This is rejected by a hook.` and `That fails the build.` point to an earlier noun. Before a new noun it is a determiner, so `This validator rejects malformed themes.` is about the validator. Enforcement of something else does not count: the second sentence of `The agent never edits the lockfile. The UI validates theme names.` does not cover the first.
- `expectation` is the second tag of the `requirement` tagger. It tags every sentence of a block under an `Expect` label, `**Expect:**` or `**Expect (negative):**`, because a negative claim is the point of that line. It is a separate tag so that a rule names it on purpose: `negative-guarantee-core` skips it, and a rule that skips only `requirement` still reports there.

The core also registers one structural tagger for this use, `table-pointer`, which emits a tag of the same name.
It tags one sentence of a table cell that says `above` or `below`, unless that sentence names a side: `to the left`, `on the right`, `at the right`, `in the left`, `to the far right`, `far left`, `rightmost`, `left-hand`, `right side`, `upper-left`, `scroll left` and the like.
Another use of `left` or `right`, as in `your right to appeal`, does not stop the tag.
The tag spans that sentence only, so a match in another sentence of the same cell is not covered.
`directional-ref` names it as a detector, so a cell may point at the text before or after its table.
A finding of another rule inside a tagged sentence lists `table-pointer` in its `contexts`.

Both taggers match without regard to case.

The core registers two more structural taggers, each emitting a tag of its own name over one block.

- `inventory-label` tags a paragraph that is only `Excluded:`, `Not included:` or `Out of scope:`, in any case, when the next block is a list item and at most 4 bytes sit between them. Those bytes fit an LF blank line and a bullet marker with its space. Without a blank line, a short ordered marker such as `1.` also fits, so that label is tagged. A label with a blank line before an ordered list, or one with a CRLF blank line, is not tagged, so the rule still reports it. The tagger sees only the blocks. The byte limit keeps a thematic break or another block between the two from passing.
  A label in a table cell, or a thematic break or a paragraph between the label and the list, gets no tag.
  `negative-inventory-core` skips it, because the list that follows is the inventory.
- `topic-heading` tags a heading whose first word is a topic gerund, written as listed: `Logging`, `Caching`, `Testing`, `Linting`, `Versioning`, `Licensing`, `Tracing`, `Profiling`, `Debugging`, `Formatting`, `Packaging`, `Onboarding` or `Troubleshooting`.
  A heading that is a task step gets no tag.
  A step sits at level 2 or deeper and meets one of two conditions.
  An enclosing heading names a procedure, in any case: `steps`, `install`, `set up`, `getting started`, `instructions`, `how to`, `walkthrough` and the like.
  Or a heading at the same level under the same enclosing headings starts with an imperative verb from a fixed list, such as `Install` or `Configure`.
  `gerund-heading` skips the tag, so `## Testing the plugin` under `# Getting started` reports and `# Testing the Rust workspace` does not.

## Test cases

`cases` follow the style of `vale test`.
The runner lints `input` with only this rule enabled.
It lints under the `normal` profile and the `reference` genre.
A rule whose `applies_to.genres` leaves out `reference` runs its cases and examples under the first genre it lists.
It lints in `prose` mode.
A rule whose `applies_to.modes` leaves out `prose` runs its cases and examples in the first mode it lists.
In `code-comments` mode the runner lints each `input` as the text of a code comment, the way lint reads the comments of a source file.
Only the rule kinds that lint runs on code comments execute there, so any other rule reports each of its checks as incomplete, with the reason `engine-rule-not-run`, and counts as unchecked.
A rule whose `applies_to.genres` names a genre that no built-in genre answers to is invalid, because no lint selects that genre.
Its cases and examples do not run.
The runner reports each such genre as an incomplete check of the rule, with the reason `context-genre-unknown` naming the genre, so the rule counts as unchecked.
This result holds even when the rule is switched off: the invalid genre wins over the level.
Any other switched-off rule reports nothing, whatever it `applies_to`.

- `want` is the finding count, or an inclusive `{min, max}` range.
- `contains` lists strings that each appear in the matched text or message of some finding.
- `absent` lists strings that appear in no finding's matched text or message.

A case needs at least one of the three.

`examples` are before-and-after pairs for the rule's documentation page.
For a mechanical rule the runner also treats `bad` as a case with at least one finding
and `good` as a case with none.
A diagram structure rule reads a diagram in a fenced `mermaid` or `plantuml` block, so its case inputs and examples hold that block.
A rule that reads the prose next to a diagram also holds that prose.

The case runner exits 1 when any case or example of a mechanically checkable rule fails, whatever else it could not check. Otherwise it exits 2 when a rule of a mechanically checkable kind was not checked, which it reports as the warning notice `cases-rule-unchecked` with the rule ids in `data.rules`. Otherwise it exits 0. Judgement rules are documentation only: they never run as cases and never change the exit code.

A judgement rule has examples and no cases.

## Category

A category is the unit users enable, disable and score by.
`weight` sets its share of the score.
A category with weight 0 counts for nothing.
When no category has a positive weight, every finding counts ([lint-report.md](lint-report.md#read-a-report)).
`max_per_100_words` is a density budget keyed by profile name.
The profile mapping in [profiles.md](profiles.md) owns what those keys mean.
Rule ids are unique within a category; the loader checks that.

## Converting 2.x rules

`scripts/contract/convert_rules_v2_to_v3.py` converts a directory of 2.x rule files. For the core categories it reads four inputs:

- the recorded 2.x YAML rules in `tests/fixtures/rules-2x/` (`--rules-dir` names another directory);
- `scripts/contract/v3_rule_overrides.json`, the 3.x changes to a converted rule;
- `scripts/contract/v3_added_rules.json`, the rules that 3.x ships and 2.x never had;
- `docs/contract/compat/removed-rules.toml`, the 2.x rules that 3.0 drops, which the converter skips.

To change a core rule, edit its entry in the overrides or added-rules file, never a category file under `crates/slopvac-plugin-loader/core/categories/` and never the recorded YAML, then run `python3 scripts/generated.py --write --only core-categories`.

```sh
python scripts/contract/convert_rules_v2_to_v3.py OUT_DIR [--rules-dir DIR] [--tiers-out FILE] [--prune] [--check]
```

It writes one `<category>.json` per category. `--prune` deletes every other `*.json` in `OUT_DIR`.
`--check` converts into a temporary directory, leaves `OUT_DIR` as it was, and exits 1 when a `*.json` file that the conversion writes is missing from `OUT_DIR` or differs by bytes. An extra file in `OUT_DIR` fails the check only with `--check --prune`, which reports it as obsolete and keeps it. `scripts/generated.py` runs `--check --prune` when it checks for drift.
`tests/contract/test_rule_conversion.py` converts every shipped rule and validates the result. The converted core category files are committed under `crates/slopvac-plugin-loader/core/categories/`. The converter regenerates them, and `tests/contract/test_rules_fixtures.py` checks them for drift.

The mapping:

- `kind` and its payload fields move into `match`. The payload keys are `tokens`, `pattern`,
  `substitutions`, `metric`, `threshold`, `comparison` and `judgement_question`.
  `judgement_question` becomes `match.question`.
- `ignore_case` and `match_all_caps` move into `match` for the three lexical kinds.
- A `structure` or `vocabulary` rule gets `match.check` set to its rule id.
- `provenance` becomes `citation`.
- `exceptions` becomes a list of named objects.
- A null `good` in an example is dropped.
- A judgement rule gets severity `suggestion`, as the 2.x loader forced.
- A missing `severity` becomes `warning`, and a missing `scope` becomes `prose`.
- The converter fails on a `\u` or `\U` escape and on an unbounded lookbehind, and names
  the rule id. It does not rewrite either. The shipped 2.x data has neither.
- The `title-case-heading` pattern gets `match.placeholders` for `ALLOWED_WORDS`. No other rule is checked, because 2.x substitutes the placeholder for that rule alone.
- A null member of `provenance` is dropped from `citation`.
- A category id outside `[a-z][a-z0-9-]*` is rejected before any output path is built.

### Tier removal

3.0 removes `tiers`.
The converter drops the field from every instance.
With `--tiers-out` it writes the 2.x per-profile dispositions as one JSON file keyed by `<category>.<rule>`.
The profile mapping carries each disposition into the legacy style for that profile (`core:legacy-strict`, `core:legacy-normal` or `core:legacy-relaxed`), and every profile's `severity_shift` is 0.
A disposition does not always become a rule entry.
An enforced checked rule needs none, and an advisory checked rule needs one only where its category level is higher.
[profiles.md](profiles.md), section 1, defines when the mapping writes an entry.
