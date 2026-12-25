# Slopvac 3.0 config and front matter

Status: contract for 3.0. Plan: [slopvac-3.md](../design/slopvac-3.md). Decision: [architecture record 0001](../design/0001-slopvac-3-architecture.md), section 20.

The schemas are [`config.schema.json`](../../schemas/v3/config.schema.json) for `slopvac.toml` and [`frontmatter.schema.json`](../../schemas/v3/frontmatter.schema.json) for the `slopvac:` block. Field meanings live in the schema `description` fields. This document states what the schemas cannot: layer order, merge rules, discovery, and the move from 2.x.

Each statement is a **2.x behavior** with its source in `packages/slopvac-lint/src/slopvac/config.py`, or a **3.0 requirement** with an owning bead.

## 1. Layers

### 1.1 Order

Lowest priority first. A higher layer wins.

| # | Layer | `ConfigSource.layer` | Holds |
|---|---|---|---|
| 1 | Core defaults | `core` | Rule definitions, built-in profiles, default `exclude`, the STE categories set to `off`, and the rules `core:prose-inclusive.exclusive` and `core:prose-craft.latinisms` set to `off` |
| 2 | Styles | `style` | The `styles` list, in order. The last listed wins. |
| 3 | Genre chain | `genre` | The settings of the document's genre and the genres it extends |
| 4 | `extends` | `extends` | Extended configs, in list order. A later entry wins. |
| 5 | Project config | `project` | The nearest `slopvac.toml` |
| 6 | Matching `[[genres]]` and `[[overrides]]` | `override` | Blocks in file order. The last writer of a field wins. |
| 7 | Front matter | `front-matter` | The `slopvac:` block, limited by `[frontmatter] allow` |
| 8 | Inline directives | `directive` | Directives in the document |
| 9 | CLI flags | `cli` | Flags such as `--profile` |

A style can turn layer 3 off with `genre_settings = false`. When any style in the `styles` list sets it, the genre chain adds no settings to any document: the `profile`, `categories` and `rules` of a genre file do not apply. Genre detection still runs. The lint report and the config record still name the genre, and the review checklist for that genre still applies. The contexts that a genre declares are not a layer 3 setting, so they still apply. A matching `[[genres]]` block in the project config is layer 6, so its own settings still apply, but the genre file it assigns adds none. Only a core style may set the key. A plugin style that sets it is refused in the same way as a style with an unknown key.

The order comes from the plan, section "Layer order". Environment switches (`SLOPVAC_OFFLINE`) are source `env`. They only set sticky values, so they sit outside the order (section 1.3).

**2.x behavior.** The chain had three layers: the profile, the top-level tables, and each matching `[[overrides]]` block in file order (`config.py`, module docstring and `resolve_for`). Front matter, genres, styles and `extends` did not exist.

#### 1.1.1 Inline directives

A `slopvac:` comment in a document sets fields for that document, in the `directive` layer. White space after `slopvac:` is optional, so `<!-- slopvac:locale=en-GB -->` sets `locale`. A comment whose body is exactly `slopvac:begin` or `slopvac:end` is a steering marker, not a directive. So are the two ownership markers that `slopvac init` and `slopvac setup` write at the top of a skill file, `slopvac:managed; slopvac setup rewrites this file` and `slopvac:managed; slopvac init or slopvac setup rewrites this file`, each matched exactly. Any other comment that starts `slopvac:managed` is read as a directive, so a setting after the word `managed` is reported.

### 1.2 Merge rules

**3.0 requirement.** A higher layer patches a lower one field by field.

- A scalar replaces the lower value. This covers `profile` fields and `locale`.
- When no layer sets `locale`, the locale is `en-US`, as in 2.x, and the value `und` turns the spelling check off. The spelling rule ships off. A `rules` or `categories` entry with an enabled severity turns it on. A `core:legacy-*` style keeps its own 2.x setting.
- A category is inactive when no rule in it is active after the styles, the profile and every `rules` and `categories` level resolve. The `spelling` category counts the generated spelling rule, so it is active exactly when that rule is on. An inactive category weighs 0 in the score, for core and plugin categories alike, unless a style or config sets its `weight` explicitly: an explicit weight wins over inactivity. A weight in the rule data, such as a plugin category's own `weight`, is not explicit. A category that is off weighs 0 even with an explicit `weight`. `severity = "off"` in its `categories` entry, `--disable <category>` and a `--category` list that leaves it out all beat the weight. `severity = "off"` with `weight = 2.0` therefore scores the category at 0. `applies_to` does not make a category inactive: it narrows where an active rule runs.
- `thresholds.max_unicode_dashes` counts the Unicode em and en dashes (U+2014 and U+2013) in the document's source, wherever they stand, code spans and fences included, as the `no-unicode-dash` rule matches them. It does not count findings, so the ceiling holds when that rule is off. Under a changed-line scope (`--diff-*`), it counts only the dashes on the changed lines. A document that an extractor hook produced is the exception: its ceiling still counts the `no-unicode-dash` findings, so it does not hold when that rule is off.
- A map merges by key. This covers `rules`, `categories`, `thresholds` and `terms`. A higher layer that names one key leaves the others alone.
- A list replaces the lower list. This covers `exclude`, `styles`, `terms.allow`, `terms.files`, `terms.blocklists` and `files`. A project that wants the default `exclude` plus one pattern restates the defaults. This matches 2.x, where a user `exclude` replaced the default list (`Config.exclude`) and an override `locale.allow` replaced the project's.
- When no layer sets `terms.files`, `lint`, `rules`, `explain`, the language server and `migrate`'s lint pass read the project file `.slopvac/terms.toml` in the directory of the nearest config, or of the `--config` file, when it exists, and skip it only when it is missing. A configless file has no such directory, so it reads no terms file (section 2, rule 4). Any other failure to reach it, such as a `.slopvac` directory that denies traversal, is the coded `terms-io` error that a listed file reports ([policies.md](policies.md), section 3.5). When a config applies, a parent directory's file is not read: a child config that wants those terms lists the file in `terms.files`. `extends` inherits an explicit `terms.files` setting of the parent, not the parent's implicit default file. Any `terms.files` list replaces that default: `files = []` reads no terms file, and an explicit list reads only the files it names. Before 3.0.0-rc.11 the default file was read only when `terms.files` listed it. A project whose file already exists can now get new `terms.casing` findings, lexical exemptions and score changes. A malformed file now makes `lint` exit 2 and the inspection commands fail with its coded error. Set `files = []` in `[terms]` to keep the earlier result.
- An explicit threshold survives a profile change. The resolver picks the final profile across all layers. Then it applies each `thresholds` entry on top, layer by layer (`resolve_for`, which also does this in 2.x).
- `severity_shift` moves the levels that come from rule definitions, styles and the genre chain. A level that a `rules` or `categories` entry sets is final, and the shift leaves it alone. `off` stays `off`, and the result clamps at `suggestion` and `error`. The numbers for each built-in profile are in the profile mapping ([profiles.md](profiles.md)).
- A higher layer cannot reset a field to unset. It sets a value. The one exception is the category budget: `max_per_100_words = "none"` clears a budget that a lower layer set, so a profile override can drop it. 2.x had no spelling for this, and thresholds have none either.

Sticky settings break the rule. `network.offline = true` in any layer, from any file in an `extends` chain, from the `SLOPVAC_OFFLINE` variable or from `--offline`, makes the run offline. No layer can set it back. See [policies.md](policies.md), section 1.3.

