#!/usr/bin/env python3
"""Fixture and report helper for the journeys J12 and J13.

Usage:
  jfixtures.py diagrams DIR   write the PNG diagram fixtures into DIR
  jfixtures.py office DIR     write the Office and OpenDocument fixtures into DIR
  jfixtures.py invalid DIR    write files that name one format and hold other bytes into DIR
  jfixtures.py extractor DIR  write a code plugin `ext` into DIR, with a `binary-extractor` hook `office` for docx
  jfixtures.py report FILE    summarize the JSON of `slopvac lint --json --out FILE`
  jfixtures.py selftest       check that `report` rejects malformed JSON; exit 1 if not

Standard library only. Each text part holds one short sentence with a word
that the slop lexicon flags, so a finding names the part that holds it.
`report` prints one line per unchecked entry (`U code kind line`), notice
(`N code kind`) and finding (`F rule line:column locator matched`), sorted by
locator, line, column and rule. The kind is `data.kind`, else `data.format`.
It exits 2 and prints no line when a value has another shape or type.
"""

import json
import struct
import sys
import tempfile
import urllib.parse
import zipfile
import zlib
from pathlib import Path
from typing import TypeVar

T = TypeVar("T")

NS_W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
NS_REL = "http://schemas.openxmlformats.org/package/2006/relationships"
NS_R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
NS_CT = "http://schemas.openxmlformats.org/package/2006/content-types"
XML = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
RT = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/"


def _chunk(kind: bytes, data: bytes) -> bytes:
    crc = zlib.crc32(kind + data) & 0xFFFFFFFF
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", crc)


def png(keyword: str | None = None, value: str = "") -> bytes:
    """A 1x1 grey PNG, with one tEXt chunk when a keyword is given."""
    out = b"\x89PNG\r\n\x1a\n"
    out += _chunk(b"IHDR", struct.pack(">IIBBBBB", 1, 1, 8, 0, 0, 0, 0))
    if keyword is not None:
        out += _chunk(b"tEXt", keyword.encode("latin-1") + b"\0" + value.encode("latin-1"))
    out += _chunk(b"IDAT", zlib.compress(b"\x00\x00"))
    return out + _chunk(b"IEND", b"")


DRAWIO = (
    '<mxfile><diagram name="Page-1"><mxGraphModel><root><mxCell id="0"/>'
    '<mxCell id="1" parent="0"/>'
    '<mxCell id="n1" value="We leverage a robust parser" vertex="1" parent="1">'
    '<mxGeometry as="geometry"/></mxCell>'
    '<mxCell id="n2" value="Output" vertex="1" parent="1"><mxGeometry as="geometry"/></mxCell>'
    "</root></mxGraphModel></diagram></mxfile>"
)
EXCALIDRAW = (
    '{"type":"excalidraw","version":2,"elements":[{"type":"text","id":"t1",'
    '"text":"We leverage a robust parser","originalText":"We leverage a robust parser"},'
    '{"type":"text","id":"t2","text":"Output","originalText":"Output"}]}'
)
PLANTUML = "@startuml\nAlice -> Bob : We leverage a robust parser\nBob -> Alice : Output\n@enduml\n"


LONG = "We leverage the incoming request from the user and then parse it carefully"


def diagrams(out: Path) -> None:
    """Write the PNG fixtures. Only a name that ends in .png holds a source or none."""
    drawio = urllib.parse.quote(DRAWIO)
    (out / "flow.drawio.png").write_bytes(png("mxfile", drawio))
    (out / "board.excalidraw.png").write_bytes(png("application/vnd.excalidraw+json", EXCALIDRAW))
    (out / "seq.png").write_bytes(png("plantuml", PLANTUML))
    (out / "by-content.png").write_bytes(png("mxfile", drawio))
    (out / "plain.png").write_bytes(png())
    (out / "empty.drawio.png").write_bytes(png())
    (out / "empty.excalidraw.png").write_bytes(png())
    (out / "broken.png").write_bytes(png("plantuml", PLANTUML)[:-20])
    long_drawio = urllib.parse.quote(DRAWIO.replace("We leverage a robust parser", LONG))
    (out / "long.drawio.png").write_bytes(png("mxfile", long_drawio))
    long_excalidraw = EXCALIDRAW.replace("We leverage a robust parser", LONG)
    (out / "long.excalidraw.png").write_bytes(png("application/vnd.excalidraw+json", long_excalidraw))
    long_plantuml = f'@startuml\ncomponent "{LONG}" as A\nnote right of A: {LONG} and why\n@enduml\n'
    (out / "long.png").write_bytes(png("plantuml", long_plantuml))


