# Binary container inputs

Status: approved, 2026-11-16. Decision 27 of the [architecture record](0001-slopvac-3-architecture.md) records the choice. Beads epic `slopvac-8l4.20` tracks the work.

Slopvac 3.0 lints text inside Office and OpenDocument archives and inside PNG images that embed a diagram source. The design here is not a contract. The files under `docs/contract/` own the wire formats, the position rules and the threat model. Where this document and a contract file differ, the contract file wins, and the owner of the contract bead fixes this document.

## Scope

Supported formats:

| Family | Variants | Text that is linted |
|---|---|---|
| OOXML Word | `.docx`, `.docm`, `.dotx` | Body, comments, footnotes, endnotes, headers and footers, text boxes |
| OOXML PowerPoint | `.pptx`, `.pptm` | Slides, speaker notes, comments, and the non-placeholder shapes of masters and layouts |
| OOXML Excel | `.xlsx`, `.xlsm` | Text cells, comments, headers and footers, data validation prompts and errors, drawing shapes and text boxes, chart and axis titles, with a chart part that holds other text reported as unsupported (see "xlsx and ods") |
| OpenDocument | `.odt`, `.odp`, `.ods` and their templates | Body, lists, tables, text boxes, annotations, footnotes and endnotes, and the master-page headers and footers of `.odt`. Slides, speaker notes and slide header and footer text of `.odp`. For `.ods`, see "xlsx and ods" |
| PNG with a diagram source | `.drawio.png`, `.excalidraw.png`, and PNG files named by an explicit include | draw.io, Excalidraw and PlantUML sources |

Macro and template variants (`docm`, `xlsm`, `pptm`, `dotx` and similar) are included and read-only. Slopvac skips macros and leaves these files unchanged.

Out of scope for 3.0:

- EPUB and PDF. The docs list both as unsupported.
- Mermaid, tldraw and Inkscape images. They embed no source in a PNG.
- Encrypted files. They produce an incomplete notice and exit 2.
- Nested archives and embedded objects.
- Binary input on stdin. The CLI reads stdin as text and rejects bytes that are not UTF-8 with `input-not-utf8`.

## Engine entry point

The engine gains a second entry point beside the text input:

- `BinaryInput { path, bytes, format }`, marked `#[non_exhaustive]`.
- `Engine::lint_binary(BinaryInput)`.
- `Engine::with_binary_extractors(...)`, which registers extractors the same way `with_diagram_checker` registers diagram checkers.
- `EngineError::Unsupported` for a format with no registered extractor.

`Input.source` stays `&str`. The engine lints each extracted segment as text through the normal pipeline, so rules, contexts, suppression and fixes keep one code path.

Detection reads the signature first: the PNG magic, or `PK\x03\x04` for a ZIP. A ZIP that holds `[Content_Types].xml` is OOXML. A ZIP whose first entry is a stored `mimetype` is ODF. The extension then picks the variant. If the signature and the extension disagree, the run is incomplete and exits 2.

## Extraction contract

One extraction contract serves two adapters. A native adapter calls first-party extractors in process. A wire adapter calls third-party extractors through the plugin host. Both adapters use one transport-independent validator.

A new plugin hook kind, `binary-extractor/extract`, carries the request. Section 9 of the plugin protocol allows additive hook kinds. The bytes travel inline as Base64 instead of as a path. Inline bytes need no shared filesystem, leave no time-of-check gap, and let the host cache by content hash.

Each extractor returns a list of segments:

```text
Segment { part, locator, span, text, context, role }
```

- `part` names the container entry, for example `word/document.xml`.
- `locator` names the unit inside the part. Examples: `word/document.xml#w:p[@w14:paraId=...]`, `ppt/slides/slide3.xml#p:sp[@id=5]/a:p[2]`, `xl/worksheets/sheet1.xml#B4`, `content.xml#text:p[8]`, and `drawio/<page>/<role>[<id>]` for diagrams. When a diagram name repeats in one file, each later occurrence adds the first free `[n]` occurrence suffix from `[2]` on, such as `drawio/Page-1/node[7][2]`, so each locator stays unique. The extractor reserves every original name first, so a generated `[n]` never takes the name of a later label.
- `span` is the physical byte range of the segment in the container. It is provenance only.
- `text` is UTF-8 prose. The extractor emits it already decoded.
- `context` and `role` carry the same tags as text extractors.

