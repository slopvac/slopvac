# Hook wiring S4 contract map

Tests for the fixer (design r3 section 4 and its contract text), written from the contract text alone. Run them with `cargo nextest run -p slopvac --test 'hooks_s4_*'`. `heavy_a_listed_plugin_with_no_fixers_entry_never_starts_and_changes_nothing` is an absence case.

Assumptions: a fix is the set of edits that name one finding index, and `rules` take report-form ids (`core:<category>.<rule>`). A skipped fix is observed through the bytes on disk, because the contract names no report field for it.

## Not black-box testable

- `Step` keeps its signature and gains no variant; the steps keep their order and error mapping; a change at the `Verify` step through the step hook. The step facts are Rust API facts with no CLI surface, and the callback's signature is unspecified. The existing step-hook tests must run unchanged.
- A `Protected` skip of a plugin edit: no built-in rule reports a span across front matter, inline code or a code block, so a plugin edit cannot reach one.
- `Refusal::TooLarge` at `MAX_FILE_BYTES` after a plugin fix: needs a file near 64 MiB.
- "The hook does not run" for dry runs, unchanged text and HTML: the step hook is not observable. The tests assert no write (bytes, mtime).
- `--allow-path` as a lint flag: the contract gives fixers none. The deny-list rows cover the protected set.