def _zip(path: Path, members: dict[str, str]) -> None:
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, body in members.items():
            z.writestr(name, body)


def _ooxml(path: Path, main: str, main_ct: str, parts: dict[str, str], extra_ct: str = "") -> None:
    cts = (
        XML + f'<Types xmlns="{NS_CT}">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        f'<Override PartName="/{main}" ContentType="{main_ct}"/>{extra_ct}</Types>'
    )
    rels = (
        XML + f'<Relationships xmlns="{NS_REL}">'
        f'<Relationship Id="rId1" Type="{RT}officeDocument" Target="{main}"/></Relationships>'
    )
    _zip(path, {"[Content_Types].xml": cts, "_rels/.rels": rels, main: parts.pop(main), **parts})


def _rels(items: list[tuple[str, str, str]]) -> str:
    body = "".join(
        f'<Relationship Id="{i}" Type="{RT}{t}" Target="{target}"/>' for i, t, target in items
    )
    return XML + f'<Relationships xmlns="{NS_REL}">{body}</Relationships>'


def _wp(text: str) -> str:
    return f"<w:p><w:r><w:t>{text}</w:t></w:r></w:p>"


def docx(path: Path, clean: bool = False) -> None:
    doc = (
        XML + f'<w:document xmlns:w="{NS_W}" xmlns:r="{NS_R}"><w:body>'
        + _wp("The parser is robust.")
        + '<w:p><w:r><w:t xml:space="preserve">Kept text. </w:t></w:r>'
        "<w:ins w:id=\"1\" w:author=\"a\"><w:r><w:t>The loop is seamless.</w:t></w:r></w:ins>"
        '<w:del w:id="2" w:author="a"><w:r><w:delText>We delve into the loop.</w:delText></w:r></w:del></w:p>'
        '<w:sectPr><w:headerReference w:type="default" r:id="rId4"/></w:sectPr></w:body></w:document>'
    )
    note = (
        XML + f'<w:footnotes xmlns:w="{NS_W}"><w:footnote w:id="1">'
        + _wp("The note is cutting-edge.")
        + "</w:footnote></w:footnotes>"
    )
    comments = (
        XML + f'<w:comments xmlns:w="{NS_W}"><w:comment w:id="0" w:author="a">'
        + _wp("Please delve into this.")
        + "</w:comment></w:comments>"
    )
    header = XML + f'<w:hdr xmlns:w="{NS_W}">' + _wp("The header is seamless.") + "</w:hdr>"
    main = "word/document.xml"
    wml = "application/vnd.openxmlformats-officedocument.wordprocessingml."
    ct = (
        f'<Override PartName="/word/footnotes.xml" ContentType="{wml}footnotes+xml"/>'
        f'<Override PartName="/word/comments.xml" ContentType="{wml}comments+xml"/>'
        f'<Override PartName="/word/header1.xml" ContentType="{wml}header+xml"/>'
        '<Default Extension="bin" ContentType="application/vnd.openxmlformats-officedocument.oleObject"/>'
    )
    parts = {
        main: doc,
        "word/_rels/document.xml.rels": _rels(
            [
                ("rId2", "footnotes", "footnotes.xml"),
                ("rId3", "comments", "comments.xml"),
                ("rId4", "header", "header1.xml"),
                ("rId5", "oleObject", "embeddings/oleObject1.bin"),
            ]
        ),
        "word/footnotes.xml": note,
        "word/comments.xml": comments,
        "word/header1.xml": header,
        "word/embeddings/oleObject1.bin": "not text",
    }
    if clean:
        body = _wp("The parser reads one file.")
        parts[main] = XML + f'<w:document xmlns:w="{NS_W}"><w:body>{body}</w:body></w:document>'
        for name in ("word/footnotes.xml", "word/comments.xml", "word/header1.xml"):
            del parts[name]
        parts["word/_rels/document.xml.rels"] = _rels([("rId5", "oleObject", "embeddings/oleObject1.bin")])
    _ooxml(path, main, wml + "document.main+xml", parts, ct)


