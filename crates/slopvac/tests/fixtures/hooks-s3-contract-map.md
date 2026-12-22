# Hook wiring S3 (reporter) contract map

Source: the hook wiring design, revision 3, signed 2026-12-22. It covers section 3 (Reporter) and
"Trust and routing (shared)", together with the proposed contract text for config.md section
1.3.4 and plugin-protocol.md section 5.2. The tests are in `crates/slopvac/tests/hooks_s3_reporter.rs`.

| Contract sentence | Test | Kind |
|---|---|---|
| `[hooks] reporters = ["acme:html"]`, then `lint --format plugin:acme:html`. The route table resolves the hook. Each routed plugin starts once per run at most. | `a_listed_reporter_selected_by_format_renders_the_run` | behavior |
| The parser accepts those (the 12 names) and the `plugin:` form. | `built_in_format_names_still_parse_and_start_no_plugin` | boundary |
| The parser accepts those and the `plugin:` form (a malformed form is not accepted). | `a_malformed_plugin_format_is_a_usage_error` | refusal |
| `--format` always names the reporter, and `[hooks]` sets no default. | `a_listed_reporter_is_not_a_default_format` | absence |
| `[hooks.options."acme:html"]` becomes `RenderParams.options`. | `the_options_table_of_the_reporter_is_sent_as_options` | behavior |
| The same sentence, with no options table. | `without_an_options_table_the_request_carries_no_option` | absence |
| An unlisted pick is `hook-not-allowed` with exit 2, before any spawn. | `an_unlisted_reporter_pick_is_hook_not_allowed_before_any_spawn` | refusal |
| A table for a hook that `reporters` or `recipes` does not list is `config-hook-options-invalid`. | `an_options_table_for_an_unlisted_reporter_is_refused` | refusal |
| `Untrusted` is `plugin-untrusted`. A failed check stops the command before any document is linted. | `a_listed_reporter_of_an_untrusted_plugin_stops_before_any_spawn` | refusal |
| The manifest declares each routed hook with the kind the route needs (`config-hook-unclaimed`). | `a_reporter_route_the_manifest_does_not_claim_stops_before_any_spawn` | refusal |
| A routed hook that the reply omits fails the whole command for a reporter (`plugin-hook-missing`). | `a_reporter_the_initialize_reply_omits_fails_the_whole_command` | refusal |
| Input: the same schema-3 report that `--format json` writes. | `the_reporter_receives_the_report_that_format_json_writes` | behavior |
| The host passes stdout `output` through `slopvac_sanitize::terminal`, so stdout is not byte-identical to `output`. | `standard_output_is_the_terminal_escaped_output` | behavior |
| Every control character other than newline and tab becomes `\u{..}`. | `standard_output_escapes_control_characters_but_keeps_newline_and_tab` | behavior |
| A backslash becomes `\\`. | `standard_output_doubles_each_backslash` | behavior |
| Each `::` that starts a line and each `##[` is escaped. | `standard_output_escapes_workflow_command_introducers` | boundary |
| `--out <file>` is the only raw path. The host writes `output` byte for byte. | `out_writes_the_output_byte_for_byte` | behavior |
| `--open` with a plugin format is a usage error. | `open_with_a_plugin_format_is_a_usage_error` | refusal |
| `media_type` changes nothing. | `media_type_changes_neither_stdout_nor_the_out_file` | behavior |
| A timeout, an invalid result or a dead process exits 2 with the plugin code. | `a_failed_render_exits_2_with_the_plugin_code` | refusal |
| Standard output stays empty. | `a_failed_render_leaves_standard_output_empty` | refusal |
| No `--out` file is created or changed. A reporter on a dead process writes nothing. | `a_failed_render_creates_and_changes_no_out_file` | refusal |
| The lint verdict otherwise keeps 0, 1 or 2. | `a_rendered_run_keeps_the_lint_verdict` | behavior |

## Not tested

| Contract sentence | Reason |
|---|---|
| A timeout exits 2 with the plugin code. | The hook timer is 30 s and the config sets no timeout in 3.0, so the case does not fit a pull-request test budget. |
| The standard output is escaped when it is a terminal. | A terminal needs a pty. The pipe case is tested, and the contract names one escape for both. |
| `media_type` is shown in `--explain-config`. | `--explain-config` starts no plugin, so no `media_type` exists to show. This needs a ruling. |
| `--help` lists the 12 names and `plugin:<PLUGIN>:<HOOK>`, and the CLI reference changes with it. | A test of it would only match help text. `checked_in_cli_reference_is_current` guards drift. |
| `Revoked` is `plugin-revoked`, and offline refusal applies to a reporter. | These are shared preflight checks that S1 owns. They are not specific to the reporter. |
