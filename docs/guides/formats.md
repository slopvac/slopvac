---
section: guides
order: 35
label: Input and output formats
---

# Input and output formats

slopvac reads prose from documents, source comments, Office files and diagram images, and it writes one report per run in one of 12 formats. This page lists every input and every report format. Each section links to the page that holds the detail.

## Input formats

### Documents

| Format | Suffixes | Notes |
| --- | --- | --- |
| Markdown | `.md`, `.markdown` | |
| MDX | `.mdx` | |
| HTML | `.html` | |
| reStructuredText | `.rst` | Read through a bundled docutils adapter, which may need Python. |
| Plain text | `.txt` | |
| Standard input | none | `--stdin` with `--language`. |

Every built-in format except reStructuredText needs no Python or other runtime.

### Source comments

slopvac lints the comments of a source file, not the code. It reads 30 languages:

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

- Labels in Mermaid and PlantUML fenced blocks inside a document.
- PNG exports from draw.io (`.drawio.png`), Excalidraw (`.excalidraw.png`) and PlantUML that embed their source. slopvac lints the extracted labels as prose.

slopvac does not lint a standalone diagram file such as `.drawio`.

### Other formats

A plugin extractor reads any other suffix through `[hooks.extractors]`. An AsciiDoc extractor for `.adoc` is one example, because no built-in format reads AsciiDoc. The [plugin protocol](../contract/plugin-protocol.md) describes the extractor hook.

slopvac does not read EPUB or PDF. Naming one on the command line reports `input-unsupported` and exits 2.

## Output formats

`--format <name>` picks the report. Exit codes do not depend on the format: 0 passes, 1 means a gate failed, and 2 means the run was incomplete.

| Format | Use it for |
| --- | --- |
| `text` | Logs, scripts and diffs: one line per finding |
| `pretty` | A person at a terminal, grouped by document |
| `full` | `pretty` with the source line quoted under a caret |
| `json` | Programs: the complete report, described by `schemas/v3/lint-report.schema.json` |
| `github` | Workflow commands that GitHub shows as annotations |
| `sarif` | GitHub code scanning and other SARIF consumers |
| `rdjsonl` | reviewdog, one diagnostic per line |
| `codeclimate` | GitLab code quality and Code Climate consumers |
| `junit` | Test dashboards |
| `checkstyle` | Tools that read Checkstyle XML |
| `markdown` | A pull request comment or a job summary |
| `html` | A report to open in a browser |

With no `--format`, a terminal gets `pretty` and any other output gets `text`. A code plugin's `reporter` hook can render the report as any other text. [Choose an output format](output-formats.md) explains each format, and the [lint report contract](../contract/lint-report.md) defines the fields.