The validator enforces, for both adapters:

- eligibility of the format and the segment fields;
- segment identity and order. Identities are unique and stable, and the order is document order;
- these distinct outcomes: valid-empty, no-source, unsupported, malformed and over-budget. A malformed payload in a named format is incomplete and exits 2. It is never a clean empty result;
- stable error codes;
- the limits in the "Limits" section.

Conformance tests also run the first-party extractors through the wire adapter, so a third party can test against the same cases.

The common `Span` in the plugin protocol schema is closed. The hook defines its own open local span type. Fields must not hide under `x-` keys.

### Transport limits

The inline Base64 encoding sets a hard ceiling. A 12 MiB file encodes to exactly 16 MiB, which equals the default `maxMessageBytes` before any JSON. So admissibility is computed on the full serialized request against the negotiated limit, not on the file size. Replies are bounded the same way, because extracted text plus JSON escaping can exceed a frame. 3.0 has no chunking. A file that does not fit in one message is incomplete for plugin extractors. The 30 second hook timeout applies, and the reply counts against the run budget.

## Segment-local positions

Matching, contexts, exclusions and fingerprints use segment-local coordinates. Each segment is a small text document with its own line 1, column 1. The container byte range stays on the segment as provenance and is never used for matching.

The position rule replaces an earlier rule that put every finding on line 1, with the column set to the container byte offset plus one and the span set to the whole entry. That rule made fingerprints depend on archive layout and made columns meaningless.

Consequences:

- Renderers print the locator plus a local `line:col`. `locate.rs` (`SourceIndex`) and the SARIF UTF-16 conversion change.
- SARIF results add `logicalLocations` that carry the locator.
- Code Climate fingerprints (`codeclimate.rs`) hash the locator and local range, not a container offset.
- Skip and exclusion logic (`skip.rs`) works in segment coordinates.
- `docs/contract/positions.md` gets a "Binary hosts" section and test vectors. The position contract owner writes them.

## Finding.origin

A finding from a binary host carries an optional `origin` structure:

```text
origin { locator, label, segment_id, local_range }
```

- `locator` is the segment locator above.
- `label` is a short human name, such as `Sheet1!B4` or `slide 3, notes`.
- `segment_id` is the stable segment identity from the validator.
- `local_range` is the range inside the segment text.

Origin strings come from file content, so they are untrusted. The contract defines escaping, uniqueness, a maximum length and stability across runs. Every renderer sanitises control characters before printing them. The lint report schema (`lint-report.schema.json`), SARIF and the fingerprints change together.

Text findings have no `origin`. Consumers must treat it as optional.

## Fix policy

`--fix` leaves binary hosts unchanged. A finding in a binary host reports its replacement text, but the fixer skips the file with `SkipReason::BinaryHost`. Rewriting a container would risk losing formatting, revision history, macros and signatures. A later release can add per-format writers.

## Format rules

### Tracked changes

Extraction follows the accepted view of a document:

- Exclude `w:del`, `w:delText`, `w:moveFrom` and `instrText`.
- Include `w:ins`, `w:moveTo` and field results.
- Handle deleted paragraph marks and deleted table rows.
- Exclude the ODF change history: `text:tracked-changes` in text documents and `table:tracked-changes` in spreadsheets, which holds earlier cell values.

A moved sentence must appear once in the output.

### xlsx and ods

xlsx and ods use a cell-occurrence model. Each text cell becomes one segment, addressed by sheet and cell reference. The xlsx locator names the sheet part and the cell, such as `xl/worksheets/sheet1.xml#B4`. For xlsx, comments, headers and footers are separate segments. For ods, the reader reads text cells, cell annotations and master-page headers and footers. Each cell annotation and each header or footer paragraph is a separate segment.

