---
id: J12
title: Lint diagram sources
version: 2
status: draft
last_reviewed: 2026-12-13
actors: [cli-user]
surfaces: [diagrams]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/contract/policies.md, docs/contract/lint-report.md, docs/guides/binary-inputs.md, docs/reference/rules.md]
---

## Goal

A user lints the labels of diagrams: fenced Mermaid and PlantUML blocks in Markdown, and PNG images with an embedded draw.io, Excalidraw or PlantUML source. Done means each form reports its label text with a location, a diagram that no rule read is reported as unchecked with exit 2, and a stand-alone diagram file is refused with `input-unsupported`.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$VENV` and `$SLOPVAC` from that recipe.
- P2: `JLIB` and `JFIX` hold the absolute paths of `docs/journeys/lib/sv.sh` and `docs/journeys/lib/jfixtures.py` in the checkout under test. `sv.sh` defines `sv_run LABEL OUT CMD...`, which prints `LABEL exit=N` and never stops the `set -e` session. `jfixtures.py` uses only the Python standard library. Its `selftest` command and the exit 2 of `report` on a value of the wrong type are checked by the block below. Its `diagrams` command writes the PNG fixtures, and its `report` command prints one line per unchecked entry (`U code kind line`), notice (`N code kind`) and finding (`F rule line:column locator matched`) of a `lint --json --out` file. The fixtures come from this block:

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
REP="$JROOT/work/rep12.txt"
rep() { PYTHONDONTWRITEBYTECODE=1 "$VENV/bin/python" "$JFIX" report "$1" > "$REP"; }
PYTHONDONTWRITEBYTECODE=1 "$VENV/bin/python" "$JFIX" selftest
printf '{"notices":[],"documents":[{"unchecked":[],"findings":[{"rule_id":"r","line":"3","column":1,"matched_text":"x"}]}]}' > "$JROOT/work/bad-report.json"
rc=0
PYTHONDONTWRITEBYTECODE=1 "$VENV/bin/python" "$JFIX" report "$JROOT/work/bad-report.json" > /dev/null 2>&1 || rc=$?
test "$rc" -eq 2
J="$JROOT/work/j12"; rm -rf "$J"; mkdir -p "$J/files" "$J/walk" "$J/walk2"; cd "$J"
printf '# Flow\n\n```mermaid\ngraph TD\n  A[Receives the incoming request from the user and then parses it carefully] --> B[Parser]\n```\n' > m.md
printf '# Seq\n\n```plantuml\n@startuml\ncomponent "Receives the incoming request from the user and then parses it carefully" as A\ncomponent Parser\nA --> Parser\nnote right of Parser: This note explains in great detail what happens when the parser receives it and why\n@enduml\n```\n\n```puml\n@startuml\ncomponent Parser\n@enduml\n```\n' > p.md
printf '# Info strings\n\n```mermaid title=x\ngraph TD\n  A --> B\n```\n\n```drawio\n<mxfile/>\n```\n\n```MERMAID\ngraph TD\n  C --> D\n```\n' > k.md
printf '# Unsupported\n\n```mermaid\ngitGraph\n  commit\n```\n\n```plantuml\n@startmindmap\n* root\n@endmindmap\n```\n' > u.md
printf '# Broken\n\n```plantuml\n@startuml\nAlice -> Bob : hi\n```\n\n```mermaid\n---\ntitle: x\ngraph TD\n  A-->B\n```\n' > b.md
printf 'schema_version = 3\n\n[categories]\ndiagram = "warning"\n' > on.toml
printf 'schema_version = 3\n\n[categories]\ndiagram = "off"\n' > off.toml
for e in drawio dio excalidraw drawio.svg mmd puml; do printf 'x\n' > "files/f.$e"; done
cp files/f.drawio walk/a.drawio; cp files/f.excalidraw walk/b.excalidraw; cp files/f.drawio.svg walk/c.drawio.svg
printf 'Plain text.\n' > walk/d.txt
PYTHONDONTWRITEBYTECODE=1 "$VENV/bin/python" "$JFIX" diagrams "$J/png"
cp png/seq.png walk2/seq.png; printf 'Plain text.\n' > walk2/d.txt
```

