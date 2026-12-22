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


REPORTER_MANIFEST = """schema_version = 3
id = "rep"
version = "1.0.0"
slopvac_api = 1
kind = "code"
[provides]
[plugin]
command = "bin/render"
args = []
network = false
hooks = [{ kind = "reporter", id = "table" }]
features = { required = [], optional = [] }
"""

# Renders one `R <rule> <locator>` line per finding of the report.
REPORTER_SCRIPT = EXT_SCRIPT.split("def send(obj):")[0] + r"""def send(obj):
    body = json.dumps(obj).encode()
    out.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    out.flush()
INIT = {"protocolVersion": 1, "pluginInfo": {"name": "rep", "version": "1.0.0"},
        "capabilities": {"hooks": [{"kind": "reporter", "id": "table"}],
                         "features": {"required": [], "optional": []}, "requiresNetwork": False},
        "limits": {"maxMessageBytes": 1048576, "maxBatchDocuments": 64, "maxInFlight": 4}}
while True:
    msg = read()
    if msg is None or msg.get("method") == "exit":
        sys.exit(0)
    id_, method = msg.get("id"), msg.get("method")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": id_, "result": INIT})
    elif method == "reporter/render":
        lines = []
        for doc in msg["params"]["report"].get("documents", []):
            for f in doc.get("findings", []):
                lines.append("R %s %s" % (f["rule_id"], f.get("origin", {}).get("locator", "-")))
        send({"jsonrpc": "2.0", "id": id_, "result": {"output": "\n".join(lines) + "\n", "media_type": "text/plain"}})
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": id_, "result": None})
    elif id_ is not None:
        send({"jsonrpc": "2.0", "id": id_, "error": {"code": -32601, "message": "unknown method"}})
"""


def reporter(out: Path) -> None:
    """Write the code plugin `rep` into `out`: a reporter hook `table` that lists rule and locator."""
    (out / "bin").mkdir(parents=True, exist_ok=True)
    (out / "slopvac-plugin.toml").write_text(REPORTER_MANIFEST)
    script = out / "bin" / "render"
    script.write_text(REPORTER_SCRIPT)
    script.chmod(0o755)
    (out / ".slopvac-exec").write_text("bin/render\n")


WML = "application/vnd.openxmlformats-officedocument.wordprocessingml."
PLAIN_TYPES = {
    "docx": WML + "document.main+xml",
    "pptx": PML + "presentation.main+xml",
    "xlsx": SML + "sheet.main+xml",
}
MAIN_TYPES = {
    "docm": ("docx", "application/vnd.ms-word.document.macroEnabled.main+xml"),
    "dotx": ("docx", WML + "template.main+xml"),
    "dotm": ("docx", "application/vnd.ms-word.template.macroEnabledTemplate.main+xml"),
    "pptm": ("pptx", "application/vnd.ms-powerpoint.presentation.macroEnabled.main+xml"),
    "ppsx": ("pptx", PML + "slideshow.main+xml"),
    "ppsm": ("pptx", "application/vnd.ms-powerpoint.slideshow.macroEnabled.main+xml"),
    "potx": ("pptx", PML + "template.main+xml"),
    "potm": ("pptx", "application/vnd.ms-powerpoint.template.macroEnabled.main+xml"),
    "xlsm": ("xlsx", "application/vnd.ms-excel.sheet.macroEnabled.main+xml"),
    "xltx": ("xlsx", SML + "template.main+xml"),
    "xltm": ("xlsx", "application/vnd.ms-excel.template.macroEnabled.main+xml"),
}