The user decided these cases on 2026-11-16. Hidden sheets are not read, because a reader does not see them. The xlsx reader reports each sheet in the `hidden` or `veryHidden` state as an unsupported part, so its text never disappears without a notice. Formulas and their cached results are not linted: the reader skips a cell with a formula, whatever its type.

The design also fixes these cases for xlsx:

- `sharedStrings.xml` is never linted as standalone prose. A shared string is linted once per cell that references it.
- The number of occurrences is budgeted before allocation, because one shared string can fan out to millions of cells.
- A sheet with threaded comments gives each threaded comment and reply once. Excel also writes a legacy copy of each one: its author is `tc={id}`, with the id of the thread, and its text starts with `[Threaded comment]`. The reader skips a legacy comment only when it can prove the copy against a threaded comment on the same sheet that has text. Either the author names the id of that thread, or the text starts with the marker and the comment sits on the thread's cell. The reader reads every other legacy note, including one on a cell that has a threaded comment.
- A VML drawing counts as read when it holds only the markup Excel writes for comment notes, and each note has an empty text box. The note text comes from the comments part. Any other element or attribute, such as a text path or an alternate text, can hold text that no reader reads. The reader reports any such VML drawing as unsupported.
- The reader reports a defined name as unsupported when its `comment` or another text attribute holds text. The entry has the locator `definedName[<n>]`.
- The reader decodes text in the `_xHHHH_` escape form, so `_x000D_` becomes a carriage return. An escape that holds a character reference, such as `_x&#48;00D_`, decodes the same way.
- Header and footer text drops its format codes. For example, `&P` stands for the page number and `&"Arial,Bold"` sets the font. `&&` stands for a literal `&`. The left, center and right sections of one header or footer become one segment, with a line break between sections.
- A data validation gives each of its `promptTitle`, `prompt`, `errorTitle` and `error` attributes that holds text as one body segment, in that order, after the sheet's comments. The reader decodes the `_xHHHH_` escapes, as in cell text. The locator names the sheet part and the validation's cell ranges, such as `xl/worksheets/sheet1.xml#dataValidation[sqref=B2:B9]@prompt`. The locator names the validation by its position instead, such as `dataValidation[2]`, in four cases:
  - the validation has no `sqref`, or an empty one
  - an earlier validation of the sheet that gave a segment used the same ranges
  - the ranges hold a character other than a capital letter, a digit, a colon or a space
  - the range list is longer than 256 bytes

  A validation that holds no text gives no segment and claims no ranges, so a later validation with the same ranges still gets the `sqref` locator.
- The reader follows the drawing that a sheet names with its `drawing` element, and the charts that the drawing's graphic frames name, when the target is a part of the package. These segments come after the sheet's data validations. The reader reads a drawing or chart that two sheets or frames share once. Each paragraph of a shape or text box is one body segment, under every anchor and inside groups, such as `xl/drawings/drawing1.xml#xdr:sp[@id=3]/a:p[1]`. A chart title is a heading segment, such as `xl/charts/chart1.xml#c:title/a:p[1]`, and an axis title is a body segment, such as `xl/charts/chart1.xml#c:valAx[1]/c:title/a:p[1]`.
- A chart title or axis title given only as a cell reference is formula-backed, so the reader skips it, as it skips a formula cell.
- The reader reads no other chart text, such as data labels and literal series names. A chart part counts as read when its only other text is the cached cell references of its titles and of the data of its series. Text anywhere else, including a `c:extLst`, leaves the chart part reported as unsupported.
- A shape whose text links to a cell holds a cached copy of that cell, which can sit on a hidden sheet. The reader does not read that text, and reports the drawing as unsupported when the copy holds text.
- A drawing counts as read only when it holds nothing but the text the reader reads. The reader still gives that text, and reports the drawing as unsupported when it holds any of these:
  - alternate text on a picture or shape, or a tooltip
  - a `SmartArt` frame, or a chart with an external target
  - the cached text of a shape linked to a cell

