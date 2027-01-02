# Slopvac 3.0 profile and tier mapping

Status: contract for 3.0. Plan: [slopvac-3.md](../design/slopvac-3.md). Config: [config.md](config.md). Plugins and styles: [plugins.md](plugins.md). Compatibility matrix: [compat/](compat/).

A 2.x profile cannot be a threshold plus a severity shift. `profiles.py` sets a severity, a density budget and a weight for each category. It also sets per-rule defaults, and each rule YAML file carries a `tiers` entry per profile. The dispositions are not monotonic. `orwell-voice` is a warning at strict and an error at normal, and `meta` is an error under each profile. 3.0 removes `tiers` and gives a profile two jobs: gate thresholds and a severity shift. This document says where the rest goes.

## 1. Mapping

| 2.x | 3.0 |
| --- | --- |
| Profile name in `profile` | The same name. The 3.0 profile sets the thresholds in section 2. Its `severity_shift` is 0. |
| Category severity, budget and weight in `profile_defaults` | The `categories` table of the style `core:legacy-<profile>`. |
| Per-rule defaults in `profile_rule_defaults` | A `rules` entry in that style, unless the category already gives the rule that level. An `off` default in a category that is `off` at the profile needs no entry: `core:legacy-relaxed` has none for `prose-craft.latinisms`, `ste-practices.gendered-or-exclusionary-language`, `ste-practices.latin-abbreviation` and `ste-practices.unclear-pronoun`. |
| Rule `tiers`: `enforced` | No entry. The rule reports at its level. |
| Rule `tiers`: `advisory` | A `rules` entry at `suggestion` when the category level is higher. |
| Rule `tiers`: `excluded` | A `rules` entry at `off`, always, even inside a category that is already off. |
| Judgement rule `tiers` | A `rules` entry for each judgement rule: `enforced` is `error`, `advisory` is `suggestion`, `excluded` is `off`. |
| `thresholds` of the profile | The profile thresholds in section 2. |
| Genre to profile (`genres.py`) | The `profile` field of the genre file (plugins.md section 4). |

`scripts/contract/profile_mapping.py` wrote the styles from the 2.x engine at the 2.x oracle commit `f95e45165649e29dd876e60520425b60b53c73b4` (tag alias `slopvac-2x-oracle-final`), and they live in [`compat/profiles/`](compat/profiles/). They are recorded files: no generator rewrites them on 3.x, so a change is a reviewed edit. `tests/contract/test_profile_mapping.py` and `tests/contract/test_preserve_behavior_frozen_2x.py` check them against the frozen 2.x results. They cover the whole catalogue: the checked rules and the judgement rules. The numbers per profile are in [`compat/profiles/mapping.json`](compat/profiles/mapping.json), with the per-rule defaults of each profile, and a test holds its `rule_entries` and `categories` counts equal to each style.

The styles name only categories that own at least one rule. The 2.x profile tables also list categories that own none: `meta`, `orwell-voice`, `prose-density` and `ste-vocabulary`. Nothing in them could report, so the styles leave them out. `slopvac migrate` drops each such category, at the top level and in every override, and prints a `migrate-category-removed` line that names it. The 2.x rule `ste-words.spelling`, which 2.x generates from the locale, has no 3.0 rule, so the styles leave it out and `slopvac migrate` drops it.

The styles also set the `terms` and `diagram` categories to `off`. Both are new in 3.0, so under a legacy style they report nothing and count for nothing in the score. The `off` level makes the diagram category inactive, so it weighs 0 until a layer turns one of its rules on (config.md, section 1.2). A category level does not reach a judgement rule (see "Judgement rules" below), so each style also sets the three diagram judgement rules, `diagram.note-needed`, `diagram.over-explained` and `diagram.prose-restates`, to `off` in `[rules]`. Without those entries they would join the `consumer` review checklist, which 2.x did not have. An inactive category keeps a weight that a style sets explicitly.

