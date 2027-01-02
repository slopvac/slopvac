---
section: guides
order: 15
label: Configure slopvac
---

# Configure slopvac

A `slopvac.toml` file sets how strict the lint is, which rules run, which files it reads and which words your project spells its own way. The sections follow the settings that most projects change, in the order you meet them. The contract in [config.md](../contract/config.md) states the full merge order, and the schema describes the fields.

The example project below comes from a recorded run. When a pull request changes the docs site, CI replays the commands against the built binary and checks the exit codes, the profile of each document and the config sources.

## An example project

The project holds a root config, two documents and a nested config with a third document. The `drafts` directory is excluded:

<!-- embed: scenario/configuration/inputs -->

The next sections explain each setting of the root config. Check the config first:

<!-- embed: scenario/configuration/check-the-config -->

Then lint the project. The report lists two documents. The `drafts/old.md` file is excluded, and the nested document takes the `relaxed` profile from its own config:

<!-- embed: scenario/configuration/lint-the-project -->

## Create the config

Run `slopvac init --skip-agents` in the project directory. It writes a `slopvac.toml` that holds `schema_version = 3` and every other setting as a commented line, next to a comment that explains it. With no `--skip-agents`, `init` also writes steering for an agent harness, which the [agent setup guide](agent-setup.md) describes.

The new config leaves `profile` unset. While no layer sets it, each document takes the strictness tier of its own genre, so a tutorial and a security policy are not held to one bar. The exception is a style that sets `genre_settings = false`, such as the `core:legacy-*` compatibility styles that `migrate` writes: while `styles` lists one, no genre sets a profile or a level. Set `profile` only when you want a single tier, whatever the genre.

Unknown keys are errors, and each error names the file and line. When the unknown key is a close misspelling of a valid key, the error suggests that key. Keys that start with `x-` are ignored, so you can keep your own notes in the file. The exception is a key inside `[rules]` or `[categories]`: those keys name rules and categories, so an `x-` key there is checked like any other name. An unknown category stops the run with exit 2.

## Know which config applies

For each file, slopvac starts in the directory of the file and walks up, one directory at a time. The first `slopvac.toml` it finds is the nearest config, and only that config applies to the file. The walk stops after the directory that holds `.git`, and after your home directory.

Three consequences follow:

