# Choose an output format

`slopvac lint` writes one report in the format you pick. This guide says which format fits which consumer. The field-level contract is [lint-report.md](../contract/lint-report.md), and the flags are in the [command-line reference](../reference/cli.md).

## Pick a format

`--format <name>` selects a format. Each machine format also has a shorthand flag. The table comes from the command line itself:

<!-- embed: format-table -->

What each format fits:

- `text`: logs, scripts and diffs. One line per finding. Stable and without color.
- `pretty`: a person at a terminal, grouped by document. The layout can change in any release.
- `full`: `pretty` with the source line quoted under a caret.
- `json`: programs. The complete report, described by `schemas/v3/lint-report.schema.json`.
- `github`: workflow commands that GitHub shows as annotations.
- `sarif`: GitHub code scanning and other SARIF consumers.
- `rdjsonl`: reviewdog, one diagnostic per line.
- `codeclimate`: GitLab code quality and Code Climate consumers.
- `junit`: test dashboards.
- `checkstyle`: tools that read Checkstyle XML.
- `markdown`: a PR comment or a job summary.
- `html`: a report to open in a browser.

## Defaults

- With no `--format` and no shorthand, a terminal gets `pretty` and any other output gets `text`.
- `--out FILE` and `--open` write `html` unless you name a format.
- A file that `--out` writes never has color.
- Exit codes do not depend on the format. 0 passes, 1 means a gate failed, and 2 means the run was incomplete.

```sh
slopvac lint docs/ --format sarif --out slopvac.sarif
slopvac lint docs/ --json > report.json
```

One run writes one format. To produce a second format, run `lint` once per format, or use the GitHub Action, which writes `rdjsonl`, SARIF and Code Climate in one step.

## Render with a plugin

A code plugin can declare a `reporter` hook that turns the report into any text. First list the hook under `reporters` in the `[hooks]` table of `slopvac.toml`, as `reporters = ["acme:html"]`. Give it settings in a `[hooks.options."acme:html"]` table, such as `title = "Weekly"`.

Then select it by name with `slopvac lint docs/ --format plugin:acme:html --out report.html`.

- `--format` always names the reporter. A listed reporter is not a default. `hook-not-allowed` refuses a hook that `reporters` does not list.
- The plugin gets the schema-3 report that `--format json` writes. It also gets the `[hooks.options."acme:html"]` table as `options`.
- On standard output, slopvac escapes the plugin text:
  - A control character other than newline and tab shows as `\u{..}`.
  - A backslash becomes two backslashes.
  - `::` at the start of a line and `##[` get an escape.
- `--out FILE` is the only raw path. The file holds the plugin's `output` byte for byte. Standard output gets the `report: <path>` line.
- `--open` with a plugin format is a usage error. Open the `--out` file yourself.
- The plugin's `media_type` changes nothing.
- A timeout, an invalid result or a dead plugin exits 2 with the plugin's code. Standard output stays empty. slopvac creates no `--out` file and leaves an existing one as it was. Otherwise the exit code is the lint verdict.

Run `slopvac plugins trust` for the plugin before the run. The [plugin protocol](../contract/plugin-protocol.md) describes the `reporter/render` request.

## Severity in each format

A finding is an `error`, a `warning` or a `suggestion`. Each format renames them, and the mapping is fixed:

| Format | error | warning | suggestion |
| --- | --- | --- | --- |
| `json`, `text`, `junit` | `error` | `warning` | `suggestion` |
| sarif | `error` | `warning` | `note` |
| rdjsonl | `ERROR` | `WARNING` | `INFO` |
| codeclimate | `major` | `minor` | `info` |
| checkstyle | `error` | `warning` | `info` |
| `github` | `error` | `warning` | `notice` |

In JUnit every finding case passes. Only the document's `gate` case fails, so a dashboard shows a failure when the gate fails, not for each finding.

## What each format omits

- `rdjsonl`, `codeclimate` and `checkstyle` place every entry in a file, so they leave out a notice that names no file. Use `json` or `sarif` when you need every notice.
- `github` prints a notice only for an unsupported file that it names.
- `sarif` and `rdjsonl` omit the column of a finding that has no span and no origin. A binary-host RDJSONL finding uses column 1 as a file anchor, not as a source column, so do not read it as a position.
- A report that holds a warning notice sets `executionSuccessful` to `false` in SARIF. The exit code stays as it was.

## Rule links

`rdjsonl` and `sarif` carry a link to the rule page for rules of the built-in `core` plugin. A rule of another plugin has no page and no link.

## Pick by destination

- GitHub pull request comments: `rdjsonl`, through [reviewdog](reviewdog-setup.md).
- GitHub code scanning: `sarif`.
- GitLab merge request widget: `codeclimate`.
- A CI test tab: `junit`.
- Your own tooling: `json`, and check `schema_version`.
- A person: leave the format unset.