The design fixes these cases for ods:

- A text cell has the value type `string` and no formula. Its paragraphs become one segment, with a line break between paragraphs. The reader skips a covered cell, because a merge hides it. The value type and formula rules apply only to the cell's own paragraphs: the reader reads a shape anchored in any cell.
- The ods locator names the sheet by its position among all sheets, hidden ones included, and the cell by its A1 reference, such as `content.xml#table[2]/B4`. A cell annotation adds `/office:annotation`, and each later annotation of the same cell adds its position, such as `/office:annotation[2]`. The locator holds no sheet name.
- A repeated cell or row is one occurrence per cell it covers, each with its own reference. The reader budgets each occurrence before it copies the text, so a large repeat count stops at the budget. A run of empty cells costs the same work for any repeat count.
- A sheet whose table style sets `table:display="false"` is hidden, and the reader does not read it. When it skips one or more sheets, the result has one unsupported entry for `content.xml`. An object embedded inline in a part, such as a formula or a document inside `draw:object`, also gives that part one unsupported entry, in each ODF format.
- A text cell or annotation past column `XFD` or row 1,048,576 makes the file malformed. A run of empty cells past that point names no cell, so the reader accepts it.

### PNG

PNG extraction reads the chunks that known tools write:

- draw.io: a `tEXt` chunk with keyword `mxfile`, whose value is URL-encoded XML. Inner pages are plain `mxGraphModel` or Base64 of raw-deflated, URL-encoded XML.
- Excalidraw: a `tEXt` chunk with keyword `application/vnd.excalidraw+json`. The value is JSON with an `encoded` Latin-1 string, zlib-deflated when `compressed` is true.
- PlantUML: an `iTXt` chunk with keyword `plantuml`. Before about October 2018 PlantUML used `zTXt`, so both are read. Samples from PlantUML 1.2026.10 (`iTXt`) and 1.2018.8 (`zTXt`) show raw source, not PlantUML-encoded text. A trailer that names the version follows the source.

The walker checks CRCs and returns a fallible result with the five outcomes of the validator.

The draw.io reader (`crates/slopvac-diagrams/src/drawio.rs`) parses XML with the DTD off. Before the parse, it blanks the first DOCTYPE in the prolog when that DOCTYPE is well formed and has no internal subset. It reports any other DOCTYPE as malformed XML. A compressed page that is not valid Base64, raw deflate or URL encoding is malformed. When the compressed pages of one file inflate past the 32 MiB `inflated-bytes` cap, the budget is spent, which is a separate outcome from malformed input. In both cases the document is incomplete.

## Routing

### CLI

Discovery matches `.docx` and the other container extensions by name. For PNG, discovery lints `.drawio.png`, `.excalidraw.png` and files an explicit include names. A bare `*.png` is not discovered, because sniffing every image would open files that rarely hold a source. Binary stdin is rejected.

### LSP

The LSP works on `&str` documents. A recognised binary URI gets one stable document-level diagnostic that says the file is unsupported in the editor, with no findings and no code actions. It is not a log line. The existing incomplete-document path in the analysis code already publishes diagnostics of that kind. The LSP diagnostic can land independently of the rest.

## Limits

First-party extractors enforce these limits. A breach makes the run incomplete and exits 2.

- Input file: 256 MiB.
- ZIP:
  - at most 10,000 entries, checked before the archive opens;
  - at most 64 MiB per entry, enforced by reading `limit + 1` bytes;
  - at most 256 MiB read in total;
  - a compression ratio of at most 100:1 once an entry passes a 100 KiB grace size;
  - no nested archives;
  - only known text parts and relationships are read;
  - entries with `..`, absolute paths, duplicate names or encryption are rejected.
- XML: a reader skips one DOCTYPE when it is well-formed, has no internal subset, and comes after any XML declaration and before the root element. It refuses every other DOCTYPE and never fetches an external DTD. A part has at most about 1M nodes and depth 256, with caps on attributes per element and namespaces. The reader checks them all before it builds the DOM.
- PNG: signature and CRC checked, at most 10,000 chunks, at most 16 MiB per text chunk, at most 32 MiB inflated in total, and chunks after `IEND` ignored.
- Extracted text: at most 32 MiB. Plugin requests and replies must fit the negotiated `maxMessageBytes`.