Each legacy style names the 2.x weight of all categories that 2.x weighted. A category whose rules the style turns off one by one, such as `prose-inclusive` under `core:legacy-relaxed`, therefore still counts as it did in 2.x. A config entry above the style turns `terms` or `diagram` on again. Neither `terms` nor `diagram` has a 2.x name, so the rename table has no entry for them. Where a profile switch restates the style (step E3), `slopvac migrate` writes `terms` and `diagram` as `core:terms` and `core:diagram`, so that a plugin category of the same name cannot make them ambiguous.

The styles set the four vocabulary rules (`ste-verbs.verb-form-not-listed`, `ste-words.verb-or-adjective-form-not-permitted`, `ste-words.word-outside-controlled-vocabulary` and `ste-words.word-used-in-wrong-part-of-speech`) to `off`. Vocabulary checking is opt-in: 2.x ran it only when `vocabulary.path` was set, and a style cannot set a word blocklist. Each profile has a companion style, `core:legacy-strict-vocabulary`, `core:legacy-normal-vocabulary` or `core:legacy-relaxed-vocabulary`. It sets only those four rules to the level the 2.x profile gave them: `error` under strict, `suggestion` under normal and `off` under relaxed. The companions were recorded from the same data as the styles.

When `slopvac migrate --preserve-behavior` moves a top-level `vocabulary.path` into `terms.blocklists`, it lists the companion after `core:legacy-<profile>` in `styles` and writes no vocabulary rule in any config layer. The levels then sit in the style layer, where 2.x kept its profile defaults, so authored rules, category levels, floors and later overrides resolve as they did in 2.x. An override that changes the path keeps the same levels.

`core:legacy-strict` and `core:legacy-normal` set `ai-tells-content-shape.superficial-ing-analysis` to `warning`, where 2.x gave it `error` through its category. 3.x differs on purpose: the rule reads part-of-speech tags now and matches about 14 times as often. In the human documents of the accuracy corpus, it had 12 findings before that change and has 168 after it. `core:legacy-relaxed` keeps the 2.x `suggestion`. The tier of the rule in each profile and the review checklist are as in 2.x. A layer above the style that sets the level of the rule or its category still wins. A migrated 2.x config that wrote a field of the category `ai-tells-content-shape` therefore gives the rule what 2.x gave it (E1 and E5, section 4). The rule gets the authored category level, or `error` under strict and normal when the config authored no `severity`.

### Removed rules

The file lists the 2.x rules that 3.0 drops, the rules that it merged into another rule included. [`compat/removed-rules.toml`](compat/removed-rules.toml) is the source of truth for the list: each entry has the rule id, a reason and the decision behind it, and the reason of a merged rule names the rule that holds its check now. `slopvac migrate` drops any config entry that names one of them. Outside an MDX document, it also drops any suppression directive that names one. A test checks that each id is a 2.x rule. `mapping.json` copies the list under `removed_rules`, and a test holds the two equal.

### Migrate decisions

- `--preserve-behavior` writes `core:legacy-<profile>` as the style, as step E1 says. 2.x used `legacy-<profile>`. The new name is intended.
- Outside an MDX document, a suppression directive whose bare rule id the rename table does not know stops the migration. `migrate` reports it as a `config-legacy-dropped` blocker that names the file and line, and exits 2 before it writes. A directive that names a rule of the removed list is not a blocker: `migrate` deletes it and reports a `migrate-rule-removed` note with its file and line. A directive whose id holds a `:`, such as a plugin rule, stays as written.
- `migrate` does not rewrite an MDX document, so a directive there draws no `config-legacy-dropped` blocker and no `migrate-rule-removed` note. For each directive that it would rename, delete or block on in another document, it warns `migrate-directive-mdx` with the file and line. MDX has no HTML comments, so a document that holds a directive as a comment in its text does not parse, and the run then stops with `migrate-lint-failed`. The user removes that comment by hand.

### Judgement rules

