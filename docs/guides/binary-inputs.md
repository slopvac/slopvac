# Linting Word, PowerPoint, Excel, OpenDocument and diagram files

`slopvac lint` reads the prose inside Office Open XML files, OpenDocument files and diagram PNG images. It extracts the text, lints it with the same rules as a Markdown file, and reports each finding with the place in the file that holds it. You do not convert the file first.

```sh
slopvac lint report.docx
slopvac lint docs/
```

## Formats slopvac reads

The file name suffix picks the format. A suffix matches without regard to case, and the longest suffix wins, so `.drawio.png` wins over `.png`. The bytes must agree with the name. Each suffix has its own format id, and the package must carry the marker of that id: an Office Open XML package names its main content type, and an OpenDocument package stores its `mimetype`. A `.docx` file must hold a Word document main part, not a macro-enabled or template one, and a `.dotx` file must hold the template one. A file that does not match is not linted. slopvac reports `binary-format-mismatch`, and the run exits 2. Two cases get another code:

- A ZIP package whose `mimetype` is `application/epub+zip` is an EPUB under any suffix in the table. slopvac reports `input-unsupported`, not a mismatch.
- An OLE compound file under an Office Open XML suffix is a password-protected file. slopvac reports `binary-encrypted`. The same bytes under an OpenDocument suffix are a mismatch.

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

The macro-enabled variants (`m` as the last letter) and the template variants are read by the same reader as their plain forms, and each keeps its own marker. They are read-only, because slopvac reports findings in them and never rewrites them. slopvac does not read macro code.

## Parts that are linted

Each paragraph with text is one unit of text, and a finding says which unit holds it. A text cell of an OpenDocument spreadsheet is one unit even when it holds several paragraphs: slopvac joins them with line breaks.

### Word (`.docx`, `.docm`, `.dotx`, `.dotm`)

- The body
- Footnotes and endnotes
- Comments
- Headers and footers
- Text boxes, which follow the paragraph they are anchored in
- Tracked changes in the accepted view: inserted text is read, and deleted text is not

### PowerPoint (`.pptx` and its variants)

- Slides, in the order of the slide list of the presentation. A hidden slide is read.
- Speaker notes
- Comments, legacy and modern, with each reply after its comment
- Slide masters, slide layouts, notes masters and handout masters. Shapes that are not placeholders are read. Placeholders hold prompt text such as "Click to edit Master title style", so they are left out.
- Text in grouped shapes and in table cells

### Excel (`.xlsx` and its variants)

- Text cells, named by sheet part and cell reference. A cell with a formula is skipped, and so are numbers, booleans, errors and dates.
- Comments, threaded comments with their replies and legacy notes
- Headers and footers of each sheet

<!-- xlsx charts and drawings: added after the drawings extractor lands -->

A hidden sheet is not read, and its part gets an `extract-unsupported` notice. So does a chart sheet, a dialog sheet or a macro sheet.

### OpenDocument (`.odt`, `.odp`, `.ods` and their templates)

- The body: paragraphs, headings, lists, tables and text boxes
- Annotations (comments) and notes
- Text documents and spreadsheets: the headers and footers of the master pages
- Presentations: speaker notes and the header and footer declarations
- Tracked changes in the accepted view

A hidden sheet of a spreadsheet is not read. One `extract-unsupported` notice on `content.xml` says that a sheet or an embedded object was skipped.

### PNG diagrams

A diagram editor can embed its source text in a PNG image. slopvac reads that source, not the pixels.

| Editor | Where the source is | What is read |
| --- | --- | --- |
| draw.io | The `mxfile` text chunk | Labels of nodes and edges |
| Excalidraw | The `application/vnd.excalidraw+json` text chunk | Text elements |
| PlantUML | The `plantuml` text chunk | Sequence, class, state, activity and component diagrams |

Export the PNG with the source embedded. A PNG that holds no source has nothing to lint.

## Skipped content

Some parts of a file hold content that no extractor reads, such as a chart or an embedded object. slopvac skips each one and reports an `extract-unsupported` notice at `info` level that names the part. The notice does not change the exit code.

Parts that hold no prose are skipped without a notice:

- Office Open XML: images, relationship files, document properties, themes, fonts, digital signatures, the macro project, and the style, settings and author-list parts of each family.
- OpenDocument: the `mimetype` file, the manifest, `meta.xml`, `settings.xml`, the RDF manifest, `Thumbnails/`, `Pictures/`, `Configurations2/` and signature files.

## How slopvac finds files

- A directory walk selects files by the suffixes in the table above, except the bare `.png`. A walk does not pick a `.png` that has no `.drawio` or `.excalidraw` part in its name, because only its bytes say whether it holds a source. To lint a PlantUML PNG, name it on the command line.
- A bare `.png` is read only when you name it on the command line. When you name a `.png` with no source, slopvac prints the `info` notice `binary-no-source` and exits 0.
- A `.drawio.png` or `.excalidraw.png` promises a source. When it has none, slopvac reports `binary-no-source` as a warning on the document, and the run exits 2.
- Standard input is always text. A binary file piped to `slopvac lint --stdin` is refused as not UTF-8.

## What is not supported

- **EPUB and PDF.** A walk skips them. Name one on the command line and slopvac reports `input-unsupported` and exits 2. An EPUB is recognized by its `mimetype` under any suffix in the table above, so an EPUB named `book.docx` gets the same code.
- **Encrypted files.** A password-protected Office file is an OLE compound file, and an encrypted OpenDocument file declares its encryption in its manifest. slopvac reports `binary-encrypted` and exits 2.
- **Corrupt files.** A package that is not well-formed is reported as `extract-malformed` or `binary-format-mismatch`, and the run exits 2.
- **Other diagram formats.** Mermaid, tldraw and Inkscape images are not read from PNG files.
- **Variants of a format that the reader does not handle.** Strict Open XML is one.

## Where a finding points

A finding in a file has an `origin` object in the JSON report:

- `locator` is the part of the file and the place in it, for example `word/comments.xml#w:p[1]`, `xl/worksheets/sheet1.xml#B4` or `content.xml#text:p[2]`.
- `range` is the match, as byte offsets into the extracted text.
- `segment` names the unit of text.

The `line` and `column` of a finding count in the extracted text of that unit, not in the file. SARIF output gives the file as the physical location and the locator as a logical location, with no region. The local line and column go in the `slopvac/local` property of the location. A finding that has an origin carries no automatic fix, because slopvac does not rewrite binary files.

## Plugins

The plugin protocol specifies binary extractors, so a plugin can add a format. The CLI does not send binary inputs to plugin hooks yet. Today only the built-in readers above run. Routing binary files to plugins is follow-up work.