NS_A = "http://schemas.openxmlformats.org/drawingml/2006/main"
NS_P = "http://schemas.openxmlformats.org/presentationml/2006/main"
PML = "application/vnd.openxmlformats-officedocument.presentationml."


def _sp(text: str, placeholder: bool = False, sid: int = 2) -> str:
    ph = '<p:nvPr><p:ph type="title"/></p:nvPr>' if placeholder else "<p:nvPr/>"
    return (
        f'<p:sp><p:nvSpPr><p:cNvPr id="{sid}" name="s"/><p:cNvSpPr/>' + ph + "</p:nvSpPr><p:spPr/>"
        f"<p:txBody><a:bodyPr/><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp>"
    )


def _slide(root: str, *shapes: str, attrs: str = "") -> str:
    return (
        XML + f'<p:{root} xmlns:a="{NS_A}" xmlns:p="{NS_P}" xmlns:r="{NS_R}"{attrs}>'
        "<p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>"
        "<p:grpSpPr/>" + "".join(shapes) + f"</p:spTree></p:cSld></p:{root}>"
    )


def pptx(path: Path) -> None:
    main = "ppt/presentation.xml"
    pres = (
        XML + f'<p:presentation xmlns:a="{NS_A}" xmlns:p="{NS_P}" xmlns:r="{NS_R}">'
        '<p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst>'
        '<p:sldIdLst><p:sldId id="256" r:id="rId2"/><p:sldId id="257" r:id="rId3"/></p:sldIdLst>'
        "</p:presentation>"
    )
    comments = (
        XML + f'<p:cmLst xmlns:p="{NS_P}"><p:cm authorId="0" idx="1"><p:pos x="0" y="0"/>'
        "<p:text>Please delve into this.</p:text></p:cm></p:cmLst>"
    )
    ct = (
        f'<Override PartName="/ppt/slides/slide1.xml" ContentType="{PML}slide+xml"/>'
        f'<Override PartName="/ppt/slides/slide2.xml" ContentType="{PML}slide+xml"/>'
        f'<Override PartName="/ppt/notesSlides/notesSlide1.xml" ContentType="{PML}notesSlide+xml"/>'
        f'<Override PartName="/ppt/slideMasters/slideMaster1.xml" ContentType="{PML}slideMaster+xml"/>'
        f'<Override PartName="/ppt/comments/comment1.xml" ContentType="{PML}comments+xml"/>'
    )
    parts = {
        main: pres,
        "ppt/_rels/presentation.xml.rels": _rels(
            [
                ("rId1", "slideMaster", "slideMasters/slideMaster1.xml"),
                ("rId2", "slide", "slides/slide1.xml"),
                ("rId3", "slide", "slides/slide2.xml"),
            ]
        ),
        "ppt/slides/slide1.xml": _slide("sld", _sp("The slide is robust.")),
        "ppt/slides/slide2.xml": _slide("sld", _sp("The hidden slide is seamless."), attrs=' show="0"'),
        "ppt/slides/_rels/slide1.xml.rels": _rels(
            [
                ("rId1", "notesSlide", "../notesSlides/notesSlide1.xml"),
                ("rId2", "comments", "../comments/comment1.xml"),
            ]
        ),
        "ppt/notesSlides/notesSlide1.xml": _slide("notes", _sp("The note is cutting-edge.")),
        "ppt/comments/comment1.xml": comments,
        "ppt/slideMasters/slideMaster1.xml": _slide(
            "sldMaster", _sp("The master is seamless."), _sp("Placeholder with delve.", True, 3)
        ),
    }
    _ooxml(path, main, PML + "presentation.main+xml", parts, ct)


NS_S = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
SML = "application/vnd.openxmlformats-officedocument.spreadsheetml."


