# Migrate from 2.x to 3.0

3.0 has no 2.x compatibility mode: a 2.x config makes every command that reads config exit 2 with `config-legacy-version`. `slopvac migrate` is the only path.

A config with no `schema_version`, or `schema_version = 2`, needs migrating. `schema_version = 3` alone prints `Nothing to migrate.`

## 1. Find the 2.x surfaces
<!-- prime: include -->

Look for:

- `.slopvac.toml`, or a `slopvac.toml` with no `schema_version = 3`.
- A `[tool.slopvac]` table in `pyproject.toml`.
- `slopvac-allow` comments whose `rule=` value has no plugin prefix, such as `rule=prose-format.no-unicode-dash`.
- Steering blocks between `<!-- slopvac:begin -->` and `<!-- slopvac:end -->` in agent instruction files. Slopvac reads those two comments as [steering markers, not directives](contract/config.md#111-inline-directives).

## 2. Preview
<!-- prime: include -->

```sh
slopvac migrate
```

It prints a diff and the finding count of each rule that changed, from the 3.0 engine on your files before and after migration. On the before side, each 2.x config and `slopvac-allow` rule id reads in its 3.0 form, and a document outside every config reads under the 2.x `normal` profile. Both sides load the terms files and word blocklists of their config and leave out the documents that its `exclude` list names. The counts do not come from 2.x and do not show that 2.x results stay the same. It exits 0 with every file unchanged. `--format=json`: `migrate-output.schema.json`.

## 3. Resolve blockers
<!-- prime: include -->

A 2.x setting with no 3.0 equivalent stops the command with exit 2 and one `config-legacy-dropped` line per setting (file, line, key, reason), before it writes.

Causes:

- `[vale]` with `enabled = true`, or with `binary`, `config` or `styles` and no `enabled = false`. Delete the table or set `enabled = false`.
- A rule or category name that is not in the rename table.
- An unknown key, or a `guidance` table inside an override.

A `slopvac-allow` comment that ends on a later line does not stop the command, whatever id it names. 2.x rejected such a comment, so migrate leaves it as written and warns `invalid 2.x directive, left as is` (`migrate-directive-invalid`).

Edit and preview again.

A 2.x category with no rules, or a rule that 3.0 removed, is dropped with `migrate-category-removed` or `migrate-rule-removed`. Both exit 0 and point to `removed-rules.toml`.

These also exit 2 and write nothing, except as `migrate-io-failed` notes:

- `document-too-large`: a document is over 64 MiB. Split it.
- `config-too-large`: a config is over 1 MiB. Shorten it.
- `migrate-run-limit`: over 100,000 entries or 1 GiB. Use less.
- `migrate-not-utf8`: a file is not UTF-8. Convert it.
- `config-parse`: a config is not valid TOML. The message gives the line.
- `config-invalid-type`: `schema_version` is not an integer. Fix it.
- `migrate-lint-failed`: the lint could not finish. Fix the file named.
- `migrate-config-conflict`: one directory holds more than one config source. Keep one and remove the others.
- `migrate-unsafe-path`: a path leaves the project, crosses a link or shares an inode, or a backup is in the way. Move or remove the path named.
- `terms-file-too-large`: a blocklist file is over 1 MiB. Shorten it.
- `migrate-io-failed`: a filesystem operation failed. A write or a restore can fail after it changed some files, or after it finished and only its summary could not be printed. Before you run either again, fix the file or permission named and check the checkout and the backup directory. A finished restore removes its backup, so running it again fails.

`config-already-migrated` is the library's name for a config that has a `schema_version` of 3 or later. The command skips such a config and does not print the code.

## 4. Apply
<!-- prime: link -->

```sh
slopvac migrate --write
```

It copies each replaced file to a new backup directory, `.slopvac/migrate-backup/<UTC time>/`, then rewrites it. Config comments and key order stay. A comment above a first `[vocabulary]` table moves to the head of `slopvac.toml`. It:

- Moves `.slopvac.toml` and `[tool.slopvac]` into `slopvac.toml` and adds `schema_version = 3`.
- Renames categories and rules to 3.0 names. A rule with only a `severity` becomes a bare level.
- Moves `locale.default` to `locale`, `locale.allow` to `terms.allow`, and `vocabulary.path` to `terms.blocklists`. The STE vocabulary rules that read a blocklist ship off, so it also turns them on with `rules` entries at `warning`.
- Rewrites each TOML blocklist it names: adds `schema_version = 3` and long-form `pos` values (`Noun` to `noun`).
- Deletes a `[vale]` table that has `enabled = false`.
- Qualifies the rule id in each `slopvac-allow` comment, except in code fences and code spans. A comment that ends on a later line stays as written, whatever id it names. A comment for a removed rule that opens its line becomes `<!-- -->`, so the blocks around it stay apart. Elsewhere in a line it is deleted. An MDX document is not rewritten: for each comment there that needs a change, the command warns with the file and line (`migrate-directive-mdx`). MDX has no HTML comments, so a comment in the text of such a document also stops the run with `migrate-lint-failed`. Remove that comment by hand and run the command again.
- Replaces each steering block with the 3.0 text, except markers that code shows: in a code fence or an indented code block, they stay as written.

It stops if one directory holds more than one of `slopvac.toml`, `.slopvac.toml` and `[tool.slopvac]`. Remove the unused ones.

It stops and names the file and line for a blocklist that is outside the project, missing, 2.x JSON or YAML, or has a `pos` 2.x rejected.

`--preserve-behavior` keeps the 2.x thresholds and the 2.x level of every rule but one. It does not keep the 2.x verdicts. It writes `profile` for the thresholds and the `core:legacy-<profile>` style for the category and rule levels. Under `strict` and `normal`, that style sets `ai-tells-content-shape.superficial-ing-analysis` to `warning`, where 2.x gave it `error`. The rule reads part-of-speech tags in 3.x and finds far more, so the error count of a migrated run can differ from 2.x, and a run that 2.x failed can pass. `ste-verbs.passive-voice`, `ste-verbs.complex-tense`, `prose-craft.unclear-antecedent` and `ste-practices.unclear-demonstrative-this` keep their 2.x levels, but they also read part-of-speech tags in 3.x and find more. Expect more findings from them than 2.x reported; under `strict`, where `ste-verbs` is an `error` category, a run that 2.x passed can fail. A config that sets the level of the rule or its category keeps that level. The deviation is in [profiles.md](contract/profiles.md), section 1. Each override then needs one pattern, such as `docs/api` or `docs/**`. Others fail with `migrate-override-overlap`. An override that sets a profile takes that profile's levels in its own block.

Before it writes, the command loads each new config as 3.0 does. A config that 3.0 refuses stops it with exit 2 and `migrate-output-invalid`, and nothing is written. It also stops that way when an override sets a profile and a category applies above it. Such a category is set in that override, or in another override whose files meet its files. A category that 3.0 removed does not count there. Any category named at the top level counts as well, even an empty entry or a category that 3.0 removed. The migrated config could not keep the 2.x levels there.

It also stops that way for some rule entries that 2.x ignored for some files. For those files, the command adds a guard override that turns the rule off. A guard with a `files` list of its own is added at the end. A guard that repeats the `files` of an existing override must merge into it, and the command stops when it cannot. The merge fails when an earlier override turns the rule's category off for the files of one document, and a later override that contains those files sets the rule. 3.0 refuses two overrides with the same `files`, with `config-duplicate-scope`. Move the rule into an override that covers only the files where it applies.

When the 2.x config sets `vocabulary.path`, `--preserve-behavior` also lists the companion style `core:legacy-<profile>-vocabulary`, so the word blocklist keeps reporting at the 2.x level. Two layouts stop with `migrate-output-invalid`, exit 2 and nothing written: a `vocabulary.path` that only an override sets, and a blocklist together with any profile switch in an override.

A data plugin now needs trust, as a code plugin does, because its data changes lint results. After `slopvac plugins sync`, run `slopvac plugins trust <id>` once for each data plugin that the config lists or that a listed plugin requires. Until then `slopvac lint` stops with `plugin-untrusted` and exit 2. `slopvac plugins status` shows that the plugin is not trusted. An installed data plugin is trusted by its content hash, so a changed one needs trust again. A data plugin read in place from a project directory is trusted by its location: an edit needs no new trust, and a move does. In CI, name each hash in `SLOPVAC_TRUST`. For a plugin in a project directory, use the `SLOPVAC_TRUST hash` that `plugins trust` prints, which covers the id and the path text and never the files. For any other plugin, use the content hash.

### Check the write

The before side can be approximate. When the command cannot reproduce the 2.x settings of a config, it prints a warning for that config and the line `Findings: the comparison is incomplete for <configs>`, and the JSON lists those configs in `incomplete`. An empty `by_rule`, or no counts at all, then does not show that nothing changed. Check the warnings and `incomplete` before you read the counts.

Before the write, save the JSON preview. Pass the same path and migration flags that you pass to `--write`, such as `--preserve-behavior`, because the counts describe the migration that those flags make. A preview without `--preserve-behavior` does not describe a `--preserve-behavior` write.

```sh
slopvac migrate --format=json > migrate-preview.json
```

Lint the project after the write:

```sh
slopvac lint . --format json > lint-after.json
```

Exit status 2 means that the lint is incomplete: some documents or checks did not run, so the counts are partial. Fix what its notices and `unchecked` entries name, and lint again before you compare. Compare only a run that exits 0 or 1.

For each rule in the `by_rule` list of `migrate-preview.json`, count the findings with that rule id in `documents[].findings[]` of `lint-after.json`, over the Markdown and MDX documents. Each count should equal the rule's `after` value. `lint .` also lints other file kinds, and the preview lists only the rules whose count changed, so compare those rules and those documents only. A config listed in `incomplete` has no reliable `before`.

Matching counts are a spot check, not proof that the write made the previewed change. They cover only the rules whose count changed, and a finding can move to another line or document without changing a count. Read the diff of the preview for the full change.

## 5. Verify and undo
<!-- prime: include -->

Check the write as "4. Apply" says.

To undo a write, run `slopvac migrate --restore`. It uses the backup of the last write, restores backed-up files, removes created files and deletes the backup. It keeps a `.slopvac/` directory you had before. Without `--force`, a file changed since stops it with `migrate-file-changed`. A write that still has changes to make stops until you restore or remove that backup. To keep the migration, remove the backup directory. A second `slopvac migrate` finds nothing to change.

## 6. Removed in 3.0
<!-- prime: link -->

These 2.x surfaces fail with exit 2. Update scripts, CI and hooks by hand. The [compatibility matrix](contract/compat/matrix.md) ([JSON](contract/compat/matrix.json)) gives the 3.0 disposition of every 2.x command, option, Action input and output, and hook.

| Surface | What to do |
|---|---|
| `--profile` on `lint`, `rules`, `explain` and `init` | Set `profile` for the thresholds and `styles = ["core:legacy-<profile>"]` for the 2.x levels in `slopvac.toml`. |
| `--rules-dir` on `lint`, `rules`, `explain`, `prime` and `reference` | A 2.x rules directory does not load as it is. Convert its rules to 3.0 rule files, list them in the manifest of a local data plugin, and declare that plugin in `slopvac.toml`. |
| `--no-vale`, `doctor --binary` | Delete the flag. Vale is removed. |
| `--comments` | Use `--mode code-comments`. |
| `compile` and its options (`--outdir`, `--profile`, `--config`, `--rules-dir`, `--no-validate`, `--format`) | Delete the call. Vale styles are removed. |
| `cache` and its options (`--prune`, `--all`) | Delete the call. The Vale cache is removed. |
| Action inputs `profile`, `vale`, `vale-version` and `rules-dir` | Delete the input. Any value fails the step, including an empty one or `false`; only the reserved value `<removed in 3.0>`, the inputs' default, passes as if omitted. Set `profile`, `styles` and plugins in `slopvac.toml`. |
| Action inputs `annotate`, `upload-sarif` and `source` | Delete the input. The step fails with exit 2 while any of these inputs is set; any value fails it, including an empty one or `false`, except the reserved value `<removed in 3.0>`, which passes as if omitted. Use `reporter` for `annotate`. Use `sarif: false` to skip the SARIF write and upload; 3.0 has no write-only mode. Build the binary in an earlier step and pass it as `binary`, or pin a release with `version`, for `source`. |
| Hook id `slopvac-no-vale` | Delete the hook. |
| Hook id `slopvac-strict` | Use the `slopvac` hook with `profile = "strict"` and `styles = ["core:legacy-strict"]` in `slopvac.toml`. |

Old Action tags are immutable, so they cannot warn you. For the root Action:

- A 2.x root Action with an empty `version` and an empty `source` resolves the latest stable release on PyPI, which is 3.0 or later.
- 3.0 removes `--no-vale`, `--profile` and `--rules-dir`, and refuses each with exit 2. A 2.x Action passes `--no-vale` when `vale` is false (2.1 and later), `--profile` when `profile` is nonempty, and `--rules-dir` when `rules-dir` is nonempty.
- To stay on 2.x, set `version` to the latest 2.x release, without a leading v, and leave `source` empty. `gh release list -R slopvac/slopvac --exclude-pre-releases --exclude-drafts --limit 200 --json tagName -q '[.[].tagName | select(startswith("v2."))][0][1:]'` prints it. To move to 3.0, follow the rest of this guide.

## 7. Schema IDs moved to slopvac.dev
<!-- prime: link -->

The `$id` of every v3 schema moved to a new base. The file names stay the same.

| Before | After |
|---|---|
| `https://slopvac.github.io/slopvac/schemas/v3/<name>.schema.json` | `https://slopvac.dev/schemas/v3/<name>.schema.json` |

For example, `https://slopvac.github.io/slopvac/schemas/v3/config.schema.json` is now `https://slopvac.dev/schemas/v3/config.schema.json`. The move is decision D1 in [policies.md](contract/policies.md), section 3.2. No schema body changed apart from its `$id`. A `$ref` between schemas is relative, such as `common.schema.json#/$defs/...`, so it now resolves against the new base.

During the redirect window the old URLs still answer. Each old schema URL serves the same bytes as the new one, so the body it returns carries the new `$id`.

If you pinned a validator to the old IDs, update it:

- Fetch each schema from its new URL, or copy it from `schemas/v3/` of the release you run.
- Register each schema under the `$id` that its file carries, instead of a URL you wrote down. A registry keyed by the old URLs cannot resolve a `$ref`, because the relative `$ref` now names the new base.
- Replace the old base in any `$schema` value, `$ref` or allow list of schema URLs in your own files with `https://slopvac.dev/schemas/v3/`.
- Search your configuration for `slopvac.github.io/slopvac/schemas/`. After these steps the search finds nothing.
