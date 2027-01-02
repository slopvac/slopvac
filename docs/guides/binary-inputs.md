---
section: guides
order: 60
label: Lint binary inputs
---

# Linting Word, PowerPoint, Excel, OpenDocument and diagram files

`slopvac lint` reads the prose inside Office Open XML files, OpenDocument files and diagram PNG images. It extracts the text, lints it with the same rules as a Markdown file, and reports each finding with the place in the file that holds it. Name the file itself on the command line, without converting it, or name a directory that holds it, as these two commands show.

```sh
slopvac lint report.docx
slopvac lint docs/
```

## Formats slopvac reads

Slopvac decides how to read a file from its name, and then checks that the contents agree. The file name suffix picks the format. A suffix matches without regard to case, and the longest suffix wins, so `.drawio.png` wins over `.png`. The bytes of the file must agree with its name, or slopvac does not read it.

An Office Open XML suffix has its own format id, and the package must name the main content type of that id in `[Content_Types].xml`. A `.docx` file must hold a Word document main part, not a macro-enabled or template one. A `.dotx` file must hold the template one.

An OpenDocument package stores a `mimetype`, and it must be of the same family as the suffix. A template suffix has no format id of its own: `.ott` and `.odt` both read as `odt`, and either text `mimetype` fits either suffix. The presentation and spreadsheet pairs work the same way.

A file that does not match its suffix is not linted. Slopvac reports `binary-format-mismatch`, and the run exits 2. Two cases get another code:

- A ZIP package whose `mimetype` entry is stored uncompressed and holds `application/epub+zip` is an EPUB under any suffix in the table. Slopvac reports `input-unsupported`, not a mismatch. A deflated `mimetype` entry is no EPUB marker, so a renamed EPUB with one gets `binary-format-mismatch`.
- An OLE compound file under an Office Open XML suffix is treated as encrypted, from its signature alone. Slopvac does not check whether the file has a password. It reports `binary-encrypted` and exits 2. The same bytes under an OpenDocument suffix are a mismatch.

The table lists every binary suffix that slopvac reads, grouped by the reader that handles it:

| Reader family | Suffixes | Reader |
| --- | --- | --- |
| Word | `.docx`, `.docm`, `.dotx`, `.dotm` | `docx` |
| PowerPoint | `.pptx`, `.pptm`, `.ppsx`, `.ppsm`, `.potx`, `.potm` | `pptx` |
| Excel | `.xlsx`, `.xlsm`, `.xltx`, `.xltm` | `xlsx` |
| OpenDocument text | `.odt`, `.ott` | `odt` |
| OpenDocument presentation | `.odp`, `.otp` | `odp` |
| OpenDocument spreadsheet | `.ods`, `.ots` | `ods` |
| draw.io image | `.drawio.png` | `drawio-png` |
| Excalidraw image | `.excalidraw.png` | `excalidraw-png` |
| Any PNG you name | `.png` | Decided by the diagram source inside the file |

The macro-enabled variants (`m` as the last letter) and the template variants are read by the same reader as their plain forms. In Office Open XML, each variant keeps its own content type marker. In OpenDocument, a template and its plain form are one format. Slopvac reports findings in all of these files, but it never writes to any of them, and it does not read macro code.

## Parts that are linted

A document holds more than its body text, so slopvac also reads some of the other parts that hold prose, such as comments, notes and headers. It reads only the parts that the lists below name for each format, and it skips others, such as a hidden sheet, with an `extract-unsupported` notice. So a clean report covers the listed parts, not the whole file. Each paragraph with text is one unit of text, and a finding says which unit holds it. A text cell of an OpenDocument spreadsheet is one unit even when it holds more than one paragraph, because slopvac joins the paragraphs with line breaks.

### Word (`.docx`, `.docm`, `.dotx`, `.dotm`)

In a Word document, slopvac reads these parts:

- The body
- Footnotes and endnotes
- Comments
- Headers and footers
- Text boxes, which follow the paragraph they are anchored in
- Tracked changes in the accepted view: inserted text is read, and deleted text is not

### PowerPoint (`.pptx` and its variants)

In a presentation, slopvac reads these parts:

- Slides, in the order of the slide list of the presentation. A hidden slide is read.
- Speaker notes
- Comments, legacy and modern, with each reply after its comment
- Slide masters, slide layouts, notes masters and handout masters. Shapes that are not placeholders are read. Placeholders hold prompt text such as "Click to edit Master title style", so they are left out.
- Text in grouped shapes and in table cells