A judgement rule produces no finding. In 2.x its tier decided whether the review checklist lists it and whether a failure blocks the verdict. Its category level and its `[rules]` entries were ignored. The level of a judgement rule in 3.0 is the review level: `error` blocks the review verdict, `suggestion` reports without blocking, and `off` skips the rule. Only a `rules` entry sets it. A `categories` entry does not.

The checklist for a genre lists the judgement rules whose category recommends the genre and whose level is not `off`. Under a legacy style (`core:legacy-strict`, `core:legacy-normal` or `core:legacy-relaxed`) this equals the 2.x selection at every profile. A 3.x-only judgement rule, such as `docs-discipline.superseded-document-remainder`, has no 2.x counterpart, and the legacy styles set it `off`. Without a legacy style it reports at its shipped level, so the checklist can list a rule that 2.x never listed.

## 2. Thresholds

A 3.0 profile sets these thresholds, which equal the 2.x values. An absent threshold is unset and its gate does not run.

| Threshold | strict | normal | relaxed |
| --- | --- | --- | --- |
| `max_total_per_100_words` | 1.5 | 3.0 | 8.0 |
| `max_errors` | 0 | 0 | unset |
| `min_score` | 85 | 70 | unset |
| `max_unicode_dashes` | 0 | 0 | 0 |

## 3. Level resolution

The mapping relies on this precedence for the level of one checked rule. It is a requirement on the config resolver.

1. The highest layer that names the rule or its category wins. For a migrated config the layers are the style layer, the project config, and then each matching override block in file order. That is the reduced case: a legacy style turns the genre chain off and 2.x had no `extends`. The full order, with the genre chain, `extends`, front matter, directives and command-line flags, is in [config.md](config.md), section 1.1.
2. Within one layer, a `rules` entry beats a `categories` entry.
3. A `rules` entry at `off` holds against each `categories` entry. Only a `rules` entry in a higher layer revives the rule.
4. A winning category level rises to the merged `minimum_severity` of the category. `off` sets no floor. A category level of `off` stays `off` under any floor, whichever layer set the level or the floor, so a floor never turns a category back on.
5. A rule that no layer names reports at the level of its definition.

2.x resolved the same cases in a different order. A profile category level did not apply to an advisory rule, but an authored category level did. A profile per-rule default beat an authored category level. The expansion in section 4 closes those gaps. The resolver needs no tier.

## 4. Preserve behavior

`slopvac migrate --preserve-behavior` writes a 3.0 config that reproduces the 2.x gates, except for the level that section 1 changes on purpose. Without the flag, `migrate` writes only the profile name and the default 3.0 styles apply. The golden suite pins the output of that config as its `default` snapshots (see `tests/golden/v3/README.md`). The expansion has these steps. The tests in `tests/contract/test_preserve_behavior_frozen_2x.py` run each as a scenario through `migrate --preserve-behavior` and compare the result with frozen 2.x results. One run of the 2.x engine recorded those results on 2026-12-21, from the 2.x source hash `03935a7af572d18ed0c8f54f0b54cc2258ec949e079d97f30ed7db6ead722ca2`, which the header of `tests/contract/fixtures/profile_mapping_2x.json` records. To record them again, check out the oracle commit `f95e45165649e29dd876e60520425b60b53c73b4` and run `tests/contract/profile_mapping_2x.py` there.