| Contract sentence | Test | Kind |
|---|---|---|
| 1,000 edits ... counted per fixer result. | `hooks_s4_caps::nightly_a_result_of_exactly_1000_edits_applies` | boundary |
| A single result over a limit is `plugin-output-invalid`. | `hooks_s4_caps::nightly_a_result_of_1001_edits_is_plugin_output_invalid` | boundary |
| 1 MiB of inserted text ... counted per fixer result. | `plugin_fixers::tests::the_parser_accepts_exactly_1_mib_with_a_wide_span_and_refuses_one_byte_more` | boundary |
| A single result over a limit is `plugin-output-invalid`. | `plugin_fixers::tests::the_parser_accepts_exactly_1_mib_with_a_wide_span_and_refuses_one_byte_more` | boundary |
| ... again across all fixers of one document: 1,000 edits. | `hooks_s4_caps::nightly_two_fixers_with_1000_edits_in_all_both_apply` | behavior |
| A result that would push the document's total over a limit is dropped whole, with the `info` notice `fix-plugin-budget`. | `hooks_s4_caps::nightly_a_second_fixer_that_pushes_the_edit_total_over_1000_is_dropped_whole` | refusal |
| ... counted ... again across all fixers of one document: 1 MiB of inserted text. | `plugin_fixers::tests::a_reply_past_the_document_total_is_dropped_whole_and_the_next_is_taken` | refusal |
| ... counted ... across all fixers: the total at the limit applies. | `plugin_fixers::tests::a_total_at_each_limit_is_taken` | boundary |
| `[[hooks.fixers]]` entries take `hook` and `rules`, a list of rule ids or `<plugin>:*` patterns. The list is the fixer allowlist. `lint --fix` runs them. The committed bytes are linted again (`file.rs:288`). | `hooks_s4_enable::lint_fix_runs_a_listed_fixer_and_the_relint_no_longer_flags_the_word` | behavior (absence) |
| `lint --fix` runs them. | `hooks_s4_enable::heavy_lint_without_fix_never_starts_the_fixer` | behavior (absence) |
| A listed plugin whose hook is not named in `[hooks]` never starts, and `lint --fix` leaves the file as it was. | `hooks_s4_enable::heavy_a_listed_plugin_with_no_fixers_entry_never_starts_and_changes_nothing` | behavior (absence) |
| A code plugin's process starts only for a hook that one of three allowlists names. ... Its trust hash must be authorized by `plugins trust` or `SLOPVAC_TRUST`, and not revoked. A failure exits 2 before any spawn. | `hooks_s4_enable::heavy_an_untrusted_fixer_plugin_exits_2_before_any_spawn_and_writes_nothing` | refusal |
| The hook must be listed, installed, declared with that kind and claim in the manifest ... A failure exits 2 before any spawn. | `hooks_s4_enable::heavy_a_fixer_entry_for_an_undeclared_hook_is_config_hook_unclaimed` | refusal |
| The hook must be ... declared with that kind ... in the manifest. | `hooks_s4_enable::heavy_a_fixer_entry_for_a_hook_of_another_kind_is_config_hook_unclaimed` | refusal |
| After the snapshot lint, the callback receives the snapshot's `Input` and `Document` and returns plugin edits. All selection, validation and merging happen against that snapshot. | `hooks_s4_enable::heavy_the_fixer_request_holds_the_snapshot_text_and_findings_that_index_it` | behavior |
| The commit passes `source.as_bytes()` as the expected original, as `fix_file_in` does at `9966e90a`, so a file changed since the read is `Refusal::Changed`. | `hooks_s4_enable::heavy_a_file_changed_after_the_read_is_refused_and_keeps_the_other_writers_bytes` | refusal |
| A plugin fix passes the same checks as a built-in fix. | `hooks_s4_enable::heavy_a_plugin_fix_with_an_unsafe_replacement_character_is_skipped` | refusal |
| Each plugin fix goes through the same `refusal` function as a built-in fix ... It is skipped whole with the same `SkipReason`. | `hooks_s4_enable::heavy_an_edit_that_names_no_finding_rejects_the_document_result` | refusal |
| Section 5.2 rejects a fixer's whole document result for a bad finding index, an edit outside its span, or an internal overlap. | `hooks_s4_enable::heavy_an_edit_outside_its_finding_span_rejects_the_document_result` | refusal |
| ... or an internal overlap. | `hooks_s4_enable::heavy_two_overlapping_edits_in_one_result_reject_the_document_result` | behavior |
| Built-in edits come first. | `hooks_s4_merge::heavy_a_plugin_edit_that_overlaps_a_built_in_edit_is_skipped` | refusal |
| Built-in edits come first. Then each fixer's fixes follow ... | `hooks_s4_merge::a_plugin_edit_and_a_built_in_edit_apply_together` | behavior |
| Then each fixer's fixes follow, in config order. | `hooks_s4_merge::nightly_the_first_fixer_in_config_order_wins_an_overlap` | behavior |
| ... in config order: the same two fixers, listed the other way round. | `hooks_s4_merge::heavy_swapping_the_config_order_swaps_the_winner` | boundary |
| It is skipped whole with the same `SkipReason` when ... an edit overlaps an accepted edit (`Overlap`). | `hooks_s4_merge::nightly_a_fix_with_one_overlapping_edit_is_skipped_whole` | refusal |
| Two insertions at one offset overlap, and the later one is skipped as `Overlap`. | `hooks_s4_merge::heavy_two_insertions_at_one_offset_keep_only_the_first` | behavior |
| An insertion at the start or end of an accepted replacement does not overlap, and it applies before the replacement's text. | `hooks_s4_merge::nightly_an_insertion_at_the_start_of_an_accepted_replacement_applies_before_it` | behavior |
| An insertion at the start or end of an accepted replacement does not overlap. | `hooks_s4_merge::nightly_an_insertion_at_the_end_of_an_accepted_replacement_does_not_overlap` | behavior |
|  | `hooks_s4_merge::diff_world` | behavior |
| Under `--diff`, an edit touches a line outside the changed lines (`OutsideChangedLines`). ... A two-line edit that touches one changed line and one unchanged line is skipped. | `hooks_s4_merge::nightly_a_two_line_edit_touching_an_unchanged_line_is_skipped` | refusal |
| The check is `lines_changed`, so every line from the edit's first to its last must be changed. | `hooks_s4_merge::nightly_a_two_line_edit_on_two_changed_lines_applies` | boundary |
| ... every line from the edit's first to its last must be changed. | `hooks_s4_merge::nightly_a_one_line_edit_on_the_changed_line_of_a_two_line_finding_applies` | boundary |
| A file whose plugin edits are all skipped and that has no built-in edit is unchanged text. | `hooks_s4_merge::nightly_a_file_whose_plugin_edits_are_all_skipped_is_not_rewritten` | refusal |
| `lint --fix --dry-run` prints the unified diff and leaves the files as they are. The flag works only with a text-shaped format, the default `text` included, and never with `--out`: a preview has no file destination. A dry run calls the callback, because the diff needs the edits, and runs no step. | `hooks_s4_preview::a_dry_run_prints_the_plugin_diff_and_writes_nothing` | behavior |
| The exit code follows the report of the unfixed text. | `hooks_s4_preview::nightly_a_dry_run_exit_code_follows_the_unfixed_text` | behavior |
| With a machine format such as `json` or `sarif` it is a usage error, so a diff never shares stdout with a report. | `hooks_s4_preview::heavy_a_dry_run_with_a_machine_format_is_a_usage_error` | refusal |
| `--dry-run` without `--fix` is a usage error. | `hooks_s4_preview::heavy_a_dry_run_without_fix_is_a_usage_error` | refusal |
| A file destination is a usage error in a preview (`dry-run-out-unsupported`), whatever the format, and nothing is written. | `hooks_s4_preview::heavy_a_dry_run_with_a_file_destination_is_a_usage_error_and_creates_no_file`, `run::tests::a_dry_run_option_error_has_one_code_per_cause` | refusal |
| A report destination (`--out` or `--open`) is refused in a preview before any report path, also when the config does not load: no report file and no temporary page. | `hooks_s4_preview::heavy_a_dry_run_destination_is_refused_before_a_config_refusal` | refusal |
| The diff is escaped for the terminal at delivery. | `hooks_s4_preview::nightly_a_dry_run_diff_escapes_terminal_controls_of_existing_source_lines` | behavior |
| When that file is a refused or `--allow-path` target of section 6 ... plugin edits are withheld, with the notice `fix-plugin-protected`. | `hooks_s4_protected::heavy_plugin_edits_are_withheld_for_a_protected_path` | refusal |
| The deny table matches the path under the project root, whatever the working directory. | `hooks_s4_protected::heavy_a_protected_path_is_withheld_from_any_working_directory` | refusal |
| Built-in fixes keep their current rules. | `hooks_s4_protected::heavy_a_built_in_fix_still_applies_in_a_protected_file` | behavior |
| Absence case: an ordinary path is not protected. | `hooks_s4_protected::nightly_an_ordinary_path_gets_the_plugin_fix_and_no_protected_notice` | behavior (absence) |
| When that file is ... in the `extends` graph, plugin edits are withheld. | `hooks_s4_protected::nightly_a_file_in_the_extends_graph_gets_no_plugin_edit` | behavior (absence) |
| Binary hosts, source files and extracted files get no plugin fix. | `hooks_s4_protected::nightly_a_binary_host_gets_no_plugin_fix` | behavior (absence) |
| Binary hosts, source files and extracted files get no plugin fix. | `hooks_s4_protected::nightly_a_source_file_gets_no_plugin_fix` | behavior (absence) |
| A file read through an extractor gets no fixer request. | `hooks_s4_protected::heavy_an_extracted_file_gets_no_fixer_request` | behavior (absence) |
| A dry run, an unchanged text and a standalone HTML file still reach no write step. | `hooks_s4_protected::nightly_a_standalone_html_file_is_not_written_by_a_plugin_fix` | behavior |
| A finding goes to the first fixer, in config order, when all of these hold: ... it matches the fixer's `rules` ... no earlier fixer received it. | `hooks_s4_select::nightly_a_finding_goes_to_the_first_fixer_in_config_order_only` | behavior |
| it matches the fixer's `rules`. | `hooks_s4_select::heavy_only_findings_of_the_listed_rules_are_sent` | behavior |
| `rules`, a list of rule ids or `<plugin>:*` patterns. | `hooks_s4_select::heavy_a_plugin_star_pattern_matches_every_rule_of_that_plugin` | behavior |
| it has no built-in fix. | `hooks_s4_select::a_finding_with_a_built_in_fix_is_not_sent` | behavior (absence) |
| it is in the snapshot report, after categories, disables, directives and the diff scope. | `hooks_s4_select::heavy_a_rule_turned_off_is_not_sent` | behavior (absence) |
| it is in the snapshot report, after categories ... | `hooks_s4_select::nightly_a_category_turned_off_is_not_sent` | behavior (absence) |
| it is in the snapshot report, after ... directives ... | `hooks_s4_select::nightly_a_finding_under_an_inline_directive_is_not_sent` | behavior (absence) |
| it is in the snapshot report, after ... the diff scope. | `hooks_s4_select::nightly_a_finding_outside_the_changed_lines_is_not_sent` | behavior (absence) |
