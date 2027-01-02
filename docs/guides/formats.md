---
section: guides
order: 35
label: Input and output formats
---

# Input and output formats

slopvac reads prose from documents, source comments, Office files and diagram images, and it writes one report per run in one of 12 built-in formats or through a plugin reporter. Some runs exit 2 before the report exists:

- A usage error exits without a report.
- Standard input is read before the report starts. A stream that is not UTF-8, or that slopvac cannot read, leaves standard output empty and prints an `error[<code>]` line on standard error.

A lint run that refuses a named file, such as a missing one, exits 2 and still writes a report that gives the reason. A machine reader checks the exit status first and handles empty output. This page lists the full set of inputs and report formats. Each section links to the page that holds the detail.

## Input formats

### Documents

| Format | Suffixes | Notes |
| --- | --- | --- |
| Markdown | `.md`, `.markdown` | |
| MDX | `.mdx` | |
| HTML | `.html` | |
| reStructuredText | `.rst` | Needs a trusted Python interpreter that can import docutils 0.21 or later. With none, the run is incomplete and exits 2 with `rst-converter-missing`. See [Read reStructuredText](#read-restructuredtext). |
| Plain text | `.txt` | |
| Standard input | none | `--stdin`, at most 64 MiB of UTF-8. A larger input stops the run with `document-too-large` and exit 2. Prose defaults to Markdown, and `--language` picks another prose format. Comment mode (`--mode code-comments`) requires `--language`. |

Every built-in format except reStructuredText needs no Python or other runtime. The [generated command reference](../reference/cli.md) lists the `lint` options.

### Read reStructuredText

slopvac runs docutils through a Python interpreter that it trusts. It takes `python3` or `python` from an absolute `PATH` directory outside the project being linted and not writable by every user, or the absolute interpreter path in `SLOPVAC_RST_CONVERTER`. An interpreter in the project, such as its `.venv`, is skipped, because the repository could change what it runs. Install docutils outside the project, for example:

1. `uv venv ~/.local/share/slopvac-rst`
2. `uv pip install --python ~/.local/share/slopvac-rst/bin/python 'docutils>=0.21'`
3. Set `SLOPVAC_RST_CONVERTER` to the absolute path of `~/.local/share/slopvac-rst/bin/python`.

### Source comments

In comment mode, slopvac lints the comments of a source file, not the code. It also lints the documentation strings of Python, Elixir and Julia as comments. A source file is read only in comment mode: under the default `prose` mode, naming `a.py` reports `input-unsupported` and exits 2. Select the mode on the command line, as in `slopvac lint --mode code-comments src/`, or with `mode = "code-comments"` in the `slopvac.toml` of the source directory.

Some rules cannot run on comments. A rule that is on by default and cannot run is listed in the info notice `comment-rules-not-run`, and the run stays complete. A rule that you enabled by name and that cannot run is listed in the warning `comment-rule-named-not-run`, and the run is incomplete and exits 2.

Comment mode reads 30 languages:

- Python, JavaScript, TypeScript, Rust, Go, Java, C, C++ and C#.
- Ruby, PHP, Swift, Kotlin, Scala, shell, Lua, Perl and R.
- Elixir, Haskell, F#, Julia, PowerShell, Protocol Buffers, Clojure and Dart.
- CSS, SCSS, Less and TOML.

TSX files read as TypeScript. slopvac also reads the extensionless files `SConstruct`, `Gemfile`, `Rakefile` and `Brewfile`.

### Office files

| Format | Suffixes | What slopvac reads |
| --- | --- | --- |
| Word | `.docx`, `.docm`, `.dotx`, `.dotm` | Body, footnotes, endnotes, comments, headers and footers |
| PowerPoint | `.pptx`, `.pptm`, `.ppsx`, `.ppsm`, `.potx`, `.potm` | Slides |
| Excel | `.xlsx`, `.xlsm`, `.xltx`, `.xltm` | Sheets |
| OpenDocument | `.odt`, `.ott`, `.odp`, `.otp`, `.ods`, `.ots` | Text, slides and sheets |

You do not convert a file first. slopvac reports findings in these files and never rewrites them, and it does not read macro code. [Office and diagram files](binary-inputs.md) has the extraction rules per format.

### Diagrams

- Labels in Mermaid and PlantUML fenced blocks inside a document. Diagram rules ship on. A fence of a diagram type that an extractor reads has its labels checked, and the [syntax table](diagram-rules.md#what-each-extractor-reads) lists those types. A fence of any other type, such as Mermaid `pie` or PlantUML `@startmindmap`, is not checked: it adds the info notice `extract-unsupported`, and the run stays complete. A `rules` entry of `off` disables one check. When no diagram rule is left, as after `"core:diagram" = "off"` under `[categories]`, each fence adds a `diagram-unchecked` entry and the run exits 2.
- PNG exports from draw.io (`.drawio.png`), Excalidraw (`.excalidraw.png`) and PlantUML that embed their source. slopvac lints the extracted labels as prose. A directory walk selects only the `.drawio.png` and `.excalidraw.png` names. A plain `.png` is read when you name it on the command line, and a walk skips it.

slopvac does not lint a standalone diagram file such as `.drawio`.

### Other formats

A plugin extractor reads a supported custom suffix through `[hooks.extractors]`. The key is a dot followed by one or more dot-separated segments of lowercase ASCII letters and digits, so `.guide.adoc` is valid. It is at most 32 bytes, and its last segment is not a built-in or binary format. The [config contract](../contract/config.md) states the constraints, and an AsciiDoc extractor for `.adoc` is one example, because no built-in format reads AsciiDoc. The [plugin protocol](../contract/plugin-protocol.md) describes the extractor hook.

slopvac does not read EPUB or PDF. Naming one on the command line reports `input-unsupported` and exits 2.

## Output formats

`--format <name>` picks the report. Exit codes do not depend on the format: 0 passes, 1 means a gate failed, and 2 means the run was incomplete.

| Format | Use it for |
| --- | --- |
| `text` | Logs, scripts and diffs: one line per finding |
| `pretty` | A person at a terminal, grouped by document |
| `full` | `pretty` with the source line quoted under a caret, for each finding whose line slopvac can show |
| `json` | Programs: the complete report, described by `schemas/v3/lint-report.schema.json` |
| `github` | Workflow commands that GitHub shows as annotations |
| `sarif` | GitHub code scanning and other SARIF consumers |
| `rdjsonl` | reviewdog, one diagnostic per line |
| `codeclimate` | GitLab code quality and Code Climate consumers |
| `junit` | Test dashboards |
| `checkstyle` | Tools that read Checkstyle XML |
| `markdown` | A pull request comment or a job summary |
| `html` | A report to open in a browser |

A shorthand flag such as `--sarif` overrides the default like `--format` does. With neither, `--out` or `--open` selects `html`; otherwise a terminal gets `pretty` and any other output gets `text`. A code plugin's `reporter` hook can render the report as any other text. [Choose an output format](output-formats.md) explains each format, and the [lint report contract](../contract/lint-report.md) defines the fields.
