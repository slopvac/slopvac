# Hook wiring S3 (reporter) contract map

Source: the hook wiring design, revision 3, signed 2026-12-22. It covers section 3 (Reporter) and
"Trust and routing (shared)", together with the proposed contract text for config.md section
1.3.4 and plugin-protocol.md section 5.2. The tests are in `crates/slopvac/tests/it/hooks_s3_reporter.rs`.

| Contract sentence | End-to-end test (tier) | In-process tests |
|---|---|---|
| `[hooks] reporters = ["acme:html"]`, then `lint --format plugin:acme:html`. The route table resolves the hook. Each routed plugin starts once per run at most. `[hooks.options."acme:html"]` becomes `RenderParams.options`. | `a_listed_reporter_selected_by_format_renders_the_run_with_its_options` (e2e, PR) | `plugin_host::tests::one_host_starts_its_plugin_once_for_every_routed_hook`, `plugin_host::tests::the_options_table_becomes_one_object_and_no_table_gives_an_empty_one`, `plugin_host::tests::a_reporter_gets_the_report_and_options_and_returns_the_output` |
| The parser accepts those (the 12 names) and the `plugin:` form. | `heavy_a_built_in_format_name_still_parses_and_starts_no_plugin` (e2e, ci) | `output::tests::the_parser_takes_a_built_in_name_or_the_plugin_form`, `output::tests::a_plugin_format_is_no_built_in_format` |
| A malformed `plugin:` form is not accepted. | `heavy_a_malformed_plugin_format_is_refused_by_the_parser` (e2e, ci) | `output::tests::the_plugin_form_needs_two_plain_parts`, `output::tests::the_parser_takes_a_built_in_name_or_the_plugin_form` |
| `--format` always names the reporter, and `[hooks]` sets no default. | `nightly_a_listed_reporter_is_not_a_default_format` (e2e, ci) | `output::tests::a_run_with_no_reporter_renders_nothing` |
| The same sentence, with no options table. | `heavy_without_an_options_table_the_request_carries_no_option` (e2e, ci) | `plugin_host::tests::the_options_table_becomes_one_object_and_no_table_gives_an_empty_one` |
| An unlisted pick is `hook-not-allowed` with exit 2, before any spawn. | `an_unlisted_reporter_pick_stops_before_any_spawn` (e2e, PR) | `rule_catalog::formats::tests::an_unlisted_reporter_pick_is_hook_not_allowed_before_any_preflight` (5 cases, the code at `Routing::new`), `plugin_host::tests::a_selected_reporter_must_be_listed`, `plugin_host::tests::an_empty_route_table_allows_no_reporter` |
| A table for a hook that `reporters` or `recipes` does not list is `config-hook-options-invalid`. | `heavy_an_options_table_for_an_unlisted_reporter_is_refused` (e2e, ci) | `plugin_host::tests::an_options_table_needs_a_listed_reporter_or_recipe` |
| `Untrusted` is `plugin-untrusted`. A failed check stops the command before any document is linted. | `a_listed_reporter_of_an_untrusted_plugin_stops_before_any_spawn` (e2e, PR) | `rule_catalog::formats::tests::the_selected_reporter_plugin_is_preflighted_and_its_refusal_keeps_its_code`, `rule_catalog::formats::tests::a_listed_reporter_that_no_command_selects_is_not_preflighted` (the refusal code is injected, because the trust store is the user's; S1 owns the trust gate cases) |
| The manifest declares each routed hook with the kind the route needs (`config-hook-unclaimed`). | `nightly_a_reporter_route_the_manifest_does_not_claim_stops_before_any_spawn` (e2e, ci) | `rule_catalog::formats::tests::a_listed_reporter_the_manifest_does_not_claim_is_config_hook_unclaimed`, `rule_catalog::formats::tests::a_plugin_that_no_plugin_loads_leaves_its_reporter_unclaimed`, `plugin_host::tests::a_reporter_route_needs_a_reporter_hook_of_that_id` |
| A routed hook that the reply omits fails the whole command for a reporter (`plugin-hook-missing`). | `nightly_a_reporter_the_initialize_reply_omits_fails_the_whole_command` (e2e, ci) | `plugin_host::tests::a_reporter_the_reply_omits_is_hook_missing` |
| Input: the same schema-3 report that `--format json` writes. | `nightly_the_reporter_receives_the_report_that_format_json_writes` (e2e, ci) | `output::tests::the_reporter_gets_the_report_that_format_json_writes` |
| The host passes stdout `output` through `slopvac_sanitize::terminal`, so stdout is not byte-identical to `output`. Every control character other than newline and tab becomes `\u{..}`, a backslash becomes `\\`, and each `::` that starts a line and each `##[` is escaped. | `standard_output_is_the_escaped_output` (e2e, PR; one literal expected text covers all four) | `output::tests::standard_output_gets_the_escaped_output`, and the sanitizer's own tests in `slopvac-sanitize` |
| `--out <file>` is the only raw path. The host writes `output` byte for byte. | `out_writes_the_output_byte_for_byte` (e2e, PR) | `output::tests::out_gets_the_raw_bytes_and_standard_output_the_path_line` |
| `--open` with a plugin format is a usage error, before `lint` reads or fixes any input. | `open_with_a_plugin_format_is_refused_before_any_fix_is_written` (e2e, PR) | `output::tests::open_with_a_plugin_format_is_refused_at_command_entry` |
| `media_type` changes nothing. | `nightly_media_type_changes_neither_stdout_nor_the_out_file` (e2e, ci) | none: the plugin host drops `media_type` before the CLI sees the result |
| A timeout, an invalid result or a dead process exits 2 with the plugin code. Standard output stays empty. No `--out` file is created or changed. A reporter on a dead process writes nothing. | A dead process: `heavy_a_failed_render_exits_2_and_creates_and_changes_no_out_file` (e2e, PR). A timeout: `a_timed_out_render_exits_2_and_writes_nothing` (e2e, ci; needs `--features test-hook-timeout`; a pipe, a new `--out` path and an existing `--out` file) | `slopvac_plugins::hooks::tests::a_render_result_that_breaks_the_shape_is_plugin_output_invalid` (3 cases, the adapter code), `output::tests::a_failed_reporter_keeps_its_code_and_writes_nothing`, `plugin_host::tests::a_failed_render_keeps_the_plugin_code_and_names_the_reporter`, `plugin_host::tests::a_timed_out_render_ends_the_plugin_for_every_later_request` |
| The lint verdict otherwise keeps 0, 1 or 2. | `nightly_a_rendered_run_keeps_the_lint_verdict` (e2e, ci) | none: the verdict comes from the run, which the e2e case proves |

Tiers: `PR` runs on pull requests (the `ci-pr` profile) and carries a `PR-justified` line in its doc
comment. `ci` runs in the `ci` profile (nightly, merge queue, release candidates), through the
exclusion list in `.config/nextest.toml`. In-process tests run on pull requests and take 10 ms or
less each.

## Rulings on the open points

| Point | Ruling |
|---|---|
| `media_type` changes nothing; the host ignores it. | Owner ruling 2026-12-22 replaced the signed clause "is shown in `--explain-config`". Built: `nightly_media_type_changes_neither_stdout_nor_the_out_file`. `--explain-config` with a plugin format stays refused (`explain-config-format-unsupported`), as for any format other than `text` and `json`. |
| The 30 s timeout. | Tested through the `test-hook-timeout` feature, which shortens the hook timer to 300 ms. No environment variable changes a release binary. |
| Escaping applies when standard output is a terminal. | One code path serves a terminal and a pipe, so the pipe test covers both. A pty test would add nothing. |
| `--help` lists the 12 names and `plugin:<PLUGIN>:<HOOK>`. | `checked_in_cli_reference_is_current` guards the generated reference. No test matches help text. |
| `Revoked` is `plugin-revoked`, and offline refusal applies to a reporter. | Shared preflight checks that S1 owns. They are not specific to the reporter. |
| Error codes. | The e2e tests assert the exit code, an empty standard output, whether the `--out` file exists and its bytes, and the plugin's request log. They do not parse standard error. The codes are asserted in process: `Routing::new` for `hook-not-allowed`, `config-hook-unclaimed` and the preflight refusal (`plugin-untrusted`), and `parse_rendered` for `plugin-output-invalid`. |