Scopes that apply to one file combine in file order, not by specificity. A glob that is more general and later in the file wins over a narrower one earlier. 2.x works this way (`resolve_for`), and 3.0 keeps it because file order needs no ranking of globs.

### 1.3 Project-wide tables

`guidance`, `network`, `review`, `plugins`, `index`, `formats`, `hooks`, `styles`, `extends`, `frontmatter`, `mode` and `exclude` apply to the whole run or to file selection. They are not part of the `Settings` patch. An `[[overrides]]` or `[[genres]]` block that names one is an error, and so is a front matter field of that name. 2.x already rejected `guidance` in an override (`Override._reject_guidance`). 3.0 extends the rule to the other tables.

`mode` is read once per run. The run takes it from its root config, the `--config` file or else the config nearest the working directory, with that config's `extends`. In a run that is not a data-plugin run, that config also supplies the plugins (section 1.3.5). `--mode` on the command line wins over the key, and `prose` applies when neither is set. A run that sets the key behaves as the same run with the matching `--mode`: discovery, the files it reads, standard input and the rules that apply all follow that one mode. A `mode` in a nested config is ignored without a notice. A nested `plugins` list applies to the inputs under it in a data-plugin run, and is ignored in any other run (section 1.3.5). `--explain-config` shows the mode of the run, with the layer that set it, for every input, so a file under a nested config shows the root's mode, not its own.

#### 1.3.1 Plugins

`[[plugins]]` lists every data plugin and code plugin that the project uses, in one array. Each entry has `id`, `source` and an optional `version` requirement. The config does not state the kind: the plugin manifest declares it, and the lockfile records it (plugins.md, section 2).

- Each `id` appears once. A repeated id is an error at the second entry.
- A `source` that is not an `oci://` reference, an `https://` archive URL, a `git+https://` URL that ends in `@` and a 40-digit commit, or a path is invalid. Every `plugins` command, in CI or not, refuses the config with `config-invalid-value`, as it does for an invalid `id` or `version` requirement.
- `core` is reserved for the built-in plugin, which the binary compiles in. An entry with the id `core` is an error.
- A listed data plugin loads only after its content hash is trusted, the same as a code plugin (plugins.md, section 8).
- A listed code plugin loads only after its content hash is trusted: `slopvac plugins trust` records trust, and in CI the `SLOPVAC_TRUST` exception of policies.md section 1.6 applies. Until then neither its process nor its data files load. A command that would call one of its hooks or read one of its data files exits 2. It reports the refusal with its code, such as `plugin-untrusted`, or `plugin-hash-mismatch` for files changed after trust.
- A separate `[[packs]]` array is an unknown key.
- `slopvac plugins add` appends an entry to the project's `slopvac.toml` and checks it by these rules. It also writes the entry's lock entry and installs the plugin (plugins.md, section 8). Trust follows the rules for a listed plugin above.
- A front matter field, an inline directive or a `[[genres]]` block may name a genre that a listed plugin supplies, as `<plugin>:<genre>`. A bare name also works when no other plugin of the run, `core` included, has a genre of that name. A bare name that two plugins have names no genre. The run refuses it with `plugin-name-ambiguous`, which names each qualified genre, and does not lint the document. The lint report and `--explain-config` name a built-in genre by its bare id and a plugin genre as `<plugin>:<genre>`.
- After it loads the plugins that apply to an input (section 1.3.5), slopvac resolves, for that input, the names that refer to them. A style can be named in `styles`. A genre can be named in a `[[genres]]` block, front matter or an inline directive. A name that no loaded plugin supplies is refused with the code it has in a run without plugins: `unknown-style` for a style, and `config-invalid-value` for a genre. An `extends` entry `<plugin>:<name>` does not resolve against a synced plugin yet, and is refused with `config-extends-missing`.
- A plugin style that `styles` lists applies its levels, and the genre chain (layer 3, section 1.1) takes the `categories` and `rules` of a plugin genre's file. It drops the genre's `profile`, as the next items say. A plugin style that `styles` does not list does not apply, the same as a core style.
- In a plugin's genre or style, a bare `categories` or `rules` key names a category or rule of that plugin: `hedging` in a genre of `acme` is `acme:hedging`. A category key that names no category of the plugin is refused with `config-unknown-category`, the same as in a config file. A rule key that names no rule of the plugin is the warning notice `config-unknown-rule`, the same as in a config file. The run continues, and the notice does not change its exit status.
- A plugin's genre or style cannot change the settings of another plugin or of `core` (threat-model.md, X6 and TM-59). The run drops a `categories` or `rules` key that names another plugin, such as `core:prose-craft`. It also drops every `terms` setting of a plugin's style, such as `terms.allow`, because a terms setting reaches every rule, the core spelling rule included. It drops the `profile` of a plugin's genre too, because the profile sets the gates and category budgets of every rule. For each dropped setting the run reports the warning notice `plugin-setting-ignored` with `data.plugin` and `data.key`. `data.key` is the qualified key, the dotted `terms` key such as `terms.allow`, or `profile`. A project sets a core key, a terms setting or a profile in its own config. The core presets set core keys.
- A plugin's genre or style may extend only a genre or style of the same plugin. One whose `extends` names a genre or style that another plugin or `core` supplies is refused with `config-preset-parent-foreign`, and nothing from the plugin loads. This holds for a qualified name such as `core:tutorial` and for a bare style name that resolves to another plugin. A core genre or style may extend any core one.

#### 1.3.2 Plugin indexes

`[index]` sets which indexes `slopvac plugins search` reads (plugin-index.md, sections 5 and 6). It is project-scoped. No user-level config layer exists, and an environment variable, front matter, `[[overrides]]` block, `[[genres]]` block or inline directive cannot set it.

- `default` is a boolean and defaults to `true`. It turns the signed first-party index on or off.
- `[[index.extra]]` is a list of at most 16 extra indexes. The default index does not count. A file with more entries is refused with `config-budget-exceeded`, `data.budget = "index-extra"` and `data.limit = 16`, before the duplicate-name check and before any fetch (policies.md, section 1.9). The loader checks every file, extended files included, and a later layer replaces the list instead of adding to it, so the merged list never holds more than 16. Each entry has `name` and `source`, both required.
- `name` is a lowercase slug of the form of a plugin id: a letter, then letters, digits and hyphens. `core` and `slopvac` are refused, because `slopvac` is the name of the default index. Each `name` appears once. A repeated name is an error at the second entry.
- `source` is an `oci://` reference or an `https://` URL, at most 2048 characters. It carries no user-info. `http://`, `git+https://` and a path are invalid.
- Naming an index grants it no trust (plugin-index.md, section 10).
- A refused `source` is reported with its field, such as `index.extra[0].source`, and the reason: unsupported scheme, user-info, no host, whitespace or too long. The message never repeats the value, because a source can carry a credential (policies.md, section 1.7). Rendered output masks the value of every `index.extra[*].source` in the quoted config line, whichever diagnostic quotes it, keeping the quotes, line and column.

#### 1.3.3 Binary formats

`[formats]` picks the hook that reads a binary format when two or more enabled hooks claim it (plugin-protocol.md, section 5.5.1). It is project-scoped, like `[index]`.

