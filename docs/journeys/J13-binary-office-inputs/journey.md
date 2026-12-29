---
id: J13
title: Lint Word, PowerPoint, Excel and OpenDocument files
version: 5
status: draft
last_reviewed: 2026-12-13
actors: [cli-user]
surfaces: [binary-inputs]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/guides/binary-inputs.md, docs/contract/plugin-protocol.md, docs/contract/positions.md, docs/contract/lint-report.md, docs/contract/config.md]
---

## Goal

A user lints office documents and PNG diagrams as [binary inputs](../../guides/binary-inputs.md) describes. Done means slopvac reads the documented parts of each format, reports each skipped part as an `extract-unsupported` notice and points each finding at its part. It refuses a file whose bytes disagree with its name, and checks each `[formats]` entry of the config before it lints.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$VENV` and `$SLOPVAC` from that recipe.
- P2: `JLIB` and `JFIX` hold the absolute paths of `docs/journeys/lib/sv.sh` and `docs/journeys/lib/jfixtures.py` in the checkout under test. `sv.sh` defines `sv_run LABEL OUT CMD...`, which prints `LABEL exit=N` and never stops the `set -e` session. `jfixtures.py` uses only the Python standard library. It checks its own parser with `selftest`, and `report` exits 2 on a value of the wrong type, which the block below tests with a line that is a string. It writes the fixtures with the commands `office`, `invalid` and `diagrams`. Its `report` command reads a `lint --json --out` file and prints one line per unchecked entry (`U code kind line`), notice (`N code kind`) and finding (`F rule line:column locator matched`), sorted by locator, line, column and rule. Each text part of a fixture holds one short sentence with a word that the `core:prose-inflation.slop-lexicon` rule flags (`robust`, `seamless`, `delve` or `cutting-edge`), so a finding names the part that holds it. `docs FILE` prints one line per document of a `lint --json --out` file (`D path pass|fail`, from `gate.passed`, sorted by path), one line per run-level notice (`M code`) and the document count from `summary.documents`. The fixtures come from this block:

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
C="$JROOT/work/c13"; rm -rf "$C"; mkdir -p "$C"
REP="$C/rep.txt"
rep() { PYTHONDONTWRITEBYTECODE=1 "$VENV/bin/python" "$JFIX" report "$1" > "$REP"; }
show() { rep "$1"; grep -E '^[NU] |slop-lexicon' "$REP" || test "$?" -eq 1; }
docs() { PYTHONDONTWRITEBYTECODE=1 "$VENV/bin/python" -c '
import json, sys
d = json.load(open(sys.argv[1]))
for x in sorted(d["documents"], key=lambda x: x["path"]):
    print("D", x["path"], "pass" if x["gate"]["passed"] else "fail")
for n in d["notices"]:
    print("M", n["code"])
print("documents", d["summary"]["documents"])
' "$1"; }
PYTHONDONTWRITEBYTECODE=1 "$VENV/bin/python" "$JFIX" selftest
printf '{"notices":[],"documents":[{"unchecked":[],"findings":[{"rule_id":"r","line":"3","column":1,"matched_text":"x"}]}]}' > "$JROOT/work/bad-report.json"
rc=0
PYTHONDONTWRITEBYTECODE=1 "$VENV/bin/python" "$JFIX" report "$JROOT/work/bad-report.json" > /dev/null 2>&1 || rc=$?
test "$rc" -eq 2
J="$JROOT/work/j13"; rm -rf "$J"; mkdir -p "$J/walk"; cd "$J"
PYTHONDONTWRITEBYTECODE=1 "$VENV/bin/python" "$JFIX" office "$J"
PYTHONDONTWRITEBYTECODE=1 "$VENV/bin/python" "$JFIX" invalid "$J/bad"
PYTHONDONTWRITEBYTECODE=1 "$VENV/bin/python" "$JFIX" diagrams "$J/png"
cp png/flow.drawio.png png/by-content.png png/seq.png png/plain.png walk/
cp report.docx Shout.DOCX; cp report.docx report.dotx; cp letter.odt letter.ott
```