def xlsx(path: Path) -> None:
    main = "xl/workbook.xml"
    book = (
        XML + f'<workbook xmlns="{NS_S}" xmlns:r="{NS_R}"><sheets>'
        '<sheet name="Data" sheetId="1" r:id="rId1"/>'
        '<sheet name="Hid" sheetId="2" state="hidden" r:id="rId2"/></sheets></workbook>'
    )
    strings = (
        XML + f'<sst xmlns="{NS_S}" count="2" uniqueCount="2">'
        "<si><t>Name</t></si><si><t>The cell is robust.</t></si></sst>"
    )
    sheet1 = (
        XML + f'<worksheet xmlns="{NS_S}" xmlns:r="{NS_R}"><sheetData>'
        '<row r="1"><c r="A1" t="s"><v>0</v></c></row>'
        '<row r="4"><c r="B4" t="s"><v>1</v></c><c r="C4"><v>42</v></c>'
        '<c r="D4" t="str"><f>"The formula is seamless."</f><v>The formula is seamless.</v></c></row>'
        "</sheetData>"
        '<dataValidations count="1"><dataValidation type="list" showInputMessage="1" sqref="A1" '
        'promptTitle="Hint" prompt="The prompt is cutting-edge." errorTitle="Bad" '
        'error="The error is seamless."><formula1>"a,b"</formula1></dataValidation></dataValidations>'
        "<headerFooter><oddHeader>The header is delve.</oddHeader></headerFooter>"
        '<drawing r:id="rId2"/><legacyDrawing r:id="rId3"/></worksheet>'
    )
    sheet2 = (
        XML + f'<worksheet xmlns="{NS_S}"><sheetData><row r="1"><c r="A1" t="inlineStr">'
        "<is><t>The hidden cell is robust.</t></is></c></row></sheetData></worksheet>"
    )
    comments = (
        XML + f'<comments xmlns="{NS_S}"><authors><author>a</author></authors><commentList>'
        '<comment ref="B4" authorId="0"><text><r><t>Please delve into this.</t></r></text></comment>'
        "</commentList></comments>"
    )
    drawing = (
        XML + '<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" '
        f'xmlns:a="{NS_A}"><xdr:twoCellAnchor><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="2" name="Box"/>'
        "<xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr/><xdr:txBody><a:bodyPr/>"
        "<a:p><a:r><a:t>The shape is seamless.</a:t></a:r></a:p></xdr:txBody>"
        "</xdr:sp></xdr:twoCellAnchor></xdr:wsDr>"
    )
    ct = (
        f'<Override PartName="/xl/worksheets/sheet1.xml" ContentType="{SML}worksheet+xml"/>'
        f'<Override PartName="/xl/worksheets/sheet2.xml" ContentType="{SML}worksheet+xml"/>'
        f'<Override PartName="/xl/sharedStrings.xml" ContentType="{SML}sharedStrings+xml"/>'
        f'<Override PartName="/xl/comments1.xml" ContentType="{SML}comments+xml"/>'
        '<Override PartName="/xl/drawings/drawing1.xml" '
        'ContentType="application/vnd.openxmlformats-officedocument.drawing+xml"/>'
    )
    parts = {
        main: book,
        "xl/_rels/workbook.xml.rels": _rels(
            [
                ("rId1", "worksheet", "worksheets/sheet1.xml"),
                ("rId2", "worksheet", "worksheets/sheet2.xml"),
                ("rId3", "sharedStrings", "sharedStrings.xml"),
            ]
        ),
        "xl/sharedStrings.xml": strings,
        "xl/worksheets/sheet1.xml": sheet1,
        "xl/worksheets/sheet2.xml": sheet2,
        "xl/worksheets/_rels/sheet1.xml.rels": _rels(
            [("rId2", "drawing", "../drawings/drawing1.xml"), ("rId3", "comments", "../comments1.xml")]
        ),
        "xl/comments1.xml": comments,
        "xl/drawings/drawing1.xml": drawing,
    }
    _ooxml(path, main, SML + "sheet.main+xml", parts, ct)


ODF_NS = (
    'xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" '
    'xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" '
    'xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" '
    'xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" '
    'xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" '
    'xmlns:presentation="urn:oasis:names:tc:opendocument:xmlns:presentation:1.0" '
    'xmlns:dc="http://purl.org/dc/elements/1.1/" office:version="1.3"'
)
ODF_MIME = "application/vnd.oasis.opendocument."


def _odf(path: Path, kind: str, content: str, styles: str = "") -> None:
    mime = ODF_MIME + kind
    manifest = (
        XML + '<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" '
        'manifest:version="1.3">'
        f'<manifest:file-entry manifest:full-path="/" manifest:media-type="{mime}"/>'
        '<manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>'
        "</manifest:manifest>"
    )
    with zipfile.ZipFile(path, "w") as z:
        z.writestr("mimetype", mime, compress_type=zipfile.ZIP_STORED)
        z.writestr("META-INF/manifest.xml", manifest, compress_type=zipfile.ZIP_DEFLATED)
        z.writestr("content.xml", content, compress_type=zipfile.ZIP_DEFLATED)
        if styles:
            z.writestr("styles.xml", styles, compress_type=zipfile.ZIP_DEFLATED)


