# Choose an output format

`slopvac lint` writes one report in the format you pick. This guide says which format fits which consumer. The field-level contract is [lint-report.md](../contract/lint-report.md), and the flags are in the [command-line reference](../reference/cli.md).

## Pick a format

`--format <name>` selects a format. Each machine format also has a shorthand flag, except `text`, `pretty` and `full`.

| Format | Shorthand | Use it for |
| --- | --- | --- |
| `text` | none | Logs, scripts and diffs. One line per finding: `path:line:column severity rule-id message`. Stable and without color. |
| `pretty` | none | A person at a terminal. Grouped by document. The layout can change in any release. |
| `full` | none | `pretty` with the source line quoted under a caret. No shorthand. |
| `json` | `--json` | Programs. The complete report, described by `schemas/v3/lint-report.schema.json`. |
| `github` | `--github` | Workflow commands (`::error file=...`) that GitHub shows as annotations. |
| `sarif` | `--sarif` | GitHub code scanning and other SARIF consumers. |
| `rdjsonl` | `--rdjsonl` | reviewdog. One diagnostic per line. |
| `codeclimate` | `--codeclimate` | GitLab code quality and Code Climate consumers. |
| `junit` | `--junit` | Test dashboards. |
| `checkstyle` | `--checkstyle` | Tools that read Checkstyle XML. |
| `markdown` | `--markdown` | A PR comment or a job summary. |
| `html` | `--html` | A report to open in a browser. |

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