def _patch(
    src: Path,
    dst: Path,
    add: dict[str, str] | None = None,
    replace: dict[str, tuple[str, str]] | None = None,
    ct: str = "",
    rels: dict[str, str] | None = None,
) -> None:
    """Copy the ZIP package src to dst with parts added, text replaced and entries appended.

    replace maps a member to (old, new) and fails when old is absent. ct is appended to
    `[Content_Types].xml` and each rels entry to the named relationships part.
    """
    add, replace, rels = add or {}, replace or {}, rels or {}
    with zipfile.ZipFile(src) as zin, zipfile.ZipFile(dst, "w", zipfile.ZIP_DEFLATED) as zout:
        for info in zin.infolist():
            data = zin.read(info.filename).decode("utf-8")
            if info.filename == "[Content_Types].xml" and ct:
                data = data.replace("</Types>", ct + "</Types>")
            if info.filename in rels:
                data = data.replace("</Relationships>", rels[info.filename] + "</Relationships>")
            if info.filename in replace:
                old, new = replace[info.filename]
                if old not in data:
                    raise ValueError(f"{info.filename}: {old!r} not found")
                data = data.replace(old, new, 1)
            zout.writestr(info, data, compress_type=info.compress_type)
        for name, body in add.items():
            if name not in zin.namelist():
                zout.writestr(name, body)


def variants(out: Path) -> None:
    """Write one package per macro-enabled, template and slide-show suffix, and the odd packages.

    Each Open XML variant is the plain fixture with only the main content type changed. The
    ODF templates carry the template mimetype. strict.docx has the strict relationship type,
    and enc.odt holds an encrypted entry in its manifest.
    """
    plain = {"docx": docx, "pptx": pptx, "xlsx": xlsx}
    for suffix, (base, new) in MAIN_TYPES.items():
        plain[base](out / f"base.{base}")
        _patch(out / f"base.{base}", out / f"v.{suffix}", replace={"[Content_Types].xml": (PLAIN_TYPES[base], new)})
    for base in ("docx", "pptx", "xlsx"):
        (out / f"base.{base}").unlink()
    for suffix, kind, body in (("otp", "presentation", odp), ("ots", "spreadsheet", ods), ("ott", "text", odt)):
        body(out / f"plain.{suffix}")
        mime = ODF_MIME + kind
        _patch(out / f"plain.{suffix}", out / f"v.{suffix}", replace={"mimetype": (mime, mime + "-template")})
        (out / f"plain.{suffix}").unlink()
    docx(out / "plain.docx")
    strict = "http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument"
    _patch(out / "plain.docx", out / "strict.docx", replace={"_rels/.rels": (RT + "officeDocument", strict)})
    (out / "plain.docx").unlink()
    odt(out / "plain.odt")
    enc = (
        '<manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml">'
        '<manifest:encryption-data manifest:checksum-type="SHA1/1K" manifest:checksum="AAAA">'
        '<manifest:algorithm manifest:algorithm-name="Blowfish CFB" manifest:initialisation-vector="AAAA"/>'
        '<manifest:key-derivation manifest:key-derivation-name="PBKDF2" manifest:iteration-count="1024" manifest:salt="AAAA"/>'
        "</manifest:encryption-data></manifest:file-entry>"
    )
    plain_manifest = '<manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>'
    _patch(
        out / "plain.odt",
        out / "enc.odt",
        replace={"META-INF/manifest.xml": (plain_manifest, enc), "content.xml": ("<office:document-content", "\x01 not xml<office:document-content")},
    )
    (out / "plain.odt").unlink()


def deep(out: Path) -> None:
    """Write deep.docx, whose body nests 300 elements, past the limit of 256 levels."""
    docx(out / "plain.docx")
    nest = "<w:sdt>" * 300 + "</w:sdt>" * 300
    _patch(out / "plain.docx", out / "deep.docx", replace={"word/document.xml": ("<w:body>", "<w:body>" + nest)})
    (out / "plain.docx").unlink()


