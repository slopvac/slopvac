// A binary extractor plugin with two hooks: `office` reads the text runs of a `.docx` file
// whose entries are stored, and `drawio` reads the labels of a draw.io diagram embedded in a
// PNG `tEXt` chunk. It is the TypeScript port of the Rust SDK's example.
//
// It is small on purpose and reads no compressed entry: a deflated entry goes in the result's
// `unsupported` list, and a deflated main part declines the document as a variant this
// extractor does not handle. A real extractor uses a hardened ZIP and XML reader.
//
// Manifest entries: `{ kind = "binary-extractor", id = "office", formats = ["docx"] }` and
// `{ kind = "binary-extractor", id = "drawio", formats = ["drawio-png"] }`.

import {
  type BinaryOutcome,
  type BinarySegment,
  type BinaryUnsupported,
  Encrypted,
  Malformed,
  Plugin,
  VariantUnsupported,
} from "../src/index";

const CFB = [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1];
const PNG = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
const LOCAL = "PK\x03\x04";
const CENTRAL = "PK\x01\x02";
const END = "PK\x05\x06";
const MAIN = "word/document.xml";

/** The bytes as a string of one character per byte, so string indices are byte offsets. */
function latin1(b: Uint8Array): string {
  let s = "";
  for (let i = 0; i < b.length; i += 8192) {
    s += String.fromCharCode(...b.subarray(i, i + 8192));
  }
  return s;
}

/** The UTF-8 text of `b[start, end)`; malformed UTF-8 is a malformed file. */
function utf8(b: Uint8Array, start: number, end: number): string {
  try {
    return new TextDecoder("utf-8", { fatal: true }).decode(b.subarray(start, end));
  } catch {
    throw new Malformed("invalid UTF-8");
  }
}

function startsWith(b: Uint8Array, prefix: number[]): boolean {
  return prefix.every((byte, i) => b[i] === byte);
}

interface Entry {
  name: string;
  method: number;
  start: number;
  end: number;
}

/** Walk the local file headers up to the central directory. */
function entries(b: Uint8Array, s: string): Entry[] {
  if (!s.includes(END)) {
    throw new Malformed("no end of central directory");
  }
  const view = new DataView(b.buffer, b.byteOffset, b.byteLength);
  const out: Entry[] = [];
  let at = 0;
  try {
    while (s.startsWith(LOCAL, at)) {
      const method = view.getUint16(at + 8, true);
      const size = view.getUint32(at + 18, true);
      const nameLen = view.getUint16(at + 26, true);
      const extraLen = view.getUint16(at + 28, true);
      const nameAt = at + 30;
      const start = nameAt + nameLen + extraLen;
      const end = start + size;
      if (end > b.length) {
        throw new Malformed("entry past the end");
      }
      out.push({ name: utf8(b, nameAt, nameAt + nameLen), method, start, end });
      at = end;
    }
  } catch (e) {
    throw e instanceof Malformed ? e : new Malformed("truncated header");
  }
  if (!s.startsWith(CENTRAL, at)) {
    throw new Malformed("no central directory");
  }
  return out;
}

/** Replace the five predefined XML entities. */
function unescape(text: string): string {
  return text
    .replaceAll("&lt;", "<")
    .replaceAll("&gt;", ">")
    .replaceAll("&quot;", '"')
    .replaceAll("&apos;", "'")
    .replaceAll("&amp;", "&");
}

function outcome(segments: BinarySegment[], unsupported: BinaryUnsupported[]): BinaryOutcome {
  return segments.length === 0
    ? { outcome: "empty", unsupported }
    : { outcome: "extracted", segments, unsupported };
}