def odt(path: Path) -> None:
    body = (
        '<text:tracked-changes><text:changed-region text:id="ct2"><text:deletion>'
        "<text:p>We delve into the loop.</text:p></text:deletion></text:changed-region>"
        "</text:tracked-changes>"
        '<text:h text:outline-level="1">The heading is robust.</text:h>'
        "<text:p>Kept text. "
        '<text:change-start text:change-id="ct1"/>The loop is seamless.<text:change-end text:change-id="ct1"/>'
        '<text:change text:change-id="ct2"/>'
        '<office:annotation><dc:creator>a</dc:creator><text:p>Please delve into this.</text:p>'
        "</office:annotation></text:p>"
        "<text:list><text:list-item><text:p>The item is cutting-edge.</text:p></text:list-item></text:list>"
        "<table:table><table:table-row><table:table-cell><text:p>The cell is seamless.</text:p>"
        "</table:table-cell></table:table-row></table:table>"
        '<text:p>Note.<text:note text:note-class="footnote"><text:note-body>'
        "<text:p>The note is robust.</text:p></text:note-body></text:note></text:p>"
    )
    content = XML + f"<office:document-content {ODF_NS}><office:body><office:text>{body}</office:text></office:body></office:document-content>"
    styles = (
        XML + f"<office:document-styles {ODF_NS}><office:master-styles><style:master-page "
        'style:name="Standard"><style:header><text:p>The header is delve.</text:p></style:header>'
        "</style:master-page></office:master-styles></office:document-styles>"
    )
    _odf(path, "text", content, styles)


def odp(path: Path) -> None:
    body = (
        '<draw:page draw:name="p1"><draw:frame><draw:text-box><text:p>The slide is robust.</text:p>'
        "</draw:text-box></draw:frame><presentation:notes><draw:frame><draw:text-box>"
        "<text:p>The note is cutting-edge.</text:p></draw:text-box></draw:frame></presentation:notes>"
        "</draw:page>"
    )
    content = XML + f"<office:document-content {ODF_NS}><office:body><office:presentation>{body}</office:presentation></office:body></office:document-content>"
    _odf(path, "presentation", content)


def ods(path: Path) -> None:
    body = (
        '<table:table table:name="Data"><table:table-row>'
        '<table:table-cell office:value-type="string"><text:p>The cell is robust.</text:p>'
        "<text:p>The second paragraph is seamless.</text:p></table:table-cell>"
        '<table:table-cell office:value-type="float" office:value="42"><text:p>42</text:p></table:table-cell>'
        "</table:table-row></table:table>"
        '<table:table table:name="Hid" table:style-name="ta2"><table:table-row>'
        '<table:table-cell office:value-type="string"><text:p>The hidden cell is delve.</text:p>'
        "</table:table-cell></table:table-row></table:table>"
    )
    hidden = (
        '<office:automatic-styles><style:style style:name="ta2" style:family="table">'
        '<style:table-properties table:display="false"/></style:style></office:automatic-styles>'
    )
    content = (
        XML + f"<office:document-content {ODF_NS}>{hidden}<office:body><office:spreadsheet>{body}"
        "</office:spreadsheet></office:body></office:document-content>"
    )
    _odf(path, "spreadsheet", content)


def office(out: Path) -> None:
    docx(out / "report.docx")
    docx(out / "clean.docx", clean=True)
    pptx(out / "deck.pptx")
    xlsx(out / "sheet.xlsx")
    odt(out / "letter.odt")
    odp(out / "talk.odp")
    ods(out / "table.ods")