Bounds apply before expensive work. The extractor reads the ZIP end-of-central-directory record itself and bounds the central-directory size and entry count before `ZipArchive::new`, which allocates headers when it opens. The Office reader bounds the bytes of an XML part before it parses it. It checks the depth, attribute, namespace and node limits as it builds its tree, and it sizes no storage from raw counts of markup characters. A per-document and an aggregate memory budget cover concurrent runs.

First-party timeouts are cooperative. An extractor checks its deadline between parts, so one part can overrun the deadline by the time the extractor needs to read it.

## Libraries

The Office reader is in place:

- It builds its own bounded tree from a streaming XML tokenizer. It skips one well-formed DOCTYPE in the prolog that has no internal subset, and it refuses every other DOCTYPE.
- It inflates entries itself under the caps.
- It uses the ZIP library only for metadata and header-consistency checks, after its own preflight.

The Office extractors read text from that tree. PNG images use a chunk walker written in the repository. The crate research found:

- The writer-centric DOCX crates (`docx-rs`, `docx-rust`, `ooxmlsdk`, `undoc`) give no byte spans and are immature or heavy.
- `calamine` reads spreadsheets but gives no byte spans.

The `slopvac-office` crate holds the Office and ODF extractors. It needs a `Cargo.lock` entry in `extra-files` in `release-please-config.json`; `task sync-release-please` writes it.

## Threat rows

Each row needs a proving fixture. The threat model owner adds them to `docs/contract/threat-model.md`.

| Threat | Control |
|---|---|
| A plugin sees the whole container, including images, revision history and embedded objects | Document it. Plugins are not sandboxed in 3.0, so the install directory is only a working directory. Binary extractors need the same trust as code plugins |
| External relationships fetch remote content, or embedded content runs | Slopvac skips external relationships and embedded content |
| Parser disagreement over a ZIP | Reject duplicate names, entries that overlap and a local/central header mismatch. Call `validate_header_consistency` |
| Locator or metadata injection through names, sheet names or labels | Sanitise every origin string before it reaches a renderer |
| Decompression bombs and ratio abuse | The ZIP and PNG limits above |
| Parser memory blow-up through attributes, namespaces or depth | Bound them before building the DOM |
| Aggregate and semantic expansion through shared-string references, segment counts or finding counts | Budget the counts before allocation |
| DTD and entity expansion | Skip one well-formed prolog DOCTYPE without an internal subset. Refuse others, also in `drawio.rs`. Never fetch an external DTD |
| A malformed payload hidden as a clean empty result | The five-outcome validator. Malformed exits 2 |

## Approved tradeoffs

The user approved all five recommendations on 2026-11-16:

1. First-party extractors run in process through the native adapter, with conformance tests through the wire adapter. The alternative was bundled subprocess plugins, which cost a spawn and Base64 encoding per file. In process, an extractor gives up crash and memory isolation: an abort or panic in it affects the host process. Its deadline is cooperative and checked between parts, while the host cancels and kills a subprocess plugin.
2. PNG discovery uses `.drawio.png`, `.excalidraw.png` and explicit includes. The alternative was to sniff every PNG.
3. Binary input on stdin is rejected in 3.0.
4. Macro and template variants are included and read-only.
5. xlsx stays in 3.0 with the narrow cell model. The alternative was to drop it.

## Order of work

Each step needs the steps before it:

1. Contract semantics, positions, `Finding.origin` and threat sign-off.
2. Shared types and the validator.
3. The engine adapter and the wire adapter.
4. First-party formats.
5. Renderers, fingerprints and CLI routing.
6. End-to-end conformance.

The LSP diagnostic lands independently. Beads `slopvac-8l4.10.10`, `.10.12` and `.10.13` are superseded only after their acceptance coverage moves to the new beads.
