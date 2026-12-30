# Hook wiring S5 contract map

Source: `hook-wiring-design-r3.md`, sections 6.2 to 6.5. One row per test function; an `rstest` function runs one case per listed value. Kind: behavior, refusal or boundary.

| Contract sentence | Test | Kind |
|---|---|---|
| The journal is trusted per-user state, never a file in the checkout. It lives at `<state_dir>/setup-journal/<key>.json` | `hooks_s5_journal::the_journal_is_per_user_state_and_not_a_file_in_the_checkout` | behavior |
| `<state_dir>` is the directory that holds the trust store | `hooks_s5_journal::the_journal_sits_in_the_state_directory_of_the_trust_store` | behavior |
| The key is the SHA-256 of the root directory's device, inode and canonical path. The file repeats those three values | `hooks_s5_journal::the_journal_is_keyed_by_a_sha256_and_repeats_the_root_identity` | behavior |
| a journal whose values differ from the open root is not read. | `hooks_s5_journal::a_journal_whose_root_identity_differs_is_not_read` | refusal |
| `--apply` and `--remove` take an exclusive `flock` ... A second command on the same checkout exits 2 with `recipe-journal-busy`. | `hooks_s5_journal::heavy_a_second_apply_while_one_runs_is_refused_with_recipe_journal_busy` | refusal |
| `--apply` and `--remove` take an exclusive `flock` | `hooks_s5_journal::a_remove_while_an_apply_runs_is_refused_with_recipe_journal_busy` | refusal |
| ... and hold[s] it until the last update. | `hooks_s5_journal::nightly_the_lock_is_free_after_a_run_and_after_a_crash` | behavior |
| Each entry records: plugin id, harness and trust hash; path and action ... state | `hooks_s5_journal::heavy_an_entry_records_plugin_harness_and_action` | behavior |
| records `pending` with both identities | `hooks_s5_journal::a_pending_entry_holds_the_staged_identity` | behavior |
| Recovery. The next `--apply` ... first resolves each `pending` entry ... write ... Staged device, inode and SHA-256 \| Committed: mark `done` | `hooks_s5_journal::heavy_a_stop_after_the_rename_is_recovered_as_committed` | behavior |
| write, merge or unmerge \| The before identity, or absent when it was absent \| Not committed: delete the temporary file when it still holds the staged identity, drop the entry, validate again | `hooks_s5_journal::heavy_a_stop_before_the_rename_is_recovered_as_not_committed` | behavior |
| Not committed ... with the before identity | `hooks_s5_journal::nightly_a_stop_before_the_rename_of_a_replacement_keeps_the_old_bytes_until_resume` | refusal |
| delete the temporary file when it still holds the staged identity | `hooks_s5_journal::heavy_a_changed_temporary_file_is_not_deleted_by_recovery` | behavior |
| write, merge or unmerge \| Anything else \| Unproven: mark `abandoned`, keep the file, report `recipe-target-changed` / A file with identical bytes created by another process after `pending`, which recovery marks `abandoned` | `hooks_s5_journal::heavy_a_foreign_file_with_identical_bytes_after_pending_is_abandoned_not_adopted` | refusal |
| An `abandoned` entry owns nothing and stays in the journal as evidence until `--remove` reports it once. / ... which recovery marks `abandoned` and `--remove` keeps | `hooks_s5_journal::heavy_remove_keeps_an_abandoned_file_and_reports_the_entry_once` | refusal |
| An `abandoned` entry owns nothing | `hooks_s5_journal::nightly_an_abandoned_entry_owns_nothing` | refusal |
| Unproven ... Anything else | `hooks_s5_journal::nightly_a_replacement_whose_target_became_a_third_state_is_abandoned` | refusal |
| The next `--apply` or `--remove` first resolves each `pending` entry under the lock. | `hooks_s5_journal::heavy_remove_resolves_a_pending_write_first` | behavior |
| a stop after each step of a write ... each followed by the recovery row it names. | `hooks_s5_journal::heavy_a_resumed_apply_after_a_stop_at_each_write_step_completes` | behavior |
| remove \| The before identity \| Not done: run the removal again remove \| Absent \| Done: delete the entry, prune owned directories / a stop after each step of ... a removal | `hooks_s5_journal::heavy_a_resumed_remove_after_a_stop_at_each_removal_step_completes` | behavior |
| remove \| Anything else \| Unproven: mark `abandoned`, keep the file, report `recipe-remove-changed` | `hooks_s5_journal::a_removal_whose_file_became_a_third_state_is_abandoned` | refusal |
| 1. The schema pattern (relative, no `..`, no drive letter, no backslash) is a first filter only | `hooks_s5_paths::the_schema_pattern_is_a_first_filter` | behavior |
| The first failure refuses the whole plan before any write. | `hooks_s5_paths::the_first_failure_refuses_the_whole_plan_before_any_write` | refusal |
| 2. A path that leaves the root, or a symlink in any component, is refused. | `hooks_s5_paths::a_parent_link_that_leaves_the_root_is_refused_and_its_target_is_unchanged` | refusal |
| ... or a symlink in any component, is refused. The walk follows no link. | `hooks_s5_paths::a_parent_link_that_stays_inside_the_root_is_refused` | refusal |
| A new walk opens each component from the root handle with no-follow and refuses a link at any depth. | `hooks_s5_paths::heavy_a_link_as_the_last_component_is_refused_and_its_target_keeps_its_bytes` | refusal |
| A path that leaves the root, or a symlink in any component, is refused. | `hooks_s5_paths::a_dangling_link_as_the_target_is_refused` | refusal |
| 3. Windows-ambiguous names are refused in every component ... The refused forms are a trailing dot or space, any of `<>:"\|?*`, a control character, and a short-name form such as `PROGRA~1`. | `hooks_s5_paths::a_windows_ambiguous_name_is_refused_in_every_component` | refusal |
| A reserved device name is refused too: `CON`, `PRN`, `AUX`, `NUL`, `CONIN$`, `CONOUT$`, `COM0` to `COM9`, `COM¹`, `COM²`, `COM³`, `LPT0` to `LPT9`, `LPT¹`, `LPT²` and `LPT³`. It is matched case-insensitively against the part of the component before its first dot, with trailing spaces removed, so `COM¹.txt` and `nul .md` are refused. | `hooks_s5_paths::a_reserved_device_name_is_refused` | refusal |
| It is matched ... against the part of the component before its first dot. | `hooks_s5_paths::a_name_that_only_resembles_a_device_name_is_written` | boundary |
| 4. An existing file with a link count above 1 is refused | `hooks_s5_paths::an_existing_file_with_a_link_count_above_one_is_refused` | refusal |
| 4. ... and so is any non-regular file. | `hooks_s5_paths::a_non_regular_target_is_refused` | refusal |
| 5. Two plan entries name one file when their NFC case-folded paths match ... The plan is then refused | `hooks_s5_paths::two_entries_whose_nfc_case_folded_paths_match_are_refused` | refusal |
| 5. ... Two plan entries name one file when their NFC case-folded paths match | `hooks_s5_paths::two_entries_with_different_names_are_written_as_two_files` | boundary |
| 6. The deny list below is matched per component, NFC case-folded. \| `.git` at any depth; `.slopvac/`; `.husky/`; `.githooks/` \| Refuse ... \| `.env`, `.env.*`, `.envrc`, `.pre-commit-config.yaml`, `lefthook.yml` \| Refuse | `hooks_s5_paths::heavy_a_refuse_row_is_refused_even_with_allow_path` | refusal |
| 6. The deny list below is matched per component, NFC case-folded. | `hooks_s5_paths::a_case_variant_of_a_refuse_row_is_refused` | refusal |
| 6. The deny list below is matched per component | `hooks_s5_paths::heavy_a_name_that_only_shares_a_prefix_with_a_row_is_written` | boundary |
| \| `.github/workflows/`, `.gitlab-ci.yml`, `.circleci/`, `Jenkinsfile`, `azure-pipelines.yml` \| `--allow-path <exact path>` \| \| Other `.github/` files \| `--allow-path <exact path>` \| \| `.claude/settings*.json`, `.codex/`, `.kiro/hooks/`, `opencode.json` \| ... \| `.vscode/`, `.devcontainer/`, `.idea/` | `hooks_s5_paths::heavy_an_allow_path_row_needs_the_exact_path` | behavior |
| `--allow-path` takes an exact path, never a glob. | `hooks_s5_paths::allow_path_takes_an_exact_path_never_a_glob` | behavior |
| The deny list below is matched per component, NFC case-folded. | `hooks_s5_paths::a_case_variant_of_an_allow_path_row_is_refused_without_the_flag` | refusal |
| 7. The protected set holds the root config and every file in `LoadedConfig::dependencies()` ... Every such file is refused. | `hooks_s5_paths::heavy_the_root_config_is_protected` | refusal |
| ... which is the resolved `extends` graph. ... Every such file is refused. | `hooks_s5_paths::heavy_a_file_in_the_extends_graph_is_protected` | refusal |
| Rules 2, 4, 6 and 7, the `--allow-path` rows and the identity guard run again at every commit and every removal | `hooks_s5_paths::rule_two_runs_again_at_commit` | behavior |
| Rules 2, 4, 6 and 7 ... run again at every commit | `hooks_s5_paths::rule_four_runs_again_at_commit` | behavior |
| Rules ... the `--allow-path` rows ... run again ... against the config that the running command loaded. | `hooks_s5_paths::a_config_edit_during_the_run_changes_no_decision_of_that_run` | behavior |
| --remove loads the config first, so a file that `extends` added after the install is protected at removal. | `hooks_s5_paths::a_file_that_extends_added_after_the_install_is_kept_at_removal` | refusal |
| The path rules of 6.3 run again, including the current protected set and the `--allow-path` rows, so removing an allow-path target needs the same flag again. | `hooks_s5_paths::heavy_removing_an_allow_path_target_needs_the_flag_again` | behavior |
| Only recorded directories are pruned. / A pre-existing empty parent directory that stays after `--remove`. | `hooks_s5_paths::a_pre_existing_empty_parent_stays_after_remove` | behavior |
| A link swapped into a parent component between `--apply` and `--remove`, refused, and the link target unchanged. | `hooks_s5_paths::a_link_swapped_into_a_parent_between_apply_and_remove_is_refused` | refusal |
| `remove` in a plan deletes a file or block that a `done` entry of the same plugin and harness owns. | `hooks_s5_paths::a_remove_entry_on_a_denied_path_is_refused` | refusal |
| **Create new.** The file is staged in the parent, then renamed without replace. | `hooks_s5_write::a_write_creates_a_new_file_and_its_missing_parents` | behavior |
| A `write` to an existing file is refused with `recipe-target-exists`, unless a `done` journal entry of the same plugin and harness owns it. | `hooks_s5_write::a_write_to_an_existing_file_is_refused_with_recipe_target_exists` | refusal |
| A target that exists at commit fails with `recipe-target-changed`. / A target created between validation and commit, through the `fsx` stage hook | `hooks_s5_write::a_target_created_between_validation_and_commit_fails_with_recipe_target_changed` | refusal |
| Missing parent directories are created one component at a time under the handle, and the journal records each one with its device and inode. | `hooks_s5_write::heavy_the_journal_records_each_created_parent_with_its_identity` | behavior |
| **Identity guard.** ... The `write_atomic_if` guard and the removal check compare all four again right before the rename or unlink. A mismatch is `recipe-target-changed`. | `hooks_s5_write::heavy_the_guard_compares_the_hash_of_an_owned_file` | behavior |
| ... compare all four again right before the rename ... (device, inode, length, SHA-256) | `hooks_s5_write::heavy_the_guard_compares_the_inode_of_an_owned_file` | behavior |
| ... compare all four again right before the rename ... (length) | `hooks_s5_write::heavy_the_guard_compares_the_length_of_an_owned_file` | behavior |
| An owned file is replaced only when its identity still matches the entry. | `hooks_s5_write::heavy_an_owned_file_that_changed_before_the_run_is_not_replaced` | refusal |
| An owned file is replaced only when its identity still matches the entry. | `hooks_s5_write::heavy_an_owned_file_with_a_matching_identity_is_replaced` | boundary |
| Equal bytes or a marker prove that two contents are equal, not who wrote them. | `hooks_s5_write::equal_bytes_do_not_prove_ownership` | refusal |
| `merge` replaces the marked block in an existing file, or creates the file. | `hooks_s5_write::a_merge_replaces_the_marked_block_and_keeps_the_rest` | refusal |
| `merge` ... or creates the file. | `hooks_s5_write::a_merge_creates_a_missing_file` | behavior |
| The `write_atomic_if` guard ... compare[s] all four again right before the rename | `hooks_s5_write::a_merge_target_that_changes_before_commit_fails_the_guard` | refusal |
| `remove` in a plan deletes a file or block that a `done` entry of the same plugin and harness owns. | `hooks_s5_write::heavy_a_plan_remove_deletes_an_owned_file` | behavior |
| `remove` in a plan deletes a file or block that a `done` entry ... owns. | `hooks_s5_write::heavy_a_plan_remove_deletes_an_owned_block_only` | behavior |
| Anything else is `recipe-remove-unowned`. | `hooks_s5_write::a_plan_remove_of_an_unowned_file_is_refused` | refusal |
| `slopvac setup acme:zed --remove` spawns nothing. | `hooks_s5_write::remove_spawns_no_plugin_process` | behavior |
| Otherwise the host deletes the created file or removes the merged block, then prunes owned directories. | `hooks_s5_write::remove_deletes_the_created_file_and_prunes_created_directories` | behavior |
| Otherwise the host ... removes the merged block | `hooks_s5_write::remove_unmerges_the_block_it_merged` | behavior |
| It removes a directory only when the journal recorded it as created, its device and inode still match, and it is empty | `hooks_s5_write::heavy_a_created_directory_that_is_not_empty_is_kept` | refusal |
| ... its device and inode still match ... | `hooks_s5_write::a_created_directory_with_another_inode_is_kept` | refusal |
| `--remove` ... A file whose identity no longer matches stays, keeps its entry, and is reported as `recipe-remove-changed`. | `hooks_s5_write::remove_after_a_user_edit_keeps_the_file_and_the_entry` | refusal |
| The removal check compare[s] all four again right before the ... unlink. | `hooks_s5_write::heavy_a_file_swapped_before_the_unlink_survives_the_removal` | refusal |
| A write validates, stages the temporary file, records `pending` with both identities, runs the guard, renames, and records `done`. | `hooks_s5_write::a_write_runs_its_steps_in_the_documented_order` | behavior |
| A removal records `pending` ..., runs the path checks and the guard, unlinks, prunes owned directories, and deletes the entry. | `hooks_s5_write::a_removal_runs_its_steps_in_the_documented_order` | behavior |
| **Write gate.** The host writes a plugin plan only under `--apply`, and asks no question. | `hooks_s5_write::without_apply_nothing_is_written` | behavior |
| `--apply` ... asks no question. | `hooks_s5_write::apply_asks_no_question` | behavior |
| **`--check`.** Plans and compares without writing. A `write` target must match ... Drift exits 1. | `hooks_s5_write::heavy_check_of_a_matching_write_exits_0_and_a_changed_or_absent_one_exits_1` | behavior |
| ... a `merge` target must hold the block from the plan | `hooks_s5_write::heavy_check_of_a_merge_target_needs_the_block` | behavior |
| ... and a `remove` target must be absent. | `hooks_s5_write::heavy_check_of_a_remove_target_needs_it_absent` | behavior |
| **`--check`.** Plans and compares without writing. | `hooks_s5_write::check_writes_nothing` | behavior |
| On the first failure the host stops. It keeps the files already committed, with their entries, and rolls nothing back. ... the command exits 2 with `recipe-apply-partial`. / A failure at the second of three files | `hooks_s5_write::a_failure_at_the_second_of_three_files_keeps_the_first_and_skips_the_third` | refusal |
| Commits then run in plan order | `hooks_s5_write::commits_run_in_plan_order` | behavior |
| A failure at the second of three files, then a resumed `--apply` | `hooks_s5_write::heavy_a_resumed_apply_completes_the_plan` | behavior |
| A copied, cloned or moved checkout therefore owns nothing. | `hooks_s5_write::nightly_a_cloned_checkout_owns_nothing` | refusal |
| A copied, cloned or moved checkout therefore owns nothing. | `hooks_s5_write::a_moved_checkout_owns_nothing` | refusal |
| A target that exists at commit fails with `recipe-target-changed` (review P1: validation's identity carries through commit, and `Create` never replaces). | `slopvac_agents::recipe::apply::tests::a_file_that_appears_between_validation_and_a_later_create_is_kept` | refusal |
| A rename keeps the staged file's inode, so the staged device and inode prove a write (review P1: a sync failure after the rename keeps `pending`). | `slopvac_agents::recipe::apply::tests::a_sync_failure_after_the_rename_keeps_the_pending_entry_for_recovery` | behavior |
| It removes a directory only when the journal recorded it as created ... and it is empty, deepest first (review P2: the record outlives the first of two files). | `slopvac_agents::recipe::apply::tests::a_created_directory_shared_by_two_files_is_pruned_after_both` | behavior |
| ... and it is empty | `slopvac_agents::recipe::apply::tests::a_created_directory_that_holds_a_user_file_stays` | boundary |
| The journal is trusted per-user state, never a file in the checkout. | `slopvac_agents::recipe::journal::tests::a_state_directory_inside_the_checkout_is_refused` | refusal |
| The journal is trusted per-user state | `slopvac_agents::recipe::journal::tests::a_journal_directory_that_is_a_link_or_not_private_is_refused`, `..._a_lock_or_journal_that_is_a_link_or_writable_by_others_is_refused` | refusal |
| `--remove` ... the same route preflight as a plan (lead ruling). | `hooks_s5_journal::remove_runs_the_route_preflight` | refusal |

## Interfaces the builder fixed

- **Stage hook.** `SLOPVAC_TEST_SETUP_HOOK=<executable>`, run as `<hook> <point> <path>` in the project root, exit 99 = crash. It exists only in a build with the `test-support` feature of `slopvac-agents` (`crates/slopvac-agents/src/recipe/hook.rs`). Only the dev-dependency of `slopvac` turns the feature on, so a release build reads no variable for it. `scripts/ci/check_test_support_edges.py` fails when a normal edge or a default feature turns it on.
- **Journal format.** `<state_dir>/setup-journal/<key>.json`, with `key` the hex SHA-256 of `<device>:<inode>:<canonical path>` of the root. The fields are `schema_version`, `root` (`device`, `inode`, `path`) and `entries`. Each entry has `plugin`, `harness`, `trust_hash`, `path`, `action`, `state`, `before`, `staged` (`name`, `device`, `inode`, `length`, `sha256`), `created_file`, `created_dirs` (`path`, `device`, `inode`) and `prior`. The lock is `<key>.lock`, an exclusive `flock` beside the journal. The state directory must resolve outside the checkout and belong to the user; `setup-journal` is mode 0700, and the lock and the journal are opened through its one handle without following a link. Each update goes through `slopvac_fs::write_atomic`, which syncs the file and its directory before the next step. The module docs of `crates/slopvac-agents/src/recipe/journal.rs` hold the full text.
- **Error codes.** Tests read the `error[<code>]` line (config.md 1.4.1). A path that the plan's parse refuses (rule 1, and the protocol path check that also covers most Windows names and rule 5 name folds) is `plugin-output-invalid`. A path on a rule 6 `Refuse` row is `recipe-path-denied`, and one on an `--allow-path` row without the flag is `recipe-path-needs-allow`, as the bead ruled. Every other policy refusal is `recipe-path-refused`.
- **Plugin manifest.** The world tries a manifest with `harnesses = ["zed"]` first and falls back to one without it, so the tests load before and after S1.

## Not tested, with the reason

- Rule 3 and 5 paths that need a case-insensitive or Windows file system (an `extends` file named by a case variant, two entries with equal device and inode): the CI file systems are case-sensitive, and rule 4 refuses a second hard link first.
- 6.5 Display (escaped path line, byte count, allow-path mark) and `--diff`: setup has no structured output for them, and text assertions would pin wording.
- 6.5 report that lists each path as committed, failed or not attempted: no structured form. The tests assert the files, the entries and `recipe-apply-partial`.
- fsync of the journal and the R6 residual race: not observable. The unit tests of `slopvac_fs::owned` cover the rename without replace and the staged-file check.
- Ownership by plugin and harness pair: the world has one plugin and one harness. A second pair needs the S6 harness work.
- Design question 7 (`--remove` on another checkout reports `recipe-remove-unowned` for each plan path) conflicts with "--remove spawns nothing", since no plan exists. Tests assert only that nothing is removed.