- P3: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 -- Lint a Word document {#S1}

- **Do:** lint `report.docx`. Its body holds a sentence with `robust`, and a second paragraph with a kept sentence, an inserted sentence (`seamless`) and a deleted sentence (`delve`). It also has a footnote, a comment, a header and an embedded `word/embeddings/oleObject1.bin`.

```sh
. "$JLIB"
cd "$JROOT/work/j13"
sv_run "docx" "$C/r.out" "$SLOPVAC" lint --json --out "$C/r.json" report.docx
show "$C/r.json"
```

- **Expect:** `docx exit=1` prints, then these lines: `F core:prose-inflation.slop-lexicon 1:8 word/comments.xml#w:p[1] delve`, `F core:prose-inflation.slop-lexicon 1:15 word/document.xml#w:p[1] robust`, `F core:prose-inflation.slop-lexicon 1:24 word/document.xml#w:p[2] seamless`, `F core:prose-inflation.slop-lexicon 1:13 word/footnotes.xml#w:p[1] cutting-edge`, `F core:prose-inflation.slop-lexicon 1:15 word/header1.xml#w:p[1] seamless` and `N extract-unsupported word/embeddings/oleObject1.bin`. The inserted text counts in the accepted view, so the `seamless` finding sits at column 24, after the kept sentence and its space.
- **Expect (negative):** no finding names the deleted text: there is no `delve` line for `word/document.xml`. No `U` line prints.
- **Trace:** `docs/guides/binary-inputs.md` (Word: body, footnotes, comments, headers, tracked changes in the accepted view; Skipped content).

### S2 -- Skip content without changing the exit code {#S2}

- **Do:** lint `clean.docx`, which holds one clean sentence and the same embedded `oleObject1.bin`.

```sh
. "$JLIB"
cd "$JROOT/work/j13"
sv_run "clean docx" "$C/r.out" "$SLOPVAC" lint --json --out "$C/r.json" clean.docx
show "$C/r.json"
```

- **Expect:** `clean docx exit=0` prints, then exactly one line, `N extract-unsupported word/embeddings/oleObject1.bin`: an `info` notice names the skipped part, and the run stays complete.
- **Expect (negative):** no `U` line and no `F` line prints.
- **Trace:** `docs/guides/binary-inputs.md` (Skipped content: the notice does not change the exit code).

### S3 -- Lint a PowerPoint presentation {#S3}

- **Do:** lint `deck.pptx`. Slide 1 holds `robust`, slide 2 is hidden and holds `seamless`, the notes page holds `cutting-edge`, a comment holds `delve`, and the slide master holds a plain shape (`seamless`) and a title placeholder (`delve`).

```sh
. "$JLIB"
cd "$JROOT/work/j13"
sv_run "pptx" "$C/r.out" "$SLOPVAC" lint --json --out "$C/r.json" deck.pptx
show "$C/r.json"
```

- **Expect:** `pptx exit=1` prints, then these lines: `F core:prose-inflation.slop-lexicon 1:8 ppt/comments/comment1.xml#p:cm[@idx=1] delve`, `F core:prose-inflation.slop-lexicon 1:13 ppt/notesSlides/notesSlide1.xml#p:sp[@id=2]/a:p[1] cutting-edge`, `F core:prose-inflation.slop-lexicon 1:15 ppt/slideMasters/slideMaster1.xml#p:sp[@id=2]/a:p[1] seamless`, `F core:prose-inflation.slop-lexicon 1:14 ppt/slides/slide1.xml#p:sp[@id=2]/a:p[1] robust` and `F core:prose-inflation.slop-lexicon 1:21 ppt/slides/slide2.xml#p:sp[@id=2]/a:p[1] seamless`. The hidden slide is read.
- **Expect (negative):** no finding names the placeholder shape of the master (`p:sp[@id=3]`), because placeholders hold prompt text and are left out. No `U` line and no `N` line prints.
- **Trace:** `docs/guides/binary-inputs.md` (PowerPoint: slides including hidden ones, notes, comments, masters without placeholders).

### S4 -- Lint an Excel workbook {#S4}

- **Do:** lint `sheet.xlsx`. The sheet `Data` holds a text cell `B4` (`robust`), a number in `C4`, a formula cell `D4` whose result text holds `seamless`, and a comment on `B4` (`delve`). It also holds a data validation with a prompt (`cutting-edge`) and an error text (`seamless`), a header (`delve`) and a drawing shape (`seamless`). The hidden sheet `Hid` holds a cell with `robust`.

```sh
. "$JLIB"
cd "$JROOT/work/j13"
sv_run "xlsx" "$C/r.out" "$SLOPVAC" lint --json --out "$C/r.json" sheet.xlsx
show "$C/r.json"
```

- **Expect:** `xlsx exit=1` prints, then these lines: `F core:prose-inflation.slop-lexicon 1:8 xl/comments1.xml#B4 delve`, `F core:prose-inflation.slop-lexicon 1:14 xl/drawings/drawing1.xml#xdr:sp[@id=2]/a:p[1] seamless`, `F core:prose-inflation.slop-lexicon 1:13 xl/worksheets/sheet1.xml#B4 robust`, `F core:prose-inflation.slop-lexicon 1:14 xl/worksheets/sheet1.xml#dataValidation[sqref=A1]@error seamless`, `F core:prose-inflation.slop-lexicon 1:15 xl/worksheets/sheet1.xml#dataValidation[sqref=A1]@prompt cutting-edge`, `F core:prose-inflation.slop-lexicon 1:15 xl/worksheets/sheet1.xml#headerFooter/oddHeader delve` and `N extract-unsupported xl/worksheets/sheet2.xml`.
- **Expect (negative):** no finding names cell `D4` (a formula cell is skipped) or `C4` (a number), and no finding names `xl/worksheets/sheet2.xml`: the hidden sheet is not read, and its part gets the notice.
- **Trace:** `docs/guides/binary-inputs.md` (Excel: text cells, comments, data validation prompts and messages, headers, drawing shapes; a formula cell and a hidden sheet are skipped).

### S5 -- Lint OpenDocument files {#S5}

- **Do:** lint `letter.odt`, `talk.odp` and `table.ods`. The text document holds a heading, a paragraph with an inserted and a deleted tracked change and an annotation, a list item, a table cell, a footnote and a header on its master page. The presentation holds a slide and a speaker note. The spreadsheet holds one cell with two paragraphs and a hidden sheet.

```sh
. "$JLIB"
cd "$JROOT/work/j13"
for f in letter.odt talk.odp table.ods; do
  sv_run "$f" "$C/r.out" "$SLOPVAC" lint --json --out "$C/r.json" "$f"
  show "$C/r.json"
done
```

- **Expect:** `letter.odt exit=1` prints, then these 7 lines: `F core:prose-inflation.slop-lexicon 1:16 content.xml#text:h[1] robust`, `... 1:24 content.xml#text:p[2] seamless`, `... 1:8 content.xml#text:p[3] delve`, `... 1:13 content.xml#text:p[4] cutting-edge`, `... 1:13 content.xml#text:p[5] seamless`, `... 1:13 content.xml#text:p[7] robust` and `... 1:15 styles.xml#text:p[1] delve`, each with the same rule id. `talk.odp exit=1` prints `... 1:14 content.xml#text:p[1] robust` and `... 1:13 content.xml#text:p[2] cutting-edge`. `table.ods exit=1` prints `... 1:13 content.xml#table[1]/A1 robust`, `... 2:25 content.xml#table[1]/A1 seamless` and `N extract-unsupported content.xml`. The two paragraphs of the cell are one unit, so the second finding sits on line 2 of the cell.
- **Expect (negative):** `letter.odt` has no `delve` finding in `content.xml` at the deleted text, and `table.ods` has no finding for the hidden sheet (`table[2]`).
- **Trace:** `docs/guides/binary-inputs.md` (OpenDocument: body, annotations, notes, master page headers, speaker notes, accepted tracked changes; a hidden sheet gets one notice on `content.xml`).

### S6 -- Lint PNG diagrams by name and by content {#S6}

- **Do:** lint four PNG files: `flow.drawio.png` (draw.io source), `board.excalidraw.png` (Excalidraw source), `by-content.png` (a bare `.png` name whose bytes hold a draw.io source) and `seq.png` (a bare `.png` whose bytes hold a PlantUML source). Each source has the label `We leverage a robust parser`.

```sh
. "$JLIB"
cd "$JROOT/work/j13"
for f in flow.drawio.png board.excalidraw.png by-content.png seq.png; do
  sv_run "$f" "$C/r.out" "$SLOPVAC" lint --json --out "$C/r.json" "png/$f"
  rep "$C/r.json"
  grep 'leverage' "$REP"
done
```

- **Expect:** each run prints `<name> exit=1`. The lines that follow are `F core:prose-inflation.slop-lexicon 1:4 drawio/Page-1/node[n1] leverage` for `flow.drawio.png` and for `by-content.png`, `F core:prose-inflation.slop-lexicon 1:4 excalidraw/text[t1] leverage` for `board.excalidraw.png`, and `F core:prose-inflation.slop-lexicon 1:4 plantuml.sequence/message[Alice -> Bob] leverage` for `seq.png`. The bytes decide the reader for a bare `.png`.
- **Expect (negative):** no run prints a `U` line.
- **Trace:** `docs/guides/binary-inputs.md` (Any PNG you name: decided by the diagram source inside the file), `docs/contract/plugin-protocol.md` (5.5.1: the first known text-chunk keyword selects the format).

### S7 -- Report a PNG with no source or a broken one {#S7}

- **Do:** lint a plain PNG with no text chunk, a `.drawio.png` and a `.excalidraw.png` that hold no source, and a PlantUML PNG that is cut off in the middle of a chunk.

```sh
. "$JLIB"
cd "$JROOT/work/j13"
for f in plain.png empty.drawio.png empty.excalidraw.png broken.png; do
  sv_run "$f" "$C/r.out" "$SLOPVAC" lint --json --out "$C/r.json" "png/$f"
  rep "$C/r.json"
  cat "$REP"
done
```

- **Expect:** `plain.png exit=0` prints with the line `N binary-no-source -`, an `info` notice. `empty.drawio.png exit=2` and `empty.excalidraw.png exit=2` each print `U binary-no-source - -`. `broken.png exit=2` prints `U extract-malformed - -`.
- **Expect (negative):** `plain.png` prints no `U` line, and no run prints an `F` line.
- **Trace:** `docs/guides/binary-inputs.md` (a bare `.png` with no source: `binary-no-source` notice, exit 0; a `.drawio.png` or `.excalidraw.png` with none: warning, exit 2; a corrupt file: `extract-malformed`, exit 2).

### S8 -- Find PNG files by walk and by glob {#S8}

- **Do:** lint the directory `walk`, which holds `flow.drawio.png`, `by-content.png`, `seq.png` and `plain.png`. Then lint the quoted pattern `walk/*.png`, which slopvac expands itself. Then pipe a PNG into `--stdin`. Each run writes a JSON report, and the step reads the linted paths from it.

```sh
. "$JLIB"
cd "$JROOT/work/j13"
sv_run "walk" "$C/r.out" "$SLOPVAC" lint --json --out "$C/r.json" walk
docs "$C/r.json"
sv_run "glob" "$C/r.out" "$SLOPVAC" lint --json --out "$C/r.json" 'walk/*.png'
docs "$C/r.json"
sv_run "stdin" "$C/r.out" "$SLOPVAC" lint --stdin --json --out "$C/stdin.json" < png/flow.drawio.png
grep -o 'error\[input-not-utf8\]' "$C/r.out"
test ! -e "$C/stdin.json"
echo "no stdin report"
```

- **Expect:** `walk exit=1` prints, then `D walk/flow.drawio.png fail` and `documents 1`. `glob exit=1` prints, then `D walk/by-content.png fail`, `D walk/flow.drawio.png fail`, `D walk/plain.png pass`, `D walk/seq.png fail`, `M binary-no-source` for `plain.png`, and `documents 4`. `stdin exit=2` prints, then `error[input-not-utf8]` and `no stdin report`.
- **Expect (negative):** the directory walk does not report `by-content.png`, `seq.png` or `plain.png`, because a walk picks no bare `.png`. The `stdin` run writes no report and reports no finding: standard input is never read as a binary format.
- **Trace:** `docs/guides/binary-inputs.md` (How slopvac finds files).

### S9 -- Refuse what slopvac does not read {#S9}

- **Do:** lint, one by one, an EPUB, a ZIP with an EPUB `mimetype` named `.docx`, a PDF, and a file with the OLE signature under `.docx` and under `.odt`. Then lint a text file named `.docx`, a workbook named `.docx` and a `.docx` cut off in the middle.

```sh
. "$JLIB"
cd "$JROOT/work/j13"
for f in book.epub epub-as.docx a.pdf ole.docx ole.odt text.docx sheet-as.docx truncated.docx; do
  sv_run "$f" "$C/r.out" "$SLOPVAC" lint --json --out "$C/r.json" "bad/$f"
  rep "$C/r.json"
  cat "$REP"
done
```

- **Expect:** every run prints `<name> exit=2`. The line that follows is `U input-unsupported epub -` for `book.epub` and `epub-as.docx`, `U input-unsupported pdf -` for `a.pdf`, `U binary-encrypted - -` for `ole.docx`, `U binary-format-mismatch - -` for `ole.odt`, `text.docx` and `sheet-as.docx`, and `U extract-malformed - -` for `truncated.docx`.
- **Expect (negative):** `epub-as.docx` is not a `binary-format-mismatch`: the EPUB `mimetype` wins over the name. No run prints an `F` line.
- **Trace:** `docs/guides/binary-inputs.md` (Formats slopvac reads, What is not supported), `docs/contract/plugin-protocol.md` (5.5.1 detection rules).

### S10 -- Match the file name to the format {#S10}

- **Do:** lint a copy of `report.docx` named `Shout.DOCX`, a copy named `report.dotx`, `letter.odt`, and a copy of it named `letter.ott`.

```sh
. "$JLIB"
cd "$JROOT/work/j13"
sv_run "upper case" "$C/r.out" "$SLOPVAC" lint --json --out "$C/r.json" Shout.DOCX
show "$C/r.json" > "$C/shown.txt"
wc -l < "$C/shown.txt" > "$JROOT/work/t-J13-1.txt"
tr -d ' ' < "$JROOT/work/t-J13-1.txt"
sv_run "template docx" "$C/r.out" "$SLOPVAC" lint --json --out "$C/r.json" report.dotx
rep "$C/r.json"
cat "$REP"
sv_run "odt" "$C/r.out" "$SLOPVAC" lint --json --out "$C/r.json" letter.odt
show "$C/r.json" > "$C/shown.txt"
wc -l < "$C/shown.txt" > "$JROOT/work/t-J13-1.txt"
tr -d ' ' < "$JROOT/work/t-J13-1.txt"
sv_run "ott" "$C/r.out" "$SLOPVAC" lint --json --out "$C/r.json" letter.ott
show "$C/r.json" > "$C/shown.txt"
wc -l < "$C/shown.txt" > "$JROOT/work/t-J13-1.txt"
tr -d ' ' < "$JROOT/work/t-J13-1.txt"
```

- **Expect:** `upper case exit=1` prints `6`, the line count of S1. `template docx exit=2` prints `U binary-format-mismatch - -`, because the package holds the main content type of a document and not of a template. `odt exit=1` and `ott exit=1` both print `7`, the line count of `letter.odt` in S5, because either text `mimetype` fits either suffix.
- **Expect (negative):** the `template docx` run prints no `F` line.
- **Trace:** `docs/guides/binary-inputs.md` (the suffix matches without regard to case; the package must name the main content type of the format id; `.ott` and `.odt` both read as `odt`).

### S11 -- Check the origin of a finding and that no file is rewritten {#S11}

- **Do:** take the path and SHA-256 of every file under the fixture directory. Lint `report.docx` as JSON and check each finding for an `origin`. Take the snapshot again. Run `lint --fix` on `report.docx`, take the snapshot, run it on `deck.pptx` and take it a last time. Every capture file lives in `$C`, outside the directory that the snapshots cover, so a file that slopvac writes into the fixture directory shows in a snapshot.

```sh
. "$JLIB"
cd "$JROOT/work/j13"
snap() { find . -type f -exec shasum -a 256 {} + > "$C/find.txt"; sort -k2 < "$C/find.txt"; }
SN="$JROOT/work/snap13"; rm -rf "$SN"; mkdir -p "$SN"
snap > "$SN/0.txt"
test -s "$SN/0.txt"
sv_run "origin" "$C/r.out" "$SLOPVAC" lint --json --out "$C/r.json" report.docx
"$VENV/bin/python" -c '
import json, re, sys
doc = json.load(open(sys.argv[1]))
found = doc["documents"][0]["findings"]
assert found, "no finding"
for f in found:
    o = f["origin"]
    assert isinstance(o["locator"], str) and re.fullmatch(r"s[0-9]+", o["segment"])
    assert 0 <= o["range"]["start"] <= o["range"]["end"]
    assert "fix" not in f and "suggestions" not in f
print(len(found), "findings with an origin and no fix")
' "$C/r.json"
snap > "$SN/1.txt"
cmp "$SN/0.txt" "$SN/1.txt"
echo "lint changed no file"
sv_run "fix docx" "$C/r.out" "$SLOPVAC" lint --fix report.docx
snap > "$SN/2.txt"
cmp "$SN/1.txt" "$SN/2.txt"
echo "fix docx changed no file"
sv_run "fix pptx" "$C/r.out" "$SLOPVAC" lint --fix deck.pptx
snap > "$SN/3.txt"
cmp "$SN/2.txt" "$SN/3.txt"
echo "fix pptx changed no file"
```

- **Expect:** `origin exit=1` prints, then `7 findings with an origin and no fix`. Every finding carries an `origin` with a locator, a segment id `s<N>` and a range whose start is not below zero or above its end. None carries a `fix` or `suggestions` key. Then `lint changed no file` prints. `fix docx exit=1` prints, then `fix docx changed no file`. `fix pptx exit=1` prints, then `fix pptx changed no file`.
- **Expect (negative):** each snapshot equals the one before it in every path and every hash, and the first snapshot is not empty.
- **Trace:** `docs/guides/binary-inputs.md` (Where a finding points: a finding that has an origin carries no automatic fix), `docs/contract/positions.md` (Binary hosts take no Edit and no fix).

### S12 -- Map a format to a reader in `[formats]` {#S12}

- **Do:** in a new project directory with a copy of `report.docx`, lint it under `docx = "core:office"` as a control. Then write the code plugin `ext`, whose `binary-extractor` hook reads `docx` and answers one fixed segment with the locator `ext:1` whatever the bytes hold. Add it with `plugins add`, map `docx` to `ext:office` and lint before and after `plugins trust ext`. The plugin script starts with `#!/usr/bin/env python3`, so a `python3` must be on the default path. Then map `docx` to a hook that does not read `docx` (`core:diagrams`), to a hook of a plugin that the config does not list (`acme:extract`), and to a value without a plugin part (`office`). Also map the unknown format id `epub`, and lint the copy after each change.

```sh
. "$JLIB"
M="$JROOT/work/j13-formats"; rm -rf "$M"; mkdir -p "$M"; cd "$M"
cp "$JROOT/work/j13/report.docx" report.docx
printf 'schema_version = 3\n\n[formats]\ndocx = "core:office"\n' > slopvac.toml
sv_run "core office" "$C/r.out" "$SLOPVAC" lint --json --out "$C/r.json" report.docx
rep "$C/r.json"
grep -c '^F ' "$REP" > "$C/core-f.txt"
if grep -q ' ext:1 ' "$REP"; then echo "core office: hook locator"; else echo "core office: no hook locator"; fi
PYTHONDONTWRITEBYTECODE=1 "$VENV/bin/python" "$JFIX" extractor "$M/plugins/ext"
printf 'schema_version = 3\n' > slopvac.toml
sv_run "plugins add" "$C/r.out" "$SLOPVAC" plugins add ext --source plugins/ext
printf '\n[formats]\ndocx = "ext:office"\n' >> slopvac.toml
rm -f "$C/r.json"
sv_run "ext untrusted" "$C/r.out" "$SLOPVAC" lint --json --out "$C/r.json" report.docx
test "$sv_rc" -eq 2
rep "$C/r.json"
grep -c 'plugin-untrusted' "$REP"
if grep -q '^F ' "$REP"; then echo "ext untrusted: findings"; else echo "ext untrusted: no findings"; fi
sv_run "plugins trust" "$C/r.out" "$SLOPVAC" plugins trust ext
rm -f "$C/r.json"
sv_run "ext trusted" "$C/r.out" "$SLOPVAC" lint --json --out "$C/r.json" report.docx
rep "$C/r.json"
grep '^F ' "$REP" | cut -d' ' -f2-5
grep -c '^F .* ext:1 ' "$REP" > "$C/ext-f.txt"
grep -c '^F ' "$REP" > "$C/all-f.txt"
cmp "$C/ext-f.txt" "$C/all-f.txt"
echo "every finding came from the hook"
test "$(tr -d ' ' < "$C/ext-f.txt")" != "$(tr -d ' ' < "$C/core-f.txt")"
echo "hook and built-in reader differ"
printf 'schema_version = 3\n' > slopvac.toml
for v in 'docx = "core:diagrams"' 'docx = "acme:extract"' 'docx = "office"' 'epub = "core:office"'; do
  printf 'schema_version = 3\n\n[formats]\n%s\n' "$v" > slopvac.toml
  rm -f "$C/r.json"
  sv_run "$v" "$C/r.out" "$SLOPVAC" lint --json --out "$C/r.json" report.docx
  docs "$C/r.json"
done
```

- **Expect:** `core office exit=1` prints, then `core office: no hook locator`. `ext untrusted exit=2` prints, then `1` for the one line of the report that names `plugin-untrusted` (a notice or an unchecked entry of the document, whichever the build reports) and `ext untrusted: no findings`: the hook did not start, and the built-in reader did not take over. `plugins trust exit=0` prints. `ext trusted exit=1` prints, then exactly these two finding lines: `core:prose-craft.first-person-plural 1:1 ext:1 We` and `core:prose-inflation.slop-lexicon 1:4 ext:1 delve`. Then `every finding came from the hook` and `hook and built-in reader differ` print. `docx = "core:diagrams" exit=2` and `docx = "acme:extract" exit=2` each print `M config-format-unclaimed` and `documents 0`. `docx = "office" exit=2` prints `M config-invalid-value` and `documents 0`. `epub = "core:office" exit=2` prints `M config-unknown-key` and `documents 0`.
- **Expect (negative):** no refused run lints the document: no `D` line prints for it, and the report counts 0 documents. The trusted run reports no locator that starts with `word/`, the part names of the built-in reader.
- **Trace:** `docs/guides/binary-inputs.md` (Plugins: a value that names no `binary-extractor` hook that reads the format stops the run with `config-format-unclaimed` and exit 2), `docs/contract/config.md` (1.3.3 Binary formats: a key that is not a format id is `config-unknown-key`, a value not of the form `<plugin>:<hook>` is `config-invalid-value`, `core:office` names the built-in reader, and a plugin hook that `[formats]` names reads the format), `docs/contract/plugin-protocol.md` (a plugin starts only after its content hash is trusted).

### S13 -- Lint every macro-enabled, template and slide-show suffix {#S13}

- **Do:** write one package per suffix that the format table lists and that S1 to S12 leave out. The suffixes are `.docm`, `.dotx`, `.dotm`, `.pptm`, `.ppsx`, `.ppsm`, `.potx`, `.potm`, `.xlsm`, `.xltx`, `.xltm`, `.otp` and `.ots`, and an `.ott` with the template mimetype. Each Open XML package is the plain fixture with only its main content type changed, and each OpenDocument template carries the `-template` mimetype. Lint the plain fixtures first, and compare the `slop-lexicon` findings and notices of each variant with those of its plain form.

```sh
. "$JLIB"
cd "$JROOT/work/j13"
V="$JROOT/work/j13v"; rm -rf "$V"; mkdir -p "$V"
PYTHONDONTWRITEBYTECODE=1 "$VENV/bin/python" "$JFIX" variants "$V"
lex() { sv_run "$1" "$C/r.out" "$SLOPVAC" lint --json --out "$C/r.json" "$2"; rep "$C/r.json"; grep -E '^[NU] |slop-lexicon' "$REP" > "$3" || test "$?" -eq 1; }
same() { if cmp -s "$1" "$2"; then echo "$3 matches $4"; else echo "$3 differs from $4"; fi; }
lex "plain docx" report.docx "$C/b-docx.txt"
lex "plain pptx" deck.pptx "$C/b-pptx.txt"
lex "plain xlsx" sheet.xlsx "$C/b-xlsx.txt"
lex "plain odp" talk.odp "$C/b-odp.txt"
lex "plain ods" table.ods "$C/b-ods.txt"
lex "plain odt" letter.odt "$C/b-odt.txt"
for pair in docm:docx dotx:docx dotm:docx pptm:pptx ppsx:pptx ppsm:pptx potx:pptx potm:pptx xlsm:xlsx xltx:xlsx xltm:xlsx otp:odp ots:ods ott:odt; do
  s=${pair%%:*}; b=${pair##*:}
  lex "$s" "$V/v.$s" "$C/v.txt"
  same "$C/v.txt" "$C/b-$b.txt" "$s" "$b"
done
```

- **Expect:** each plain run prints `exit=1`. Each of the 14 variant runs prints `<suffix> exit=1` and then `<suffix> matches <plain>`. `<plain>` is `docx` for the Word suffixes, `pptx` for the PowerPoint suffixes and `xlsx` for the Excel suffixes, and `odp` for `otp`, `ods` for `ots` and `odt` for `ott`. `dotx` is the suffix that S10 refuses with a plain document, and it reads here because its package holds the template content type.
- **Expect (negative):** no run prints `differs from`, and no variant prints a `U` line. A macro-enabled or template suffix is not refused when its package holds its own content type. Slopvac does not read macro code, so no finding names a macro part.
- **Trace:** `docs/guides/binary-inputs.md` (Formats: variants), `docs/contract/plugin-protocol.md` (Format ids: the main content type of each variant).

### S14 -- Refuse a strict, an encrypted and an over-deep package {#S14}

- **Do:** lint a Word package whose officeDocument relationship has the strict Open XML type, and an OpenDocument text with an encrypted entry in its manifest. Then lint a Word package whose body nests 300 elements, past the limit of 256 levels.

```sh
. "$JLIB"
cd "$JROOT/work/j13"
V="$JROOT/work/j13v"; D="$JROOT/work/j13d"; rm -rf "$D"; mkdir -p "$D"
PYTHONDONTWRITEBYTECODE=1 "$VENV/bin/python" "$JFIX" deep "$D"
unchecked() { "$VENV/bin/python" -c '
import json, sys
for doc in json.load(open(sys.argv[1]))["documents"]:
    for u in doc["unchecked"]:
        d = u.get("data") or {}
        print("U", u["code"], d.get("budget", "-"), d.get("limit", "-"))
    print("findings", len(doc["findings"]))
' "$1"; }
for f in "$V/strict.docx" "$V/enc.odt" "$D/deep.docx"; do
  sv_run "$(basename "$f")" "$C/r.out" "$SLOPVAC" lint --json --out "$C/r.json" "$f"
  unchecked "$C/r.json"
done
```

- **Expect:** `strict.docx exit=2` prints `U binary-input-declined - -` and `findings 0`. `enc.odt exit=2` prints `U binary-encrypted - -` and `findings 0`. `deep.docx exit=2` prints `U extract-budget xml-depth 256` and `findings 0`.
- **Expect (negative):** no run reads any text of the package: each prints `findings 0`. The encrypted file is refused by its manifest, not by parsing the bytes of its entry, which are not XML.
- **Trace:** `docs/guides/binary-inputs.md` (Encrypted files; Variants of a format that the reader does not handle), `docs/contract/lint-report.md` (`extract-budget`, `data.budget` `xml-depth`).

### S15 -- Read the parts that S1 to S5 leave out {#S15}

- **Do:** lint one fixture for each built-in extractor with the parts that the guide lists and the earlier fixtures omit. `box.docx` adds a text box. `parts.pptx` adds a legacy reply, a modern comment with a reply, a handout master, a table and a grouped shape. `parts.xlsx` adds a threaded comment with a reply and a chart with a title and an axis title. `box.odt` adds a text box, and `decl.odp` adds a header and a footer declaration.

```sh
. "$JLIB"
cd "$JROOT/work/j13"
P="$JROOT/work/j13p"; rm -rf "$P"; mkdir -p "$P"
PYTHONDONTWRITEBYTECODE=1 "$VENV/bin/python" "$JFIX" parts "$P"
for f in box.docx parts.pptx parts.xlsx box.odt decl.odp; do
  sv_run "$f" "$C/r.out" "$SLOPVAC" lint --json --out "$C/r.json" "$P/$f"
  show "$C/r.json" | sed 's/^F core:prose-inflation.slop-lexicon /F /'
done
```

- **Expect:** each run prints `<name> exit=1`. Beyond the lines of its plain fixture (S1, S3, S4, S5), `box.docx` prints `F 1:12 word/document.xml#w:p[2] seamless`, so the text box is its own unit after the paragraph that anchors it. `parts.pptx` prints `F 1:21 ppt/comments/comment1.xml#p:cm[@idx=2] robust`, `F 1:15 ppt/comments/modernComment_1.xml#p188:cm[@id=1]/a:p[1] cutting-edge`, `F 1:14 ppt/comments/modernComment_1.xml#p188:cm[@id=1]/p188:reply[@id=2]/a:p[1] delve`, `F 1:16 ppt/handoutMasters/handoutMaster1.xml#p:sp[@id=3]/a:p[1] delve`, `F 1:13 ppt/slides/slide1.xml#p:graphicFrame[@id=7]/a:tbl/a:tr[1]/a:tc[1]/a:p[1] robust` and `F 1:14 ppt/slides/slide1.xml#p:sp[@id=21]/a:p[1] seamless`. `parts.xlsx` prints `F 1:15 xl/threadedComments/threadedComment1.xml#threadedComment[1] delve`, `F 1:21 xl/threadedComments/threadedComment1.xml#threadedComment[2] robust`, `F 1:14 xl/charts/chart1.xml#c:title/a:p[1] seamless` and `F 1:13 xl/charts/chart1.xml#c:catAx[1]/c:title/a:p[1] cutting-edge`, and its only `N` line is `N extract-unsupported xl/worksheets/sheet2.xml`, for the hidden sheet. `box.odt` prints `F 1:12 content.xml#text:p[3] seamless`. `decl.odp` prints `F 1:15 content.xml#presentation:footer-decl[1] seamless` and `F 1:15 content.xml#presentation:header-decl[1] robust`.
- **Expect (negative):** the replies are findings of their own, so no reply text is merged into its parent comment. `parts.xlsx` prints no notice for `xl/charts/chart1.xml`, because the chart holds only titles.
- **Trace:** `docs/guides/binary-inputs.md`, section Parts that are linted. It lists Word text boxes, and PowerPoint comments with replies, handout masters, grouped shapes and table cells. It also lists Excel threaded comments and chart titles, and OpenDocument text boxes and the header and footer declarations.

### S16 -- Route a format that two readers claim {#S16}

- **Do:** in a project that lists the trusted code plugin `ext`, whose `office` hook reads `docx`, lint `box.docx` with no `[formats]` entry. Then map `docx` to `core:office`, then to `ext:office`. In a second project that lists `ext` but does not trust it, map `docx` to `ext:office`.

```sh
. "$JLIB"
R="$JROOT/work/j13-route"; rm -rf "$R"; mkdir -p "$R"; cd "$R"
cp "$JROOT/work/j13p/box.docx" box.docx
PYTHONDONTWRITEBYTECODE=1 "$VENV/bin/python" "$JFIX" extractor "$R/plugins/ext"
printf 'schema_version = 3\n' > slopvac.toml
"$SLOPVAC" plugins add ext --source plugins/ext > "$C/r.out" 2>&1
"$SLOPVAC" plugins trust ext > "$C/r.out" 2>&1
cp slopvac.toml base.toml
shape() { rep "$C/r.json"; echo "findings $(grep -c '^F ' "$REP") hook $(grep -c '^F .* ext:1 ' "$REP") unchecked $(grep -c '^U ' "$REP")"; grep '^U ' "$REP" || test "$?" -eq 1; }
rm -f "$C/r.json"
sv_run "default" "$C/r.out" "$SLOPVAC" lint --json --out "$C/r.json" box.docx
shape
grep -o 'Set the config key `formats.docx`' "$C/r.json" | sort -u
for v in core:office ext:office; do
  cp base.toml slopvac.toml; printf '\n[formats]\ndocx = "%s"\n' "$v" >> slopvac.toml
  sv_run "$v" "$C/r.out" "$SLOPVAC" lint --json --out "$C/r.json" box.docx
  shape
done
U="$JROOT/work/j13-route-untrusted"; rm -rf "$U"; mkdir -p "$U"; cd "$U"
cp "$R/box.docx" box.docx; cp -R "$R/plugins" plugins
printf 'schema_version = 3\n' > slopvac.toml
"$SLOPVAC" plugins add ext --source plugins/ext > "$C/r.out" 2>&1
printf '\n[formats]\ndocx = "ext:office"\n' >> slopvac.toml
rm -f "$C/r.json"
sv_run "untrusted" "$C/r.out" "$SLOPVAC" lint --json --out "$C/r.json" box.docx
grep -c 'plugin-untrusted' "$C/r.json"
```

- **Expect:** `default exit=2` prints `findings 0 hook 0 unchecked 1`, then `U binary-format-ambiguous - -`, and the config-key error naming `formats.docx`: no hook wins, and the file is not linted. `core:office exit=1` prints `findings 8 hook 0 unchecked 0`: the built-in reader read the file. `ext:office exit=1` prints `findings 2 hook 2 unchecked 0`: both findings carry the locator `ext:1` of the plugin. `untrusted exit=2` prints a count above 0 for `plugin-untrusted`.
- **Expect (negative):** the ambiguous run reports no finding from either reader. The untrusted run does not fall back to the built-in reader.
- **Trace:** `docs/contract/config.md` (1.3.3 Binary formats), `docs/contract/plugin-protocol.md` (5.5.1: with two hooks and no mapping the host reports `binary-format-ambiguous`).

### S17 -- Render a binary finding in every output format {#S17}

- **Do:** lint `report.docx` once per built-in report format, in a project that maps `docx` to `core:office`. Check that each report names the Word part and the rule, and that no run changes a file.

```sh
. "$JLIB"
Q="$JROOT/work/j13-fmt"; rm -rf "$Q"; mkdir -p "$Q"; cd "$Q"
cp "$JROOT/work/j13/report.docx" report.docx
printf 'schema_version = 3\n\n[formats]\ndocx = "core:office"\n' > slopvac.toml
snapq() { find . -type f ! -name 'out.*' -exec shasum -a 256 {} + | sort -k2; }
snapq > "$C/q0.txt"
for f in text pretty full json github sarif rdjsonl codeclimate junit checkstyle markdown html; do
  sv_run "$f" "$C/r.out" "$SLOPVAC" lint --format "$f" --out "$Q/out.$f" report.docx
  echo "part $(grep -c 'word/document.xml' "$Q/out.$f") rule $(grep -c 'slop-lexicon' "$Q/out.$f")"
done
snapq > "$C/q1.txt"
cmp "$C/q0.txt" "$C/q1.txt"
echo "no file changed"
```

- **Expect:** each of the 12 runs prints `<format> exit=1`, then `part N rule M` with `N` and `M` both above 0: every report names `word/document.xml` and the `slop-lexicon` rule. Then `no file changed` prints.
- **Expect (negative):** no run changes `report.docx` or the config: the two snapshots are equal. No report holds a fix or suggestion for a finding with an origin.
- **Trace:** `docs/guides/output-formats.md`, `docs/contract/positions.md` (Binary hosts take no Edit and no fix).

### S18 -- Render a binary finding through a reporter hook {#S18}

- **Do:** trust the code plugin `rep`, whose `table` reporter hook prints `R <rule> <locator>` per finding, list the hook in `[hooks] reporters`, and lint `report.docx` with `--format plugin:rep:table`. Then lint once more with the hook left out of the list.

```sh
. "$JLIB"
Q="$JROOT/work/j13-rep"; rm -rf "$Q"; mkdir -p "$Q"; cd "$Q"
cp "$JROOT/work/j13/report.docx" report.docx
PYTHONDONTWRITEBYTECODE=1 "$VENV/bin/python" "$JFIX" reporter "$Q/plugins/rep"
printf 'schema_version = 3\n' > slopvac.toml
"$SLOPVAC" plugins add rep --source plugins/rep > "$C/r.out" 2>&1
"$SLOPVAC" plugins trust rep > "$C/r.out" 2>&1
printf '\n[formats]\ndocx = "core:office"\n' >> slopvac.toml
cp slopvac.toml unlisted.toml
printf '\n[hooks]\nreporters = ["rep:table"]\n' >> slopvac.toml
h0=$(shasum -a 256 report.docx slopvac.toml)
sv_run "reporter" "$C/r.out" "$SLOPVAC" lint --format plugin:rep:table --out "$Q/out.txt" report.docx
grep -c '^R .*word/document.xml' "$Q/out.txt"
[ "$h0" = "$(shasum -a 256 report.docx slopvac.toml)" ] && echo "inputs unchanged"
sv_run "unlisted" "$C/r.out" "$SLOPVAC" lint --config unlisted.toml --format plugin:rep:table report.docx
grep -o '^error\[[a-z-]*\]' "$C/r.out" | head -1
```

- **Expect:** `reporter exit=1`, then a count above 0 of `R ... word/document.xml` lines: the hook renders the origin locator of each finding. Then `inputs unchanged`. `unlisted exit=2` and `error[hook-not-allowed]`: a reporter runs only when `[hooks] reporters` lists it.
- **Expect (negative):** the run changes neither `report.docx` nor the config, and the unlisted selector starts no plugin.
- **Trace:** `docs/contract/plugin-protocol.md` (5.2 reporters), `docs/contract/config.md` section 1.3.4 (`reporters`, `hook-not-allowed`), `docs/guides/output-formats.md`.

### S19 -- Preview a fix on a binary file {#S19}

- **Do:** run `lint --fix --dry-run` on `report.docx` and compare the directory before and after.

```sh
. "$JLIB"
cd "$JROOT/work/j13"
h0=$(find . -type f | sort | xargs shasum -a 256 | shasum -a 256)
sv_run "dry run" "$C/r.out" "$SLOPVAC" lint --fix --dry-run report.docx
grep -c -E '^(\+\+\+|---) ' "$C/r.out" || test "$?" -eq 1
[ "$h0" = "$(find . -type f | sort | xargs shasum -a 256 | shasum -a 256)" ] && echo "directory unchanged"
```

- **Expect:** `dry run exit=1`: the exit code follows the report of the file as it is. Then `0`: a binary host takes no edit, so the preview holds no diff header. Then `directory unchanged`.
- **Expect (negative):** the file is not rewritten.
- **Trace:** `docs/reference/cli.md` (`--dry-run`), `docs/guides/writing-plugins.md` (binary hosts get no plugin fix), `docs/contract/positions.md`.

## Success criteria

- SC1: S1, S3, S4 and S5 report findings for every documented part that the fixtures fill: 5 Word locators, 5 PowerPoint locators, 6 Excel locators and 10 OpenDocument locators. Each finding names its part and a line and column inside the text unit.
- SC2: S1, S4 and S5 report 3 skipped parts as `extract-unsupported` notices, and S2 shows that such a notice leaves the exit code at 0.
- SC3: S6 reports the source of the 4 PNG kinds with the right locator form, and S7 reports 4 PNG outcomes with their codes and exit codes (0, 2, 2, 2).
- SC4: S9 refuses 8 files with exit 2, each with the code that the contract gives.
- SC5: S11 shows 7 findings with an origin, and no path or hash differs after `--fix`.
- SC6: S12 lints 1 document under the `core:office` entry, and routes it to the trusted `ext:office` hook so that every finding carries the hook's locator. It refuses the document with `plugin-untrusted` before the trust, and refuses 4 `[formats]` entries with exit 2 and 0 documents linted.
- SC7: S13 reads 14 variant suffixes with the findings of their plain form and no refusal. S14 refuses 3 packages with `binary-input-declined`, `binary-encrypted` and `extract-budget`. S15 reads 5 more fixtures that hold the omitted parts. S16 gives 4 outcomes for one two-reader fixture (ambiguous, built-in, plugin, untrusted). S17 renders 12 report formats that each name the part and the rule.

## Known gaps

- G1: S15 covers the parts that the guide lists and S1 to S5 leave out, one fixture per extractor. It does not cover PowerPoint comments that a legacy reply links to its parent through `p15:threadingInfo` (the fixture writes the reply as a second legacy comment), or the header and footer declarations of a presentation that sit outside `office:presentation`. A maintainer has not confirmed this gap.
- G3: S13 compares each variant with its plain fixture, so a variant whose content type is read but whose parts differ from the plain form is not covered. The encrypted OpenDocument case (S14) uses an entry whose bytes are not XML, not a real encrypted file from an office suite.
- G4: S14 covers the budget `xml-depth` only. The other budgets (`zip-entries`, `entry`, `container`, `zip-ratio`, `input` and the XML limits) need large or crafted packages and no step runs them. A maintainer has not confirmed this gap.
- G5: S16 routes `docx` only. No step routes a PNG or another format to a plugin, and none covers a plugin answer that declines or fails.
- G6: The generic flags `--offline`, `--color` and `--no-color` have one matrix in J17 (S7), not one per journey.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
- **Δ5** 2026-12-29 · S11, S16 · behavior-change
  `core:orwell.unsupported-evaluative` merged into `core:prose-inflation.slop-lexicon`, so the office fixtures give fewer findings: 7 with an origin in S11, 8 for `core:office` in S16.
  Evidence: PR #1763, `docs/reference/rules.md` · by: rc.13 cut sweep (intent-gated)
- **Δ2** 2026-12-22 · S8, +S12 · behavior-change
  The CLI now routes a binary format to the reader that `[formats]` names, and refuses an entry that names no reader of the format with `config-format-unclaimed`. S8 reads the linted paths from the JSON report.
  Evidence: #1139 (route a format mapped in `[formats]` to its binary extractor, `crates/slopvac/src/rule_catalog/formats.rs`), `docs/contract/config.md` 1.3.3 · by: journey-scribe (intent-gated)
- **Δ3** 2026-12-22 · +S13, +S14, +S15, +S16, +S17, +S18, +S19 · behavior-change Adds the
  variant suffixes, the strict, encrypted and over-deep refusals, the omitted parts and routing
  between two readers. Also adds the 12 report formats, the reporter hook and `--fix --dry-run`.
  Evidence: #1139, #1616, #1621, `docs/contract/plugin-protocol.md` (Format ids) · by:
  journey-scribe (intent-gated)
- **Δ4** 2026-12-23 · S18, S19 · behavior-change
  A plugin reporter runs only when `[hooks] reporters` lists it, and `--fix --dry-run` previews a binary file without a diff or a write.
  Evidence: PR #1616, PR #1621, `docs/contract/config.md` section 1.3.4 · by: journey-scribe (intent-gated)
