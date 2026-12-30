# Slopvac 3.0 plugins

Status: contract for 3.0. Plan: [slopvac-3.md](../design/slopvac-3.md). Decision: [0001-slopvac-3-architecture.md](../design/0001-slopvac-3-architecture.md), decision 9. Plugin protocol: [plugin-protocol.md](plugin-protocol.md). Plugin index: [plugin-index.md](plugin-index.md).

A plugin is a folder or an OCI artifact with a `slopvac-plugin.toml` manifest. "Plugin" covers both kinds:

- A **data plugin** holds files that declare rules, styles, genres, terms and taggers. It holds no code.
- A **code plugin** also holds a command that the host runs as a subprocess (plugin-protocol.md).

Each file type has a schema in `schemas/v3/`, and the schema holds the field descriptions. One command group, `slopvac plugins`, manages both kinds (section 8).

2.x has no plugins. Its rules, genres and profiles are built into the Python package. Each statement below is a 3.0 requirement.

## 1. Files

| File | Schema | Notes |
| --- | --- | --- |
| `slopvac-plugin.toml` | [`plugin-manifest`](../../schemas/v3/plugin-manifest.schema.json) | One per plugin, at the plugin root. |
| category files | [`category`](../../schemas/v3/category.schema.json) | Rule categories. |
| style files | [`style`](../../schemas/v3/style.schema.json) | Ordered presets. |
| genre files | [`genre`](../../schemas/v3/genre.schema.json) | Genres with detection signals. |
| tagger files | [`tagger`](../../schemas/v3/tagger.schema.json) | Declarative context taggers. |
| terms files | [`terms`](../../schemas/v3/terms.schema.json) | Also the format of `.slopvac/terms.toml`. |
| blocklist files | [`blocklist`](../../schemas/v3/blocklist.schema.json) | YAML, TOML or JSON (`.yml`, `.yaml`, `.toml` or `.json`; the suffix picks the format). The opt-in vocabulary check reads them. |
| `.slopvac/plugins.lock` | [`plugins-lock`](../../schemas/v3/plugins-lock.schema.json) | Written by `slopvac plugins add` and `slopvac plugins update`. `plugins sync` reads it. |

Every file carries `schema_version = 3`. Unknown keys are errors, and keys with the prefix `x-` are ignored. The manifest lists its files under `provides`. `slopvac lint` applies the rule categories, the genres and the taggers of a synced plugin, and a style of it that the config lists in `styles` (config.md, section 1.3.1). It applies the terms files of a plugin that applies to the input (config.md, section 1.3.5), and no terms file of a plugin that only a listed plugin requires. It applies no blocklist file that a plugin provides. A plugin that a config of the run lists may provide a blocklist file. Then `lint` reports the warning notice `plugin-content-not-applied` once for that plugin, and the run exits 2. `slopvac lint --explain-config` lists the same plugins and kinds, and exits 0. A path that leaves the plugin, by an absolute path, a drive letter, a backslash or a `..` segment, is invalid.

The `prime` snippets are not lint content. `slopvac prime` reads them through the same checked load as `lint`:

- The base topic loads the plugins that the config lists, and the plugins that they need.
- A named topic, such as `prime write`, shows no snippet. It loads no plugin.
- The trust, revocation, signature and provenance-floor checks apply.
- The base topic prints each snippet after the built-in guidance, under `## Plugin notes`. A label names the plugin and the file, and marks the text as data.
- When the load refuses a plugin, `prime` prints the built-in guidance only: no snippet, and no project notes from `.slopvac/PRIME.md`. Then it exits 2 under the code of the refusal.

## 2. Manifest

