# Hook wiring S2 contract map

Source: `hook-wiring-design-r3.md`, sections 1 (Tagger), 2 (Extractor), 5 (Scorer) and "Trust and routing (shared)". One row per test; a parametrised test (`#[rstest]`) is one row with all its cases. The quoted text is the head of the doc comment above the test, which holds the full contract sentences.

| Contract sentence | Test (file::name) | Kind |
|---|---|---|
| The `[hooks]` tables that map `.adoc` to the `asciidoc` hook, plus `extra` top-level text. | `hooks_s2_extractor::adoc_cfg` | behavior |
| A trusted world with an `asciidoc` extractor for `.adoc`. | `hooks_s2_extractor::world` | behavior |
| **Mapping.** `[hooks.extractors]` maps a suffix to a listed hook, such as `".adoc" = "acme:asciidoc"`. Mapped suffixes join `select`: a walked `.adoc` file is read. | `hooks_s2_extractor::heavy_a_mapped_suffix_sends_the_whole_file_to_the_hook` | behavior |
| **Mapping back.** Each segment is its own text run. A finding in a segment without converted `text` maps exactly, at `span.start` plus its local offset. | `hooks_s2_extractor::heavy_a_finding_maps_exactly_in_a_verbatim_segment_and_to_the_whole_span_in_a_converted_one` | behavior |
| Control for **No fix**: the same word in a plain `.md` file does carry a `fix`, so the absence above is the extractor's doing. | `hooks_s2_extractor::a_finding_in_a_markdown_file_carries_a_fix` | behavior |
| **No fix.** `--fix` reports `fix-extracted-unavailable` once per such file, and the file stays as it was. | `hooks_s2_extractor::fix_on_an_extracted_file_reports_once_and_writes_nothing` | behavior |
| **Input and spans.** A non-UTF-8 file gets `input-not-utf8` and is not sent. | `hooks_s2_extractor::a_non_utf8_mapped_file_is_input_not_utf8_and_not_sent` | refusal |
| **Input and spans.** Segment spans must be in range, on character boundaries, in source order and non-overlapping. Otherwise the reply is `plugin-output-invalid` and the file is unchecked. | `hooks_s2_extractor::heavy_a_bad_segment_list_makes_the_file_unchecked` | refusal |
| Boundary of the span rule: segments that touch (`end == next start`), and a segment over the whole file, are valid. | `hooks_s2_extractor::heavy_touching_segments_and_a_whole_file_segment_are_valid` | boundary |
| **Suffix spelling.** A key matches `^\.[a-z0-9]+(\.[a-z0-9]+)*$` and is at most 32 bytes. Any other key, an uppercase key included, is `config-invalid-value`. | `hooks_s2_extractor::a_malformed_suffix_key_is_config_invalid_value` | refusal |
| Boundary of the suffix length: a key of 33 bytes is refused, and one of 32 bytes is accepted. | `hooks_s2_extractor::heavy_the_key_length_limit_is_32_bytes` | boundary |
| Boundary of the suffix spelling: a two-segment key and a key with digits are accepted. | `hooks_s2_extractor::heavy_a_well_formed_suffix_key_is_accepted` | boundary |
| **Suffix spelling.** A file name matches a key when its ASCII-lowercased name ends with the key. | `hooks_s2_extractor::heavy_the_file_name_is_lowercased_before_it_is_matched` | boundary |
| **No competition with built-ins.** A key whose last segment is a suffix of the built-in kind table or of the binary table is refused with `config-invalid-value`. For example, `.md` and `.tpl.md` are both refused. | `hooks_s2_extractor::heavy_a_key_that_a_built_in_reads_is_refused` | refusal |
| **No competition with built-ins.** Among mapped keys, the longest match wins. | `hooks_s2_extractor::heavy_the_longest_mapped_key_wins` | behavior |
| **Discovery.** A walked file is dropped silently when excluded, and `exclude` applies as for text kinds. A mapped suffix is selected by a walk. `lint` reads no ignore file for any kind. | `hooks_s2_extractor::heavy_a_walked_mapped_file_is_selected_unless_excluded` | behavior |
| **Discovery.** A named target is skipped with a reason when excluded: the hook gets no request. A named, non-excluded `.adoc` file is selected. | `hooks_s2_extractor::a_named_excluded_mapped_file_is_skipped_and_never_sent` | behavior |
| **Diff scope.** `--diff` keeps a finding when its mapped span touches a changed line of the file. | `hooks_s2_extractor::heavy_diff_keeps_a_finding_whose_mapped_span_touches_a_changed_line` | behavior |
| **Empty extraction.** Zero segments add the informational `extract-empty` notice. Scoring still applies to the empty document; the scorer rows below pin it. | `hooks_s2_extractor::zero_segments_add_an_info_notice` | boundary |
| **Enable (routing).** A listed plugin whose hook no `[hooks]` key names changes nothing: an `.adoc` file is not selected by a walk, and the process never starts. | `hooks_s2_extractor::an_extractor_hook_without_a_mapping_changes_nothing` | behavior |
| **Routes resolve once, before spawn.** An untrusted extractor plugin never starts, and the run exits 2 with `plugin-untrusted` before any document is linted. | `hooks_s2_extractor::an_untrusted_extractor_plugin_never_starts` | refusal |
| **Routes resolve once, before spawn.** The manifest declares each routed hook with the kind the route needs, and each extractor claim (`suffixes`) covers the mapped value. A failed check is `config-hook-unclaimed` with exit 2. | `hooks_s2_extractor::heavy_a_mapping_the_manifest_does_not_claim_is_config_hook_unclaimed` | refusal |
| **Negotiated claims.** A reply that adds `suffixes` outside the manifest's list for that hook is `plugin-declaration-mismatch`, and the plugin is killed. | `hooks_s2_extractor::heavy_a_reply_that_adds_a_suffix_is_a_declaration_mismatch` | refusal |
| **Failure.** An extractor process that dies leaves its file unchecked under the failure's code, and the run exits 2. | `hooks_s2_extractor::heavy_an_extractor_process_that_dies_leaves_the_file_unchecked` | refusal |
| `[[hooks.scorers]]` entries: a hook and an optional `min`. | `hooks_s2_scorer::cfg` | behavior |
| A trusted world with the scorers `ids`, configured as `entries`. | `hooks_s2_scorer::world` | behavior |
| The scorer `id` answers every document with `result`. | `hooks_s2_scorer::answers` | behavior |
| **Field.** A document gains `plugin_scores`, one entry per route in `[[hooks.scorers]]` order. `hook` is `<plugin>:<hook>`, and `score` is a finite number of at least 0 present only for `scored` and `below-min`. `min` is present only when set, and `status` is one of `scored`, `below-min`, `missing` and `failed`.  `scored`: no effect on  | `hooks_s2_scorer::heavy_a_scorer_without_min_is_scored_and_leaves_the_exit_alone` | behavior |
| **Field.** With no scorer route the field is absent, so such a report matches one from 3.0.0. A listed plugin whose scorer hook `[[hooks.scorers]]` does not name changes nothing. | `hooks_s2_scorer::heavy_without_a_scorer_route_the_field_is_absent_and_the_plugin_never_starts` | refusal |
| **Field.** The built-in `score` and its gates do not change, and **Summary**: the run summary gets no plugin score aggregate. | `hooks_s2_scorer::nightly_a_scorer_changes_neither_the_built_in_score_nor_the_summary_shape` | behavior, nightly |
| **Outcomes.** `below-min`: `score < min`. A gate reason from the message `gate-plugin-score`, which names the hook, fails the document, and the run exits 1. | `hooks_s2_scorer::heavy_a_score_under_min_fails_the_gate_and_exits_1` | behavior |
| **Edges.** A score equal to `min` passes, and `below-min` means `score < min`. | `hooks_s2_scorer::heavy_a_score_equal_to_min_passes` | boundary |
| **Edges.** A score of 0 is a finite number of at least 0, so it is `scored` (and `below-min` under a positive `min`). | `hooks_s2_scorer::heavy_a_score_of_zero_is_a_valid_score` | boundary |
| **Edges.** A score that is negative, or that the parser cannot hold as a finite `f64`, rejects the document's entry with `plugin-output-invalid`, and its status is `failed`. **Outcomes.** `failed` exits 2, with or without `min`. | `hooks_s2_scorer::heavy_a_score_that_is_not_a_finite_non_negative_number_fails_the_entry` | behavior |
| **Edges.** A duplicate document id makes the whole result invalid, so each document of the request is `failed`. | `hooks_s2_scorer::heavy_a_duplicate_document_id_fails_every_document_of_the_result` | behavior |
| **Edges.** A hook listed twice in `[[hooks.scorers]]` is refused at the second entry with `config-invalid-value`. | `hooks_s2_scorer::a_scorer_listed_twice_is_config_invalid_value` | refusal |
| **Outcomes.** `missing`: the document's entry is present and has no `score`. Without `min`, nothing else changes. | `hooks_s2_scorer::a_missing_score_without_min_changes_nothing` | refusal |
| **Outcomes.** `failed`: an entry that the result leaves out breaks protocol section 5.3, so the result is invalid. Each document of the request is `failed` with `plugin-output-invalid`, with or without `min`, and the run exits 2. | `hooks_s2_scorer::heavy_an_entry_that_the_result_leaves_out_is_failed_and_exits_2` | refusal |
| **Outcomes.** `missing`: with `min`, `scorer-score-missing` goes into `unchecked`, and the run exits 2. `min` is present, `score` is not. | `hooks_s2_scorer::a_missing_score_with_min_is_unchecked_and_exits_2` | refusal |
| **Outcomes.** `below-min` ... exits 1. | `hooks_s2_scorer::heavy_an_incomplete_run_exits_2_even_with_a_below_min_scorer` | behavior |
| **Outcomes.** `failed`: the request errored or hit a dead process. The code goes into `unchecked`, and the run exits 2, with or without `min`. | `hooks_s2_scorer::a_failed_scorer_goes_into_unchecked_and_exits_2` | refusal |
| **Outcomes.** `failed`: a request-level error is also `failed`, and exits 2. | `hooks_s2_scorer::a_scorer_request_error_is_failed_and_exits_2` | refusal |
| **Field.** `plugin_scores` holds one entry per route in `[[hooks.scorers]]` order. | `hooks_s2_scorer::heavy_entries_follow_the_configured_order` | behavior |
| **Trust (shared).** An untrusted scorer plugin never starts: the run exits 2 with `plugin-untrusted` before any document is linted. | `hooks_s2_scorer::an_untrusted_scorer_plugin_never_starts` | refusal |
| **Routes (shared).** A `[[hooks.scorers]]` entry for a hook the manifest does not declare is `config-hook-unclaimed` with exit 2, before any spawn. | `hooks_s2_scorer::a_scorer_route_to_an_undeclared_hook_is_config_hook_unclaimed` | refusal |
| A document with the word in two sentences and a free word in a third paragraph. | `hooks_s2_tagger::text` | behavior |
| `[hooks] taggers = [...]` for the listed `hooks`. | `hooks_s2_tagger::cfg` | behavior |
| A trusted world with the `domain` tagger, listed in `[hooks]`, that tags `SENT1` with `acme-sentinel` for the text of [`text`]. | `hooks_s2_tagger::world` | behavior |
| The tagger `domain` answers every document with `tags`. | `hooks_s2_tagger::script_tags` | behavior |
| Lint `doc.md` and return the run. | `hooks_s2_tagger::lint` | behavior |
| **Enable.** `[hooks] taggers = ["acme:domain"]`. The manifest hook declares `tags`, the context kinds it may emit, as a list of at least one slug. | `hooks_s2_tagger::a_listed_tagger_tags_a_sentence_and_a_gated_rule_fires_only_in_it` | behavior |
| A listed plugin whose hook isn't named in `[hooks]` changes nothing: the process never starts, and the gated rule never fires. | `hooks_s2_tagger::a_tagger_hook_that_hooks_does_not_name_changes_nothing` | behavior |
| A code plugin's process starts only for a route, and an untrusted plugin never starts. Preflight calls `TrustGate::state` and accepts only an authorized hash: `Untrusted` is `plugin-untrusted`, and the command stops with exit 2 before any document is linted. | `hooks_s2_tagger::an_untrusted_tagger_plugin_never_starts` | refusal |
| Order. `collect_tags_with` runs every registered tagger over the same `DocumentView`, so no tagger reads another's tags. | `hooks_s2_tagger::nightly_permuting_the_tagger_list_changes_no_report_and_no_tagger_reads_another` | behavior, nightly |
| Reserved kinds. Each code tagger's `tags` and `<plugin>:tagger/<id>` go through `check_taggers` before spawn. | `hooks_s2_tagger::a_code_tagger_may_not_emit_a_reserved_kind` | refusal |
| Reserved kinds. A reused tagger id is refused: a code tagger's `<plugin>:tagger/<id>` may not repeat the id of a declarative tagger of the same plugin. | `hooks_s2_tagger::heavy_a_code_tagger_may_not_reuse_a_declarative_tagger_id` | refusal |
| Reply validation. For each document, before any tag is built, every tag's `kind` is in the hook's declared `tags`. Every span lies inside the document text, on character boundaries, and confidence is finite and in 0 to 1. | `hooks_s2_tagger::heavy_one_bad_tag_rejects_the_whole_reply_for_that_document` | refusal |
| Reply validation, boundaries: confidence 0 and 1, and a span over the whole text, are all valid. | `hooks_s2_tagger::heavy_the_edges_of_the_valid_range_are_accepted` | boundary |
| Budget. The ceiling is `source_len / 64 + 65,536`, and the tags of several taggers add up against it. Nightly tier (about 3 s): real 13,000-tag replies. | `hooks_s2_tagger::nightly_the_tags_of_several_taggers_add_up_against_one_ceiling` | refusal |
| Budget, PR tier. Each code tagger is asked for the room left in the shared sink, and a reply over that room is `context-budget-exceeded` before any of its tags is built. | `slopvac-engine/tests/code_hooks.rs::code_taggers_share_one_budget_and_a_reply_over_the_room_left_is_a_breach` | refusal |
| Budget. The context of an extracted segment is charged to the segment's tag budget. | `slopvac-engine/tests/code_hooks.rs::an_extracted_segment_context_is_charged_to_the_tag_budget` | boundary |
| Order, PR tier. Overlapping tags of one kind from two code taggers give the same document in either order. | `slopvac-engine/tests/code_hooks.rs::overlapping_tags_of_one_shared_kind_give_the_same_document_in_either_tagger_order` | behavior |
| No memoization. The run sends one request per document and caches nothing. | `hooks_s2_tagger::nightly_every_document_is_sent_and_nothing_is_cached_across_runs` | behavior, nightly |
| Failure. A per-document error leaves the document without the plugin's tags, with the code in `unchecked`. | `hooks_s2_tagger::heavy_a_per_document_tagger_error_leaves_that_document_unchecked_and_fails_the_gate` | refusal |
| Failure. A dead process leaves the document without the plugin's tags, with the code in `unchecked`, and the run exits 2. | `hooks_s2_tagger::a_tagger_process_that_dies_leaves_the_document_unchecked` | refusal |
| Failure. A request-level error leaves the document without the plugin's tags, in `unchecked`, and the run exits 2. | `hooks_s2_tagger::a_tagger_request_error_leaves_the_document_unchecked` | refusal |
| Failure. A reply that omits the whole document entry is not a success: a result holds exactly one entry per document (plugin-protocol.md, section 5.3), so a missing entry makes the result invalid. | `hooks_s2_tagger::a_tagger_result_that_omits_the_document_is_plugin_output_invalid` | refusal |
| Failure. Each segment of a binary or extracted file goes to the tagger as its own document. | `hooks_s2_tagger::each_extracted_segment_goes_to_the_tagger_as_its_own_document` | behavior |
| Negotiated claims. A reply that adds `tags` outside the manifest's list for that hook is `plugin-declaration-mismatch`, and the plugin is killed. | `hooks_s2_tagger::heavy_a_reply_that_adds_a_tag_kind_is_a_declaration_mismatch` | refusal |
| Negotiated claims. A routed hook that the reply omits fails each route to it with `plugin-hook-missing`. | `hooks_s2_tagger::heavy_a_routed_tagger_that_the_reply_omits_is_plugin_hook_missing` | refusal |