- A parent config does not merge into a nested one. To inherit, list the parent in `extends` (see [Share settings](#share-settings)).
- A file with no `slopvac.toml` on its path uses the core defaults.
- `--config <file>` skips the walk and applies that one file to the whole run.

To see which setting came from where, run `slopvac lint <file> --explain-config`. Each line ends with a source such as `[project slopvac.toml:3:1]`, `[extends ../slopvac.toml:4:1]`, `[front-matter docs/a.md:4:3]` or `[genre plugin:core/genres/consumer.yaml:4:1]`.

The input path and the config root in the output are relative to the working directory, so run the command from the project directory. A path above the working directory shows with `..` while it stays in the same repository, that is, under the same nearest `.git`. A path in another repository prints as `<external>/<name>`, including one in a checkout nested below the working directory. When no repository holds the working directory, every path outside that directory prints this way. Config files, on the `config file:` lines and in the bracketed sources, are relative to the config root instead.

Give the path as you would to `lint`, relative to the directory you run the command in, not to the config. A path that does not exist is an error. For a file or directory that an `exclude` pattern covers, the command prints one line, ``<path>: not checked, the `exclude` pattern `<pattern>` covers it``, then exits 0 with no settings. A directory also counts as covered when it has at least one walked file and `exclude` leaves them all out. When several patterns do so, the line names each of them: ``<path>: not checked, the `exclude` patterns `<pattern>`, `<pattern>` cover each file in it``.

## Set the strictness

`profile` is `strict`, `normal` or `relaxed`. A profile sets the gate thresholds and shifts severities, and nothing else. The example sets `profile = "strict"` and `locale = "en-GB"`.

The example adds `min_score = 80` under `[thresholds]`. The keys are `max_errors`, `max_warnings`, `max_total_per_100_words`, `max_unicode_dashes` and `min_score`. A document fails its gate when it breaks any threshold in force. A threshold that neither the profile nor any layer sets is unset, and its gate does not run. An explicit threshold stays in force when a later layer changes the profile.

`locale` is the spelling target: `en-US` (the default), `en-GB` or `und`. The value `und` turns the spelling check off.

## Turn rules and categories on or off

`[rules]` and `[categories]` map a name to a level: `error`, `warning`, `suggestion` or `off`. The example lowers the `core:prose-inflation` category to `warning` and turns off the `core:prose-craft.first-person-plural` rule.

Write a name as `<plugin>:<id>`. A bare name works when only one active plugin uses it, and an ambiguous bare name is an error that asks you to qualify it. A level that you set here is final: a profile's severity shift does not move it. Find a rule id in a finding, or run `slopvac rules` for the list and `slopvac explain <rule-id>` for one rule.

An unknown rule id is a warning notice and does not change the exit code. An unknown category stops the run with exit 2.

## Choose which files are read

`exclude` is a list of gitignore patterns, matched against the path from the directory of the config. Slopvac checks the file path first and then each parent directory, and the last matching pattern at the first match wins. The example adds `drafts/**`. The built-in list still applies, so `build/**` and the other default directories stay excluded.

Without a config file, the built-in list still applies, and Slopvac matches it against the path from the directory you run the command in. From the parent of `vendor`, `vendor/a.md` is excluded, but from inside `vendor`, `a.md` is checked. A file outside that directory is not matched. In a nested repository below that directory, the path starts at the root of the nested repository, so `vendor/nested/notes.md` is checked when `vendor/nested` holds `.git`.

A config that sets `exclude` extends the built-in list, and `--explain-config` shows both. The built-in list covers `node_modules`, `apm_modules`, `.venv`, `venv`, `dist`, `build`, `vendor`, `target`, `__pycache__`, `.git` and `CHANGELOG.md`. To lint one of them, add a `!` pattern: `exclude = ["!vendor/"]` lints `vendor`. The generated `slopvac.toml` lists the built-in entries in a comment.

The `exclude` of a config also reaches every file below a nested config. A nested config cannot undo it: a `!` pattern or a longer list in the nested config removes only what that config's own list excluded. A nested repository is the exception: its `.git` ends the walk up, so the `exclude` of the project root does not reach its documents.

A file that you name on the command line and `exclude` covers is not checked, and the report carries an `input-excluded` notice that names the pattern. A directory that you name on the command line, whose walked files `exclude` all covers, gets one `input-excluded` notice that names the patterns. Other files that a directory walk finds are skipped without a notice.

## Change settings for some paths

An `[[overrides]]` block patches the settings of the files its `files` globs match. A `[[genres]]` block has `files` and `genre`: it assigns a genre to those files and patches their settings too. For example, `[[overrides]]` with `files = ["docs/**"]` and `profile = "relaxed"` relaxes the documents under `docs`.

The matching blocks apply in file order, and the last writer of a field wins. A later, more general glob beats an earlier, narrower one, because file order needs no ranking of globs. Two `[[overrides]]` blocks, or two `[[genres]]` blocks, in the same file with the same `files` globs are an error, whatever the order of the globs or the spaces around them. A `[[genres]]` block and an `[[overrides]]` block can share the same globs, and both apply. A block cannot set a project-wide table such as `exclude` or `plugins`.

The built-in genres are on the [genres page](../genres/index.md). Run `slopvac genre <file>` to see which genre slopvac picked for a file and why.

## Add project vocabulary

Words your project spells its own way go in `[terms]`, and the key you use depends on what should accept them:

- `allow` is for the casing rules: a heading may capitalize a listed word. The example sets `allow = ["slopvac"]`. It does not exempt a word from the word lists: with `allow = ["leverage"]`, `core:prose-inflation.slop-lexicon` still reports `leverage`.
- A terms file entry whose `term` holds an uppercase letter or a space, such as `term = "Amazon Web Services"`, exempts that text from the lexical rules.
- A single lowercase word in a terms file exempts nothing. A `[[patterns]]` entry, described below, can exempt an identifier.

With no `terms.files` setting, slopvac reads `.slopvac/terms.toml` from the directory of the nearest config, when the file exists. A `terms.files` list replaces that default, and `files = []` reads no terms file. The `slopvac terms` command manages the file.

A terms file can also hold `[[patterns]]`, for identifiers that are too regular to list one by one. Each entry has a PCRE2 `pattern` and an optional `description`. A match exempts its text from the lexical rules, as a listed term does. For example, an entry with `pattern = '\bACME-STD-\d+\b'` exempts the `ACME-STD-` numbers. Anchor each pattern to the identifier it declares, because a broad one hides real findings.

Run `slopvac terms list --patterns` to list patterns in the project terms files. Lint also applies the patterns of plugins, which this command does not list. The limits on pattern count and matching work are in the [config contract](../contract/config.md) and in [plugins.md, section 6](../contract/plugins.md).

## Share settings

`extends` lists configs to merge below the current one, lowest first. A later entry wins, and the extending file wins over all of them. Paths are relative to the file that holds them, and an extended file must carry `schema_version = 3`.

These refusals stop the load with exit 2. An `extends` path that does not exist reports `config-extends-missing`: fix the path. A file that exists but cannot be read, or is not UTF-8, reports `config-io`: fix its permissions or encoding. A chain that loops back on itself reports `config-extends-cycle`: remove one link of the loop. A chain deeper than 32 levels, or a graph past its file or byte budgets, reports `config-budget-exceeded` with the budget in `data.budget`: flatten the chain. The limits are in [policies.md, section 1.9](../contract/policies.md#19-input-size-caps).

`extends` is how a nested config keeps the settings of the project root. The nested config of the example sets `extends = ["../../slopvac.toml"]` and changes only the profile. Ask for its resolved settings, and each one names its source:

<!-- embed: scenario/configuration/explain-the-profile-of-a-nested-file -->

The `locale` and `min_score` settings come from the extended root, and the `profile` comes from the nested file. Without `extends`, a nested config stands alone.

## Set options for one document

A document can carry its own settings, after the project layers and before the command line:

- Front matter. A `slopvac:` block in the front matter, with `v: 3`, sets `genre`, `profile`, `locale`, `thresholds`, `rule_thresholds`, `categories`, `rules` or `terms.allow`.
- Inline directives. A comment such as `<!-- slopvac:locale=en-US -->` sets a field for that document.

The project decides which front matter fields count. `[frontmatter] allow` defaults to `genre`, `locale` and `terms`, and a field outside the list is an error. A stricter project removes `genre` from the list. A document can set `rule_thresholds`, the threshold of a metric rule, only when the project adds `rule_thresholds` to the list. `enabled = false` makes the block ordinary data.

The full order of layers, from the lowest, is: core defaults, styles, the genre chain, `extends`, the project config, matching `[[overrides]]` and `[[genres]]` blocks, front matter, inline directives and command-line flags. A style with `genre_settings = false` in `styles` turns the genre chain off for every document.

## Use plugins

`slopvac plugins add <id>` appends a `[[plugins]]` entry to `slopvac.toml`, locks the version in `.slopvac/plugins.lock` and installs the plugin. Slopvac loads a plugin only after you trust it, so the install is two commands: `slopvac plugins add terms`, then `slopvac plugins trust terms`. A code plugin and a data plugin from an archive, OCI or git source are trusted by content hash, so a changed tree needs trust again. A data plugin in a project directory read in place is trusted by its location: the record does not cover what the directory holds later, and a moved directory needs trust again.
The [Plugins page](../plugins/bundled/index.md) lists the first-party plugins and their install lines. A config takes `[[plugins]]` from itself and the configs it extends.

Each file gets the plugins, `[hooks]` and `[formats]` of its own nearest config, with what that config extends, and the lock `.slopvac/plugins.lock` in that config's directory. Files under one config share one load. The kind of plugin does not matter: a listed code plugin follows the same rule. Run `slopvac plugins sync` in the directory of each `slopvac.toml` that lists plugins. A child config that does not extend the root config takes none of the root config's plugins, hooks or formats.

Two cases differ:

- A nested config that extends the `slopvac.toml` of a directory above it, and inherits the list without redeclaring it, uses the lock of that directory. A nested config that declares the list itself, even the same list, uses its own lock.
- A run that selects a plugin reporter with `--format` needs a single config, which supplies the plugins, hooks and formats of every file. With files under more than one config, it stops with `reporter-config-ambiguous` before it lints anything: pass `--config` to choose the config.

The [contract](../contract/config.md) states this under plugin sets.

`plugins trust` always needs the plugin id. `slopvac plugins trust` alone fails with a usage error.

In CI, name the hash of a data plugin in `SLOPVAC_TRUST` instead of running `plugins trust`. The variable authorizes the run that reads it and stores no trust record. For a data plugin read in place, the hash covers the plugin id and the path text of its `source`, so it authorizes whatever directory stands at that path in the checkout. A code plugin's hash is not portable, because it covers the install path and the `PATH`. On a fresh runner, no saved hash matches a code plugin that receives an environment value such as `ACME_TOKEN`. [Code plugins](../ci/github-action.md#code-plugins) says which runners can approve one.

A code plugin starts with a minimal environment. To pass it a variable of your shell, list the name in the `env` key of its `[[plugins]]` entry in the root `slopvac.toml`, as in `env = ["ACME_TOKEN"]`. The plugin receives the variable only when its manifest also lists the name in `env`. Only the root config passes variables, even when a nested config lists them. The trust hash covers the names and the values the plugin receives, so trust the plugin again after you change the list or the value, such as after a token rotation. Slopvac replaces an exact copy of a granted value of 8 bytes or more in its own output with `[redacted:<NAME>]`. The redaction does not contain the plugin: it can still write the value to a file or the network, or print it in another encoding. Grant a credential with the narrowest scope that the plugin needs.

All plugins of one run share an output budget: 2 GiB of standard output, 512 MiB of standard error and 4000 messages that match no request. When a plugin crosses a limit, it fails with `plugin-protocol-violation`, and the run starts no further plugin. A binary extractor has its own budgets, such as 32 MiB of extracted text for each document. A breach is `extract-budget`, with `data.budget` and `data.limit`, and the run exits 2. A config that routes the hooks of more than 8 code plugins fails with `config-budget-exceeded` and `data.budget = "plugin-hosts"`.

## Check the result

- `slopvac validate` checks the config and the files it names. `slopvac validate .`, or `validate` with named files, also checks the front matter and inline directives of those documents, without linting.
- `slopvac lint <file> --explain-config` prints every resolved setting with its source.
- `slopvac doctor` reports the config chain of the working directory, which is its nearest config and the files that config extends. It also reports the health of the plugins with the cause of each refused load, the reviewer agent files that `slopvac setup` manages and the status of the cached revocation list. It does not list the configs of nested directories.

A nested config that fails to load makes the files under it incomplete and no others. The run lints everything else and exits 2. A failure in the config of the working directory, or in the file that `--config` names, stops the run before it finds any file, and `lint` reports no documents.

## Move from 2.x

A command that needs a valid config rejects a 2.x config with `config-legacy-version` and exit 2. `--help` and `--version` without `--json` still run, and so does `migrate`. Run `slopvac migrate` to convert the config, the inline directives and the steering blocks, and read the [migration guide](../migrate-2-to-3.md) first.

## Next steps

- The [configuration reference](../config/index.md) lists the fields.
- The [contract](../contract/config.md) states the merge rules and the discovery steps.
- The [CI guide](ci.md) shows how to run the same config in a pipeline.