- **E1.** Set `profile` to the 2.x profile and `styles` to `["core:legacy-<profile>"]`. Copy the authored `categories` and `rules`. All `core:legacy-*` styles set `genre_settings = false`, because 2.x had no genres (config.md, section 1.1), so a genre file cannot change a 2.x level.
- **E2.** For each category that a layer authors, write into that layer a `rules` entry for each profile default of that category that the layer does not set itself. The value is the default for the profile in force in that layer. In 2.x a per-rule default beat an authored category level.
- **E3.** The 3.0 config forbids `styles` in an override, and it refuses two override blocks with the same `files`. For each override i that sets `profile`, fold the profile switch into block i, at the place of block i. The switch holds:
  - the category dials of the target style, minus any field the top level authors;
  - `max_per_100_words = "none"` for each category that the target style leaves without a budget while another style gives it one (this clears a budget that the base style or an earlier switch set);
  - the category's own 2.x weight for each category that the target style leaves without a weight while another style gives it one;
  - one `rules` entry for each rule that any legacy style or the top level names, set to the state of the target profile. A 3.x-only rule, which the 2.x catalogue lacks, gets no entry unless the top level names it. The legacy styles all set it `off`, and that `off` holds under each profile, so the switch has nothing to restore;
  - for a rule that the top level authors, the authored level when 2.x does not ignore it under the target profile, and the target state otherwise;
  - no entry for an advisory rule in a category that the top level authors;
  - no entry for a checked rule in a category that block i or a restated block authors, unless the target profile excludes the rule or gives it a default, because 2.x applied the authored category level to that rule;
  - no entry for a checked rule in a category that a moved block authors, unless the target style names the rule.

  Inside block i, the authored entries of the block beat the switch entries. Each earlier override j that the containment forest relates to block i changes as follows:
  - j contains i (all files of i match j): restate the authored categories and rules of j in block i, under the keys that block i authors. The restatement is exact, because 2.x applied j to all files of i.
  - j lies inside i: move block j to directly after block i and expand it under the target profile. Drop from it any setting that block i, a block after j that contains i, or a block that j gave way to in an earlier move also sets. A block can move more than once, and each move keeps what the earlier ones dropped. Then restate their `rules` entries in each category that block j still levels, because a category entry in a later block beats a rule entry in an earlier one. The block that won in 2.x then still wins. The order of the other blocks that relate to j stays.
  - j and i are disjoint: no change.

  A second profile override then resets everything the first one set.

  Limit: `migrate` refuses a category entry that applies above a profile switch, with `migrate-output-invalid` and exit 2, before it writes anything. For a block i that sets `profile`, these entries are refused:
  - any category that 3.0 keeps, even an empty entry, in block i, in an earlier block that contains i or lies inside i, or in a later block whose files meet those of i;
  - any named category at the top level, even an empty entry, with any profile switch.

  E5 gives such a category a level, and a `rules` entry at `off` in a lower layer holds against it (section 3, rule 3). The migrated config would then not keep the 2.x levels, so 3.0 does not migrate these layouts.
- **E4.** Handle an authored `rules` entry that 2.x ignored. A file matches a set of override blocks, and 2.x decides from the final profile and category levels of that set. The expansion lists the sets that the block globs allow. It finds them from the containment of the globs. It drops an entry that is ignored in all the sets it can see, with a notice. An entry that is ignored in some sets stays, and a guard block at the end of the overrides sets the rule to `off` for the files of each such set. The guard `files` list uses a negated pattern for each block nested inside the region. When a guard has the same `files` as a block, its `off` entries merge into the last such block instead, because 3.0 refuses two blocks with the same `files`. The merge happens only when no later block whose `files` contain or equal the guard's sets a guarded rule or the `severity` of its category, because either would outrank the merged `off`. Otherwise the guard stays its own block at the end. Known limit: that guard repeats the `files` of the block, so the config does not load, and `migrate` stops with `migrate-output-invalid` before it writes anything. 2.x ignored an entry for a judgement rule, a tier-excluded rule, or a rule in a category that is off in the final levels of the set. `migrate` always drops a judgement entry.
- **E5.** 2.x credited the whole category as authored when a layer wrote any field of it. An advisory rule then took the category level. When an authored category has no `severity`, write the severity of the profile in force.
- **E6.** `none` is the 3.0 spelling that clears a budget. A higher layer cannot unset a field by omission, and 2.x had no such spelling. The style and config schemas accept it, and the resolver treats it as "no budget". The category weights that E3 writes come from the `[weights]` table of `crates/slopvac-migrate/data/legacy/catalogue.toml`, which `crates/slopvac-migrate/tests/fixtures/generate.py` recorded from the 2.x ruleset at the oracle commit. No generator rewrites it on 3.x, and the preserve tests in `crates/slopvac-migrate/tests/it/preserve_2x.rs` read it. Under the E3 limit, the weight step takes no effect: each category whose weight it restores is `off` in the relaxed style, and the limit refuses any layer that could turn it on.

