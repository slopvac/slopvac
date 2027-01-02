---
section: guides
order: 40
---

# Choose an output format

`slopvac lint` writes one report per run, in the format you pick. Some runs stop before the report exists, such as on a usage error or on standard input that is not UTF-8. Such a run leaves standard output empty and prints the reason on standard error, so a script checks the exit status before it parses the output. This page helps you match a format to the person or tool that reads the report. The field-level contract of the report is [lint-report.md](../contract/lint-report.md), and the [command-line reference](../reference/cli.md) lists the flags.

## Pick a format

You select a format with `--format <name>`. Each machine format also has a shorthand flag, such as `--json` for `--format json`, so a script can stay short. The following table comes from the command line itself, so it lists the formats of the version that the documentation was built from:

<!-- embed: format-table -->

Each format suits a different reader:

- `text` suits logs, scripts and diffs. It prints one line per finding, stays stable between releases and uses no color.
- `pretty` suits a person at a terminal. It groups the findings by document, and its layout can change in any release, so do not parse it.
- `full` is `pretty` with the source line quoted under a caret, so you can see the match without opening the file. A finding whose line slopvac cannot quote, or whose quote does not fit the width of the table, is listed without one.
- `json` suits programs. It holds the complete report, and `schemas/v3/lint-report.schema.json` describes it.
- `github` prints workflow commands, which GitHub shows as annotations on the pull request.
- `sarif` feeds GitHub code scanning and any other tool that reads SARIF.
- `rdjsonl` feeds reviewdog, with one diagnostic per line.
- `codeclimate` feeds GitLab code quality and other tools that read Code Climate reports.
- `junit` feeds test dashboards.
- `checkstyle` feeds tools that read Checkstyle XML.
- `markdown` suits a pull request comment or a job summary.
- `html` produces a report to open in a browser.

## Defaults

When you name no format, slopvac picks one from where the output goes. These rules decide it:

- With no `--format` and no shorthand flag, a terminal gets `pretty`, and any other output, such as a pipe or a file, gets `text`.
- `--out FILE` writes `html` unless you name a format.
- `--open` writes `html` and opens it in a browser. It takes no other format: `--open` with `--json`, or with `--format` naming anything but `html`, is a usage error and exits 2.
- A file that `--out` writes never contains color codes.

The exit code does not depend on the format, so a CI job can switch formats without changing how it gates. Slopvac exits with 0 when every document passes, with 1 when a gate failed, and with 2 when the run was incomplete.

Of the following two commands, the first writes a SARIF file, and the second writes the JSON report to standard output and redirects it to a file:

```sh
slopvac lint docs/ --format sarif --out slopvac.sarif
slopvac lint docs/ --json > report.json
```

One run writes one format. To produce a second format, run `lint` once for each format. The GitHub Action does the same inside its lint step: it runs `lint` once for JSON, once for `rdjsonl`, and once each for SARIF and Code Climate unless their inputs turn them off.

## Render with a plugin

When no built-in format fits, a code plugin can render the report. The plugin declares a `reporter` hook, which turns the lint report into any text. To use one, follow these steps in order:

1. Trust the plugin with `slopvac plugins trust <id>`, where `<id>` names the plugin.
2. List the hook under `reporters` in the `[hooks]` table of `slopvac.toml`. Settings for the hook go in a `[hooks.options."<plugin>:<hook>"]` table.
3. Pick the hook as the format of a run with `--format plugin:<plugin>:<hook>`. The formats in the tables above are the built-in ones, and the [command-line reference](../reference/cli.md) lists the `--out` option.
4. Keep the run to one config. A reporter takes its plugins, `[hooks]` and `[formats]` from a single config. When the inputs resolve to two or more configs, such as two nested projects, the run stops with `reporter-config-ambiguous` and exit 2 before it lints anything. Pass `--config FILE` to name the config, as [Use plugins](configuration.md#use-plugins) shows.
5. Read the result on standard output, or in the file that `--out` names.

A reporter is never a default format, so it runs only when you select it. Slopvac refuses a hook that `reporters` does not list. When a reporter fails, the run ends as incomplete, and any existing `--out` file stays as it was. On standard output slopvac shows the plugin text escaped, while the `--out` file holds the text exactly as the plugin wrote it. The [plugin protocol](../contract/plugin-protocol.md) defines the request, the reply and the failure codes, and the [configuration contract](../contract/config.md) defines the hook settings.

## Severity in each format

A finding has one of three severities: `error`, `warning` or `suggestion`. Most formats have their own names for severity levels, so slopvac maps each severity to the nearest name of the format. The mapping is fixed, and the table lists it:

| Format | error | warning | suggestion |
| --- | --- | --- | --- |
| `json`, `text`, `junit` | `error` | `warning` | `suggestion` |
| sarif | `error` | `warning` | `note` |
| rdjsonl | `ERROR` | `WARNING` | `INFO` |
| codeclimate | `major` | `minor` | `info` |
| checkstyle | `error` | `warning` | `info` |
| `github` | `error` | `warning` | `notice` |

JUnit treats findings differently from the other formats. A finding becomes a test case that passes, and only the document's `gate` case can fail. A dashboard therefore shows a failure when the gate of a document fails, not once for each finding. A run that could not read an input can show no failed test case, so keep the exit status of `slopvac lint` in the job and fail on 2.

## What each format omits

Some formats cannot hold the whole report, so they leave a part out. Check this list before you rely on one of them:

- `rdjsonl`, `codeclimate` and `checkstyle` attach each entry to a file, so they leave out any notice that names no file. Use `json` or `sarif` when you need the full set of notices.
- `github` prints a notice only when its code is `extract-unsupported` and it names a file.
- `sarif` and `rdjsonl` omit the column of a finding that has no span and no origin. A finding in a binary host file carries column 1 in RDJSONL as an anchor for the file, not as a source column, so do not read it as a position.
- When the report holds a warning notice, SARIF sets `executionSuccessful` to `false`. The exit code does not change.

## Rule links

`rdjsonl` and `sarif` link each finding to the page of its rule, so a reader can open the explanation from the review. Only rules of the built-in `core` plugin have a page. A rule of another plugin has no page, so its findings carry no link.

## Pick by destination

If you know where the report goes, this list names the format to use:

- For GitHub pull request comments, use `rdjsonl` through [reviewdog](reviewdog-setup.md).
- For GitHub code scanning, use `sarif`.
- For the GitLab merge request widget, use `codeclimate`.
- For the test tab of a CI system, use `junit`.
- For your own tooling, use `json`, and check its `schema_version` before you read other fields.
- For a person, leave the format unset, and slopvac picks `pretty` or `text`.