- Each key is a format id of plugin-protocol.md section 5.5.1, such as `docx` or `drawio-png`. Any other key is refused with `config-unknown-key`.
- Each value names one hook as `<plugin>:<hook>`. `core:<hook>` names a built-in extractor, because `core` is the id of the built-in plugin: `core:office` reads the Office Open XML and OpenDocument formats, and `core:diagrams` reads the PNG diagram formats. A value of another form is refused with `config-invalid-value`.
- After the plugins load, the run checks each value. A value that names no `binary-extractor` hook of a listed plugin, or a hook that does not list the format, stops the run with `config-format-unclaimed` and exit 2. The message names the key and every hook that claims the format.
- A mapped format goes only to the mapped hook, and the run reports no `binary-format-ambiguous` for it. A format without a key keeps the rule of section 5.5.1.
- A mapped code plugin still needs `slopvac plugins trust`. The run checks its trust before it lints any document, as section 1.3.4 says, and starts it only when it lints a file of a mapped format.

#### 1.3.4 Plugin hooks

`[hooks]` lists the code hooks that `lint` and `setup` may call. It is project-scoped like `[formats]`, and a later layer replaces each list. Each value names one hook as `<plugin>:<hook>`. A listed plugin's declarative rules, taggers, genres and styles apply as section 1.3.1 says.

A data plugin needs trust too, because its data can change lint results: its content hash must be authorized by `plugins trust` or `SLOPVAC_TRUST` before its data loads. A code plugin's process starts only for a hook that one of three allowlists names: `[formats]` for binary extractors, `[review] provider` for the review provider, and `[hooks]` for every other kind.

- `taggers` lists tagger hooks. Every tagger reads the same document, and the list order changes no result.
- `extractors` maps a suffix to an extractor hook. A key matches `^\.[a-z0-9]+(\.[a-z0-9]+)*$`, is at most 32 bytes, and has a last segment that no built-in or binary format uses. Any other key is refused with `config-invalid-value`. The longest matching key wins. Named and walked files of a mapped suffix are selected, and `exclude` applies to them: a named file that `exclude` covers is skipped with a reason, and a walked one is dropped silently. The hook gets the whole UTF-8 file and returns segments, each linted as its own text run. A finding in a segment without converted `text` maps exactly, and one in a converted segment maps to the whole segment span. A finding from such a file carries no fix: `--fix` leaves the file as it is and reports `fix-extracted-unavailable`. A reply with no segments adds the informational `extract-empty` notice. The notice does not bypass scoring: a scorer reads the file as empty text, so a `min` can fail it (see `lint-report.md`).
- `[[hooks.scorers]]` entries take `hook` and an optional `min`. A score less than `min` fails the document's gate. A repeated `hook` is refused at the second entry.
- `[[hooks.fixers]]` entries take `hook` and `rules`, a list of rule ids or `<plugin>:*` patterns. The list is the fixer allowlist, and `lint --fix` runs the fixers in list order. A finding goes to the first fixer that lists its rule, when the finding has a span, has no built-in fix and no earlier fixer received it. A finding with no span, such as a metric finding, goes to no fixer. A fixer writes only the linted file. It does not write a file that the deny table of `setup` refuses or needs `--allow-path` for, nor the root config or a file of its `extends` graph: the run reports `fix-plugin-protected`. The deny table matches the path under the directory of the root config, whatever the working directory. `lint --fix --dry-run` calls the fixers, prints the diff to standard output and writes nothing. It takes a text-shaped format (`text`, `pretty` or `full`) and refuses a report destination, `--out` or `--open`, with `dry-run-out-unsupported` and exit 2 before the lint, also when the config does not load.
- `reporters` lists the reporter hooks that `--format plugin:<plugin>:<hook>` may select. `recipes` lists the recipe hooks that `setup` may run.
- `[hooks.options."<plugin>:<hook>"]` is sent as `options` to a hook that `reporters` or `recipes` lists. A table for any other hook is refused with `config-hook-options-invalid`. A table enables nothing.
- Before it lints or plans, the command checks every hook it may call. The hook must be listed, installed, declared with that kind and claim in the manifest, and allowed by offline mode. Its trust hash must be authorized by `plugins trust` or `SLOPVAC_TRUST`, and not revoked. A failure exits 2 before any spawn. At spawn the host hashes the plugin tree again and runs the verified copy. In `lint`, the check reads each plugin's lock entry from the lock that the run's plugin load read, so the manifest whose declarations approved the routes and the launch the check approves come from one entry. In `lint` and `setup`, the start of a plugin reads its lock entry again: an entry that differs from the one the check read, because `plugins sync` ran in between, refuses the start with `plugin-lock-changed`. The spawn then refuses a prepared launch whose trust hash differs from the hash that the check computed with `plugin-launch-changed`, even when the new hash is trusted too. A selector that names an unlisted hook exits 2 with `hook-not-allowed`.
- A `[hooks]` route of a kind that slopvac does not call yet stops the run with `config-hook-unsupported` and exit 2, after the checks above and before any spawn.
- Offline mode decides only whether the host starts a plugin. It does not contain one. A plugin that declares `network = true` does not start offline, for any hook.

#### 1.3.5 Plugin sets

A run in which the root config (section 2.2) names no `[hooks]` route and no `[formats]` mapping to a plugin hook, no input's effective config names one, and `--format` selects no plugin reporter, is a data-plugin run. In a data-plugin run, each input takes `[[plugins]]` from its own effective config and the lock `.slopvac/plugins.lock` under the root of its nearest config. Inputs with the same nearest config share one load. Under `--diff-base` or `--diff-working-tree`, a config counts only through the inputs that the diff scope keeps. A config whose files are all unchanged loads no plugin and takes no plugin-set slot. Its `[hooks]` routes do not make the run take the root config. Its `rules` and `categories` keys qualified with `core:` are still checked against the core catalogue, as section 4 says, so `"core:nope"` under `[categories]` stops the run with `config-unknown-category`. Its other keys and its `styles` are not checked. A bare key or a key of a plugin may name something that only an unloaded plugin defines. Each load checks the lock, the provenance floor, the revocations and the trust of every plugin it reaches, required plugins included. A load that fails makes the inputs of that config incomplete and no others.

In any other run, every input takes `[[plugins]]`, `[hooks]` and `[formats]` from the root config, as before. That includes an input below a child config that does not extend the root config: the root config's hooks apply to it, and the child's `[[plugins]]` list does not. The root config is read and must load in every run, as section 2.2 says.

A run loads the plugins of at most 32 configs. The inputs of a later config are incomplete, with `config-budget-exceeded` and `data.budget = "plugin-sets"`.

A config routes the `lint` hooks of at most 8 code plugins, each with its own process. A config over it stops the run with `config-budget-exceeded` and `data.budget = "plugin-hosts"`, from the config alone: no lock, manifest or install is read, and no plugin is checked or started. A plugin that only the selected reporter reaches does not count. `lint --explain-config` checks it too, because it can start a mapped extractor to read a binary input. A command that calls no hook, such as `rules` or `inspect`, starts no plugin, so the limit does not apply to it.

`slopvac validate` checks the genre that a document names against the plugins of the document's own nearest config. It loads them as a data-plugin run does, with one rule-load budget and at most 32 plugin sets. A document of a later config gets the `config-budget-exceeded` refusal as a problem, once for its config, and `validate` exits 2. Configs that list no plugin share the built-in genres and load nothing.

In a data-plugin run, each `--category` or `--disable` value must name a category or rule of some plugin set of the run. Otherwise the run stops with a usage error and exit 2. One exception: a value qualified with a plugin that a config lists, and whose set failed to load, passes the check, because no catalogue can say what that plugin defines. A plugin that loaded in every set that lists it gets no such exception, so `--disable alpha:c.typo` stops the run when `alpha` loaded. In each input, the value selects only what that input's set defines. `--disable alpha:c.r0` leaves an input whose set lacks `alpha` linted in full, and `--category alpha:c` runs no category in it.