function office(b: Uint8Array): BinaryOutcome {
  if (startsWith(b, CFB)) {
    throw new Encrypted("compound file");
  }
  const s = latin1(b);
  if (!s.startsWith(LOCAL)) {
    throw new Malformed("not a ZIP file");
  }
  const all = entries(b, s);
  const rels = all.find((e) => e.name === "_rels/.rels");
  // A Strict Open XML document names its parts in the purl.oclc.org namespaces.
  if (rels !== undefined && s.slice(rels.start, rels.end).includes("purl.oclc.org/o")) {
    throw new VariantUnsupported("strict");
  }
  const unsupported: BinaryUnsupported[] = all
    .filter((e) => {
      const embedded = e.name.startsWith("word/embeddings/") || e.name.startsWith("word/media/");
      return embedded || (e.method !== 0 && e.name !== MAIN);
    })
    .map((e) => ({ part: e.name }));
  const main = all.find((e) => e.name === MAIN);
  if (main === undefined) {
    throw new Malformed("no main part");
  }
  if (main.method !== 0) {
    throw new VariantUnsupported("deflated main part");
  }
  utf8(b, main.start, main.end);
  const xml = s.slice(main.start, main.end);
  const segments: BinarySegment[] = [];
  let rest = 0;
  for (;;) {
    const open = xml.indexOf("<w:t", rest);
    if (open === -1) break;
    const after = xml[open + 4];
    const gtAt = xml.indexOf(">", open);
    if (gtAt === -1) {
      throw new Malformed("unclosed tag");
    }
    const gt = gtAt + 1;
    rest = gt;
    if (after !== ">" && after !== " ") {
      continue; // another element, such as <w:tbl>
    }
    const close = xml.indexOf("</w:t>", gt);
    if (close === -1) {
      throw new Malformed("unclosed text run");
    }
    rest = close;
    const text = unescape(utf8(b, main.start + gt, main.start + close));
    if (text === "") continue;
    segments.push({
      part: MAIN,
      locator: `${MAIN}#w:t[${segments.length + 1}]`,
      span: { start: main.start + gt, end: main.start + close },
      text,
      context: "prose",
      role: "body",
    });
  }
  return outcome(segments, unsupported);
}

/** The `value="..."` labels of the diagram XML at bytes `[base, stop)` of the file. */
function labels(b: Uint8Array, s: string, base: number, stop: number): BinaryOutcome {
  utf8(b, base, stop);
  const xml = s.slice(base, stop);
  const segments: BinarySegment[] = [];
  let rest = 0;
  for (;;) {
    const found = xml.indexOf(' value="', rest);
    if (found === -1) break;
    const at = found + 8;
    const end = xml.indexOf('"', at);
    if (end === -1) {
      throw new Malformed("unclosed value");
    }
    rest = end;
    const text = unescape(utf8(b, base + at, base + end));
    if (text === "") continue;
    segments.push({
      part: "tEXt:mxfile",
      locator: `drawio/label[${segments.length + 1}]`,
      span: { start: base + at, end: base + end },
      text,
      context: "prose",
      role: "label",
    });
  }
  return outcome(segments, []);
}

function drawio(b: Uint8Array): BinaryOutcome {
  if (!startsWith(b, PNG)) {
    throw new Malformed("not a PNG file");
  }
  const s = latin1(b);
  const view = new DataView(b.buffer, b.byteOffset, b.byteLength);
  let at = PNG.length;
  while (at < b.length) {
    if (at + 8 > b.length) {
      throw new Malformed("truncated chunk");
    }
    const len = view.getUint32(at);
    const kind = s.slice(at + 4, at + 8);
    const dataAt = at + 8;
    if (dataAt + len > b.length) {
      throw new Malformed("chunk past the end");
    }
    if (kind === "tEXt" && s.startsWith("mxfile\0", dataAt)) {
      return labels(b, s, dataAt + 7, dataAt + len);
    }
    if (kind === "IEND") break;
    at = dataAt + len + 4;
  }
  return { outcome: "no-source" };
}

new Plugin({ name: "example-binary-extractor", version: "1.0.0" })
  .binaryExtractor("office", ["docx"], (doc) => office(doc.bytes))
  .binaryExtractor("drawio", ["drawio-png"], (doc) => drawio(doc.bytes))
  .run();
