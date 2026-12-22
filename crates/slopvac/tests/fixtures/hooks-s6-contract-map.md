# Hook wiring S6 contract map

Source: `hook-wiring-design-r3.md`, sections 6.1, 6.4 and 6.5, and the recipe rows of "Trust and routing (shared)". There is one row per test function. Kind is behavior, refusal or boundary. Each test runs the built binary against trusted fixture plugins (`fixtures/hooks/s6/recipe_plugin.py`) that the test writes. It asserts on the exit code, the `error[<code>]` line (config.md 1.4.1), the project tree, the journal, and the plugin's spawn and request logs.

| Contract sentence | Test | Kind |
|---|---|---|
| `setup <p>:<harness>` needs the recipe hook in `recipes`. / `slopvac setup acme:zed` takes the qualified form. | `hooks_s6_select::the_qualified_form_runs_the_listed_recipe_that_claims_the_harness` | behavior |
| A bare name works when exactly one listed recipe claims it and no built-in harness uses it. | `hooks_s6_select::a_bare_name_runs_the_one_listed_recipe_that_claims_it` | behavior |
| A bare name works when exactly one listed recipe claims it (an unlisted claim does not count) | `hooks_s6_select::a_bare_name_ignores_a_claim_of_an_unlisted_recipe` | boundary |
| ... and no built-in harness uses it. | `hooks_s6_select::a_bare_name_that_a_built_in_harness_uses_never_reaches_the_plugin` | boundary |
| `slopvac setup acme:zed` takes the qualified form (for a built-in harness name) | `hooks_s6_select::the_qualified_form_reaches_a_recipe_for_a_built_in_harness_name` | boundary |
| Two hooks that claim one harness, across plugins ..., refuse the bare name with `setup-harness-collision`. | `hooks_s6_select::a_bare_name_two_plugins_claim_is_refused_with_setup_harness_collision` | refusal |
| ... refuse the bare name (the qualified form still works) | `hooks_s6_select::the_qualified_form_picks_one_of_two_plugins_that_claim_a_harness` | boundary |
| ... or within one plugin, refuse the bare name with `setup-harness-collision`. A claim within one plugin is refused at load. | `hooks_s6_select::two_hooks_of_one_plugin_that_claim_a_harness_are_refused_before_any_spawn` | refusal |
| A bare name works when exactly one listed recipe claims it (none claims it) | `hooks_s6_select::a_bare_name_that_nothing_claims_is_refused_before_any_spawn` | boundary |
| `[hooks] recipes = ["acme:zed"]` is the allowlist. / An unlisted pick is `hook-not-allowed` with exit 2, before any spawn. | `hooks_s6_select::a_recipe_that_recipes_does_not_list_is_refused_with_hook_not_allowed` | refusal |
| `setup <p>:<harness>` needs the recipe hook in `recipes` (a listed sibling hook does not count) | `hooks_s6_select::a_listed_sibling_hook_does_not_allow_the_recipe_that_claims_the_harness` | refusal |
| each extractor or recipe claim (`suffixes`, `harnesses`) covers the mapped value ... `config-hook-unclaimed` | `hooks_s6_select::a_harness_that_the_listed_recipe_does_not_claim_is_refused_with_config_hook_unclaimed` | refusal |
| `[hooks.options."acme:zed"]` becomes `RecipeParams.options`. | `hooks_s6_select::the_options_table_of_the_recipe_is_sent_as_options` | behavior |
| `[hooks.options."<p>:<h>"]` enables nothing. A table for a hook that `reporters` or `recipes` does not list is `config-hook-options-invalid`. | `hooks_s6_select::an_options_table_for_an_unlisted_recipe_is_refused_and_enables_nothing` | refusal |
| Only `Trusted` and `TrustedByEnv` pass. `Untrusted` is `plugin-untrusted`. / A failure exits 2 before any spawn. | `hooks_s6_select::an_untrusted_recipe_plugin_is_refused_with_plugin_untrusted_before_any_spawn` | refusal |
| A plugin that declares `network = true` does not start offline, for any hook. | `hooks_s6_select::a_network_recipe_plugin_does_not_start_offline` | refusal |
| A hook that the host routes and the reply omits fails each route to it with `plugin-hook-missing`. ... the whole command for a reporter or recipe. | `hooks_s6_select::a_reply_that_omits_the_routed_recipe_fails_with_plugin_hook_missing` | refusal |
| A reply that lists a value outside the manifest's list for that hook is `plugin-declaration-mismatch`. | `hooks_s6_select::a_reply_that_claims_an_undeclared_harness_fails_with_plugin_declaration_mismatch` | refusal |
| `--list` ... spawns nothing. | `hooks_s6_list::list_starts_no_plugin` | behavior |
| `--list` prints built-ins, then each listed recipe from its manifest with its route status. | `hooks_s6_list::list_prints_the_built_ins_then_each_listed_recipe` | behavior |
| ... from its manifest with its route status. | `hooks_s6_list::list_shows_an_untrusted_recipe_with_another_status_than_a_trusted_one` | behavior |
| ... each listed recipe (an unlisted one is not printed) | `hooks_s6_list::list_omits_a_recipe_that_recipes_does_not_list` | boundary |
| **Display.** One line per file: action, path escaped with `slopvac_sanitize::line` | `hooks_s6_plan::the_plan_shows_one_line_per_file_with_the_path_escaped` | behavior |
| ... byte count | `hooks_s6_plan::the_plan_line_shows_the_byte_count_of_the_content` | behavior |
| ... action | `hooks_s6_plan::the_plan_line_shows_the_action` | behavior |
| ... and a mark for each path that needs `--allow-path`. | `hooks_s6_plan::the_plan_line_marks_a_path_that_needs_allow_path` | behavior |
| One line per file: action, path, byte count, mark (no content without `--diff`) | `hooks_s6_plan::the_plan_without_diff_prints_no_content` | boundary |
| `--diff` prints content through `slopvac_sanitize::terminal`. | `hooks_s6_plan::diff_prints_the_content_through_the_terminal_escape` | behavior |
| A `write` to an existing file is refused with `recipe-target-exists`, unless a `done` journal entry of the same plugin and harness owns it. (another harness) | `hooks_s6_plan::a_write_to_a_file_another_harness_owns_is_refused_with_recipe_target_exists` | refusal |
| ... of the same plugin and harness (another plugin) | `hooks_s6_plan::a_write_to_a_file_another_plugin_owns_is_refused_with_recipe_target_exists` | refusal |
| `remove` in a plan deletes a file or block that a `done` entry of the same plugin and harness owns. Anything else is `recipe-remove-unowned`. | `hooks_s6_plan::a_plan_remove_of_a_file_another_harness_owns_is_refused_with_recipe_remove_unowned` | refusal |
| `--remove` ... handles each `done` entry of that plugin and harness. | `hooks_s6_plan::remove_handles_only_the_entries_of_its_plugin_and_harness` | behavior |
| e2e: plan only, `--apply`, `--check` before and after an edit, `--remove`, and `--remove` after a user edit. | `hooks_s6_plan::the_setup_lifecycle_runs_plan_apply_check_edit_and_remove` | behavior |

## Not tested, with the reason

- `Revoked` is `plugin-revoked`: a revocation needs a signed revocation list, and no fixture can sign one.
- The offline refusal's code: the contract names only "the existing offline refusal". The test asserts exit 2, no spawn and an unchanged tree.
- The report that lists each path as committed, failed or not attempted (6.5, partial failure): setup prints no structured form. S5 covers `recipe-apply-partial`.
- The exact wording of the display line, the mark and the route status. Setup prints no JSON, so the tests compare stdout with `slopvac_sanitize` output and compare two lines with each other.