def invalid(out: Path) -> None:
    """Write files whose name and bytes disagree, or that slopvac does not read."""
    epub = out / "book.epub"
    with zipfile.ZipFile(epub, "w") as z:
        z.writestr("mimetype", "application/epub+zip", compress_type=zipfile.ZIP_STORED)
        z.writestr("chapter.xhtml", "<html/>", compress_type=zipfile.ZIP_DEFLATED)
    (out / "epub-as.docx").write_bytes(epub.read_bytes())
    (out / "a.pdf").write_bytes(b"%PDF-1.4\n%%EOF\n")
    ole = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1" + bytes(600)
    (out / "ole.docx").write_bytes(ole)
    (out / "ole.odt").write_bytes(ole)
    (out / "text.docx").write_text("This is not a ZIP package.\n", encoding="utf-8")
    docx(out / "source.docx")
    xlsx(out / "sheet-as.docx")
    packed = (out / "source.docx").read_bytes()
    (out / "truncated.docx").write_bytes(packed[: len(packed) // 2])
    (out / "source.docx").unlink()


EXT_MANIFEST = """schema_version = 3
id = "ext"
version = "1.0.0"
slopvac_api = 1
kind = "code"
[provides]
[plugin]
command = "bin/extract"
args = []
network = false
hooks = [{ kind = "binary-extractor", id = "office", formats = ["docx"] }]
features = { required = [], optional = [] }
"""

# One segment per document whatever the bytes hold, so a finding with the locator `ext:1`
# can come only from this hook and never from the built-in reader.
EXT_SCRIPT = r"""#!/usr/bin/env python3
import json, sys
inp, out = sys.stdin.buffer, sys.stdout.buffer
TEXT = "We delve into this matter."
INIT = {"protocolVersion": 1, "pluginInfo": {"name": "ext", "version": "1.0.0"},
        "capabilities": {"hooks": [{"kind": "binary-extractor", "id": "office", "formats": ["docx"]}],
                         "features": {"required": [], "optional": []}, "requiresNetwork": False},
        "limits": {"maxMessageBytes": 1048576, "maxBatchDocuments": 64, "maxInFlight": 4}}
def read():
    n = None
    while True:
        line = inp.readline()
        if not line:
            return None
        line = line.rstrip(b"\r\n")
        if not line:
            break
        key, _, value = line.partition(b":")
        if key.lower() == b"content-length":
            n = int(value)
    return json.loads(inp.read(n))
def send(obj):
    body = json.dumps(obj).encode()
    out.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    out.flush()
while True:
    msg = read()
    if msg is None or msg.get("method") == "exit":
        sys.exit(0)
    id_, method = msg.get("id"), msg.get("method")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": id_, "result": INIT})
    elif method == "binary-extractor/extract":
        results = [{"document": d["id"], "outcome": "extracted", "segments": [{
            "part": "plugin/text", "locator": "ext:1", "span": {"start": 0, "end": len(TEXT)},
            "text": TEXT, "context": "prose", "role": "body"}]} for d in msg["params"]["documents"]]
        send({"jsonrpc": "2.0", "id": id_, "result": {"results": results}})
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": id_, "result": None})
    elif id_ is not None:
        send({"jsonrpc": "2.0", "id": id_, "error": {"code": -32601, "message": "unknown method"}})
"""


def extractor(out: Path) -> None:
    """Write the code plugin `ext` into `out`: an extractor hook for docx with a fixed answer."""
    (out / "bin").mkdir(parents=True, exist_ok=True)
    (out / "slopvac-plugin.toml").write_text(EXT_MANIFEST)
    script = out / "bin" / "extract"
    script.write_text(EXT_SCRIPT)
    script.chmod(0o755)
    (out / ".slopvac-exec").write_text("bin/extract\n")


def _typed(value: object, kind: type[T]) -> bool:
    """True when value has exactly the type, so a bool never passes for an int."""
    return type(value) is kind


def _field(obj: object, key: str, kind: type[T]) -> T:
    if not isinstance(obj, dict) or not _typed(obj.get(key), kind):
        raise ValueError(f"missing or mistyped key {key!r}")
    return obj[key]


def _data(entry: object, *keys: str) -> str:
    """The first of keys that the entry's data object holds, or "-" when none does.

    Every key but `line` holds a string and `line` holds an integer. Any other
    shape raises, so a value of the wrong type never renders like a valid one.
    """
    data = _field(entry, "data", dict) if isinstance(entry, dict) and "data" in entry else None
    if data is None:
        return "-"
    for key in keys:
        if key in data:
            return str(_field(data, key, int if key == "line" else str))
    return "-"


def report(path: Path) -> list[str]:
    doc = json.loads(path.read_text(encoding="utf-8"))
    rows = []
    for entry in _field(doc, "notices", list):
        rows.append((("N", "", 0, 0, ""), f"N {_field(entry, 'code', str)} {_data(entry, 'kind', 'format')}"))
    for item in _field(doc, "documents", list):
        for entry in _field(item, "unchecked", list):
            text = f"U {_field(entry, 'code', str)} {_data(entry, 'kind', 'format')} {_data(entry, 'line')}"
            line = _data(entry, "line")
            rows.append((("U", "", int(line) if line.isdigit() else 0, 0, text), text))
        for found in _field(item, "findings", list):
            has_origin = isinstance(found, dict) and "origin" in found
            locator = _field(_field(found, "origin", dict), "locator", str) if has_origin else "-"
            line = _field(found, "line", int)
            column = _field(found, "column", int)
            matched = _field(found, "matched_text", str).strip() or "-"
            rule = _field(found, "rule_id", str)
            rows.append((("F", locator, line, column, rule), f"F {rule} {line}:{column} {locator} {matched}"))
    return [text for _, text in sorted(rows)]


FINDING = {"rule_id": "r", "line": 3, "column": 1, "matched_text": "x"}
MALFORMED = {
    "line as a string": {"notices": [], "documents": [{"unchecked": [], "findings": [{**FINDING, "line": "3"}]}]},
    "line as a bool": {"notices": [], "documents": [{"unchecked": [], "findings": [{**FINDING, "line": True}]}]},
    "column as a float": {"notices": [], "documents": [{"unchecked": [], "findings": [{**FINDING, "column": 1.0}]}]},
    "unchecked line as a string": {
        "notices": [],
        "documents": [{"unchecked": [{"code": "c", "data": {"kind": "k", "line": "3"}}], "findings": []}],
    },
    "unchecked kind as a number": {
        "notices": [],
        "documents": [{"unchecked": [{"code": "c", "data": {"kind": 3}}], "findings": []}],
    },
    "origin as null": {"notices": [], "documents": [{"unchecked": [], "findings": [{**FINDING, "origin": None}]}]},
    "origin as a string": {"notices": [], "documents": [{"unchecked": [], "findings": [{**FINDING, "origin": "s1"}]}]},
    "origin without a locator": {"notices": [], "documents": [{"unchecked": [], "findings": [{**FINDING, "origin": {}}]}]},
    "notice data as null": {"notices": [{"code": "c", "data": None}], "documents": []},
    "notice data as a list": {"notices": [{"code": "c", "data": []}], "documents": []},
    "documents missing": {"notices": []},
    "not an object": [],
}


def selftest() -> int:
    """Feed every malformed shape to `report` and fail unless each is rejected."""
    with tempfile.TemporaryDirectory() as tmp:
        good = Path(tmp) / "good.json"
        good.write_text(json.dumps({"notices": [], "documents": [{"unchecked": [], "findings": [FINDING, {**FINDING, "origin": {"locator": "p"}}]}]}))
        if report(good) != ["F r 3:1 - x", "F r 3:1 p x"]:
            print("jfixtures selftest: a valid report did not render", file=sys.stderr)
            return 1
        for name, doc in MALFORMED.items():
            bad = Path(tmp) / "bad.json"
            bad.write_text(json.dumps(doc))
            try:
                report(bad)
            except ValueError:
                continue
            print(f"jfixtures selftest: accepted {name}", file=sys.stderr)
            return 1
    print(f"jfixtures selftest: rejected {len(MALFORMED)} malformed reports")
    return 0


def main() -> int:
    if sys.argv[1:] == ["selftest"]:
        return selftest()
    if len(sys.argv) != 3 or sys.argv[1] not in ("diagrams", "office", "invalid", "extractor", "report"):
        print(__doc__, file=sys.stderr)
        return 2
    target = Path(sys.argv[2])
    if sys.argv[1] == "report":
        try:
            lines = report(target)
        except (OSError, ValueError) as err:
            print(f"jfixtures: {err}", file=sys.stderr)
            return 2
        if lines:
            print("\n".join(lines))
        return 0
    target.mkdir(parents=True, exist_ok=True)
    {"diagrams": diagrams, "office": office, "invalid": invalid, "extractor": extractor}[sys.argv[1]](target)
    return 0


if __name__ == "__main__":
    sys.exit(main())