**Migration.** Before 3.0.0, `slopvac lint` took `[[plugins]]` from the config of the directory you ran it in, and ignored the lists in configs below it. In a data-plugin run, each file now takes `[[plugins]]` from its own nearest `slopvac.toml`, with what it extends, wherever you run the command. The lock is `.slopvac/plugins.lock` in the directory of each `slopvac.toml` that lists plugins or extends a list: run `slopvac plugins sync` in each of those directories and trust what it installs. Extending a shared list does not share its lock. The other settings come from where they came from before. A run that uses code hooks or a plugin reporter takes every plugin, `[hooks]` and `[formats]` from the root config. `[network]` and offline mode come from the config of the working directory, for the whole run. `slopvac review` reads `[review]` from the config of the working directory.

### 1.4 Provenance

Every resolved value carries a `ConfigSource` (`common.schema.json#/$defs/ConfigSource`):

- `layer` is one of the names in section 1.1, or `env`.
- `file` is the path relative to the project root. A value from a plugin uses `plugin:<id>/<path>`. A `core`, `cli` or `env` value has no file.
- `line` and `column` are one-based and point at the key that set the value. For front matter, they count from the start of the document file, not from the start of the block.
- A `[[genres]]` or `[[overrides]]` value uses layer `override`. The report names the block by its index.

`slopvac lint --explain-config` prints the layer, file, line and column of each value and the value it overrode. 2.x printed only a label such as `overrides[0] (docs/**)` (`provenance` in `resolve_for`).

#### 1.4.1 `--explain-config` output