- P3: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 -- Lint a Mermaid fence with no diagram rule on {#S1}

- **Do:** lint `m.md`, which holds one Mermaid fence that opens on line 3, with `off.toml`, which turns the `diagram` category off. The diagram rules are on by default, so only a config that turns them off leaves a fence unchecked.

```sh
. "$JLIB"
cd "$JROOT/work/j12"
sv_run "mermaid off" r.out "$SLOPVAC" lint --config off.toml --json --out r.json m.md
rep r.json
cat "$REP"
```

- **Expect:** `mermaid off exit=2` prints. The report has exactly one line, `U diagram-unchecked mermaid 3`: one `diagram-unchecked` entry for the `mermaid` diagram that opens on line 3.
- **Expect (negative):** the report has no `F` line, because no rule read the labels, and no `N` line.
- **Trace:** `docs/contract/policies.md` (Diagrams: each fence adds one `diagram-unchecked` entry and the run exits 2), `docs/contract/lint-report.md` (`diagram-unchecked` keys).

### S2 -- Lint a Mermaid fence with the diagram category on {#S2}

- **Do:** lint `m.md` with the default config, where the diagram rules are on, and then with `on.toml`, which sets `categories.diagram` to `warning`.

```sh
. "$JLIB"
cd "$JROOT/work/j12"
sv_run "mermaid default" r.out "$SLOPVAC" lint --json --out r.json m.md
rep r.json
cat "$REP"
sv_run "mermaid on" r.out "$SLOPVAC" lint --config on.toml --json --out r.json m.md
rep r.json
cat "$REP"
```

- **Expect:** `mermaid default exit=0` and `mermaid on exit=0` print, and each report has exactly one line, `F core:diagram.label-run-on 5:5 - Receives the incoming request from the user and then parses it carefully`: the 12-word label of node `A` at line 5, column 5, which is the first character of the label text.
- **Expect (negative):** no `U` line prints, because an active diagram rule read the fence. No finding points at the label `Parser`.
- **Trace:** `docs/contract/policies.md` (a `categories` entry turns a diagram rule on; a fence that an active rule reads adds no `diagram-unchecked`), `docs/reference/rules.md` (`core:diagram.label-run-on`: cut the label to at most four words).

### S3 -- Lint PlantUML fences {#S3}

- **Do:** lint `p.md`, which holds a `plantuml` fence on line 3 and a `puml` fence on line 12, with `off.toml` and then with `on.toml`.

```sh
. "$JLIB"
cd "$JROOT/work/j12"
sv_run "plantuml off" r.out "$SLOPVAC" lint --config off.toml --json --out r.json p.md
rep r.json
cat "$REP"
sv_run "plantuml on" r.out "$SLOPVAC" lint --config on.toml --json --out r.json p.md
rep r.json
cat "$REP"
```

- **Expect:** the run with `off.toml` prints `plantuml off exit=2` and two lines, `U diagram-unchecked plantuml 3` and `U diagram-unchecked plantuml 12`. The run with `on.toml` prints `plantuml on exit=0` and two lines: `F core:diagram.label-run-on 5:12 - Receives the incoming request from the user and then parses it carefully`, the component label after its opening quote, and `F core:diagram.note-long 8:23 - This note explains in great detail what happens when the parser receives it and why`, the note text after the colon of the line `note right of Parser:`.
- **Expect (negative):** the run with `on.toml` prints no `U` line, and no finding for the `Parser` component or for the `puml` fence.
- **Trace:** `docs/contract/policies.md` (a fence is a diagram when the first word of its info string is `mermaid`, `plantuml` or `puml`), `docs/reference/rules.md` (`core:diagram.note-long`).

### S4 -- Choose diagram fences by their info string {#S4}

- **Do:** lint `k.md`, which holds a `mermaid title=x` fence on line 3, a `drawio` fence on line 8 and an upper-case `MERMAID` fence on line 12, with `off.toml` and then with `on.toml`.

```sh
. "$JLIB"
cd "$JROOT/work/j12"
sv_run "info strings off" r.out "$SLOPVAC" lint --config off.toml --json --out r.json k.md
rep r.json
cat "$REP"
sv_run "info strings on" r.out "$SLOPVAC" lint --config on.toml --json --out r.json k.md
rep r.json
cat "$REP"
```

- **Expect:** the run with `off.toml` prints `info strings off exit=2` and two lines, `U diagram-unchecked mermaid 3` and `U diagram-unchecked mermaid 12`. The run with `on.toml` prints `info strings on exit=0` and no report line.
- **Expect (negative):** no entry names line 8: a fence with the info string `drawio` is a code block, not a diagram.
- **Trace:** `docs/contract/policies.md` (Diagrams, first bullet), `docs/contract/lint-report.md` (a fence with the info string `drawio` is a code block).

### S5 -- Report an unknown or a broken diagram {#S5}

- **Do:** lint `u.md`, whose Mermaid `gitGraph` and PlantUML mind map are types that slopvac does not read, with `off.toml` and with `on.toml`. Then lint `b.md`, which holds a PlantUML block with no `@enduml` and a Mermaid block whose front matter never closes, with `on.toml`.

```sh
. "$JLIB"
cd "$JROOT/work/j12"
sv_run "unknown off" r.out "$SLOPVAC" lint --config off.toml --json --out r.json u.md
rep r.json
cat "$REP"
sv_run "unknown on" r.out "$SLOPVAC" lint --config on.toml --json --out r.json u.md
rep r.json
cat "$REP"
sv_run "broken on" r.out "$SLOPVAC" lint --config on.toml --json --out r.json b.md
rep r.json
cut -d' ' -f1,2 "$REP"
```

- **Expect:** the run with `off.toml` prints `unknown off exit=2` and two lines, `U diagram-unchecked mermaid 3` and `U diagram-unchecked plantuml 8`. The run with `on.toml` prints `unknown on exit=0` and two lines, `N extract-unsupported mermaid` and `N extract-unsupported plantuml`: two `info` notices, and the run stays complete. The broken run prints `broken on exit=2` and two lines, each `U extract-malformed`.
- **Expect (negative):** the `unknown on` run prints no `U` line. The `broken on` run prints no `N` line and no `F` line.
- **Trace:** `docs/contract/lint-report.md` (an unknown diagram type in a recognized fence is unsupported; a broken diagram of a type slopvac reads is `extract-malformed`).

### S6 -- Refuse stand-alone diagram files {#S6}

- **Do:** name each stand-alone diagram file on the command line (`.drawio`, `.dio`, `.excalidraw`, `.drawio.svg`, `.mmd`, `.puml`). Then lint a directory that holds three of them next to a text file.

```sh
. "$JLIB"
cd "$JROOT/work/j12"
for f in files/f.*; do
  sv_run "$f" r.out "$SLOPVAC" lint "$f"
  grep -o 'error\[input-unsupported\]' r.out
done
rc=0; "$SLOPVAC" lint --json walk > w.json 2> w.err || rc=$?; echo "walk exit=$rc"
"$VENV/bin/python" -c 'import json; d=json.load(open("w.json")); print(d["summary"]["documents"], [x["path"] for x in d["documents"]], d["summary"]["findings"], [x["unchecked"] for x in d["documents"]], d["notices"])'
```

- **Expect:** each of the six named runs prints `files/f.<suffix> exit=2` and one `error[input-unsupported]` line. The directory run prints `walk exit=0`, then `1 ['walk/d.txt'] 0 [[]] []`: the JSON report holds one document, the text file, with no finding, no unchecked entry and no notice for the three diagram files.
- **Expect (negative):** the directory run reports nothing about the three diagram files, and no named run prints a finding.
- **Trace:** `docs/contract/policies.md` (`lint` does not read a standalone diagram file: a named one is `input-unsupported` and exits 2, and a walk skips it).

### S7 -- Lint a PNG with an embedded draw.io source {#S7}

- **Do:** lint `png/flow.drawio.png`, whose draw.io source holds a node `n1` labelled `We leverage a robust parser` and a node `n2` labelled `Output`. Run it with the default config in the JSON form and in the SARIF form.

```sh
. "$JLIB"
cd "$JROOT/work/j12"
sv_run "drawio json" r.out "$SLOPVAC" lint --json --out r.json png/flow.drawio.png
rep r.json
grep 'slop-lexicon' "$REP"
sv_run "drawio sarif" s.out "$SLOPVAC" lint --sarif --out s.sarif png/flow.drawio.png
"$VENV/bin/python" - <<'EOF'
import json
results = json.load(open("s.sarif"))["runs"][0]["results"]
print(len(results))
for res in results:
    loc = res["locations"][0]
    print(res["ruleId"], loc["physicalLocation"]["artifactLocation"]["uri"], loc["logicalLocations"][0]["fullyQualifiedName"], "region" in loc["physicalLocation"])
EOF
```

- **Expect:** both runs exit 1. The JSON report holds `F core:prose-inflation.slop-lexicon 1:4 drawio/Page-1/node[n1] leverage` and `F core:prose-inflation.slop-lexicon 1:15 drawio/Page-1/node[n1] robust`: the line and column count inside the label, and the locator names the page and the node. The SARIF run prints `3`, the number of results, then three lines in the order of the JSON findings. Each line has the file `png/flow.drawio.png`, the locator `drawio/Page-1/node[n1]` and `False` for a `region`: `core:prose-craft.first-person-plural`, `core:prose-inflation.slop-lexicon` and `core:prose-inflation.slop-lexicon`. The step does not remove a duplicate line, so a doubled finding would show.
- **Expect (negative):** no finding names the locator of node `n2`, and no line reports an offset into the PNG file as its line or column.
- **Trace:** `docs/guides/binary-inputs.md` (PNG diagrams, Where a finding points), `docs/contract/positions.md` (Binary hosts).

### S8 -- Lint a PNG with an embedded Excalidraw source {#S8}

- **Do:** lint `png/board.excalidraw.png`, whose Excalidraw source holds a text element `t1` (`We leverage a robust parser`) and a text element `t2` (`Output`).

```sh
. "$JLIB"
cd "$JROOT/work/j12"
sv_run "excalidraw" r.out "$SLOPVAC" lint --json --out r.json png/board.excalidraw.png
rep r.json
grep 'slop-lexicon' "$REP"
```

- **Expect:** `excalidraw exit=1` prints, then `F core:prose-inflation.slop-lexicon 1:4 excalidraw/text[t1] leverage` and `F core:prose-inflation.slop-lexicon 1:15 excalidraw/text[t1] robust`.
- **Expect (negative):** no finding names `excalidraw/text[t2]`.
- **Trace:** `docs/guides/binary-inputs.md` (Excalidraw: the `application/vnd.excalidraw+json` text chunk, text elements).

### S9 -- Lint a PNG with an embedded PlantUML source {#S9}

- **Do:** lint `png/seq.png`, a PNG that holds a `plantuml` text chunk with two messages. Name it on the command line. Then lint the directory `walk2`, which holds `seq.png` next to a text file.

```sh
. "$JLIB"
cd "$JROOT/work/j12"
sv_run "plantuml png" r.out "$SLOPVAC" lint --json --out r.json png/seq.png
rep r.json
grep 'slop-lexicon' "$REP"
sv_run "png walk" w.out "$SLOPVAC" lint walk2
grep -c 'seq.png' w.out || test "$?" -eq 1
```

- **Expect:** `plantuml png exit=1` prints, then `F core:prose-inflation.slop-lexicon 1:4 plantuml.sequence/message[Alice -> Bob] leverage` and `F core:prose-inflation.slop-lexicon 1:15 plantuml.sequence/message[Alice -> Bob] robust`. The directory run prints `png walk exit=0` and a count of `0` for the lines that name `seq.png`.
- **Expect (negative):** no finding names the message `Bob -> Alice`, whose label is `Output`. The directory run does not pick up a bare `.png` with no `.drawio` or `.excalidraw` part in its name.
- **Trace:** `docs/guides/binary-inputs.md` (PlantUML: the `plantuml` text chunk; a walk does not pick a bare `.png`; to lint a PlantUML PNG, name it).

### S10 -- Lint the labels of a PNG source as prose {#S10}

- **Do:** lint the three PNG files with ordinary labels (`long.drawio.png`, `long.excalidraw.png`, `long.png`) with `on.toml`, which turns the `diagram` category on. Each holds the label `We leverage the incoming request from the user and then parse it carefully`. `long.png` holds it as a PlantUML component and as the start of a note.

```sh
. "$JLIB"
cd "$JROOT/work/j12"
bad=0
for f in long.drawio.png long.excalidraw.png long.png; do
  out="r-$f.json"
  rm -f "$out" "$REP"
  sv_run "$f" r.out "$SLOPVAC" lint --config on.toml --json --out "$out" "png/$f"
  if test "$sv_rc" -ne 1; then echo "$f: exit $sv_rc, expected 1"; bad=1; fi
  if ! test -s "$out"; then echo "$f: no report written"; bad=1; continue; fi
  rep "$out"
  cut -d' ' -f1,2,3 "$REP"
  grep -q 'core:prose-inflation.slop-lexicon' "$REP" || { echo "$f: no prose finding"; bad=1; }
  if grep -q 'core:diagram\.' "$REP"; then echo "$f: unexpected diagram finding"; bad=1; fi
  if grep -q '^U ' "$REP"; then echo "$f: unexpected U line"; bad=1; fi
done
test "$bad" -eq 0
```

- **Expect:** each run prints at least one `F core:prose-inflation.slop-lexicon` line for `leverage`, and exits 1.
- **Expect (negative):** no run prints a `core:diagram.` finding, and no run prints a `U` line, in particular no `diagram-unchecked`. The labels of a PNG are prose segments, and the `diagram` category reads fenced blocks only.
- **Trace:** `docs/contract/policies.md` (Diagrams), `docs/guides/binary-inputs.md` (slopvac lints the extracted labels as prose, with the same rules as a Markdown file). Whether the diagram rules should also read a PNG source is JV-0011, open.

### S11 -- Turn on one diagram rule {#S11}

- **Do:** lint `m.md` and `p.md` with a config that turns the `diagram` category off and turns on only `core:diagram.label-run-on` in `[rules]`.

```sh
. "$JLIB"
cd "$JROOT/work/j12"
printf 'schema_version = 3\n\n[categories]\ndiagram = "off"\n\n[rules]\n"core:diagram.label-run-on" = "warning"\n' > one.toml
sv_run "one rule mermaid" r.out "$SLOPVAC" lint --config one.toml --json --out r.json m.md
rep r.json
cut -d' ' -f1-3 "$REP"
sv_run "one rule plantuml" r.out "$SLOPVAC" lint --config one.toml --json --out r.json p.md
rep r.json
cut -d' ' -f1-3 "$REP"
```

- **Expect:** `one rule mermaid exit=0` and the one line `F core:diagram.label-run-on 5:5`. `one rule plantuml exit=0` and the one line `F core:diagram.label-run-on 5:12`: the long note of `p.md` gives no `core:diagram.note-long` finding, because that rule is off with its category.
- **Expect (negative):** neither run prints a `U` line: one active diagram rule reads each fence, so no fence is `diagram-unchecked`.
- **Trace:** `docs/contract/policies.md` (Diagrams: a fence that an active rule reads adds no `diagram-unchecked`), `docs/reference/rules.md` (`core:diagram.label-run-on`, `core:diagram.note-long`).

### S12 -- Read a PNG that holds no source, or the wrong one {#S12}

- **Do:** lint the PNG fixtures one by one, each named on the command line, and read the JSON report. The fixtures are a bare `plain.png` with no source, and an `empty.drawio.png` that promises a source and holds none. They also include a copy of the draw.io PNG that is named `.excalidraw.png`, and `by-content.png`, a bare `.png` that holds a draw.io source.

```sh
. "$JLIB"
cd "$JROOT/work/j12"
cp png/flow.drawio.png png/mis.excalidraw.png
for f in plain.png empty.drawio.png mis.excalidraw.png by-content.png; do
  sv_run "$f" r.out "$SLOPVAC" lint --json --out r.json "png/$f"
  rep r.json
  cut -d' ' -f1-3 "$REP"
done
```

- **Expect:** `plain.png exit=0` and the one line `N binary-no-source -`: a bare `.png` that a command-line argument selects and that holds no source is an `info` notice, and the run stays complete. `empty.drawio.png exit=2` and the one line `U binary-no-source -`: a name that promises a source turns the missing source into an unchecked entry. `mis.excalidraw.png exit=2` and the same `U binary-no-source -` line: the file name picks the Excalidraw extractor, which finds no Excalidraw source, and the draw.io source in the bytes is not read. `by-content.png exit=1` and the three lines `F core:prose-craft.first-person-plural 1:1`, `F core:prose-inflation.slop-lexicon 1:4` and `F core:prose-inflation.slop-lexicon 1:15`: a bare `.png` that holds a draw.io source is read by its content, the same as `flow.drawio.png`.
- **Expect (negative):** no run reports an offset into the PNG as a line, and the mismatched name does not fall back to the draw.io reader.
- **Trace:** `docs/guides/binary-inputs.md` ("How slopvac finds files": a bare `.png` that selects no source prints `binary-no-source`; a `.drawio.png` or `.excalidraw.png` promises a source, and its absence is a warning on the document and exit 2).

### S13 -- Route a PNG diagram format to a hook {#S13}

- **Do:** map the format `drawio-png` in `[formats]` to a hook that does not read it, and then to the built-in hook that does. Lint `png/flow.drawio.png` with each config.

```sh
. "$JLIB"
cd "$JROOT/work/j12"
printf 'schema_version = 3\n\n[formats]\ndrawio-png = "nosuch:hook"\n' > fmt-bad.toml
printf 'schema_version = 3\n\n[formats]\ndrawio-png = "core:diagrams"\n' > fmt-ok.toml
sv_run "unclaimed" r.out "$SLOPVAC" lint --config fmt-bad.toml png/flow.drawio.png; grep -o '^error\[[a-z0-9-]*\]' r.out
sv_run "core" r.out "$SLOPVAC" lint --config fmt-ok.toml --json --out r.json png/flow.drawio.png
rep r.json
cut -d' ' -f1-3 "$REP"
```

- **Expect:** `unclaimed exit=2` with `error[config-format-unclaimed]`, and the message names the hook `core:diagrams` as the one that reads `drawio-png`. `core exit=1` and the three `F` lines of S7: a mapping to the built-in hook is the default route.
- **Expect (negative):** the refused config lints no document.
- **Trace:** `docs/guides/binary-inputs.md` ("Plugins": a value that names no hook that reads the format stops the run with `config-format-unclaimed` and exit 2), `docs/contract/config.md` section 1.3.3.

### S14 -- Select and disable diagram rules on the command line {#S14}

- **Do:** lint `m.md` with `on.toml`, then with `--category diagram`, with `--category terms`, and with `--disable core:diagram.label-run-on`. Then lint it with `--category diagram` and `off.toml`.

```sh
. "$JLIB"
cd "$JROOT/work/j12"
for opt in "" "--category diagram" "--category terms" "--disable core:diagram.label-run-on"; do
  sv_run "[$opt]" r.out "$SLOPVAC" lint --config on.toml $opt --json --out r.json m.md
  rep r.json
  cut -d' ' -f1-3 "$REP"
done
sv_run "[off.toml, category diagram]" r.out "$SLOPVAC" lint --config off.toml --category diagram --json --out r.json m.md
rep r.json
cut -d' ' -f1-3 "$REP"
```

- **Expect:** `[] exit=0` and `F core:diagram.label-run-on 5:5`. `[--category diagram] exit=0` with the same line. `[--category terms] exit=2` and `U diagram-unchecked mermaid`: the category filter removes the diagram rules, so the fence is unchecked. `[--disable core:diagram.label-run-on] exit=0` and no line: the rule is off and nothing else reports. `[off.toml, category diagram] exit=2` and `U diagram-unchecked mermaid`: `--category` selects among the categories that are on and turns none on.
- **Expect (negative):** no run reports a finding for the label `Parser`.
- **Trace:** `docs/reference/cli.md` (`--category`, `--disable` of `slopvac lint`), `docs/contract/policies.md` (Diagrams).

### S15 -- Compare the locator in the text, the rdjsonl and the checkstyle forms {#S15}

- **Do:** lint `png/flow.drawio.png` in the `text`, `rdjsonl` and `checkstyle` forms, and compare the first finding of each with the JSON report.

```sh
. "$JLIB"
cd "$JROOT/work/j12"
sv_run "json" r.out "$SLOPVAC" lint --json --out r.json png/flow.drawio.png
"$VENV/bin/python" -c 'import json; f=json.load(open("r.json"))["documents"][0]["findings"][1]; print(f["rule_id"], f["line"], f["column"])'
sv_run "text" t.out "$SLOPVAC" lint --format text png/flow.drawio.png; grep 'slop-lexicon' t.out | head -1 | cut -d' ' -f1,3
sv_run "rdjsonl" d.out "$SLOPVAC" lint --format rdjsonl png/flow.drawio.png
"$VENV/bin/python" - <<'EOF'
import json
rows = [json.loads(l) for l in open("d.out") if l.startswith("{")]
r = [x for x in rows if x["code"]["value"] == "core:prose-inflation.slop-lexicon"][0]
print(len(rows), r["location"]["path"], r["location"]["range"]["start"], r["original_output"])
EOF
sv_run "checkstyle" c.out "$SLOPVAC" lint --format checkstyle png/flow.drawio.png
grep -c 'png/flow.drawio.png!drawio/Page-1/node\[n1\]:1:4' c.out
```

- **Expect:** `json exit=1` and `core:prose-inflation.slop-lexicon 1 4`. `text exit=1` and `png/flow.drawio.png!drawio/Page-1/node[n1]:1:4 core:prose-inflation.slop-lexicon`: the text form writes the locator and the local position after the file name. `rdjsonl exit=1` and the line `3 png/flow.drawio.png {'column': 1, 'line': 1} png/flow.drawio.png!drawio/Page-1/node[n1]:1:4`: three rows, the location is the file at line 1 and column 1 (a binary file has no line of its own), and `original_output` carries the locator with the local position. `checkstyle exit=1` and the count `1`: the message of the finding holds the same locator.
- **Expect (negative):** no form reports the local position of the label as a line or column of the PNG file.
- **Trace:** `docs/guides/binary-inputs.md` ("Where a finding points": the local line and column count in the extracted text of the unit; SARIF gives no region), `docs/contract/positions.md` (Binary hosts). The general lint journeys J02 and J03 cover the input, report, gate and fix options for every format; this journey does not repeat them.

## Success criteria

- SC1: S1 and the `off` runs of S3 and S4 print exit 2 with one `diagram-unchecked` line for each diagram fence (1, 2 and 2 lines). Both runs of S2 and the `on` runs of S3 and S4 print exit 0.
- SC2: S2 and S3 report 3 findings whose line and column point at the label or note text (`5:5`, `5:12` and `8:23`).
- SC3: S5 exits 2 for two unsupported fences with `off.toml`, exits 0 for them with `on.toml` and two `extract-unsupported` notices, and exits 2 for two broken fences with two `extract-malformed` entries.
- SC4: S6 exits 2 for each of the 6 named diagram files and exits 0 for the directory with 1 document.
- SC5: S7, S8 and S9 each report findings whose locator names the diagram element (`drawio/Page-1/node[n1]`, `excalidraw/text[t1]`, `plantuml.sequence/message[Alice -> Bob]`), with no finding for the `Output` label.
- SC6: S10 reports prose findings for the labels of 3 PNG sources, with no diagram finding and no `diagram-unchecked` entry.
- SC7: S11 gives exactly 1 finding per document from the one rule it turns on, and 0 `diagram-unchecked` entries.
- SC8: S12 gives 1 `N binary-no-source` for a bare PNG and 2 `U binary-no-source` for the names that promise a source. S13 refuses an unclaimed hook with `config-format-unclaimed`. S14 changes the result of 1 fence in 4 of 5 option sets as documented, and S15 gives the same locator in the `text`, `rdjsonl` and `checkstyle` forms.

## Known gaps

- G1: The directory-walk rule for a `.drawio.png` and a `.excalidraw.png` file is a step of J13, not of this journey. The maintainer has not confirmed this split.
- G2: No step runs the judgement rules of `core:diagram` (`over-explained`, `note-needed`, `prose-restates`). They call a model provider, and this campaign makes no provider call. A maintainer has not confirmed this gap.
- G3: Mermaid and PlantUML fences inside other host formats (MDX, reStructuredText, HTML) are not run. A maintainer has not confirmed this gap.
- G4: The documents disagree on stand-alone diagram files. `docs/contract/policies.md` says a named diagram file is `input-unsupported` (step S6 asserts that). `docs/contract/lint-report.md` says a `.drawio.svg` file with no source is `extract-malformed`, and `docs/contract/plugin-protocol.md` says the diagram checker reads a `.drawio.svg` file. A maintainer has to decide which text is right. The question is open and unconfirmed.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
- **Δ2** 2026-12-29 · S1 to S5, S7, S11 to S15 · behavior-change
  The diagram rules are on by default, so a fence is read without a config. The `off.toml` fixture turns the category off and keeps `diagram-unchecked` covered. `core:orwell.unsupported-evaluative` merged into `core:prose-inflation.slop-lexicon`, so each PNG fixture gives 3 findings, not 4.
  Evidence: PR #1763, `docs/reference/rules.md` · by: rc.13 cut sweep (intent-gated)