def parts(out: Path) -> None:
    """Write one fixture per extractor with the parts that office() leaves out (guide, Parts that are linted)."""
    docx(out / "plain.docx")
    box = (
        '<w:r><w:pict xmlns:v="urn:schemas-microsoft-com:vml"><v:shape><v:textbox><w:txbxContent>'
        + _wp("The box is seamless.")
        + "</w:txbxContent></v:textbox></v:shape></w:pict></w:r>"
    )
    _patch(
        out / "plain.docx",
        out / "box.docx",
        replace={"word/document.xml": ("The parser is robust.</w:t></w:r>", "The parser is robust.</w:t></w:r>" + box)},
    )
    (out / "plain.docx").unlink()
    pptx(out / "plain.pptx")
    mod_ns = 'xmlns:p188="http://schemas.microsoft.com/office/powerpoint/2018/8/main" xmlns:a="' + NS_A + '"'
    modern = (
        XML + f"<p188:cmLst {mod_ns}>"
        '<p188:cm id="1" authorId="a"><p188:replyLst><p188:reply id="2" authorId="a"><p188:txBody><a:bodyPr/>'
        "<a:p><a:r><a:t>The reply is delve.</a:t></a:r></a:p></p188:txBody></p188:reply></p188:replyLst>"
        "<p188:txBody><a:bodyPr/><a:p><a:r><a:t>The remark is cutting-edge.</a:t></a:r></a:p></p188:txBody></p188:cm></p188:cmLst>"
    )
    legacy_reply = (
        '<p:cm authorId="0" idx="2"><p:pos x="0" y="0"/><p:text>The legacy reply is robust.</p:text></p:cm></p:cmLst>'
    )
    table = (
        '<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="7" name="T"/><p:cNvGraphicFramePr/><p:nvPr/>'
        '</p:nvGraphicFramePr><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl>'
        "<a:tr><a:tc><a:txBody><a:bodyPr/><a:p><a:r><a:t>The cell is robust.</a:t></a:r></a:p></a:txBody></a:tc></a:tr>"
        "</a:tbl></a:graphicData></a:graphic></p:graphicFrame>"
    )
    group = (
        '<p:grpSp><p:nvGrpSpPr><p:cNvPr id="20" name="G"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>'
        + _sp("The group is seamless.", sid=21)
        + "</p:grpSp>"
    )
    handout = _slide("handoutMaster", _sp("The handout is delve.", sid=3))
    _patch(
        out / "plain.pptx",
        out / "parts.pptx",
        add={"ppt/comments/modernComment_1.xml": modern, "ppt/handoutMasters/handoutMaster1.xml": handout},
        replace={
            "ppt/slides/slide1.xml": ("</p:spTree>", table + group + "</p:spTree>"),
            "ppt/comments/comment1.xml": ("</p:cmLst>", legacy_reply),
        },
        ct=(
            '<Override PartName="/ppt/comments/modernComment_1.xml" ContentType="application/vnd.ms-powerpoint.comments+xml"/>'
            f'<Override PartName="/ppt/handoutMasters/handoutMaster1.xml" ContentType="{PML}handoutMaster+xml"/>'
        ),
        rels={
            "ppt/slides/_rels/slide1.xml.rels": (
                '<Relationship Id="rId9" Type="http://schemas.microsoft.com/office/2018/10/relationships/comments" '
                'Target="../comments/modernComment_1.xml"/>'
            ),
            "ppt/_rels/presentation.xml.rels": (
                f'<Relationship Id="rId9" Type="{RT}handoutMaster" Target="handoutMasters/handoutMaster1.xml"/>'
            ),
        },
    )
    (out / "plain.pptx").unlink()
    xlsx(out / "plain.xlsx")
    tc = "http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments"
    thread = (
        XML + f'<ThreadedComments xmlns="{tc}">'
        '<threadedComment ref="A1" dT="2024-01-01T00:00:00.00" personId="{P}" id="{T1}"><text>The thread is delve.</text></threadedComment>'
        '<threadedComment ref="A1" dT="2024-01-01T00:00:00.00" personId="{P}" id="{T2}" parentId="{T1}"><text>The thread reply is robust.</text></threadedComment>'
        "</ThreadedComments>"
    )
    c_ns = "http://schemas.openxmlformats.org/drawingml/2006/chart"
    chart = (
        XML + f'<c:chartSpace xmlns:c="{c_ns}" xmlns:a="{NS_A}"><c:chart>'
        '<c:title><c:tx><c:rich><a:bodyPr/><a:p><a:r><a:t>The chart is seamless.</a:t></a:r></a:p></c:rich></c:tx></c:title>'
        '<c:plotArea><c:layout/><c:catAx><c:axId val="1"/><c:title><c:tx><c:rich><a:bodyPr/><a:p><a:r>'
        "<a:t>The axis is cutting-edge.</a:t></a:r></a:p></c:rich></c:tx></c:title><c:crossAx val=\"2\"/></c:catAx>"
        "</c:plotArea></c:chart></c:chartSpace>"
    )
    frame = (
        '<xdr:twoCellAnchor><xdr:graphicFrame macro=""><xdr:nvGraphicFramePr><xdr:cNvPr id="9" name="Chart 9"/>'
        '<xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm/><a:graphic>'
        f'<a:graphicData uri="{c_ns}"><c:chart xmlns:c="{c_ns}" xmlns:r="{NS_R}" r:id="rId1"/></a:graphicData></a:graphic>'
        "</xdr:graphicFrame></xdr:twoCellAnchor>"
    )
    _patch(
        out / "plain.xlsx",
        out / "parts.xlsx",
        add={
            "xl/threadedComments/threadedComment1.xml": thread,
            "xl/charts/chart1.xml": chart,
            "xl/drawings/_rels/drawing1.xml.rels": _rels([("rId1", "chart", "../charts/chart1.xml")]),
        },
        replace={"xl/drawings/drawing1.xml": ("</xdr:wsDr>", frame + "</xdr:wsDr>")},
        ct=(
            '<Override PartName="/xl/threadedComments/threadedComment1.xml" ContentType="application/vnd.ms-excel.threadedcomments+xml"/>'
            '<Override PartName="/xl/charts/chart1.xml" ContentType="application/vnd.openxmlformats-officedocument.drawingml.chart+xml"/>'
        ),
        rels={
            "xl/worksheets/_rels/sheet1.xml.rels": (
                '<Relationship Id="rId9" Type="http://schemas.microsoft.com/office/2017/10/relationships/threadedComment" '
                'Target="../threadedComments/threadedComment1.xml"/>'
            )
        },
    )
    (out / "plain.xlsx").unlink()
    odt(out / "plain.odt")
    frame_odt = (
        "<draw:frame><draw:text-box><text:p>The box is seamless.</text:p></draw:text-box></draw:frame>"
    )
    _patch(
        out / "plain.odt",
        out / "box.odt",
        replace={"content.xml": ("<text:p>Kept text. ", "<text:p>" + frame_odt + "Kept text. ")},
    )
    (out / "plain.odt").unlink()
    odp(out / "plain.odp")
    decl = (
        '<presentation:header-decl presentation:name="hdr1">The header is robust.</presentation:header-decl>'
        '<presentation:footer-decl presentation:name="ftr1">The footer is seamless.</presentation:footer-decl>'
    )
    _patch(
        out / "plain.odp",
        out / "decl.odp",
        replace={"content.xml": ("<office:presentation>", "<office:presentation>" + decl)},
    )
    (out / "plain.odp").unlink()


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
    if len(sys.argv) != 3 or sys.argv[1] not in ("diagrams", "office", "invalid", "extractor", "reporter", "variants", "deep", "parts", "report"):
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
    {"diagrams": diagrams, "office": office, "invalid": invalid, "extractor": extractor, "reporter": reporter, "variants": variants, "deep": deep, "parts": parts}[sys.argv[1]](target)
    return 0


if __name__ == "__main__":
    sys.exit(main())