- `slopvac_api` is the extension API the plugin targets, apart from `schema_version`. It is an integer from 1 to 4294967295, as in the lockfile and the index. A host that implements an earlier API exits 2 and does not load the plugin.
- The reader refuses a manifest over 256 KiB. The schema cannot state that cap, because JSON Schema bounds no document size, so an otherwise schema-valid manifest over the cap still fails the reader.
- The `provides` glob limits in policies.md, section 1.9, apply when the host loads the plugin, not when it reads the manifest. An otherwise schema-valid manifest whose globs are too complex fails the load with `plugin-glob-too-complex`.
- `kind` is `data` or `code`. `kind = "data"` forbids the `[plugin]` table. `kind = "code"` requires it. The lockfile, `slopvac plugins status` and the doctor report use the same two values.
- `requires` lists other plugins with a version requirement. The host resolves them first and reports a cycle as an error.
- `slopvac_api` and `requires` repeat the values in the plugin's manifest, and `requires` keeps only the ids, each once. `plugins update` takes them from the manifest of the new version. `plugins sync` and every load of the plugin refuse an entry whose values differ from the installed manifest, with `plugin-manifest-mismatch`. A load refuses a manifest whose `slopvac_api` this slopvac does not implement with `plugin-api-unsupported`, before it compares that value with the lock.
- The `[plugin]` table embeds the [`PluginDeclaration`](../../schemas/v3/plugin-protocol.schema.json#/$defs/PluginDeclaration) fields `network`, `hooks` and `features` flat, next to `command`, `args` and `env`. The host reads the declaration from the same bytes that `slopvac plugins trust` hashes (plugin-protocol.md section 4.3). A change to any field in the table changes the hash. `env` names the environment variables that the plugin may receive; it grants none. A variable reaches the plugin only when the project's `[[plugins]]` entry for it also lists the name in `env` (config.md, section 1.3.1). The host then passes the value that the slopvac process holds. Nothing else of the process environment passes. The host adds its baseline of constants: `PATH=/usr/bin:/bin` and `LANG=C.UTF-8` on Unix, and `SystemRoot` and its `System32` directory as `PATH` on Windows. Those names cannot be granted (config.md, section 1.3.1). The manifest closes the hook entries and the `features` table, so they take only the declared keys and `x-` keys.
- `runtime` in the `[plugin]` table says how to run `command`. `native`, the default, runs it as a program. For `native`, `command` names a file of the plugin. A plugin from an archive or OCI source gets the execute bit on that file only, and the manifest in the same archive names it. A git or directory plugin keeps the modes of its source. The digest of a git plugin covers them, and so does the trust hash of a code plugin from either source. A `command` with a `.` or an empty segment makes the manifest invalid. `python` runs it as a script of the plugin in a managed Python environment, and the table then needs `python`, the interpreter version request such as `3.12`. The script path is relative with no `..` segment, backslash or leading dash, and `args` follow it. `slopvac plugins sync` builds the environment from the plugin's `pylock.toml` and its wheels, offline when the sync is offline. A build needs `uv` from an absolute `PATH` directory. Once links are resolved, both that directory and the file `uv` resolves to must lie outside the project. The directory, that file, and every ancestor of either must belong to root or the current user and must not be writable by others. A root-owned sticky ancestor such as `/tmp` is the one exception. Group write is refused, except for the `admin` group when the current process belongs to it, which covers a typical Homebrew `/usr/local/bin`. Once the interpreter directory passes its own check, a build with no such `uv` fails with `plugins-pyenv-uv-not-found`; an environment that a sync built earlier and that still passes its checks is reused without `uv`. The host then runs the plugin as `<env>/bin/python -I -B <command> <args>` (threat-model.md section 6.6). `python` is invalid without `runtime = "python"`. Both fields sit in the table, so they are part of the trust hash.
- A `native` command may be a single-file executable that carries its own runtime. The TypeScript SDK builds one with `bun build --compile`: the Bun runtime, the bundled script and the SDK's Node-API addon sit in that one file. The host runs it as any other program. The tree hash covers every byte of the file, so the trust hash covers the embedded runtime and addon too. A rebuild with another Bun release, or a change to any embedded file, needs new trust. The plugin tree, this file included, stays inside the 256 MiB expanded-size limit of threat-model.md section 5.5.
- Rule ids take the plugin id as their prefix: `<plugin>:<category>.<rule>`. The id `core` belongs to the built-in plugin, and a manifest with the id `core` is invalid (section 9). A style or genre name qualifies the same way, as `<plugin>:<name>`. Config accepts the bare name too when no other active plugin claims it, as the `Ref` definition in [`config.schema.json`](../../schemas/v3/config.schema.json) states.
- A built-in rule keeps its local id reserved when it ships off, as the spelling rule does. A config can turn it on at any time. The host refuses a synced plugin that defines a rule with the local id of a built-in rule, with `plugin-rule-id-collision`.
- A plugin and a category id together identify a category, so two plugins may ship the same bare category id. The lint report names a category of the `core` plugin by its bare id and a category of any other plugin as `<plugin>:<category>`. The `rules` and `explain` output name every category by its bare id, `core` included. A rule carries it in `category` and a category entry in `id`, and a separate `plugin` field names the plugin. Each keeps its own weight and budget in the score.

## 3. Styles

A style sets levels for categories and rules, and may bring terms. A style has no id: its name is the file name without the extension, qualified by the plugin id. A category entry is a bare level or a table with `severity`, `minimum_severity`, `max_per_100_words` and `weight`. `max_per_100_words = "none"` clears a budget that a lower layer set. 2.x had no way to unset a field, and 3.0 adds this one because a profile override must be able to drop a budget. The host applies `extends` in the order listed. Then it applies the style. When a config lists two or more styles, the last one wins. A rule entry beats a category entry in the same style.

`conflicts` names styles that must not be active with this one. When both are active, the run reports `style-conflict` as a notice with both names and uses the order rule above. Both styles stay active, and the notice is the only effect.

A load checks every style file that a plugin lists, before any config resolves a style. The check refuses a file that is not valid TOML or breaks the style schema. It also refuses a file that sets a key that only a core style may set, such as `genre_settings` (config.md, section 1.1). The run then exits 2 with the config code of the first problem, such as `config-unknown-key`, and nothing from the plugin loads. The message names the plugin and the file, and quotes nothing from the file.

## 4. Genres

A genre may extend other genres, so `how-to` can build on `consumer`. Settings merge from the lowest extended genre up to the genre itself. A cycle in `extends` is an error.

Detection scores each genre by summing the weights of the signals that match a document. A genre is a candidate when its score reaches `min_score`. The highest score wins. A tie goes to the genre listed last in the config, and then to the one with the lexically smaller qualified id. A document with no candidate gets the genre `consumer`, the 2.x default. A `[[genres]]` block in the config or a front matter genre overrides detection, and the report names the source (lint-report.md).

Signal kinds are `path` (glob over the project-relative path), `front-matter` (a key, with an optional exact value), `heading` and `text` (PCRE2 patterns). Patterns follow the PCRE2 subset of the rule schema.

The 2.x genres map to genre files with these profiles: `consumer` normal, `reference` strict, `change-comms` normal, `internal` normal, `informal` relaxed.

The built-in `decision-record` genre extends `internal`, with the `normal` profile and `min_score` 3. A path under `adr/`, `adrs/`, `decisions/` or `decision-records/` weighs 5, above the 4.5 that `internal` scores for a path under `adr/` or `decisions/` plus one of its headings, such as `Status`. `internal` scores a path under `adrs/` at 1.5 with that heading, because its path globs do not include `adrs`.

A file or directory named `adr-...` or `adr_...` also weighs 5 wherever it sits, so `docs/ADR-0003.MD` and `docs/adr-notes/use-x.md` are records; path globs match without regard to case. A numbered or dated file name, such as `0007-use-postgres.md` or `2020-10-10-use-x.md`, weighs 1.5, and so does the MADR title heading `Context and Problem Statement`: a numbered file is a record only with that heading. The other MADR headings, from `Decision Outcome` to `Negative Consequences`, are one signal of weight 1, so a numbered pull request, RFC or postmortem with MADR-style headings stays out. A record elsewhere needs front matter or a `[[genres]]` block. The genre sets `docs-discipline.history-narration`, `docs-discipline.history-internal-reference` and `prose-scope.implementation-leak` to `suggestion`, and turns `docs-discipline.internal-refs` off.

## 5. Taggers

A declarative tagger sets one context tag. Output equals what a code tagger returns: a span, the tag as `kind`, `confidence` and `evidence`. Taggers are deterministic. A tagger has `match` entries or a `when` object, never both.

A tagger with `match` sets the tag on each text unit where a `match` entry matches and no `unless` entry matches. The tag span is the whole unit, and the tagger reads nothing but the unit text.

A tagger with `when` reads document structure. `when` takes these conditions, and all given conditions must hold:

- `path` matches the file path with forward slashes.
- `front_matter` names a `key` and optionally a `matches` pattern for its value. Without `matches` the key only has to exist.
- `heading_path` matches when any enclosing heading matches.
- `admonition_title` matches the title of the enclosing admonition.
- `block_kind` is one of `heading`, `paragraph`, `list-item`, `table-row`, `code-block` and `quote`. Blocks of kind `code-block` are skipped unless `block_kind` names them.
- `sentence` matches the text of a sentence.

`scope` sets how far the tag spreads: `sentence` (the default) tags each matching sentence, `paragraph` the matching block, `section` the enclosing heading section and `document` the whole document. `scope` needs `when`, and `when` excludes `unit`. The built-in structural taggers use this shape.

A genre lists `contexts` to give every document of the genre a context tag for the whole document, at confidence 1. Genres that extend it inherit the tags. A context such as `security` comes only from a declaration like this one and never from vocabulary.

A plugin adds taggers and tags, and none of them replaces one of the core's. A load refuses a plugin when one of its taggers does any of these:

- It takes the id of a core or built-in tagger, or of another plugin tagger, in the same plugin or an earlier one.
- It sets a context tag that a core or built-in tagger sets.
- It sets a context tag that a built-in genre declares, or that the config declares for its genres.

Only ids must be unique. Two plugin taggers may set the same context tag, in one plugin or in two.

A code tagger declares in its manifest hook the `tags` it may emit. The load applies the rules above to those tags and to `<plugin>:tagger/<id>`, against core, built-in, genre-declared and declarative tags and every other code tagger, before it starts any process. A reply tag of an undeclared kind, or with a span outside the text, fails that document with `plugin-output-invalid`: the document is linted without the plugin's tags, and the code goes into `unchecked`.

The run exits 2 with `plugin-tagger-collision`, and nothing from the plugin loads. The message names the plugin and the tagger id, and holds no pattern text (policies.md, section 1.7).

## 6. Terms and blocklists

A terms entry needs `term`. The `term` must hold at least one character that is not white space. This rule does not apply to `variants`. `variants` lists spellings that checks may accept or flag and correct to `term`. `kind` is an optional kebab-case label. Any terms file, including one that a plugin ships, may hold any kebab-case `kind`. `slopvac terms add --kind` accepts only the kinds that the terms schema names and the built-in terms use: `acronym`, `database`, `format`, `framework`, `identifier`, `jargon`, `language`, `library`, `platform`, `product`, `proper-noun`, `protocol`, `runtime`, `tool` and `vendor`. Write another kind into the file by hand.

Casing has three modes:

- Default: the check matches `term` and its variants without regard to case. A match with a casing that is neither the canonical spelling nor a declared variant is a finding.
- `ignore_case = true`: any casing passes. The entry works as an allow-list entry.
- `case_sensitive = true`: only the exact spelling of `term` and its variants match. Other casings are different words and never flag. Use it for names that are also common words, such as Go, Rust, React, Windows and REST, so that `go` in running text is not a finding.

The two flags cannot combine.

The casing check matches a term only as a whole word, and a hyphen between word characters is part of the word. With the term `SARIF`, `upload-sarif` and `SARIF-based` are not matches, while `sarif` standing alone is. A hyphen with no word character on its side, as in `sarif -` or `sarif-`, does not join anything.

A term occurrence also exempts its span from the lexical rules. A lint run drops a finding of such a rule when the match lies wholly inside an occurrence of a term or variant within one block. The occurrence is a spelling that the casing winner of its slot accepts, plus any plural ending such as `s`; a possessive ending such as `'s` stays outside it. A slot holds the spellings that differ only in ASCII case, so with plain `Seamless` declared before plain `SEAMLESS`, only `Seamless` exempts. Each slot decides its own exemption, even where two slots match the same bytes. The casing check takes the longest match at a position, while the exemption falls back to a shorter spelling when the longer one does not exempt. With `GitHub` and `GitHubS` declared, the casing check flags `GitHubs` as the longer spelling, and `GitHub` plus the plural `s` still exempts the same bytes. A finding that only partly overlaps an occurrence still fires. A rule of the `raw` scope reads the whole source, but an occurrence exempts its span only inside the source of one block that the parser reports. In a block of prose that is the source of its text, cut at HTML markup. The content of an element that the prose leaves out, such as `<pre>`, `<script>` or `<style>`, is therefore not indexed, even on a line that holds prose. In code it is only Markdown fenced and indented code blocks, a fence inside an HTML block included, and reStructuredText literal blocks (`::`, `code`, `code-block`, `sourcecode` and `parsed-literal`) and doctest blocks whose lines the parser confirms. HTML `<pre>` and reStructuredText math are not exempt. Front matter and HTML elements that leave no block are not indexed either, and a table or admonition as a whole is not indexed.

- Exempt: pattern, token, substitution and capitalization rules. A capitalization finding covers its whole unit, so a term exempts it only when that unit lies inside one occurrence, such as a heading that is only the term.
- Not exempt: `terms.casing`, the vocabulary blocklist rules, and sentence- and block-level rules such as sentence length and readability.

A spelling exempts only when, with leading and trailing white space trimmed, it holds an uppercase letter or a space, such as `Well-Architected` or `HPE Synergy`. A hyphen does not join words for this test, so `well-architected` is one lowercase word. For an `ignore_case` term, both the declared spelling and the text of the occurrence must pass the test.

A lowercase single-word spelling, one that holds no white space, still drives casing but exempts no span from lexical rules. A hyphenated spelling such as `well-architected` counts as single-word. When a project, plugin or style terms file declares one, the run raises one `term-exemption-refused` info notice that lists it (policies.md, section 3.5). The notice leaves out built-in terms such as `npm`.

A terms file may also hold `patterns`, a list of at most 64 entries (`[[patterns]]` in TOML). Each entry has a PCRE2 `pattern` and an optional `description`, and a project declares its own identifiers with it, such as `\bACME-STD-\d+\b`. A pattern exempts its matches as an occurrence of a term does. A lint run drops a finding of a lexical rule when the match lies wholly inside one match of a pattern within one block. The same rules are exempt and not exempt as for a term. Matching is case-sensitive, and a match that consumes no text exempts nothing. A pattern does not drive the casing check and is not a declared term of the `declared-term` detector.

A terms pattern is PCRE2 syntax as written, in UTF mode with Unicode properties (`PCRE2_UCP`): `\w`, `\d`, `\s`, `\b` and the POSIX classes follow the Unicode properties as PCRE2 defines them. Unlike the pattern of a plugin rule, it gets no rewrite to the word class of the Python `regex` module. The two differ on a character such as `²`, a number that is not a decimal digit. PCRE2 counts it as a word character, so the terms pattern `\bm\b` does not match the `m` of `5 m²`, while the same pattern in a plugin rule matches it.

A pattern exempts whatever it matches, so a broad one hides real findings. A pattern such as `.+` or `[A-Z].*` matches a whole line or block, and then every finding of a covered lexical rule in that line or block is dropped. Anchor a pattern to the identifier it declares, as in `\bACME-STD-\d+\b`.

The reader refuses a blank pattern, a pattern that the file already lists, and a list of more than 64 entries. Every command that reads the terms files for a lint also compiles each pattern as the engine does, and so does `slopvac validate`. It refuses a pattern at load with `terms-invalid` when the pattern does any of these:

- It is longer than 8192 bytes.
- It does not compile.
- It can match an empty string, as PCRE2 reports it.
- It calls a group by recursion or as a subroutine: `(?R)` or `(?0)`, `(?1)`, `(?+1)` or `(?-1)`, `(?&name)`, `(?P>name)`, or `\g<…>` or `\g'…'` with a name or a number. The work budget does not bound the walk that PCRE2 makes of the open calls at each call inside another call. A backreference such as `\1`, `\g{1}` or `\k<name>` is not a call.
- It holds a script run: `(*sr:…)`, `(*script_run:…)`, `(*asr:…)` or `(*atomic_script_run:…)`. PCRE2 checks the whole run again each time the match leaves the group, and the work budget does not bound that check.
- It holds `\X`, an extended grapheme cluster. A grapheme cluster has no length limit, and the work budget does not bound the text that `\X` reads before it fails.

The last three checks read the pattern text. A spelling counts inside a class, a comment or `\Q…\E` too, unless a backslash escapes its first character. To match such text literally, escape that character, as in `\(\?R\)`.

`slopvac terms list --patterns` lists the patterns of the terms files that `terms list` reads, in place of the terms. It prints one line for each pattern, file by file and in the order of `patterns`, with three fields separated by a tab: the pattern, its `description` or `-` when it has none, and the terms file as the command names it. Each field is escaped as one line, by `slopvac_sanitize::line`. A backslash is doubled, and a tab, a line break or another unsafe character, such as a Unicode line separator or a bidirectional control, becomes `\u{..}`. So a pattern that holds a tab prints as `\u{9}`, and one that holds `\t` prints as `\\t`. A `::` that starts a field and every `##[` are escaped too. The command compiles the patterns of every file it reads before it prints, and a refused pattern leaves stdout empty. It keeps at most 64 MiB of rows before it prints them. A run whose rows would take more stops with `terms-patterns-too-large`, exits 2, and leaves stdout empty too. `--patterns` cannot combine with `--kind` or `--builtin`, and the command line is refused.

A refused pattern makes `lint` exit 2, as any terms file that does not load does. `slopvac validate` reports it as a problem of the file's content and exits 1. The refusal names the file and the entry by its place in `patterns`, never the pattern text.

A pattern with a nested repeat, such as `(a+)+`, or a backreference, such as `(\w)\1`, is slow: its search work can grow fast with the document. Such a pattern loads, and the work budget below bounds it. Each command that reads it warns once per run with the `warning` notice `term-pattern-slow` and leaves the exit code alone. The notice names the pattern by its place and its terms file:

- `lint` reports it once per run, however many settings groups read the file, with `path` set to the terms file;
- `slopvac validate` prints it as `warning[term-pattern-slow]`, once per run for each file and entry, however many configs and settings groups read the file;
- `terms list`, `terms check` and the other `terms` commands that only read print it on stderr, from the files that `lint` reads outside every override or the `--files` they name;
- `terms add`, `terms remove`, `terms import` and `terms suggest --accept` print it on stderr only for the file they wrote, from the text they wrote under its lock, so a file that they refuse to write gives no warning;
- `plugins validate` compiles the patterns of the plugin but does not print the warning: the plugin's patterns warn in the `lint` of a project that lists the plugin;
- the language server shows it once for each load of the config.

Every search of one document by every terms pattern spends one work budget: (256 + 128 × the patterns of the settings group) units per byte of the document, plus 1,048,576, at most 2^34 (policies.md, section 1.9, `term-pattern-work`). The cap binds near 5 MB of document for 25 patterns and near 0.5 MB for 256. A larger document keeps the budget of 2^34 units, so its searches spend less for each byte, and it is refused only when they spend more than that. A search whose work exceeds the budget leaves the document unchecked, so an exemption is never assumed. The run exits 2 with `context-budget-exceeded` and the `term-pattern-work` budget, and the message, `engine-term-pattern-work-budget`, names the pattern by its place and its terms file, never its text or a rule. A pattern that reaches a PCRE2 match, depth or heap limit leaves the document unchecked the same way. The run exits 2 with `lint-failed`, and the message, `engine-term-pattern-match-failed`, names the pattern and its terms file.

The patterns of one document may match at most 1,048,576 times in its prose, counted as each match is found; the matches of every pattern and every block share the budget. The `prose` and `document` scopes read the same prose, so a match counts once for both. The source, which a `raw` rule reads, has a budget of the same size. At the first match past a budget, the document is not checked: the run exits 2 with `context-budget-exceeded` and the `term-pattern-spans` budget (policies.md, section 1.9).

Each settings group of a run builds its own engine. Its terms files, the project's and the plugins', may hold at most 256 patterns together. The 257th pattern stops the run before the documents of that group are checked: the run exits 2 with `engine-unavailable` and the message id `engine-term-pattern-count` (policies.md, section 1.9, `term-pattern-count`). `slopvac validate` counts the patterns of the terms files that `lint` reads for each settings group of each config, the default `.slopvac/terms.toml` included. A group is the config's own `terms.files`, or the list of an `[[overrides]]` or `[[genres]]` block that sets one, as `lint` reads it for a document that the block matches. It reports the same refusal at the first file past the cap. It reads each file once per run, and its other checks and every group use that read. Only `lint` counts the plugins' patterns.

The compiled patterns of the terms files of every settings group of a run may take at most 16 MiB together, as PCRE2 reports their size. Each pattern compiles once for each group that reads its file, and the groups draw on the budget in the order they run. The first pattern past it stops the run before the documents of that group are checked: the run exits 2 with `engine-unavailable`. The message, `engine-term-pattern-bytes`, names the pattern by its place and the limit (policies.md, section 1.9, `term-pattern-bytes`). With `--fix`, the groups before it have their fixes written. `slopvac validate` sums the compiled sizes of the files whose patterns it counts, in rank order, for each settings group alone, and reports the same refusal. Only `lint` counts the plugins' patterns and the sum across groups.

`slopvac terms suggest` reads the files and directories that it is given. It walks a directory as `slopvac lint` does. The exclude lists of each file's config and of the configs that enclose it apply. It selects only the built-in prose types: Markdown, MDX, HTML, reStructuredText and plain text. It does not select a binary container such as `.docx`, or a file of an extension that a config maps to an extractor, which `lint` reads. A directory that holds only such files yields no suggestions.

The project file `.slopvac/terms.toml` and the terms files from plugins and styles merge. A term from the project file wins over a plugin term with the same text, and a plugin term wins over a built-in term with the same text.

A blocklist file holds an `entries` list (`[[entries]]` in TOML) with `word`, `pos`, `reason` and an optional `replacement`. The loader trims `word` and folds it to lowercase. It rejects a repeated word and part-of-speech pair. An entry with no reason is invalid. A style or config names blocklists under `terms.blocklists`. Only the four STE vocabulary rules read a blocklist, and the STE categories ship off, so a blocklist checks nothing until the `ste` style or a `rules` entry turns those rules on.

The `pos` value is case-sensitive and matches exactly, with no trimming. It loads as its long form. These values are valid:

- Short forms: `n`, `v`, `adj`, `adv`, `prep`, `conj`, `pron`, `art`.
- Long forms: `noun`, `verb`, `adjective`, `adverb`, `preposition`, `conjunction`, `pronoun`, `article`.
- spaCy tags: `NOUN`, `VERB`, `ADJ`, `ADV`, `ADP`, `CCONJ`, `SCONJ`, `PRON`, `DET`.

Any other value, such as `Noun`, `adp`, or `noun` with a leading space, is invalid.

## 7. Lockfile

`slopvac plugins add` and `slopvac plugins update` write `.slopvac/plugins.lock` sorted by plugin id. An entry pins `version`, `source` and `digest`, and records `kind` as `data` or `code`.

- `slopvac_api` is an integer from 1 to 4294967295. A larger value makes the lockfile invalid, as it does in the manifest and the index.
- The built-in core is never locked. A lock entry with the id `core` makes the lockfile invalid.

- A `git+https` source ends in `@` and a full 40-digit commit hash. A branch or tag name is invalid.
- The `digest` of a git source is the tree hash of the files at that commit, the hash a project directory gets. `sync` fetches only that commit and reads its files without a checkout, so no hook, filter or attribute in the repository runs. It refuses symbolic links and submodules, and it installs nothing when the tree hash differs from the lock.
- An `https://` release archive is a valid source. `http://` is invalid.
- A path source is relative to the project root. A path source that names a project directory pins that path and nothing else: the entry has no `digest`, `plugins add` writes none, and the plugin loads from the directory as it is. A data plugin therefore follows the working tree. A code plugin keeps the trust check, whose hash covers the tree (section 8, `plugins trust`), so a change to the tree needs `plugins trust` again. A lock written before that can hold a `digest` for a directory. `sync`, a run and `plugins status` ignore it, and `plugins sync` says so with the notice `plugins-sync-path-digest-ignored`, once per entry. A directory has no digest, so the revocation list never matches one by digest, not even a `digest` that an earlier lock left. An archive is identified by its digest. The list therefore matches the digest of a path source that names an archive file in the project, as it matches an OCI, `https://` archive or git digest. `sync`, a run, `plugins status` and `plugins trust` all apply that rule. `plugins sync` reads the revocation list before it reads any source, so a list that it cannot read or refresh stops it first. Then it opens the path of a path source. When the path names nothing, sync stops with the error of the missing source. When it names an archive file, sync matches the digest against the list before it reads the file. A run and `plugins trust` never read that file: they read the cached archive of the digest, whether or not the file is there. `plugins status` reads the tree installed for the digest. Each of them matches that digest against the list. The list still matches the key of a signature that an entry records, for every source. A path source that names an archive file in the project still pins the digest of the file, and a change to it is a `digest-mismatch`. To lock the changed file again, remove the entry from `slopvac.toml` and run `plugins add <id> --source <source>`, plus `--version <requirement>` when the entry set `version`.
- `signature` appears only when the host verified a minisign signature. It holds `key_id` and `not_before`, the `notBefore` time of the signed statement in UTC with a `Z` suffix. The schema rejects impossible months, days and clock values. The host rejects 29 February of a non-leap year when it parses the time. `plugins update` refuses an older `not_before` than the lockfile holds unless the user passes the downgrade flag (threat-model.md, section 5.3).
- The lockfile records no trust. `slopvac plugins trust` keeps trust apart, per content hash.
- The provenance floor: a signature binds a registry host and namespace, not a plugin id. So slopvac records a floor once `plugins sync` verifies the signature of an OCI entry, or `plugins update` or `plugins add` locks a version whose signature it verified. The floor is the id's source kind, registry host, namespace and key id for that project. The record is the per-user file `provenance.json` in the state directory, mode 0600, keyed by the canonical project root and the plugin id. `plugins sync`, `plugins trust` and `plugins update` then refuse a lock entry for that id that records no signature, has a source other than OCI, or names another registry host or namespace. Each exits 2 with `lock-provenance-downgrade` before it fetches, installs or trusts anything, and the message names the plugin and the change. The synced-plugin load, which `lint` and `doctor` run, checks the same floor for each plugin that it loads, the plugins that the config lists and the plugins they require. The check comes after the revocation check and before the pin check of the signing key, so an entry that drops its signature is refused as a downgrade, not as `sync-unsigned`. The load refuses an entry below its floor with `lock-provenance-downgrade` and exit 2 before it reads a file of the plugin, and the run gets no rule from it. The load only reads the record: it takes no write guard, creates and writes nothing, and accepts no flag. A missing record holds no floor, and a record that cannot be read or does not parse stops the load with `plugins-store-failed`. The check runs on every synced-plugin load. `prime` does not read synced plugins yet; once it does, the check covers the prime snippet load too. `plugins update` takes the repository of each entry from the lock. It therefore checks the entries in its scope under the record's write guard before it fetches anything, and holds the guard until it has recorded the new floors. Each of the three commands takes the record's write guard before its check. It holds the guard through the install, the trust record or the lock write, until it has recorded the new floors. Two commands therefore cannot both pass the check and then replace each other's floor. It records them before it writes the lock, each marking its entry as the pending successor with its digest. When the lock write fails, a plain retry whose resolution lands on exactly that successor completes and clears the mark. Any other entry is still checked against the floor. Before it writes the config or the lock, `plugins add` checks the version that it resolved against the floor of its id. It holds the guard from that check to the lock write and records the floor the same way. When that lock write fails, it puts the record back, so no floor stays for a plugin that it did not lock. With `--allow-provenance-downgrade`, any of the three commands accepts the change. `plugins sync` with the flag then moves the floor to the new entry, or removes it when the entry is not a signed OCI entry. `plugins update` with the flag moves the floor to the origin of each entry that it moves. `plugins trust` never writes the record. The flag waives the floor comparison only. Each command still reads the record first. A record that cannot be read, does not parse or has no `floors` field is refused with `plugins-store-failed` before the command fetches, installs, trusts or writes anything, and slopvac leaves it as it is. Taking the guard can create the state directory and the guard file first. A missing file is the first use, with no floors. The flag does not waive a signature either, so an OCI entry with no signature is still `sync-unsigned`. A new key id in the same namespace, as after a rotation, is not a downgrade. The floor does not stop a rollback within one origin: a lock entry edited to an older signed version from the same registry host and namespace meets the floor, and `plugins sync` installs it. Only `plugins update` refuses an older `not_before` than the lockfile holds. The floor holds only on a machine that ran the verified sync or update (threat-model.md, section 5.3 and R26).
- A run recomputes the digest of each loaded plugin that pins one. A mismatch is an error with exit 2. A path directory pins none.

## 8. Commands

`slopvac plugins` is the one command group for data plugins and code plugins.

| Command | Purpose |
| --- | --- |
| `plugins list` | Lists the built-in core and each plugin that the config names, with its kind, version and lock state. Reads local files only. It refuses the same way as `plugins status` when a locked plugin's in-place source goes through a link. With `--format json` it prints the document of section 8.1, which also lists the files each installed plugin provides. |
| `plugins add <id> [--source <source>] [--namespace <namespace>] [--index <name>] [--version <requirement>]` | Adds a plugin in one step. It appends one `[[plugins]]` entry to the project's `slopvac.toml`, locks the newest version that the entry allows and installs it. It keeps the other bytes of the file, comments and order included. The source is an `oci://` reference, a path, an `https://` archive or a `git+https://` commit. Without `--source`, it takes the source from the one listing of `<id>` in the indexes that the config names (plugin-index.md, sections 7 and 10). `--namespace` keeps only the listings in that namespace, and `--index` reads only the configured index with that name. Neither can be combined with `--source`. With no `--version`, it writes `version = "^X.Y.Z"` for the version X.Y.Z that it locks: the newest stable version of an `oci://` source, or the version in the manifest of any other source, a prerelease included. It resolves and verifies that version as `plugins update` does, writes its lock entry in place of any entry with the same id, then installs it as `plugins sync` does. A path, an archive or a commit has one version, the one in its manifest. `plugins add` reads its content as `plugins sync` reads it. The lock entry of an archive or a commit pins the digest that `sync` checks, and the revocation list can name that digest. The entry of a project directory pins its path alone, has no digest, and no digest on the list refuses it (section 7). The manifest gives the kind, the version, `slopvac_api` and `requires`. The entry records no signature. Only a path needs no network. Only `plugins trust` records trust. |
| `plugins search <query> [--index <name>]` | Searches the plugin indexes that the config names: the signed first-party index and each `[[index.extra]]` (plugin-index.md, sections 5 to 9). `--index` limits the search to one configured index. An extra index whose entries are out of order is a failed read. |
| `plugins sync [--allow-provenance-downgrade]` | Installs what the lockfile pins and verifies the digest of each entry that has one (section 7). A project directory has no digest: it is used in place, and a digest that an older lock holds for it is ignored. It refuses an entry below its provenance floor unless the flag is passed. |
| `plugins status` | Reports each locked plugin with its kind, install state, revocation state and trust state. All three come from the tree that the status inspected: the trust of a directory data plugin is looked up by the location of the directory that the inspection opened. A code plugin read in place takes its trust state from the tree hash and manifest of the inspection's one pass, so the tree is not read again. Its trust hash still covers the canonical location of the directory, as every code plugin's does: when that location does not resolve, the trust state is unknown. Any other code plugin's trust state comes from its load. When that load reads a directory in place where the inspection read an archive, the line gives `plugins-part-source-changed` in place of a trust state and the exit is 2. A read-only look at the path ends each entry, archive or directory. The path may no longer name the tree that the status inspected: another directory took the place of the inspected one, or a directory appeared where it inspected an archive. Then the line gives the same, with exit 2, in place of the trust state it read. A code plugin whose load failed gets the same look, so a load that failed on a directory that appeared over its archive also gives `plugins-part-source-changed`. The one exception is a trust state that is already unknown: it claims nothing about a tree, so the look leaves it as it is. A source that the look refuses, such as a link that appeared at the path, fails the command with `sync-failed`, as the inspection does. Each entry's directory handle is closed before the next entry is read. It refuses a plugin whose in-place source goes through a link with `sync-failed`, which names the plugin and its source relative to the lock. When a segment of that source is missing, it reports the plugin's state in the store. |
| `plugins outdated` | Lists later versions and digests from the pinned sources. |
| `plugins update [--allow-provenance-downgrade]` | Moves the lock to the newest versions that the config allows. It refuses an entry below its provenance floor unless the flag is passed (section 7). It takes each version's `slopvac_api` and `requires` from its manifest, and reports a change. It refuses a version whose `slopvac_api` this slopvac does not implement with `plugin-api-unsupported`, and keeps that entry. It stores the verified archive of each new version in the plugin store, so a later `plugins sync` needs no second download. A damaged copy that the store already holds stays in place: update uses a fresh download once and does not store it, and only `plugins sync` repairs the store. It records the provenance floor of each entry that it moves (section 7). Before it writes the lock, it prints how the declaration of each code plugin that it moves differs from the trusted one, as the list after this table says. Only `plugins trust` records trust. |
| `plugins trust <id> [--allow-provenance-downgrade]`, `plugins untrust <id>` | Records or removes trust for the trust hash of a code plugin (threat-model.md, section 5.4). The id is required: without it the command is a usage error. Before it loads anything, `plugins trust` refuses an entry below its provenance floor with `lock-provenance-downgrade`, unless the flag is passed (section 7). Before it hashes, `plugins trust` checks the installed tree against the tree hash that the lockfile expects: the locked digest for a git source, otherwise the cached artifact re-hashed against the locked digest. A project directory pins no content, so its tree has no expected hash: the trust hash covers the tree as it is, and a change to it needs `plugins trust` again. When the plugin is not installed or its tree differs from that expected tree hash, `plugins trust` exits 2 with `plugins-trust-inputs-failed`. The trust hash also covers the path of the tree in the plugin store, so the same tree at another path needs new trust. A moved tree still matches its expected tree hash, so it is untrusted, not tampered. For an OCI plugin, the load also checks the signature. When the lock entry records no signature, `plugins trust` exits 2 with `sync-unsigned`. When the cached statement or signature is missing, does not verify, comes from a key that is not allowed or differs from the one the lockfile records, it exits 2 with `signature-invalid`. The message gives the reason in three cases. The first is a lock entry with no signature. The second is a key other than the one pinned for the namespace with `slopvac plugins pin`, when the statement names the entry's namespace and that key id is well formed. The third is a well-formed key id in the lock, when the namespace is a third-party one that `plugins pin` accepts and has no pin on that registry host and no policy key. A first-party `slopvac` lock key that does not match stays withheld. The last one names the pin command. Each of those has a next step. A statement that names a namespace other than the entry's is refused with `signature-invalid`. The details are withheld: the message names no namespace or key id and gives no pin command. For any other signature refusal, the message withholds the details. A git or directory plugin has no signature to check, and `plugins trust` records it as unsigned. When `plugins trust` exits 2 with one of the codes above, or with any other refusal that comes before it records, it records nothing. When the revocation cache is missing or stale, it writes a notice before it records trust. When that write fails, it exits 2 with `plugins-output-failed` and records nothing. Otherwise it records trust before it writes its success output. When that write fails, it exits 2 with `plugins-output-failed` and the record stays. The same code therefore covers both outcomes: a failed output before the record leaves nothing recorded, and a failed success output after it keeps the record. The exit code does not tell the two apart. `plugins status` reports the current trust state of each code plugin, which includes trust recorded earlier and trust from `SLOPVAC_TRUST`, so it does not show which write failed. |
| `plugins pin <namespace> <fingerprint> --key <file> [--registry <host>]` | Pins a publisher key for one namespace on one registry host. `--key` names the publisher's `minisign.pub` file, and the key must have the fingerprint. |
| `plugins rotate <namespace> <fingerprint> --statement <file> --old-signature <file> --new-signature <file> [--registry <host>]` | Accepts a key rotation for a pinned key and replaces the pin (threat-model.md, section 5.3). The fingerprint is that of the new key. |
| `plugins new`, `validate`, `test`, `build`, `publish` | Author a plugin: create its files, check them against their schemas, run its tests, build the artifact and push it. |

- `plugins add` checks its values as the config does (config.md, section 1.3.1). Each of these refusals exits 2 and leaves the config and the lock as they were:
  - `config-invalid-value`: the id is not a valid plugin id, is `core` or is already in the config, the source has a form that the config refuses, or the version requirement does not parse. The message names the plugin and leaves the source out.
  - `plugins-add-source-unsupported`: the source is a path that leads outside the project root, or a directory that holds the config file or the lock. A lock entry holds only a path inside the root (section 7), and add would write into a directory that holds either file after it hashes the directory, so no sync could install it.
  - `plugins-add-no-config`: the project has no `slopvac.toml`.
  - `plugins-add-inherited`: the `plugins` list comes from a file that the project config extends. An entry in the project config would replace that whole list.
  - `plugins-add-no-version`: no tag of the repository is a version that the requirement allows. For a path, an archive or a commit, the requirement does not allow the version in its manifest.
  - `plugin-manifest-mismatch`: the manifest of a path, an archive or a commit declares another id than `<id>`, or no valid version or kind.
  - `plugins-config-write-failed`: slopvac cannot read or write the config, or the file changed while the command ran.
  - The codes of `plugins update`, such as `offline-network-needed`, `signature-invalid`, `plugin-revoked` and `plugin-api-unsupported`, when the version cannot be resolved or fails a check.
  - Precedence when a candidate fails more than one manifest check. An OCI candidate has a signed statement that names its version and kind. A path, an archive or a commit has none.
    - `plugins add` of a path, an archive or a commit (`plugins update` skips these sources). slopvac reads the manifest first. A manifest that is missing, is not UTF-8, is not TOML or has no `kind` that is a string gives `plugin-manifest-mismatch` with the text that the manifest names no kind. Then a `version` that is not a version, or a `kind` that is not a plugin kind, gives `plugin-manifest-mismatch` with the text that the manifest has another version or kind than the lock. This comes before the id check, even when the id also differs. Next, a `slopvac_api` above 4294967295, the largest value a lock holds, gives `plugin-api-unsupported`, even when the manifest also names another id than `<id>`. Then another id than `<id>` gives `plugin-manifest-mismatch` with the text that the manifest has another id than the lock, and an invalid `slopvac_api`, or a `requires` that a lock entry cannot hold, gives `sync-failed`. Last, a valid `slopvac_api` above the API this slopvac implements gives `plugin-api-unsupported`. The version and the kind come from the manifest itself, so no other valid version or kind causes a mismatch. The requirement can still refuse that version with `plugins-add-no-version`.
    - An OCI repository, for `plugins add` and `plugins update`. slopvac fetches the layer and reads the manifest after the signature checks. The over-cap rule needs a manifest that is UTF-8 TOML with a `kind` that is a string. Otherwise the command gives `plugin-manifest-mismatch` first, with the text that the manifest names no kind. Then a `slopvac_api` above 4294967295 gives `plugin-api-unsupported`, even when the manifest version is not a version, or names another id, version or kind than the statement. Next, an id, version or kind that differs from the statement gives `plugin-manifest-mismatch`, and an invalid `slopvac_api`, or a `requires` that a lock entry cannot hold, gives `sync-failed`. Last, a valid `slopvac_api` above the API this slopvac implements gives `plugin-api-unsupported`.
    - A lock entry cannot hold a `requires` that is not an array, has an entry that is not a table with a plugin id as its `id`, or names more than 256 different ids. `plugins add` and `plugins update` check nothing else in `requires`. An entry with a valid `id` and a missing or invalid `version`, or with an unknown key, reaches the lock. The loader makes the full manifest check and refuses such a manifest when it loads the plugin.
  - `lock-provenance-downgrade`: the version that `plugins add` resolved names another registry host or namespace than the floor that the record keeps for the id in this project (section 7). A source other than OCI has no signature, so it is below any floor. `plugins add` has no flag that accepts it.
- Without `--source`, `plugins add` first checks the id, the project config and the version requirement as above. Then it resolves the source through the indexes. Each of these refusals exits 2 and leaves the config and the lock as they were; the index cache updates as `plugins search` updates it:
  - `offline-network-needed`: offline, it refuses before it reads any index, cache included.
  - `index-unknown`: `--index` names an index that the config does not define.
  - A revocation code of `plugins update`, such as `revocation-list-unavailable`: online, when it selects at least one index, it first refreshes the revocation list before it reads any index, and that refresh failed. The refresh reports the failure codes of `plugins update`. Unlike `plugins update`, which does not retry, `plugins add` retries the list's token request once without the login after a 401 or 403 answer to a request that carried one. The default index verifies against the refreshed list, so a machine that never ran `plugins sync` can still add a plugin through it.
  - `plugins-add-index-incomplete`: a selected index could not be read fresh, so a listing could be missing. This includes an index whose entries are out of order or repeat a pair (plugin-index.md, section 4): the command refuses even when another selected index lists the id. It first prints that index's notice as `plugins search` prints it (plugin-index.md, section 9), whether or not the index has a cache.
  - `plugins-add-not-listed`: no selected index lists the id, or none lists it in the namespace of `--namespace`. In that second case, the message lists the namespaces that do list it. With no index selected, it refuses before it refreshes or reads anything.
  - `plugins-add-namespace-ambiguous`: without `--namespace`, the indexes list the id in more than one namespace. The message lists them.
  - `plugins-add-listing-conflict`: the indexes list the id in its namespace as conflicting listings (plugin-index.md, section 7). It first prints each listing as a result line, as `plugins search` shows it, with its source. The message names only the namespace and the id. `--index` or `--source` picks one.
  - `plugins-add-source-unsupported`, or `config-invalid-value`: the listing's source fails the source checks above.
- A listing in the namespace `slopvac` that the default index does not list goes ahead. `plugins add` first prints it as `plugins search` shows it, with the line `not in the slopvac index`. The index supplies only the source string. The lock checks the key, pins and the provenance floor of that source as they would check a `--source` value.
- When the install fails, `plugins add` exits 2 with the code of `plugins sync` and keeps the config and lock entries that it wrote. A later `plugins sync` installs them.
- When the provenance record cannot be updated after the lock is written, `plugins add` exits 2 with `plugins-store-failed`, keeps the config and lock entries that it wrote and installs nothing. The record still marks the entry as the pending successor, and a later `plugins sync` installs it and completes the floor.
- `plugins add` records no trust. For a code plugin it ends with a notice to run `plugins trust <id>`.
- Before it writes the lock, `plugins update` prints how the declaration of each code plugin that it moves differs from the latest trusted record of that plugin (threat-model.md, O13). Each difference is one line, `` plugin `<id>` <version>: <change> ``, and the changes come in this order:
  - `network: <old> -> <new>`;
  - `hook added: <kind>/<id>` for each hook that the new version adds, then `hook removed: <kind>/<id>` for each hook that it drops;
  - for each hook in `<kind>/<id>` order, `hook <kind>/<id> format added: <format>`, then `hook <kind>/<id> format removed: <format>`. Only a `binary-extractor` hook lists formats. A hook that the declaration lists more than once counts as one hook, whose formats are the union of those of its entries. A hook that is added or removed gains or loses all of its formats;
  - `required feature added: <name>`, `required feature removed: <name>`, `optional feature added: <name>` and `optional feature removed: <name>`.

  A trust record that a slopvac without hook formats wrote keeps no formats. When the new declaration lists any, update prints the single line `formats not recorded: the trusted record predates hook formats, so format changes cannot be shown` in place of the format lines. Names from the manifest are escaped. A plugin with no trusted record gets no lines. A version whose declaration does not decode gets none either: every load and `plugins trust` refuse its manifest, so it cannot be trusted. When slopvac cannot read the trust store, update exits 2 with `plugins-store-failed`, and the lock stays as it was. `plugins status` and `plugins trust` print no declaration lines.
- `plugins trust` and `plugins untrust` apply to data plugins and code plugins. The data of a data plugin changes lint results, so it needs trust too. Its trust hash covers its id and the digest in the lock, and no launch. A path source that names a project directory pins no content, and no trust hash reads a digest from its lock entry, not even one that an earlier lock left. `plugins trust` records such a plugin under the SHA-256 of the canonical JSON `{"kind":"data","location":<location>,"name":<id>,"v":3}`. `location` is the canonical absolute path of the directory: every link resolved, and the result must name the directory that the walk from the project root opened, or the plugin is untrusted. The trust store belongs to the user, not to a project, and the location tells projects apart: the same id and path in another project, or the directory after a move, is another location, so it is untrusted until `plugins trust` runs there. An edit to the files in the directory changes lint results with no new `plugins trust`, because the directory is the user's working tree and a data plugin runs no code. `SLOPVAC_TRUST` names such a plugin by a portable hash instead (policies.md, section 1.6). The two hashes differ, so `plugins trust` and `plugins status` print the portable one as a separate line or part, `SLOPVAC_TRUST hash: <hash>`, and `plugins list --format json` gives it as `env_hash`. `plugins trust` records the hash of a data plugin only when all of these hold:
  - The installed tree matches the lock. A project directory pins no content, so instead it passes the checks of a load: one pass reads the tree under the 32 MiB cap of a data plugin's tree (policies.md, section 1.9), the manifest parses and its id, version, kind, `slopvac_api` and `requires` match the lock entry, and the files it provides parse. A manifest that is missing, does not parse or no longer matches the lock exits 2 and records nothing.
  - The entry is not below its provenance floor.
  - The revocation list does not name its signing key or, for any source but a project directory read in place, its digest.

  Otherwise it exits 2. For a missing or changed tree the code is `plugins-trust-inputs-failed`. `plugins untrust` removes every record of the plugin.
- A data plugin loads only after the user trusts it: its content hash, or the location of a project directory (above). This holds for a listed plugin and for a plugin that a listed plugin requires. `plugins trust` records the trust, and in CI the `SLOPVAC_TRUST` exception of policies.md section 1.6 applies. Until then no file of the plugin loads. A command that reads its files exits 2 with `plugin-untrusted`, and the refusal names `slopvac plugins trust`. A changed tree from any source other than a project directory has another content hash, so it needs trust again. These commands report the trust state:
  - `plugins sync` prints the notice `plugins-sync-untrusted` for each data plugin with no trust.
  - `plugins status` prints the trust state of each plugin.
  - `slopvac doctor` shows a data plugin with no trust as awaiting trust.
- A code plugin that the config lists loads only after its content hash is trusted: `plugins trust` records trust, and in CI the `SLOPVAC_TRUST` exception of policies.md section 1.6 applies. Until then nothing from it loads, neither its process nor any file that its manifest lists under `provides`. Those files are its category, style, genre, tagger, terms and blocklist files (section 1), its config files and its `prime` snippets. A command that would call one of its hooks or read one of its data files exits 2. It reports the refusal with its code, such as `plugin-untrusted`, `plugin-tampered` for an installed tree edited in place so that it fails lock verification, or `plugin-hash-mismatch` for an installed tree that no longer matches its hash at the spawn gate (plugin-protocol.md, section 10). `plugins trust` also reports `plugin-hash-mismatch` when its own tree or environment check fails, without a spawn. A verified replacement tree that has no new trust is `plugin-untrusted`, never `plugin-hash-mismatch`. Three tests cover these boundaries: `a_code_plugin_updated_after_trust_needs_new_trust_and_exits_2_with_plugin_untrusted` and `an_in_place_directory_plugin_changed_after_the_lock_is_tampered` in `crates/slopvac/tests/it/lint_synced_plugins.rs`, and `tm6_one_changed_byte_after_trust_stops_the_spawn` in `crates/slopvac-plugins/tests/it/trust.rs`. A command that uses neither leaves its exit code unchanged. Reading and hashing a plugin's files to check them against the lock and the trust hash is not loading. Of an untrusted code plugin, only the manifest is parsed, to check it against the lock entry and to compute the trust hash. Nothing else from it is parsed, compiled, registered or charged to a budget.
- `--registry` names the registry host, such as `ghcr.io`, and defaults to `ghcr.io`. A pin binds a key to the pair of registry host and namespace, and only to that pair.
- `plugins pin` and `plugins rotate` refuse the namespaces `slopvac` and `core` with exit 2 (section 9).
- `plugins pin` reads the key from the file that `--key` names. That file is a `minisign.pub` file, or a file that holds only its Base64 line, of at most 4 KiB. A file that cannot be read, is larger, or holds no minisign public key is refused with `key-invalid`. slopvac computes the fingerprint of the key (threat-model.md, section 5.2). A key whose fingerprint differs from the argument is refused with `key-fingerprint-mismatch`. The message shows both fingerprints.
- `plugins pin` for a pair that already has the same key changes nothing and exits 0. A pair that has another key is refused with `namespace-bound`, and only `plugins rotate` changes it.
- `plugins rotate` reads the rotation statement from `--statement`, and its two signatures from `--old-signature` and `--new-signature`. Each file holds at most 4 KiB. The new key is the statement's `newKey`. Its fingerprint must equal the argument, or slopvac refuses with `key-fingerprint-mismatch`. slopvac checks the cached revocation list. When no list was ever fetched on this machine, it refuses the rotation with `rotation-revocations-missing`. An online `plugins sync` fetches the list.
- `plugins pin` and `plugins rotate` refuse `slopvac` and `core` before they read any file. Neither command uses the network.
- No command in the group prompts. Only `plugins trust` records trust, and only `plugins pin` and `plugins rotate` change a key pin.
- An added index supplies listings for search, and the source that `plugins add <id>` takes when `--source` is absent. A key an index lists is for display, and a pin belongs to a pair of registry host and namespace, whichever index lists the plugin (plugin-index.md, section 10).

The authoring commands `plugins new`, `plugins validate` and `plugins test` work on a plugin in place, in the directory of its author. They read no lockfile, store or trust store, and they use no network. They look for no project config: a `slopvac.toml` in the working directory or above it, valid or not, does not change what they do. The configs that the plugin provides are files of the plugin, and `validate` checks them as the next list says.

`plugins new <name> [--kind data|code] [--dir <path>]` creates a data plugin. It writes into `--dir`, or into a new directory `<name>` under the working directory. It writes these files:

- `slopvac-plugin.toml`, with the id `<name>`, the version `0.1.0` and the highest `slopvac_api` that this slopvac implements;
- one category file under `categories/`, with one rule that carries a test case and an example;
- `CHANGELOG.md`.

Each file gets the mode `0644`, less the bits that the process umask clears. When the umask cannot be read, the command refuses with `plugin-write-failed` and writes nothing.

`plugins new` refuses these inputs with exit 2, and then writes no file and replaces none:

| Input | Code |
| --- | --- |
| A `<name>` that is not a plugin id: a lowercase slug that starts with a letter and is not `core` | `plugin-id-invalid` |
| A target that exists and is not an empty directory | `plugin-dir-exists` |
| `--kind code`. The command creates data plugins only. | `plugin-kind-unsupported` |

A file that the command cannot write stops it with `plugin-write-failed`, exit 2.

`plugins validate [path]` loads the plugin in `path`, by default the working directory. It loads it the way a lint run loads a synced plugin, with these checks:

- the manifest, and every file that `provides` lists, against their schemas. A config file is checked on its own against the config schema: its keys, their types and their values. Nothing it names is resolved, neither a config it extends nor a style it lists, because both depend on the project that extends it and on the plugins that project syncs. A lint run that extends the config checks them. Two configs with the same file stem give `plugin-invalid`, because a project names a config `<plugin>:<stem>` and would reach only the first;
- the `slopvac_api` of the manifest, which this slopvac must implement (`plugin-api-unsupported`), and each requirement on `core`, which this slopvac's version must meet (`plugin-requirement-unmet`). A requirement on another plugin is not checked, because no lockfile names that plugin;
- the path rules of section 1;
- the load budgets;
- the rule id check against the built-in rules;
- each pattern of a terms file that `provides` lists, compiled and checked on its own as a lint run checks it (section 6), so a pattern that `lint` refuses fails validation. `plugins validate` checks neither the byte budget nor the pattern cap of a settings group, which also count the project's files;
- for a code plugin, that its `command` is a file of the plugin, as `plugins build` checks it (`plugin-input-missing`).

It reports the first problem that the load finds. The report carries the code of the problem, such as `plugin-rule-id-collision` or `plugin-file-not-text`, or `plugin-invalid` for a problem without a code.

Every other failure of the group exits 2. `plugins validate` is a check, like `slopvac lint` and `slopvac validate`, so it uses the exit codes of a check:

| Exit | Meaning |
| --- | --- |
| 0 | The plugin is valid. |
| 1 | A file of the plugin has a problem. |
| 2 | The check could not run. A path that does not exist or is not a directory, or a file that slopvac cannot read, gives `plugin-dir-unreadable`. |

`plugins test [path]` loads the plugin as `plugins validate` does. Then it runs the test cases and examples of the plugin's own rules. The case runner of rules.md runs them (section "Test cases"). The command takes its exit codes:

| Exit | Meaning |
| --- | --- |
| 0 | Every check passed. |
| 1 | A case or example failed. |
| 2 | An active rule of a mechanically checkable kind had nothing to check. The warning notice `cases-rule-unchecked` names it. |

A plugin with no rule, such as a data plugin that provides only terms files, has no case to run. `plugins test` then exits 0 with the info notice `plugin-test-no-rules`.

`plugins test` also exits 2 in these cases:

- The plugin does not load. The command reports the problem with the code that `plugins validate` gives.
- The path gives `plugin-dir-unreadable`.
- The case runner cannot run the rules: `plugin-test-not-run`.

`plugins build [path] --to oci://<host>/<namespace>/<name> --key-id <hex>` packs the plugin in `path` for the repository that `--to` names. Like the other authoring commands, it reads no lockfile, store, trust store or project config, and it uses no network. It loads the plugin as `plugins validate` does. A plugin that does not load exits 2 with the code that `plugins validate` gives. It signs nothing: the publisher signs the statement with minisign, outside slopvac.

The command writes an OCI image layout to `<path>/target/plugin/`. It replaces the layout of an earlier build only after the new one is written whole, and only when it can prove that a build wrote everything the earlier one holds:

- `oci-layout`, `index.json` and the blobs under `blobs/sha256/`;
- the manifest of threat-model.md section 5.1, without the two signature layers, with the `artifactType` of the plugin's kind, the empty config blob, one pack layer and the `dev.slopvac.id` and `dev.slopvac.version` annotations;
- `statement.json`, the canonical statement for that manifest, unsigned.

The manifest can also have the `org.opencontainers.image.description` and `org.opencontainers.image.source` annotations, which verification does not read. A first-party destination, a repository under `ghcr.io/slopvac/`, gets both with fixed values: a description that names `plugins add`, and the slopvac repository. Any other destination gets each annotation only from the optional key `package_description` or `package_source` of `slopvac-plugin.toml`, and a key that is absent publishes no annotation. The first-party annotations ignore these keys, but `plugins build` checks them for every destination and refuses a value that breaks a limit.

`package_description` is one line of at most 300 characters, with no control character and no line or paragraph separator. `package_source` is an `https` URL of at most 512 characters whose authority is a host name, with no user-info, no port and no white space. The host name has no trailing root dot. The loader also applies IDNA to the host and refuses a name that IDNA does not allow. The published schema does not check IDNA, so it can accept a manifest that `plugins build` refuses.

The one entry in `index.json` names the manifest. Its annotation `org.opencontainers.image.ref.name` holds the plugin version, and `dev.slopvac.destination` holds the repository of `--to`.

The statement takes its fields from these sources:

- `id` and `version` from the manifest;
- `namespace` from the first segment of the repository in `--to`;
- `keyId` from `--key-id`, in uppercase;
- `notBefore` from the environment variable `SOURCE_DATE_EPOCH`, in whole seconds since 1970-01-01 UTC.

The signature over the statement binds these fields and the payload descriptors of the manifest: its `artifactType`, the config digest and the digest, size and media type of the pack layer. It binds the namespace of `--to`, and not the registry host or repository name, the tag in `index.json` or the digest of the manifest.

The build reads the files of the plugin once. The load, the checks and the pack layer all use those bytes. So a file that changes while the build runs cannot reach the layer unchecked. The pack layer is a gzip-compressed tar archive of the regular files that the load of the plugin lists. It leaves out the entries that every listing of a plugin directory passes over, as the next paragraph says. None of them reaches the artifact: not the pack layer and not any other blob of the layout.

`plugins validate` and `plugins build` list the files of a plugin by one rule. Both pass over the top-level `target` directory and every file or directory whose name starts with a dot, at any depth. They do not enter those entries while they list, do not count them toward the load's limit of 1024 entries, and do not refuse a link among them. So the output of an earlier build counts for nothing, and an entry that one listing passes over cannot make the other refuse the plugin. This parity covers the listing only. `plugins build` also opens `target` as its output directory. A `target` that is a link or not a directory stops the build with `plugin-output-occupied`, though `plugins validate` passes over it.

A file that the manifest selects must reach the artifact. So `plugins validate`, `plugins test` and `plugins build` refuse a manifest that selects a file under one of those entries, with `plugin-input-excluded`. The message names the file. The manifest selects a file in these ways:

- a path that `provides` lists, `prime` included;
- the `command` of a code plugin;
- a file that a `provides` glob matches.

A glob whose literal directories lie under one of those entries, such as `target/*.toml` or `configs/.drafts/*.toml`, can select no other file. The commands refuse it with `plugin-input-excluded` even when no file matches it, and the message names the glob.

To find a glob match, the commands list the names under the passed-over entries, and they read none of those files. They enter only the directories on the literal path to a glob. For `categories/**/*.yml`, that is `categories` and the directories below it. This second listing refuses nothing. It skips a link, a name that is not UTF-8 and a directory that it cannot read. It takes the entries in byte order of their paths and stops at the first match.

The second listing has two limits. It visits at most 10,000 entries under the passed-over entries. It goes down at most 16 levels, the depth limit of the listing. A glob that it cannot check in full within these limits gives `plugin-input-scan-limit`, because the commands cannot tell that the glob selects no passed-over file. The message names the glob and the limits. A narrower glob keeps the listing out of `target` and `.git`: `categories/*.yml` in place of `**/*.yml`.

`plugins validate` reports either refusal with exit 1. `plugins test` and `plugins build` exit 2.

The `target` directory that `plugins build` writes counts for nothing to the listing above, and a build inside a plugin that the project locks with a path source does not fail `plugins sync`: the lock pins a project directory by its path and not by its content (section 7). A data plugin follows the working tree. A code plugin keeps the trust check, which covers its content, so after a rebuild or any other change `plugins trust <id>` records the new content, and until then the plugin is untrusted. `plugins status` says `not trusted; run slopvac plugins trust <id>`.

A named pipe, a socket or a device is not a file of the plugin, and the layer leaves it out, as the load does. The build reads each file through a handle on `path`, and opens every directory on the way without following a link. It refuses a file that is a link or has a second hard link, checked on the opened file. The layer holds one entry per file, in byte order of the relative path, with these fixed fields:

- mode 0644;
- owner and group 0, with no user or group name;
- a modification time of 0.

The gzip header has a modification time of 0 and no file name. The same files, `--to`, `--key-id` and `SOURCE_DATE_EPOCH` give a byte-identical layout, whatever the times, owners and modes of the files on disk. Sync sets the executable bits of a code plugin from its manifest, so the archive carries none.

`plugins build` refuses these inputs with exit 2, and then writes no layout:

| Input | Code |
| --- | --- |
| `SOURCE_DATE_EPOCH` unset, or not a whole number of seconds from 0 to 253402300799. The message names the variable. | `plugin-build-epoch-required` |
| A `--to` that is not `oci://<host>/<namespace>/<name>`, or that has a tag or a digest. Also a `--to` whose namespace is `core` or is not a name that a statement can carry: a lowercase letter, then lowercase letters, digits and dashes | `plugin-destination-invalid` |
| A `--key-id` that is not 16 hex digits | `plugin-key-id-invalid` |
| A plugin version longer than the 128 characters of an OCI tag, which a long prerelease can give | `plugin-version-untaggable` |
| A symbolic link that the build finds while it lists the files of the plugin, as `plugins validate` refuses it | `plugin-file-link` |
| More than 1024 entries or 16 levels among the files that the build lists, as `plugins validate` refuses them | `plugin-too-many-entries` |
| A file that the build refuses as it reads it. It is a link that took the place of a listed file, a file with a second hard link, or an entry that is not a regular file. The check runs on the opened file. | `plugin-entry-refused` |
| A file name that is not UTF-8 | `plugin-file-not-text` |
| A file under `target/` or under a name that starts with a dot that the manifest selects, as `plugins validate` refuses it. The message names the file. | `plugin-input-excluded` |
| A glob whose check for such a file stops at the limit of 10,000 entries or 16 levels. The message names the glob. | `plugin-input-scan-limit` |
| A code plugin whose `command` is not a file of the plugin, or a Python plugin without its `pylock.toml` or a wheel that the lock names. The message names the file. | `plugin-input-missing` |
| A `pylock.toml` that does not parse as sync parses it, or a locked wheel that sync would refuse. Sync refuses a sha256 that differs from the lock, bytes that are not a ZIP archive that sync reads, an entry that sync refuses to install, or wheels past the bounds of the environment. The build runs the wheel checks of sync on the bytes that it packs. | `plugin-invalid` |
| A `target` that is not a directory, or a `target/plugin` with an entry that the build cannot prove an earlier build wrote. The message names the entry. The build proves only `oci-layout`, `index.json`, `statement.json` and the blobs in `blobs/sha256/` that `index.json` names or that a manifest it names refers to. Each must be a regular file with one link whose bytes match its digest. So the first check or the second refuses an `index.json` that does not parse, a blob whose bytes changed, or a file named like a digest that the index does not reach. | `plugin-output-occupied` |
| A layer that `plugins sync` would refuse to extract. Such a layer has an entry name with a colon or two names that collide, or is over the extraction limits of sync for compressed size, expanded size, ratio or entries. The build runs the check of the extractor on the layer before it writes anything. | `plugin-layer-refused` |

The build writes through a handle on `target` that it opens without following a link, so a `target` that is replaced while it runs cannot move a write out of the plugin. It checks an earlier layout again after it moves it aside to `target/.plugin-old-<suffix>`. It then removes only the files that this second check proved, and a blob only after a best-effort recheck of its content. The recheck reads the blob again and skips the removal when the read fails or the bytes no longer have the digest in its name. The read fails for a file that is gone, is not a regular file or has more than one hard link. The recheck is not atomic: a replacement that is a regular file with one link and the same bytes is removed, and a different replacement that arrives after the re-read can still be removed. A file that another process adds to that directory after the second check, or a blob whose removal the recheck skips, stays there with the directory. The new layout is already in place, so the build exits 0 and prints a warning that names the directory.
A file that the command cannot read gives `plugin-dir-unreadable`, and a layout that it cannot write gives `plugin-write-failed`. Both exit 2.

`plugins publish [path] --to oci://<host>/<namespace>/<name> --signature <file>` pushes the layout that `plugins build` wrote to `<path>/target/plugin/`. `--to` names the destination as it does for `plugins build`, and is required. The signature does not cover the repository, so the command does not read the destination from the layout. A layout that names another registry host or repository than `--to`, such as another repository in the same namespace, gives `plugins-publish-destination-differs` before any other check and before any network access. A `--to` that `plugins build` would refuse gives `plugin-destination-invalid`. `--signature` names the minisign signature of `statement.json`, made outside slopvac: a regular file that is not a link, of at most 4 KiB, the cap that sync puts on a signature blob. The command reads it in one capped read, so a file that grows after a size check still stops at the cap. A publisher signs with `minisign -S -H -m statement.json`. slopvac takes no secret key. The command reads no lockfile or store. It reads the project config around the working directory through the strict preflight of every command that is not an authoring command (config.md, section 2.2). A config that the preflight refuses stops it with that config code. The config gives it only the project root and `[network] offline`, both from that one read. The command does not look for the config again, so a config that changes or goes away after the preflight does not move the project root. A credential helper that the push needs runs from neither the project nor the plugin tree. The project root is the root of the project config around the working directory, as for `plugins sync`, so a publish from a subdirectory keeps helpers out of the whole project. A registry that serves the push without a login after a helper was refused gets the `credential-helper-anonymous` notice on stderr, as for `plugins sync` (policies.md, section 3.5).

Before it uses the network, the command checks the artifact as `plugins sync` checks a fetched one. It pushes only the bytes it checked, to the registry host, repository and tag it checked them for:

- the signature over the statement, by the key that the trust store pins for the registry host and namespace of the destination with the statement's `keyId`. The publisher pins their own key first with `slopvac plugins pin`. The first-party namespace `slopvac` is the exception: on any registry host, its key is the plugins key compiled into slopvac (section 10), and `plugins pin` refuses that namespace. The compiled key replaces only the lookup of a pin for the pair. The command reads and validates the trust store for every namespace, so a trust store that cannot be read stops a first-party publish too, with the code of the trust store failure;
- the statement against the manifest: its layers, config, `artifactType`, id, namespace and version;
- the revocation list, for the key and the artifact, taken from the cache alone: a missing cache counts as an empty list.

A cached list past its `expires` is used as it is. With a missing or an expired list the command goes on, online too, and reports no notice. This differs from `plugins sync`, which applies the freshness rules of threat-model.md, section 5.3.

The three sources of offline mode reach the check before the push: `--offline`, `SLOPVAC_OFFLINE=1` and the project's `[network] offline = true`. Any one of them stops the command after the checks above, with `offline-network-needed` and before any network access.

The refusals are those of `plugins sync`, with the same redaction. A refusal names no local path, such as that of the revocation cache, and no text of a damaged cache or of the unverified statement. A signature that does not verify, or a key that the trust store does not pin, gives `signature-invalid`. When the policy holds no key for the registry host and namespace of `--to`, and the statement names that namespace, the message names `slopvac plugins pin` with that namespace and host, never the statement's `keyId`. When the pair has a key, pinned or first-party, and the statement names another one, the message names no pin command. A statement that names a namespace other than the one `--to` names is refused with `signature-invalid`. The details are withheld: the message names no namespace or key id and gives no pin command. A revoked key or artifact gives `plugin-revoked`.

Then the command prints the destination, and pushes the blobs and the manifest by digest. It then sets one tag, the version. It sets no other tag, such as `latest`. A tag that already names this artifact leaves the registry as it is, and the command exits 0. A tag that names another artifact stops the command before any upload.

After it sets the tag, the command reads the tag back. When the tag names another artifact at that moment, the command exits 2 with `plugin-version-exists`. The message reports what the read saw: the digest that the tag names, which is not the one this publish wrote. It does not say who changed the tag, which another publish or any client with write access can do. The read sees only a difference that exists when it runs.

A published version stays as published only as far as the registry allows. OCI has no create-only tag, so slopvac cannot stop two publishes of one version that run at the same time, or a later write to the tag with the same credentials. Two publishes that both find the tag absent can both write, and each can read back its own artifact and report success. The read of the tag reports only a tag that names another artifact when it reads. A consumer can still rely on what `plugins sync` checks: the lockfile pins the digest, the signature must come from the pinned key, and the statement must meet the `notBefore` floor of the lock (threat-model.md, TM-42a).

`plugins publish` exits 2 in these cases:

| Case | Code |
| --- | --- |
| No layout, or a layout that is not what `plugins build` writes, or a signature file that cannot be read, is over 4 KiB or is not UTF-8 | `plugin-invalid` |
| The version tag names another artifact, before the push or after it. The message names the digest that the tag holds. | `plugin-version-exists` |
| The registry answers 401 or 403 to a request of the push. The message names the destination and the `write:packages` scope, and prints no credential and no answer from the registry (threat-model.md, TM-42). | `registry-write-denied` |
| The registry demands a login after slopvac refused to start a credential helper from a directory that is not trusted, or when the project directory is unknown (policies.md, section 3.5). The message shows the helper's directory only under the project root. | `credential-helper-untrusted`, `credential-helper-project-unknown` |
| A manifest whose `slopvac_api` is above 4294967295, the largest value a lock holds. The check runs after the signature checks and before any push, so a refused run publishes nothing. The message names the id, the version and the API, and says that nothing was published. | `plugin-api-unsupported` |
| Any other registry failure. The message names the destination and withholds the detail of the failure, as `plugins sync` does, because it can quote the Docker config or the answer of the registry. | `plugin-publish-failed` |
| Offline mode, after the signature checks | `offline-network-needed` |

The group replaces the names that earlier drafts of this contract used. No old name stays as an alias.

| Earlier name | Name now |
| --- | --- |
| `slopvac packs search` | `slopvac plugins search` |
| `slopvac pack new`, `pack validate`, `pack test`, `pack publish` | `slopvac plugins new`, `plugins validate`, `plugins test`, `plugins publish` |
| `slopvac plugins trust --key <fingerprint>`, and the data-pack pinning command | `slopvac plugins pin <namespace> <fingerprint> --key <file>` |
| The pinning command that confirms a rotation | `slopvac plugins rotate <namespace> <fingerprint> --statement <file> --old-signature <file> --new-signature <file>` |
| (none) | `slopvac plugins list`, `plugins add`, `plugins untrust`, `plugins build` |
| `plugins sync`, `status`, `outdated`, `update`, `trust` | Unchanged |
| The `slopvac packs` placeholder command | Removed. `slopvac plugins` covers it. |
| `kind = "plugin"` in the manifest, the lockfile, the index and the doctor report | `kind = "code"` |
| `[[packs]]` and `[[plugins]]` in `slopvac.toml` | One `[[plugins]]` array |
| Pack, data pack, plugin pack | Plugin, data plugin, code plugin |

Files, keys and codes:

| Earlier name | Name now |
| --- | --- |
| `slopvac-pack.toml` | `slopvac-plugin.toml` |
| `.slopvac/packs.lock` | `.slopvac/plugins.lock` |
| `pack-manifest.schema.json` | `plugin-manifest.schema.json` |
| `packs-lock.schema.json` | `plugins-lock.schema.json` |
| `pack-index.schema.json` | `plugin-index.schema.json` |
| `docs/contract/packs.md`, `docs/contract/pack-index.md` | `docs/contract/plugins.md`, `docs/contract/plugin-index.md` |
| `packs` key of the lockfile (`[[packs]]`, `[packs.signature]`) | `plugins` (`[[plugins]]`, `[plugins.signature]`) |
| `packs` key of the plugin index | `plugins` |
| `packs` key of the doctor report | `plugins` |
| Error code `offline-pack-missing` | `offline-plugin-missing` |
| Error code `pack-revoked` | `plugin-revoked` |
| Error code `pack-api-unsupported` | `plugin-api-unsupported` |
| `data.budget` values `pack-files`, `pack-entries`, `pack-bytes` | `plugin-files`, `plugin-entries`, `plugin-bytes` |
| `--pack` option of the rule case runner | `--plugin` |
| Site route `/v3/plugins/packs/` | `/v3/plugins/bundled/` |

No release shipped the earlier names, so no old code is retired: each one goes.

### 8.1 Machine output

`plugins list`, `plugins sync`, `plugins add`, `plugins update`, `plugins outdated`, `plugins search` and `plugins publish` take `--format text|json`. `--json` stands for `--format json`, and a command takes one of the two, not both. Text is the default, and its output is the same with or without the flag. With `--format json`, standard output carries one JSON document and nothing else. `schemas/v3/plugins-output.schema.json` describes it. The other commands of the group take neither flag. The JSON spells C1 controls and bidirectional characters as `\uXXXX` escapes, as [the lint report](lint-report.md#read-a-report) describes.

The paths in the `provides` lists of `plugins list` are the decoded, expanded paths: the files that the loader finds once it expands the globs of the manifest, not the globs. A JSON writer escapes U+0000 to U+001F on the wire, and a reader that decodes the document gets the characters back. The command adds no other escape to the decoded path. The escaping convention for control and bidirectional characters is pending; see the Conventions in [README.md](README.md).

The document has these members:

| Member | Value |
| --- | --- |
| `schema_version` | `3`. |
| `slopvac_version` | The version of the binary that wrote it. |
| `command` | `list`, `sync`, `add`, `update`, `outdated`, `search` or `publish`. The set grows as more commands print the document, so a consumer must accept a new value. |
| `result` | What the command did, in the fields that the table after this one lists. It is present when the command completed, and its fields are those of `command`. |
| `notices` | The notices of the run: the command's own notices in the order the command raised them, then one `credential-helper-anonymous` notice for each registry that served a request without a login, sorted by registry name. Each one has the shape of a lint report notice (lint-report.md): `code`, `level` (`info` or `warning`), `message`, and `data` when the code defines it. |
| `error` | `code` and `message` of the failure that stopped the command, the same as its `error[<code>]` line on standard error. It is present when the command stopped, and then `result` is absent. |

A document has exactly one of `result` and `error`; the schema refuses one with both or with neither, and a `result` whose fields are not those of its `command`.

A command that stops still prints the document, with every notice raised before it stopped. That includes the notices that the text output prints only once the command completes, such as the revocation notices of a `sync` whose provenance record fails. That includes a failure before the command runs, such as a `slopvac.toml` that does not parse or a config that the group cannot use. The exit codes are those of the text output.

With `--help`, a command prints its help text on standard output and no document, with `--json` or without it. A usage error from the argument parser, such as `--json` with `--format`, prints no document either. Its `error[usage]` line goes to standard error, and the exit code is 2.

| Command | `result` |
| --- | --- |
| `list` | `core` holds the binary's `version` and its `provides`. `plugins` holds one entry per locked plugin in lock order, with `id`, `version`, `kind`, `state` (`installed`, `not-installed` or `changed`) and `provides`. `not_locked` holds the ids that the config names and the lock does not. `provides` holds the lists `categories`, `styles`, `genres`, `terms`, `taggers`, `configs`, `blocklists` and `prime`. Each list holds the pack-relative paths that the loader finds once it expands the globs of the manifest (section 2), in the loader's order and once each. `plugins list` reads them from the installed tree without loading a rule or running code. `provides` is absent for a plugin whose `state` is not `installed`. A plugin that ships no category, style, genre or other listed file has `provides` with empty lists. Take a plugin whose state is `installed` but whose files the loader could not list, because of a manifest or a glob that it refuses or a tree that it cannot read. It has no `provides`, and has `provides_failure` with the `code` and the `reason` of the refusal. `core` has the same two members. A consumer that needs the inventory stops on `provides_failure`; it must not read the absence as an empty list. `core` can also have `compat_styles`, the qualified names of the compat styles of the core, such as `core:legacy-normal`. They restore the 2.x levels of a profile for `slopvac migrate --preserve-behavior`, and config `styles` accepts them by name. No file of the core pack holds them, so `provides.styles` does not list them. `compat_styles` is absent when the binary has no compat styles, and its absence means an empty list. A data plugin read in place from a project directory also has `env_hash`, the value that `SLOPVAC_TRUST` takes for it (policies.md, section 1.6). Every other plugin has no `env_hash`: its `SLOPVAC_TRUST` value is the hash that `plugins trust` prints. |
| `sync` | `plugins`: one entry per locked plugin with `id`, `version`, `change` (`installed`, `unchanged`, `reinstalled` or `in-place`) and `repaired`, which is true when sync fetched a damaged cached file again. |
| `add` | `id`, `file` (the config file that got the entry), `version_requirement`, `version` (the locked version) and `plugins`, the install as `sync` reports it. |
| `update` | `updates`: one entry per plugin. Each has `id`, `locked` (the version locked before) and `outcome` (`updated`, `unchanged` or `refused`). An update adds `to`, and a refusal adds `refused` with its code. `api_change` (`from` and `to`), `requires_added`, `requires_removed` and `outside_range` are present when they apply. `declaration_changes` holds the declaration lines that update prints before it writes the lock, each with `id`, `version` and `change`. |
| `outdated` | `plugins`: one entry per locked plugin that has a later version, with `id` and `locked`. `update` is the latest version in range. `outside_range` is a later stable version that the range does not allow. An entry has one of the two, or both. `failed`: one entry per plugin whose versions could not be listed, with `id`, `code` and `reason`. The exit code is 2 when `failed` is not empty. |
| `search` | `listings`, best first. Each listing has the fields that the first index in search order gives it: `namespace`, `id`, `version`, `kind`, `slopvac_api`, `name`, `description`, `source` and `publisher_key` (`key_id` and `fingerprint`). Those fields are the index's claims, never a verified identity. `source` drops any query and fragment, which can carry a credential, and keeps the commit pin of a Git source. `listed_by` names each index that lists it, in search order. An index has `cached_at` when the search read a cached copy. `conflicting` and `not_in_default` are the marks of the text output. |
| `publish` | `id`, `version`, `destination` (the repository of `--to`), `digest` (the artifact that the tag names) and `outcome`. The outcome is `published`, or `unchanged` when the tag already named the artifact. |

Every line that the text output prints as `notice[<code>]: <message>` becomes an entry of `notices` with the same code and message:

- `credential-helper-anonymous`, a warning, for each registry that served the command without a login after slopvac refused to start its credential helper from an untrusted directory (policies.md, section 3.5). It is present whether the command succeeded or not. The refusal itself, when the registry demands a login, is the error `credential-helper-untrusted`.
- the revocation notices, such as `revocation-list-missing` and `revocation-list-stale`, as warnings.
- for `add` without `--source` and for `search`, the index notices of `plugins search` (plugin-index.md, section 9), such as `index-fetch-failed`, as warnings.

`plugins outdated` gives its plain lines for a later version as info notices: `plugins-sync-notice-update` for a version in range and `plugins-sync-notice-outside` for one outside it. `plugins publish` leaves out the `publishing` line that the text output prints before the push.

`plugins add` also gives two plain lines of the text output as notices. The line for a code plugin that needs `plugins trust` is the info notice `plugins-add-trust-needed`. A first-party listing that the default index does not list is the warning notice `plugins-add-not-in-default`, in place of the listing that the text output prints. The document leaves out the listings that the text output prints before `plugins-add-listing-conflict`: the error names the namespace and the id, and `plugins search` shows the listings.

The document escapes ids, versions, registry hosts, index names and messages for one line, as the text output does.

## 9. Namespaces and the built-in core

A namespace is the owner segment of the repository that an artifact is published under (threat-model.md, section 5.1). Two names are special.

- **`slopvac`** is the only first-party namespace. An artifact in it verifies only against the compiled plugins key (section 10), on any registry. No user pin applies to it: `plugins pin` and `plugins rotate` refuse it. An index may list an entry under `slopvac`. Search shows such an entry as an unverified claim (plugin-index.md, section 3). The id `plugin-index` in `slopvac` names the first-party index. That artifact verifies by its index artifact type, so a plugin with that id cannot stand in for the index (plugin-index.md, section 5.1).
- **`core`** is reserved as an id and as a namespace, and the reservation fails closed. A manifest, lock entry, index entry, config entry, key pin or signed statement that uses `core` as an id or a namespace is refused with exit 2. A reader refuses the whole document and does not skip the entry.

The built-in core is a data plugin compiled into the binary. Its version is the binary's version, and its rules carry the prefix `core:`. It is never in the lockfile, an index or a registry, so `sync`, `update` and `outdated` never fetch it. `plugins list` shows it with the kind `data` and the binary's version.

In `slopvac.toml` an entry in `[[plugins]]` with the id `core` is an error, and so is an id that two entries share (config.md, section 1.3.1).

## 10. Signing keys

The binary compiles in two public keys. Each has one job:

| Key | Signs | Verified by |
| --- | --- | --- |
| Release key (`keys/slopvac-release.pub`) | Release archives, and the revocation list | `self update`, and every read of the revocation list |
| Plugins key | First-party plugins (namespace `slopvac`), and the first-party plugin index | `plugins sync` and `update` for the `slopvac` namespace, `plugins add` of a first-party OCI artifact (with or without `--source`), and the first-party index search (`plugins search`, and the source lookup of `plugins add` without `--source`) |

- The release key is the revocation root. It signs no plugin.
- The plugins key signs no binary and no revocation list. A leaked plugins key therefore cannot replace a binary or withdraw a revocation.
- The release key can revoke the plugins key: the revocation list names its key id. From then on no first-party plugin and no first-party index verifies. Both fail closed until a slopvac release ships a new plugins key.
- A binary without a usable compiled plugins key verifies nothing in the `slopvac` namespace.
- A compiled key changes only with a slopvac release.
- A publisher key for any other namespace comes from one place: the file that the user names to `plugins pin --key`, checked against the fingerprint that the user names. After that, only a rotation statement that the pinned key and the new key both sign replaces it, through `plugins rotate`. No index, artifact, lockfile, flag, environment variable or network fetch supplies a publisher key.

Threat-model.md sections 5.2 and 5.3 give the key policy and the revocation list format.

## 11. First-party plugins

The slopvac repository holds the source of each first-party plugin under `plugins/<name>/`, where `<name>` is the plugin id. The directory has the layout of any plugin: `slopvac-plugin.toml` at its root and the files that `provides` lists. A first-party plugin is in the `slopvac` namespace and is signed with the plugins key. A first-party code plugin still needs `plugins trust`, like any other code plugin.

The workflow [`plugin-release.yml`](../../.github/workflows/plugin-release.yml) releases a first-party plugin. Release-please gives each plugin its own component, `plugin-<name>`, and its release creates the tag `plugin-<name>-vX.Y.Z` (`scripts/sync_release_please_crates.py`). The push of that tag starts the workflow, and its jobs run in this order:

1. **Route.** The tag must match `plugin-<name>-vX.Y.Z` exactly. `plugins/<name>/slopvac-plugin.toml` must exist, with the id `<name>` and the version `X.Y.Z`. The kind picks the signing environment: `plugins-signing` for a data plugin, `plugins-signing-code` for a code plugin. A run that may publish also requires the tagged commit on `main` and the tag on that commit.
2. **Ruleset.** The pinned tag rulesets for `plugin-*` must cover the tag (`scripts/release_ruleset.py check`). The job reads them with a read-only release App token, because GitHub shows rulesets only to a token with administration read.
3. **Build.** This job reads no secret. It runs `plugins validate` and `plugins test` with slopvac built from the tagged commit. When a stable `v3.Y.Z` release is published, it also runs both commands with the newest one, installed from its archive after a check of the archive's release-key signature. Without such a release, it logs a notice and skips that pass. The manifest's `slopvac_api` must not be above the highest value that the `slopvac --version --json` of that release lists, or of the tagged build while no release exists. Then `plugins build plugins/<name> --to oci://ghcr.io/slopvac/plugins/<name> --key-id 089DF22CF142CD2B` writes the layout and the unsigned statement, with `SOURCE_DATE_EPOCH` set to the commit time of the tagged commit.
4. **Sign.** The job runs in the environment of the kind. It rebuilds the layout from the same commit and requires a statement equal byte for byte to the one that the build job made. It then signs it with `minisign -S -H` and the plugins key. Only the signature leaves the job.
5. **Push.** The job holds the workflow token with `packages: write` and no other secret. It checks the tag again, then runs `plugins publish plugins/<name> --to oci://ghcr.io/slopvac/plugins/<name> --signature <file> --format json` and takes the pushed digest from `result.digest` of its JSON document. It reads the version tag back. The tag must name the digest that `plugins publish` reported, and the manifest must hold the layers of the build, the statement and the signature, and nothing else. The workflow sets no `latest` tag. A version tag that names another artifact stops the job with `plugin-version-exists`. Runs that publish the same tag run one at a time. Runs for different versions can run at the same time, because each push writes only its own version tag.
6. **Smoke.** In an empty project, with a fresh home directory and fresh cache and state directories and no registry login, `plugins add <name> --source oci://ghcr.io/slopvac/plugins/<name> --version =X.Y.Z` must lock the pushed digest. A second user with empty caches then runs `plugins sync` from that lockfile.
7. **Index.** Three jobs rebuild the first-party plugin index ([plugin-index.md](plugin-index.md), sections 2 and 5.1). Their input is the push job's outputs: the plugin name, the version and the pushed digest.
   - The job `index-build` reads the published index and the tag of each listed version with a read-only token. It builds the document and the unsigned statement.
   - The job `index-sign` runs in `plugins-signing`. It rebuilds both from the same input, requires the same bytes and signs the statement with the plugins key.
   - The job `index-push` holds the workflow token with `packages: write` and no other secret. This job shares one group across all runs, so two runs never push the index at once. Before it writes anything, it checks that `latest` still names the index that `index-build` read, and that no version tag names another index. Otherwise it stops, and a new run of all jobs builds the index again. Then it pushes the index under its version tag, reads the tag back and moves `latest` to it.

A manual run (`workflow_dispatch`) takes a tag and `dry-run`, which is true by default. A dry run runs the route and build jobs only, and signs and pushes nothing. Every manual run, dry or not, must start on the tag itself, with the same tag as the input: `gh workflow run plugin-release.yml --ref plugin-<name>-vX.Y.Z -f tag=plugin-<name>-vX.Y.Z`. The route job refuses a run on a branch, including a branch with the tag's name. Every job then checks out the run's own commit, so a manual run never builds a commit that `main` caches can see. A manual run also takes `first_index_publication`, which is false by default. Only a run that sets it may build an index when none is published. Without it, a missing index stops `index-build`.

## 12. Conformance

| ID | Case | Expect |
| --- | --- | --- |
| K1 | Every file in `schemas/v3/conformance/<artifact>/valid/` | The schema accepts it. |
| K2 | Every file in `invalid/` | The schema rejects it at the pointer in `cases.toml`. |
| K3 | A manifest with `kind = "code"` and no `[plugin]` table, or a `data` manifest with one | Rejected. |
| K4 | A `[plugin]` table without `network`, or a hook without `id` | Rejected through `PluginDeclaration`. |
| K4a | `runtime = "python"` without `python`, `python` without that runtime, an unknown `runtime`, or a `python` request that starts with a dash | Rejected. |
| K5 | A lock entry with an unpinned git source or a non-sha256 digest | Rejected. |
| K6 | The kind `plugin` in a manifest, a lock entry, an index entry or a doctor report | Rejected. The kinds are `data` and `code`. |
| K7 | `core` as a manifest id, a lock id, an index id or namespace, or a config plugin id | Rejected. |
| K8 | A config with a `[[packs]]` array | Rejected as an unknown key. |
| K9 | A config that lists one plugin id twice | The config validator rejects the second entry. JSON Schema cannot express this rule, so it has no schema case. |
| K10 | `plugins pin acme <fp> --key <file>` where the key in the file has fingerprint `<fp>`, then the same command again | Exit 0 both times. The trust store holds one pin for `ghcr.io` and `acme` with that key and fingerprint. The second run writes nothing. |
| K11 | `plugins pin` with a key file whose key has another fingerprint | `key-fingerprint-mismatch`, exit 2. The message shows both fingerprints. The store is unchanged. |
| K12 | `plugins pin` with a missing file, a 4097-byte file, a file with no key line, and a file whose key line is not a 42-byte minisign key | `key-invalid`, exit 2, each time. The store is unchanged. The message names the file by its root-relative or `<external>/<file name>` label and quotes no file content. |
| K13 | `plugins pin` and `plugins rotate` for `slopvac` and for `core`, each with key and statement paths that do not exist | `namespace-reserved`, exit 2. No file is read, and the revocation source is never used. |
| K14 | `plugins pin` for a pinned pair with a second key, and the second key for the same namespace on another `--registry` | The first gives `namespace-bound`, exit 2. The second exits 0, and the store holds two pins. |
| K15 | `plugins pin` with a fingerprint in uppercase, with 63 digits, with no `--key`, or with the namespace `Acme` | A usage error from the argument parser, exit 2. The store is unchanged. |
| K16 | `plugins rotate acme <new-fp>` with a statement that the pinned key and the new key both sign | Exit 0. The pin holds the new key and the statement's `notBefore`. An artifact signed by the old key then fails `plugins sync` with `signature-invalid`. |
| K17 | `plugins rotate` for a pair with no pin, including a namespace that is pinned only on another registry | `namespace-not-pinned`, exit 2. |
| K18 | `plugins rotate` with a statement that only the old key signs, one that only the new key signs, and one for another namespace. Also one whose `oldKeyId` is not the pinned key, one whose `newKeyId` is not the id of `newKey`, one that is not canonical, one over 4 KiB, and a signature file over 4 KiB | `rotation-invalid`, exit 2, each time. The pin is unchanged. |
| K19 | `plugins rotate` with a statement whose `notBefore` equals the `notBefore` of the pin's last rotation | `rotation-rollback`, exit 2. The pin is unchanged. |
| K20 | `plugins rotate` with a valid statement where the cached list names the old key id, where it names the new key id, where no list was ever fetched, and where the cache is damaged | `rotation-key-revoked`, `rotation-key-revoked`, `rotation-revocations-missing` and `revocation-cache-invalid`, each with exit 2. The pin is unchanged. |
| K21 | `plugins rotate` with a valid statement and a fingerprint argument that is not the fingerprint of `newKey` | `key-fingerprint-mismatch`, exit 2. The pin is unchanged. |
| K22 | Each case from K10 to K21 with stdin closed and with the network unavailable | Same result. No prompt, and no network connection opens. |
| K23 | A trust store whose `schema_version` is 1, and a version 2 store with a key pin that has no `registry`, each read by `plugins status` and by `plugins pin` | `plugins-store-failed`, exit 2, each time. The file is unchanged. The message names no namespace, fingerprint or key from the file. |

**K4a translation.** `python` follows semver rules, and uv takes PEP 440 specifiers, so the host translates the value before it calls uv. The environment key uses the translated form. A part may have one to three numbers.

| Manifest | uv request |
| --- | --- |
| `3.12` or `3.12.4`, alone | unchanged |
| `=3`, `=3.12`, `=3.12.4` | `==3.*`, `==3.12.*`, `==3.12.4` |
| `^3.12` | `>=3.12,<4` |
| `^0.2.3`, `^0.0.3` | `>=0.2.3,<0.3`, `>=0.0.3,<0.0.4` |
| `~3.12`, `~3.12.4`, `~3` | `>=3.12,<3.13`, `>=3.12.4,<3.13`, `>=3,<4` |
| `>=3.12`, `<3.13` | unchanged |
| `>3.12`, `>3`, `>3.12.4` | `>=3.13`, `>=4`, `>3.12.4` |
| `<=3.12`, `<=3`, `<=3.12.4` | `<3.13`, `<4`, `<=3.12.4` |
| `>=3.11,<3.13` | the comparators joined with commas |

A bare version inside a list means `=`. Slopvac does not translate a pre-release request such as `3.12.0-rc.1`. The manifest accepts a suffix only on a version with three components, and slopvac's translator then rejects the request without quoting the value. The refusal applies where the host selects the managed launch: sync, which builds the environment, `plugins trust`, which refuses before it records trust, and the start of the plugin. Lint does not select the managed launch, so its trust query still finds a matching record trusted. The plugin's data files need no interpreter. A trusted plugin's rules, styles and taggers therefore load while slopvac cannot translate the request.

The host behaviors in sections 3 to 11 (conflict notices, genre ties, digest mismatch, the command surface and key handling) get tests in the engine and plugin loader, which cite this file.