Override glob grammar. `migrate --preserve-behavior` accepts one pattern per block, in one of two forms: an anchored literal path such as `docs/api`, or a tree such as `docs/**`. Gitignore matches a literal path and everything below it, and a tree matches the descendants only, so `docs/api` holds `docs/api/**`. A segment holds no wildcard, `!`, `#`, `.` or `..`, and the pattern contains a slash.

The trees form a containment forest: a region is a node minus its children, plus the root region of files that no block matches. A project with n blocks has n + 1 regions at most. Any other pattern, a block with two or more patterns, or a negated pattern stops the migration with an error that names the block.

Limit for a word blocklist. `--preserve-behavior` refuses three layouts with `migrate-output-invalid`, exit 2 and nothing written, because a style cannot hold their 2.x levels. First, a `vocabulary.path` that only an override sets, with none at the top level. The companion applies to all files, and a file outside the override would then report `vocabulary-no-blocklist`, which 2.x never did. Second, a top-level blocklist together with any profile switch in an override, even to the same profile. A switch block restates the target profile's category levels, and those can override the companion style's rule levels (an explicit `off` holds). So `--preserve-behavior` refuses any profile switch when a blocklist is set.

Third, a top-level blocklist together with a later override that sets a vocabulary category in either of these ways. One is an explicit level other than `off`, after an earlier layer set a rule of that category to an explicit level other than `off`. The other is no `severity`, after an earlier layer set a rule of that category at any level, or set the category itself. The later category then can replace the earlier rule level, or can turn on a rule that 2.x left off, and the companion style cannot reproduce either. `migrate` checks this limit before the E3 limit, so a config that breaks both gets the blocklist refusal. 3.0 does not migrate these layouts.

Known limit. A block without `profile` that authors a category takes its rule defaults from the top-level profile. When the block matches a file that a profile override also matches, three defaults can differ from 2.x: `orwell.compound-preposition`, `ai-tells-structure.definitional-negation-pair` and `ai-tells-structure.negative-guarantee-core`.

The reference for E1 to E6 is `tests/contract/preserve_expansion.py`. Its glob handling is three pure functions (`parse_glob`, `relate`, `build_regions`) over that forest, and `crates/slopvac-migrate/src/overlap.rs` implements the same three.

## 5. Tests

| ID | Case | Expect |
| --- | --- | --- |
| M1 | Resolve every rule, checked and judgement, under each legacy style. | The level equals the 2.x engine state, except for the rule that section 1 sets to `warning`. |
| M2 | Compare category budgets and weights. | They equal the 2.x resolved config. |
| M3 | Compare thresholds and shift. | They equal the 2.x values, and the shift is 0. |
| M4 | Validate each style against `style.schema.json`. | No errors. |
| M5 | Retired. The legacy styles are recorded files now, and no generator rewrites them, so there is no `--check` to run. | Not applicable. |
| M6 | Select the review checklist for each genre and profile under a legacy style through `slopvac rules` after `migrate --preserve-behavior` (`crates/slopvac/tests/it/migrate_review_checklist.rs`). | The Markdown checklist and the JSON listing equal the 2.x selection recorded in `crates/slopvac-migrate/tests/fixtures/preserve/checklist-2x.json`. The legacy style sets each 3.x-only rule `off`. |
| M7 | Expand each scenario config and resolve it for each sample file. | Levels, budgets and weights equal the 2.x engine. The scenarios cover a profile override, two profile overrides, and authored category, floor, rule and `off` settings. |

The reference resolver and expansion are in `tests/contract/preserve_expansion.py`. `slopvac-migrate` and the `slopvac-config` resolver run the same scenarios (`crates/slopvac-migrate/tests/it/preserve_2x.rs`). M7 also covers the glob grammar, the region count for many blocks, and the generated guard lists against the gitignore matcher that 2.x used.