### Excel (`.xlsx` and its variants)

In a workbook, slopvac reads these parts:

- Text cells, named by sheet part and cell reference. A cell with a formula is skipped, and so are numbers, booleans, errors and dates.
- Comments, threaded comments with their replies and legacy notes
- Data validation prompts and error messages
- Headers and footers of each sheet
- The text of shapes and text boxes in a sheet's drawing, one segment per paragraph
- The rich-text title of a chart in that drawing, and the rich-text title of each of its axes. A title that refers to a cell is not read. The rest of a chart, such as data labels and literal series names, is not read. A chart that holds only titles and cell references gets no notice, but only when each reference has a formula (`c:f`) with text in it. A reference with an empty or whitespace formula, or with no `c:f` at all, leaves the chart reported. A chart with other text, such as a data label or an extension, still gets an `extract-unsupported` notice.

A drawing that holds text the reader does not take also gets an `extract-unsupported` notice. The notice covers alternate text, a tooltip, a shape whose text links to a cell, a chart that sits in another file, and a graphic frame that is not a chart, such as SmartArt.

A hidden sheet is not read, and its part gets an `extract-unsupported` notice. So does a chart sheet, a dialog sheet or a macro sheet.

### OpenDocument (`.odt`, `.odp`, `.ods` and their templates)

In an OpenDocument file, slopvac reads these parts:

- The body: paragraphs, headings, lists, tables and text boxes
- Annotations (comments) and notes
- Text documents and spreadsheets: the headers and footers of the master pages
- Presentations: speaker notes and the header and footer declarations
- Tracked changes in the accepted view

A hidden sheet of a spreadsheet is not read. One `extract-unsupported` notice on `content.xml` says that a sheet or an embedded object was skipped.

### PNG diagrams

A diagram editor can embed its source text in a PNG image. Slopvac reads that source, not the pixels, so it finds the labels without any text recognition. The table names the editors it supports:

| Editor | Where the source is | What is read |
| --- | --- | --- |
| draw.io | The `mxfile` text chunk | Labels of nodes and edges |
| Excalidraw | The `application/vnd.excalidraw+json` text chunk | Text elements |
| PlantUML | The `plantuml` text chunk | Sequence, class, state, activity and component diagrams |

Export the PNG with the source embedded. A PNG that holds no source has nothing for slopvac to lint.

Slopvac lints the extracted label text as prose, in the same way as a Markdown file. It does not check the embedded source as a diagram. A `diagram` entry in the config does not change how the source is read, and the report has no `diagram-unchecked` entry for the source. A fence inside a label is checked under the normal Markdown rules.

## Skipped content

Some parts of a file hold content that no extractor reads, such as an embedded object or a chart sheet. Slopvac skips each one and reports an `extract-unsupported` notice at `info` level that names the part, so you know what the lint did not cover. The notice does not change the exit code.

Parts that hold no prose are skipped without a notice, because there is nothing in them to report:

- Office Open XML: images, relationship files, document properties, themes, fonts, digital signatures, the macro project, and the style, settings and author-list parts of each family.
- OpenDocument: the `mimetype` file, the manifest, `meta.xml`, `settings.xml`, the RDF manifest, `Thumbnails/`, `Pictures/`, `Configurations2/` and signature files.

## How slopvac finds files

When you name a directory, slopvac walks it and picks the files it can read. A file you name directly follows slightly different rules. These rules decide which files get linted:

- A directory walk selects files by the suffixes in the [format table](#formats-slopvac-reads), except the bare `.png`. A walk does not pick a `.png` that has no `.drawio` or `.excalidraw` part in its name, because only its bytes say whether it holds a source. To lint a PlantUML PNG, name it on the command line.
- A bare `.png` is read only when a command-line argument selects it. A file path selects it, and so does a glob such as `images/*.png`, which selects every match without a path for each file. When a selected `.png` holds no source, slopvac prints the `info` notice `binary-no-source` and exits 0.
- A `.drawio.png` or `.excalidraw.png` promises a source. When it has none, slopvac reports `binary-no-source` as a warning on the document, and the run exits 2.
- Standard input is read as text only. Bytes that are not valid UTF-8 are refused with `input-not-utf8`, and the run exits 2, so a binary file piped to `slopvac lint --stdin` is refused. Standard input is never read as a binary format: input that is valid UTF-8 goes to the text pipeline, whatever the file it came from. Standard input holds at most 64 MiB; a larger input stops the run with `document-too-large` and exit 2, before any report. The binary budgets below do not apply to it.

## What is not supported

Some files look like documents that slopvac reads but are not. The list explains what happens to each kind:

- **EPUB and PDF.** A walk skips them. When you name one on the command line, slopvac reports `input-unsupported` and exits 2. An EPUB is recognized by a stored (uncompressed) `mimetype` entry under any suffix in the [format table](#formats-slopvac-reads), so an EPUB named `book.docx` gets the same code.
- **Encrypted files.** A password-protected Office file is an OLE compound file, and an encrypted OpenDocument file declares its encryption in its manifest. Slopvac reports `binary-encrypted` for both and exits 2.
- **Corrupt files.** A package that is not well-formed is reported as `extract-malformed` or `binary-format-mismatch`, and the run exits 2.
- **Other diagram formats.** Mermaid, tldraw and Inkscape images are not read from PNG files.
- **Variants of a format that the reader does not handle.** Strict Open XML is one of them.
- **Files over a budget.** A file is capped in input size (256 MiB), zip entries (10,000), bytes per entry (64 MiB) and in total (256 MiB). The compression ratio is capped at 100 after the first 100 KiB of an entry. XML parts have size and nesting limits, extracted text is capped at 32 MiB for each document, and reading stops after 30 seconds. Slopvac reports `extract-budget` with the budget name and limit, and the run exits 2. [Notice data](../contract/lint-report.md#notice-data) lists every budget.

## Where a finding points

A finding in a binary file cannot point at a line of the file, so it points at a part of the file and a place in that part. In the JSON report, such a finding has an `origin` object with four required fields and the optional `kind`:

- `locator` names the part of the file and the place in it, for example `word/comments.xml#w:p[1]`, `xl/worksheets/sheet1.xml#B4` or `content.xml#text:p[2]`. Compare it byte for byte and do not parse it.
- `label` is the display name of the unit.
- `range` is the match, as byte offsets into the extracted text.
- `segment` names the unit of text.
- `kind`, when present, says what the locator names.

The `line` and `column` of a finding count in the extracted text of that unit, not in the file. SARIF output gives the file as the physical location and the locator as a logical location, with no region. The local line and column go in the `slopvac/local` property of the location. A finding that has an origin carries no automatic fix, because slopvac does not rewrite binary files.

## Plugins

When slopvac has no reader for a format you need, or you want another reader, a plugin can extract the text. The built-in readers are claimants too, named `core:office` and `core:diagrams`, so a `[formats]` entry such as `docx = "core:office"` picks the built-in reader when a plugin also claims the format. The plugin protocol specifies binary extractors (`docs/contract/plugin-protocol.md`, section 5.5). A plugin can supply a `binary-extractor` hook for a format in the closed set of format ids (`docs/contract/plugin-protocol.md` section 5.5.1), and the host refuses a plugin that declares any other format id.

The CLI routes a binary file to a plugin only when the config says so. Map the format to the hook in `[formats]`, with a value of the form `<plugin>:<hook>` (`docs/contract/config.md`, section 1.3.3):

<!-- embed: file/binary-inputs-config -->

This config maps the `docx` format to a plugin hook. A trusted binary-extractor plugin receives the whole container, including images, revision history and embedded objects, and it can keep that content or send it elsewhere. Version 3.0 has no sandbox, so map a format to an extractor only for documents you would hand to that plugin's author. Try a new extractor on a synthetic document with no private content first. The threat model records this risk as R15 in [threat-model.md](../contract/threat-model.md).

The mapping follows these rules:

- A mapped format goes only to the mapped hook. A format without a key follows section 5.5.1: when two or more enabled hooks claim it, the run reports `binary-format-ambiguous`.
- After the plugins load, the run checks each value. A value that names no `binary-extractor` hook of a listed plugin, or a hook that does not list the format, stops the run with `config-format-unclaimed` and exit 2. The message names the key and every hook that claims the format.
- The content hash of a mapped code plugin must be trusted before the hook starts. Trust it with `slopvac plugins trust <id>`, where `<id>` names the plugin, or in CI authorize the hash through `SLOPVAC_TRUST` (`docs/contract/plugin-protocol.md` section 1). The hook starts only when the run lints a file of the mapped format. A mapped file whose plugin is untrusted is unchecked with `plugin-untrusted`, and the run exits 2.