| Failure. A tagger timeout leaves every document without the plugin's tags, in `unchecked` under `plugin-timeout`, and the plugin starts once. Needs the `test-hook-timeout` feature; nightly and RC once the workflow lock lifts. | `hooks_s2_timeout::a_tagger_timeout_leaves_each_document_unchecked_and_the_plugin_is_not_restarted` | refusal |
| Failure. A scorer that times out is `failed`, and the run exits 2. Same feature and tier. | `hooks_s2_timeout::a_scorer_timeout_is_failed_and_exits_2` | refusal |
| Scorer input. A file read in segments is scored once, on the segment texts in order joined by a blank line, with each finding placed in that text. A binary container read with no text (`empty`, `no-source`) is scored on empty text. | `slopvac-engine/tests/code_hooks.rs::a_binary_container_is_scored_once_on_its_segments_in_order`, `::a_binary_container_read_with_no_text_is_scored_on_empty_text`, `::an_extracted_file_is_scored_once_on_its_segments_in_order` | behavior |
| Empty extraction. Zero segments are still scored on empty text, so a `min` fails the file. | `slopvac-engine/tests/code_hooks.rs::an_empty_extraction_is_scored_on_empty_text_so_a_minimum_fails_it` | boundary |
| Numbers. A bare `1e999` fails only the entry that holds it, as a score or where text belongs; the digits inside a string are text; `01e999` makes the message invalid. | `slopvac-plugins/tests/host.rs::an_out_of_range_number_fails_only_its_entry_and_its_digits_in_a_string_are_text`, `slopvac-plugins/src/strict.rs` tests | refusal |

## Contract sentences not tested

- Timeouts in the PR tier: the two timeout cases need the `test-hook-timeout` feature, which no checked-in workflow enables yet, so CI does not run them. They do not assert that cancellation reaches the plugin.
- Reserved kinds, code tagger against every other code tagger and every synced plugin's declarative tags. Plugins.md section 5 says two plugin taggers may set one tag, and the design sentence says the check runs against every other code tagger. The two disagree, so only the id and core/genre cases are tested. The design needs a ruling.
- Request count per document in process: only the nightly CLI case counts requests; no PR-tier case counts them.
- `confidence` not finite: JSON cannot carry NaN or infinity, and a bare `1e999` confidence fails its entry like any out-of-range number; no tagger case pins it.
- Sections 3, 4 and 6 (reporter, fixer, recipe) and the S5 races, path and journal cases: out of this slice.
- `--explain-config`, doctor and LSP rows of the shared section: S1.