`slopvac lint --explain-config <targets>` prints how the settings of each input resolve, then exits. It lints nothing: no report, no gate and no summary. It prints text by default and JSON with `--format json`. The JSON spells C1 controls and bidirectional characters in a path as `\uXXXX` escapes, as [the lint report](lint-report.md#read-a-report) describes.

- It writes to standard output and exits 0. A target that cannot be read is reported on standard error as for a lint run, the exit code is 2, and the input is left out of the output.
- An input can name a genre that no layer registers, in its `slopvac:` block or an inline directive. Standard error reports it with the code `config-invalid-value`, as for a lint run, and the exit code is 2. A lint run skips that input, so the output leaves it out. The other inputs keep their records.
- An input whose `slopvac:` block or inline directives have any other error is reported on standard error as for a lint run, and the exit code is 2. The block or the directives that hold the error contribute nothing, and the input keeps its record.
- A nested config that cannot be loaded leaves out the inputs under it and no others (section 2, rule 12). The run exits 2, standard error holds the error of the config, and the other inputs keep their records. The next item covers the configs that every input depends on.
- A config that cannot be loaded stops the run before any input resolves. The exit code is 2 and standard error holds `error[<code>]: <message>` with the code of the failure. In the text form standard output stays empty. With `--format json`, standard output holds what `slopvac lint --format json` prints for the same failure: the lint report (`lint-report`) with no documents and one warning notice that carries the same code. This covers the configs that every input depends on: the `--config` file, or the nearest `slopvac.toml` of the working directory (section 2.2), and each file either one extends. The error names the file that failed as a user can find it, relative to the config root, or `<external>/<file name>` outside it. The warning notice of the JSON form carries the same text in its `path`.
- `--explain-config` with a `--format` other than `text` or `json` fails before any file is read, with the code `explain-config-format-unsupported` and exit 2.
- `--explain-config` with `--min-score`, `--max-per-100-words`, `--locale`, `--category`, `--disable`, `--out`, `--open` or `--verbose` fails the same way, with the code `explain-config-option-unsupported` and exit 2, in both formats. It does not show the command-line layer yet, and the refusal keeps it from ignoring those options.

Both forms keep these guarantees:

- One record per input, in argument order. A record is headed by the input's path as the report shows it (policies.md, section 1.7), or `<stdin>` for standard input.
- Each input resolves as a lint run of the same input resolves it: with its own `slopvac:` block, its inline directives and its genre. The record holds the settings that lint applies to that input.
- The config root is `.` for the working directory, the path relative to the working directory for a directory below it, and `<external>/<name>` for any other directory (policies.md, section 1.7). The root and the path metadata (the input path, the config files and the origins) never carry an absolute path.
- Values are printed as configured, except that a value that is a URL is printed without its user-info, query and fragment. A value that starts with a scheme, such as `mailto:`, is a URL even when it holds whitespace, and a value with whitespace also takes the rule for a URL inside a longer value. This includes the values that the `slopvac:` block and inline directives set.
- Both forms also apply these redactions to values:
  - Each entry of `terms.files` and `terms.blocklists`, final or replaced, shows as the label of its class. Slopvac decides the class once, from the configured text and the path it resolves to. The four classes:
    - A recognized URL shows as `<scheme>://<host>`, then the fixed suffix `/...` when its path is more than `/`. The parsed scheme and host form the base of the label, and the path decides only whether the fixed suffix follows. A port, user-info, each path segment, the query and the fragment therefore stay out of it. The WHATWG URL parser reads a recognized URL with a scheme and a non-empty host, and its text starts with `<scheme>://`. The text between `<scheme>://` and the next `/`, `?` or `#` is the written authority, and it is not empty. The parser skips extra slashes, so it would read a path segment of `https:///private/list.toml` as the host. Its text holds no whitespace, control character or backslash, and no `%` outside a percent-encoded byte. Its authority, up to the first `/`, has no `?` or `#` before its last `@`. For example, `https://user:password@example.test:8443/a/list.toml` shows as `https://example.test/...`.
    - An ambiguous or rejected entry shows as `<redacted>`. That covers a Windows drive prefix (a letter, `:`, then `/` or `\`) with `://` anywhere after it, such as `C:/https://example.test/list.toml`. It covers `@`, `?`, `#`, `%` or a control character outside a recognized URL, such as `my notes?draft.toml`. It covers a URL with an ambiguous authority, such as `https://user:43210?x@example.test`. It covers a URL with an empty written authority, such as `https:///private/list.toml`, `http:///x` or `https:////x`, and a scheme without `//`, such as `https:x/y`. It also covers anything else that is neither a recognized URL nor a path, such as `mailto:` or `x://host/list.toml`.
    - A path is a drive path, or text that the URL parser reads as relative, with none of the characters above. A path that resolves outside the config root shows as `<external>`, with no file name. Links count, and a path that slopvac cannot place shows the same way.
    - A path that resolves inside the root, under the root as written, shows its alias: the path relative to the root, with `.` and `..` folded and `/` separators. It shows only when each character of the alias is an ASCII letter or digit, `.`, `_`, a space, `-`, `/` or `\`. Any other alias shows as `<redacted>`. A path inside the root only through a link from outside it shows as `<redacted>` too.
    - The project names the files of in-root aliases, so an alias can hold a word that looks like a secret. This redaction does not keep such words out.
  - The warning notice of a refused `slopvac lint --format json` run carries the error message. That message follows the same two rules: it quotes no absolute path, and a URL in it keeps only its scheme, host and port. A URL with no authority, such as `file:/etc/x`, keeps only its scheme and shows as `<scheme>:/...`.
- Each resolved key comes with its final value and origin, and the values it replaced follow, highest layer first. The thresholds that the profile supplies are keys too: `thresholds.max_errors`, `thresholds.max_total_per_100_words`, `thresholds.max_unicode_dashes` and `thresholds.min_score`, each with the value the profile gives it ([profiles.md](profiles.md), section 2) and the origin of `profile.name`. A profile that gives no value for a threshold lists no key for it, and a threshold that a layer sets keeps its own origin. A `categories` or `rules` key is always spelled with the qualified id of the catalogue entry it names, such as `core:ste-safety`, however the layer that set it spelled it. A key that names no catalogue entry keeps the spelling of the layer. The keys appear in the order of their key paths, compared segment by segment, and the order does not depend on the input. A key that names a rule or a category is grouped under the catalogue entry it names, so the spellings of one rule are one key.
- The origin of a `core` value has no file. The origin of a value from the `slopvac:` block or an inline directive names the input as the record's heading does, with the line and column of the key in the document.

The text form prints each record as a block, with a blank line between blocks. Below the heading, a block lists `config root: <root>` and one `config file: <file> (<layer>)` line for each file of the config stack. Every field, the heading included, is escaped as one line, so a file name or a value cannot inject a control sequence or a line break. Then comes each resolved key as `<key> = <value>  [<layer> <file>:<line>:<column>]`, and each value the key replaced follows on an indented line `replaced <value>  [<origin>]`.

The JSON form is the document of `explain-config.schema.json`:

- The root has `schema_version` (3), `slopvac_version` and `inputs`, an array with one record for each input that resolved.
- A record has `path`, `config_root`, `config_sources`, `profile`, `genre`, `settings`, `rules`, `configured_rules` and `front_matter_resolved`.
- `config_sources` lists the built-in defaults and then each config file, as the lint report lists them for a document, with the same labels. A config file below the config root shows relative to it. A file outside it but in the same repository shows relative to the root, with `..` for each directory it climbs out of, such as `../../slopvac.toml`. The repository of a path is the nearest directory at or above it that holds `.git`, so a file in a repository nested below the root's is outside the root's repository. A file outside the repository, or outside the root when no repository holds the root, shows as `<external>/<file name>`. When a second `<external>` label would have the same file name, its label is `<external>/2/<file name>`, the third `<external>/3/<file name>`, so no two files share a label. The numbers apply to `<external>` labels only: two files in the repository with the same name have different relative paths, so each keeps its own.
- `genre` is the genre of the input, also when a style keeps its settings from applying (section 1.1). Its `id` and `source` equal the `genre` of the lint report for the same input. The source is `explicit` when a layer names the genre: a config file, a `[[genres]]` block, the `slopvac:` block or an inline directive. It is `detected` when genre detection chose the genre, and `default` otherwise.
- Each entry of `settings` has `key`, `value`, `source` and `replaced`, an array of `value` and `source` pairs, highest layer first. A value keeps the JSON type that the config or the document gave it.
- An origin is `layer`, `file`, `line` and `column`, as in section 1.4. An origin with no file leaves out the `file` key, and no key is ever `null`. A config file outside the config root, such as an `extends` target above it, shows as in `config_sources`, in every origin and in the lint report's `config_sources`: relative to the root with `..` when it lies in the same repository, else as `<external>/<file name>`, never with the directories above or beside the repository. Two such files with one name are told apart as `config_sources` says. The `layer` enum and the level enum of `configured_rules` carry `"x-slopvac-extensible": true`, because the command-line layer is not shown yet and a later release adds it.
- `rules.total` is the number of rules in the catalogue. `rules.configured` counts the rules that a layer gave a level, by `error`, `warning`, `suggestion` and `off`. A rule that no layer names keeps the level of its definition and its genre, and no count includes it. `configured_rules` lists those rules, sorted by id, each with `id`, `level` and `source`. Every id is a qualified id: `core:<category>.<rule>` or `<plugin>:<category>.<rule>`. The level is the one `lint` applies, after the profile's `severity_shift`.
- `front_matter_resolved` is `true` when the input's `slopvac:` block and inline directives took part in resolution. It is `false` when `[frontmatter] enabled = false` turns both off.

## 2. Nearest config

**2.x behavior.** `find_config` runs once from the working directory (`cli.py`, `config_path or find_config(Path.cwd())`). It checks `slopvac.toml`, then `.slopvac.toml`, then a `[tool.slopvac]` table in `pyproject.toml`, in each directory from the start upward. It stops after the first directory that contains `.git`. The docstring of `config.py` says discovery walks up from each target file. The code does not: one config applies to every file in the run.

**3.0 requirement.**

1. For each file, start in the file's directory. Walk up, one directory at a time.
2. The first directory that holds `slopvac.toml` supplies the config. Call it the nearest config.
3. A directory that holds `.git`, as a directory or a file, ends the walk after its own `slopvac.toml` is checked. So does the home directory, when `HOME` is an absolute path; a relative or empty `HOME` sets no home ceiling, because it would resolve against the working directory. `slopvac migrate` ends its search above the migration root at the same ceilings. The repository root, or the home directory, is the last directory eligible for the search. No lookup but `extends` crosses that directory, including the check of an enclosing `exclude` for a config that fails to load (rule 12).
4. A file without a `slopvac.toml` on its path uses the core defaults. It reads no `.slopvac/terms.toml`, whatever the working directory. `migrate` compares a configless file the same way.
5. Only the nearest config applies. A parent config does not merge in on its own. Use `extends` to inherit.
6. `--config <path>` skips discovery and applies that one file to every file in the run. Its directory is the root for globs.
7. Input from `--stdin` uses the nearest config of the working directory.
8. A config pattern in `exclude`, `files` or a negated form matches the path relative to the directory of the nearest config. A file outside that directory matches no override. The 2.x fallback to the bare file name is removed. The `exclude` of every config that encloses the nearest config (the nearest config of each directory above it, up to the ceiling of rule 3) also applies, matched against the path relative to that config's own directory. An enclosing `exclude` reaches the files under a nested config, including a directory that holds its own `slopvac.toml`, and the nested config cannot undo it: a `!` pattern or a longer `exclude` in the nested config removes only what that config's own list excluded.
9. Path values for files (`terms.files`, `terms.blocklists`, a local `plugins` source, `extends`) are relative to the file that holds the value.
10. The walk finds only `slopvac.toml`. A `.slopvac.toml` file or a `[tool.slopvac]` table that the walk meets is a 2.x config and is rejected (section 5).
11. A `pyproject.toml` that the walk meets is parsed to look for `[tool.slopvac]`. When the TOML parser itself fails on it, whatever the file holds, the walk stops with a `config-parse` error: slopvac cannot tell whether the file holds a 2.x config. The error is a parser failure, not a syntax error in the file. A `pyproject.toml` that is malformed TOML is still ignored and the walk goes on, so a parent `slopvac.toml` still applies.

12. A nearest config that cannot be loaded makes the inputs under it incomplete and no others. The run lints every other input and exits 2. Slopvac reports the failure once for that config, with the error code of the failure, the file named as section 1.4.1 says, and the same file as the notice's `path`. When a config that encloses the failed one excludes an input, the input is dropped as for any excluded file and the failure is not reported for it. The configs asked are the nearest config of each directory above the failed one, nearest first, up to the ceiling of rule 3; one that fails to load too is passed over. A failed config at a repository root or at the home directory has no enclosing config, so its failure is reported. A config that every input depends on, as section 1.4.1 lists them, still stops the run.

13. Discovery loads one project config automatically for a document: its nearest `slopvac.toml` and the files that config lists in `extends`. No other project file merges in. The other layers of the order in section 1.1 still apply: styles, the genre chain, `[[overrides]]` blocks, front matter, inline directives and CLI flags. A config has no `root` key: the nearest config is the root for its files, because rules 2, 3 and 5 stop the walk and keep a parent from merging in. A config that sets `root` is refused with `config-unknown-key`, and its help line names this rule.
14. A nested repository is a boundary for the walk up. In ordinary discovery, the walk up stops at the `.git` of the nested repository (rule 3), so its documents use its own `slopvac.toml` or the core defaults. The `exclude` of the project root does not reach them, because rule 8 measures a pattern from the nearest config of the document and a nested repository without a config has none. Two cases differ from that:
    - A directory walk (`slopvac lint .`) still enters a directory below the project root that holds `.git`, as a directory or a file, and lints its documents. Naming the repository as a target is not the only way to reach it. Choose targets whose walks do not reach the nested repository.
    - `--config <path>` skips discovery (rule 6), so no boundary applies and that one file governs every document.
    A config in the nested repository that cannot be loaded gets no fallback from the enclosing `exclude`: the lookup of rule 12 ends at the nested repository's `.git` too, so the failure is reported. `migrate` does not enter a nested repository (section 5).

Resolution is cached per directory, so a run over many files reads each config once.

### 2.1 `extends`

- Entries apply in list order, and a later entry wins. The extending file wins over all of them.
- An entry is a path relative to the extending file, or `<plugin>:<name>` for a config that a plugin ships.
- An extended file is a v3 config. It must carry `schema_version = 3`. It may extend others.
- A cycle is an error that names the chain: `config-extends-cycle`.
- The nearest config decides override globs, wherever the pattern was written. It decides `exclude` globs together with every enclosing config (section 2, rule 8): a file is excluded when any of them excludes it.

### 2.2 Command preflight

**3.0 requirement.** Before a command runs, slopvac resolves the configuration once for the working directory. It takes the command's `--config` file when it is given, or else the nearest config of the working directory (rules 1 to 3 and 10 above), with every file it extends. The network settings `[network] offline` and `update_check` come from this resolution, so offline stays sticky across the whole `extends` chain. `lint` still resolves the nearest config of each input (rule 1).

A resolution that fails stops the command with exit 2. Standard error holds `error[<code>]: <message>`, the line that `lint` prints for the same failure, and standard output stays empty. `lint`, with `--explain-config` too, reports the failure as section 1.4.1 says, so `--format json` still prints the lint report.

A removed 2.x option on the command line is refused with `removed-option` and its migration pointer before the config is read, so a broken or unmigrated `slopvac.toml` never masks it. For `lint`, the `--out` collision check in [lint-report.md](lint-report.md) comes first.

These invocations skip the preflight:

- help, for any command: `--help`, `-h`, `help`, and `slopvac` with no arguments
- `--version` and `-V` without `--json`
- `completions`, `man` and `cli-reference`
- `onboard` and `reference`, which print text built into slopvac and read no project config
- `init`, `validate` and `migrate`, which create, check or convert a config
- `lsp`, which resolves the config of each open document and keeps running, from startup on, while the config does not load. It shows the failure as an error diagnostic on the config file that failed, with the code that `lint` reports for the same failure, and clears it once the fixed file loads. When the TOML parser itself failed on the file, so no position in the text caused the failure, the diagnostic has no position of its own. The protocol requires a range, so the server anchors it to the file start, a zero-width range at line 0, character 0. Its message names the file and no line or column. When an `extends` target is missing or cannot be read, the diagnostic goes on the `extends` entry of the file that names it. While the config or a terms file that it names does not load, each open document shows one `lsp-lint-incomplete` diagnostic instead of findings. The server reads the config again when the client saves a config file, or reports a change to one through file watching. The server asks for file watching only when the client supports dynamic registration of it. With another client, a change made outside the editor takes effect when the file is saved in the editor or the server starts again.
- `report`, so that a user with a broken config can still file a bug. A config fact that the report would include is marked as unavailable. `report` takes no network action until the config resolves (policies.md, section 1.5).

`doctor` resolves the configuration but does not stop when that fails. It reports each file with a status (doctor.md, section 2.3) and exits 2 when one is not `ok`. While the configuration does not resolve, no update check starts.

Every other command stops on a configuration that does not resolve. This includes `--version --json`, whose update state depends on `update_check`.

## 3. Front matter

The block is the mapping under the `slopvac:` key of a document's front matter. Front matter in YAML (`---`), TOML (`+++`) or JSON is read, and the block has the same shape in each. The schema validates the parsed mapping. Conformance instances are YAML.

- `v` is required and equals 3, the same number as `schema_version`. A larger value is an error that names the versions supported and the upgrade command.
- The fields are `genre`, `profile`, `locale`, `thresholds`, `categories`, `rules` and `terms.allow`. No other key is allowed, and a misspelling is an error at its line and column.
- `[frontmatter] allow` in the project config sets which fields take effect. The default is `genre`, `locale` and `terms`. A field outside the list is an error: `config-frontmatter-field-denied`. Slopvac reports it every time.
- The default list lets a document weaken its own gate without a project opt-in, the same way an inline `slopvac-allow` comment does. A document that picks a lenient genre, or lists `terms.allow` words, changes what it is held to. A stricter project removes `genre` from the list. For example, `allow = ["locale", "terms"]` makes a `genre` field in any document an error, and the genre comes from the `[[genres]]` blocks or from detection.
- The `genre` field changes the genre only. Contexts that a `[[genres]]` block or the config assigns to a file are additive, so a document cannot remove them by naming another genre. The report lists both the front matter reason and the path reason.
- A `genre` field or `genre` directive that names a genre that no layer registers is an error with the code `config-invalid-value`. `lint` reports it, skips that document, lints the other documents and exits 2. The message names the place that sets the genre and never names the genre. `validate` reports it as a problem in that document and exits 1.
- `[frontmatter] enabled = false` makes `slopvac:` ordinary data. Slopvac neither reads nor validates it.
- Keys outside `slopvac:` are the document's own and are never checked.
- Keys that start with `x-` are ignored inside the block.

## 4. Other config rules

- Every `slopvac.toml` carries `schema_version = 3`. A file without it, or with 2, is a 2.x config.
- Unknown keys are errors with file, line and column, and the nearest valid key. Keys that start with `x-` are ignored. The exception is a map keyed by rule or category name (`rules`, `categories`). Its keys are data, so `x-` has no special meaning there ([policies.md](policies.md), section 3.3).
- A rule or category key is qualified (`<plugin>:<id>`) or a bare name that is unambiguous across the active plugins. An ambiguous name is an error: `ambiguous-category` or `ambiguous-rule`. The same holds for a bare `--category` or `--disable` value. `--disable <category>` turns that category off, and `--category` turns off every category that it names neither directly nor through one of its rules. A category that either flag turns off has weight 0, so it counts for nothing in the score, as in 2.x ([profiles.md](profiles.md), M7). `--disable <rule>` turns off only that rule. When it is the last enabled rule of its category, the category becomes inactive and weighs 0, as section 1.2 states, so `--disable acme:c.hit` zeroes `acme:c` when `hit` is its only enabled rule. An explicit `weight` for the category keeps it, as for any inactive category. `--category <rule>` keeps the weight of that rule's category; like any `--category` value, it gives weight 0 to every category it does not select. The id `core:ste-words.spelling` names the rule that 3.0 renamed to `core:spelling.locale-variant`. The qualified old id is read as the new id in a `rules` key of every layer, in an `slopvac-allow` directive, and in `--disable`, `--category` and `explain`. The bare old id `ste-words.spelling` is read the same way in a config file, in front matter and in those options. In a style or genre file, a bare key names a rule of the plugin that ships the file. For a plugin, the bare old id stays that plugin's own key. In a genre file of the core, that plugin is `core`, so the bare old id is the core rule and is read as the new id. A style file reads the qualified old id only. No shipped style or genre names the old id. A config key, a front-matter entry, an `slopvac-allow` directive, a flag and `explain` report the info notice `config-renamed-rule`. `explain` writes it to stderr. Reports show the new id. When one table spells the rule more than one way, the new id wins. With no new id, the qualified old id beats the bare one. Each losing entry sets nothing, and its notice says that it was not applied and names the key that won. A losing entry's bare name is not checked for ambiguity, so it cannot cause `ambiguous-rule`; its level is still validated. The local id `ste-words.spelling` is effectively reserved. A bare `ste-words.spelling` key in a config file or in front matter resolves to the core rule and reports the notice, even when an active plugin defines that local id. To name the plugin's rule, qualify it as `<plugin>:ste-words.spelling`. An unknown rule id is the warning notice `config-unknown-rule`. The notice does not make the run incomplete and does not change its exit status ([lint-report.md](lint-report.md), Notice data). An unknown category is the error `config-unknown-category`, and the command exits 2. The message names the config file and the category. For a key in a document's `slopvac:` front matter, the message names the document instead. The schema checks only the form.
- `rules` takes a bare level. The 2.x table form `[rules."x"] severity = "off"` is not valid, because a level is the only field.
- Two blocks in `[[overrides]]` or `[[genres]]` with the same `files` set are an error: `config-duplicate-scope`. This keeps `Config._reject_duplicate_scopes` from 2.x. The patterns compare as a set after whitespace is trimmed.
- A `[[genres]]` block assigns a genre to the files it matches and patches their settings. The genre itself is defined in a genre file (`genre.schema.json`, owned by another bead).
- Config `exclude` and `files` patterns use gitignore syntax. Slopvac checks the file path first, then its parent directories from nearest to farthest, and stops at the first path or directory that any pattern matches. At that path or directory, the last matching pattern wins. A positive match excludes the file for `exclude` or selects it for `files`. A pattern that starts with `!` does neither. If no pattern matches the file or its parents, the list does not exclude or select the file.
- A named input that `exclude` covers is not checked. The report carries an info notice with the code `input-excluded` that names the input and the pattern. A hook-mapped input also keeps its skip reason. A file that a directory walk finds and `exclude` covers gets no notice.
- A threshold absent from a profile and from every layer is unset, and its gate does not run.

## 5. Moving from 2.x

3.0 invalidates 2.x configs. No compatibility mode exists, and there is no warning period. Section 3.7 of [policies.md](policies.md) states the policy.

- A config with no `schema_version`, or with 2, makes every command that reads config exit 2 with `config-legacy-version`. The error names the file and points to `slopvac migrate`. Nothing is linted.
- Discovery treats a `.slopvac.toml` file and a `[tool.slopvac]` table as 2.x configs and fails the same way.
- `slopvac migrate` is the only path. It previews every change and then rewrites the file with comments kept. It compares findings before and after.
- `migrate` reads the Markdown and MDX documents under the project root that `lint` would select under the migrated configs. It leaves out a document that the `exclude` list of its nearest config excludes, or that of a config that encloses the nearest one (sections 2 and 4, and section 2, rule 8). Each list includes what its config inherits through `extends`, and a 2.x config counts in its migrated form. The nearest config can lie above the project root, as section 2 finds it. `migrate` also reads the configs above the project root, up to the ceiling of rule 3 and within the repository bound and the byte budget that section 5 states for the configs it reads, and applies their `exclude` lists to every document. It neither migrates nor rewrites them. As for lint, the walk above the root ends at a directory that holds a 2.x config source and no `slopvac.toml`. A 2.x source is a `.slopvac.toml` file, or a `pyproject.toml` that has a `[tool.slopvac]` table or cannot be read. An enclosing config that fails to load, such as one over the size cap, with malformed TOML or nested deeper than `migrate` parses, adds no `exclude`, and the configs above it still add theirs. It costs the byte budget only the bytes read from it. A nearest config that fails to load still stops the comparison. When the project root lacks a `slopvac.toml`, the nearest config above it is the root config of the run, as it is for `lint` run from the project root. One that fails to load then stops the comparison, even when a config in a child directory covers every document. `migrate` neither reads nor rewrites an excluded document, its directives cannot stop the migration, and the comparison does not lint it.
- `migrate` does not enter a nested repository: a directory below the project root that holds `.git`, as a directory or a file. It neither reads nor migrates a config there, and it neither reads nor rewrites a document there. To migrate that repository, run `migrate` on its root.
- `migrate` checks each file that an `extends` entry names before it reads the file. It reads a file only when the file lies in the repository that holds the project root and in none of its nested repositories. Any other file stops the migration with `migrate-unsafe-path`. With no repository around the root, a file in any repository stops it the same way. Each file counts toward the byte budget of the run, and a file that nests too deep stops the migration with `config-legacy-dropped`. An `extends` graph over one of the budgets in [policies.md](policies.md), section 1.9, such as `extends-depth`, stops the migration with `migrate-lint-failed`.
- The comparison loads no synced plugin. When the effective config of the comparison root, `extends` included, lists `[[plugins]]`, `migrate` exits 2 with `migrate-lint-failed` and writes nothing. The message names the file that supplied the list. A nested config's list stops it the same way, because lint can load the plugins of each input's own config (section 1.3.5). Lint follows a symlinked config, and `migrate` refuses one. It stops the same way, with a message that names the link, on a root config, a config above the project root that section 2 finds, or an `extends` file that is a symlink. A symlinked `pyproject.toml` that the walk above the root checks for a 2.x table stops it too. Inside the repository it reads a config above the root through the repository root with no link followed on the way, so a directory swapped for a link stops the migration the same way. It stops the same way, with a message that names the link, on an `extends` path that passes through a symlinked directory and on a dangling link. A link that resolves to a proper ancestor of the canonical project root is not refused: on macOS, `/tmp` -> `/private/tmp` is one. A link inside the project stays refused, however the path reaches it.
- A setting with no 3.0 equivalent stops the migration with `config-legacy-dropped`. The error names the key, the file, the line and the reason. `migrate` writes nothing until the user removes or rewrites that setting. It reports every such setting in one run, up to the 100-record cap per list.

### 5.1 Dispositions

- **preserve**: the key and its meaning carry over. `migrate` copies the value. For the `exclude` and `files` pattern rows, the key and the patterns carry over, but the files that match can differ, because 3.0 matches as section 4 states.
- **migrate**: 3.0 has the setting under a new key or form. `migrate` rewrites it.
- **remove**: 3.0 has no equivalent. `migrate` fails with `config-legacy-dropped`, except where the table says the removal is lossless or ends in a notice.

### 5.2 Mapping table

Rule and category names change with the plugin model. `migrate` maps a 2.x name such as `prose-format.no-unicode-dash` to its 3.0 qualified id through the rename table in the binary. A name with no entry stops the migration. The exception is a `slopvac-allow` comment that ends on a later line, whatever id it names. 2.x read each directive on one line and rejected that comment. `migrate` leaves it as written, reports `migrate-directive-invalid` as a warning and continues. The table is part of the profile and rule mapping in [profiles.md](profiles.md). The rows below call this "rename".

| 2.x setting | Disposition | 3.0 | `slopvac migrate` |
|---|---|---|---|
| File `slopvac.toml` | preserve | `slopvac.toml` | Adds `schema_version = 3`. |
| File `.slopvac.toml` | migrate | `slopvac.toml` in the same directory | Renames the file. Stops if a `slopvac.toml` exists there, because 2.x ignored the dotfile in that case. |
| Table `[tool.slopvac]` in `pyproject.toml` | migrate | `slopvac.toml` next to `pyproject.toml` | Writes the new file and deletes the table from `pyproject.toml`, keeping its comments. |
| No version field | migrate | `schema_version = 3` | Adds it. |
| `mode` | preserve | `mode` | Copies it. |
| `profile` | preserve | `profile`, as a name | Copies the name. What a tier does changes: it sets thresholds and a severity shift only. The rule defaults it carried move to styles and rule definitions. |
| `exclude` | preserve | `exclude` | Copies the patterns in order. A list replaces the default, as in 2.x. The excluded files can differ: for `["*.md", "!keep/"]`, 2.x lints `keep/a.md` and 3.0 excludes it. |
| Negated globs in `exclude` | preserve | `!pattern` | Copies them in order. 3.0 stops at the first path or directory that a pattern matches, so a negated directory does not bring back a file that a pattern matches itself. For `["build/**", "!build/api/"]`, 2.x lints the files under `build/api/` and 3.0 excludes every file under `build/`. |
| `categories.<name>` as a bare level | preserve | `categories.<name>` | Renames the category. |
| `categories.<name>.severity` | preserve | `categories.<name>.severity`, or a bare level when it is the only field | Renames the category. |
| `categories.<name>.minimum_severity` | preserve | same key, `off` included | Renames the category. In 2.x, `off` sets no floor (`engine.py`, the rank test skips it), and 3.0 gives it the same meaning. |
| `categories.<name>.max_per_100_words` | preserve | same key | Renames the category. |
| `categories.<name>.weight` | preserve | same key | Renames the category. |
| `rules.<id>` as a bare level | preserve | `rules.<qualified id>` | Renames the rule. |
| `rules.<id>.severity` as a table | migrate | `rules.<qualified id>` as a bare level | Renames the rule and writes the bare level. |
| A rule that 3.0 removed, or a category with no rules in 3.0 | remove, with a notice | none | Drops the entry. Each drop prints a non-fatal notice and `migrate` exits 0. A removed category has the code `migrate-category-removed`. A removed rule has the code `migrate-rule-removed`, at info level. Both notices point to [`compat/removed-rules.toml`](compat/removed-rules.toml), which lists the removed rule ids. Policies section 3.7 forbids a silent drop. |
| `thresholds.max_total_per_100_words` | preserve | same key | Copies it. |
| `thresholds.max_errors` | preserve | same key | Copies it. |
| `thresholds.max_warnings` | preserve | same key | Copies it. |
| `thresholds.min_score` | preserve | same key | Copies it. |
| `thresholds.max_unicode_dashes` | preserve | same key | Copies it. |
| `locale.default` | migrate | `locale` | Moves the value up one level. A value other than `en-US`, `en-GB` or `und` has no 3.0 equivalent: the migration stops with `config-legacy-dropped`. |
| `locale.allow` | migrate | `terms.allow` | Moves the list. The words still skip the spelling check. |
| `vocabulary.path` | migrate | `terms.blocklists = [<path>]` | Keeps the path and rewrites each 2.x blocklist: it adds `schema_version = 3` and normalises `pos` values that 3.0 does not accept to their long form. The entries keep `word`, `pos` and `reason`. It rewrites TOML blocklists inside the project only. For any other blocklist it names what to change by hand. Only the four STE vocabulary rules read a blocklist, and they ship off. The same scope therefore also gets a `rules` entry at `warning` for each one that its `rules` or `categories` do not already name. `--preserve-behavior` sets them through the vocabulary companion style instead. |
| `vale.enabled = false` | remove, lossless | none | Deletes the table and lists the deletion in the summary. Vale is gone in 3.0 (architecture record 0001, decision 2). |
| `vale.enabled = true` | remove | none | Fails with `config-legacy-dropped`. |
| `vale.binary` | remove | none | Fails, unless `vale.enabled = false` is set in the same table. |
| `vale.config` | remove | none | Fails, unless `vale.enabled = false` is set in the same table. |
| `vale.styles` | remove | none | Fails, unless `vale.enabled = false` is set in the same table. |
| `guidance.write` | preserve | `guidance.write` | Copies it. |
| `guidance.review` | preserve | `guidance.review` | Copies it. |
| `guidance.review_depth` | preserve | `guidance.review_depth` | Copies it. |
| `guidance.report` | preserve | `guidance.report` | Copies it. |
| None (new) | none | `guidance.level` | Not written. The default is `standard`. |
| `overrides[].files` | preserve | `overrides[].files` | Copies the patterns in order, negated globs included. The selected files can differ, as for `exclude`. Patterns now match from the nearest config's directory. |
| `overrides[].profile` | preserve | same key | Copies it. |
| `overrides[].categories` | preserve | same key | Renames the categories. |
| `overrides[].rules` | preserve | same key | Renames the rules and writes bare levels. |
| `overrides[].thresholds` | preserve | same key | Copies it. |
| `overrides[].locale.default` | migrate | `overrides[].locale` | Moves the value up one level. A value other than `en-US`, `en-GB` or `und` has no 3.0 equivalent: the migration stops with `config-legacy-dropped`. |
| `overrides[].locale.allow` | migrate | `overrides[].terms.allow` | Moves the list. |
| `overrides[].vocabulary.path` | migrate | `overrides[].terms.blocklists` | Same as the project-level row. |
| `overrides[].vale` | remove | none | Same rules as the project-level `vale` rows. |
| `overrides[].guidance` | preserve (rejected) | rejected | 2.x already refused it. The error carries over. |
| Unknown keys rejected (`extra="forbid"`) | preserve | unknown keys are errors | The error gains line and column. |
| Duplicate override scopes rejected | preserve | `config-duplicate-scope` | Fails on the same inputs. |
| Override cascade in file order, last writer wins | preserve | layer 6 | Order is kept. |
| One config chosen from the working directory | migrate | nearest config per file | No rewrite. The effect is described in section 2. |
| Override match on the bare file name outside the root | remove | none | No rewrite. The file matches no override. |
| Table `[tool.slopvac]` and `.slopvac.toml` discovery | remove | none | Section 2, rule 10. |

The `minimum_severity` row has one 2.x quirk. `CategorySettings` declares the field twice. The two declarations are identical, so the duplicate has no effect, and `migrate` ignores it.

## 6. Conformance

The conformance corpus is the lasting golden. Generated schemas must accept and reject the same files.

- `schemas/v3/conformance/config/valid/` holds TOML configs: a minimal one, one that uses every table, and one in the shape `migrate` writes.
- `schemas/v3/conformance/config/invalid/` holds one defect per file. Each is mapped to a JSON pointer in `cases.toml`. The cases cover a missing or old `schema_version`, a 2.x `[vale]` table, unknown keys, bad levels, the 2.x table form of a rule and a `guidance` table inside an override. Further cases cover an invalid plugin id, the reserved id `core` and the retired `[[packs]]` array, and an index with a reserved name, an unsupported source scheme or user-info in its source.
- `schemas/v3/conformance/frontmatter/` holds YAML front matter, including a document with other keys, a document with no `slopvac:` key, and an `x-` key inside the block.
- `schemas/v3/conformance/common/` holds `ConfigSource` instances for each layer shape.

A schema checks form only. These behaviors need the resolver and have their own tests there: ambiguous rule names, duplicate scopes, `extends` cycles, denied front matter fields, and sticky offline mode. A repeated plugin id is an error that JSON Schema cannot express, so the config validator checks it and its tests cover it. The same holds for a repeated `[[index.extra]]` name.
