// The values a hook receives and returns.
//
// Their shapes are the wire types of `protocol.ts`, generated from
// schemas/v3/plugin-protocol.schema.json, with one change: a text span holds JavaScript
// string indices (UTF-16 code units), the offsets `String.prototype.slice` and `indexOf`
// use. The addon converts them to and from the wire's UTF-8 byte offsets. Binary spans stay
// byte offsets into the document's bytes.

import type * as wire from "./protocol";

export type { wire };

/**
 * A half-open range `[start, end)` of string indices into a document's `text`. It must lie
 * inside the text, not split a surrogate pair, and not fall between the CR and LF of a CRLF
 * (positions.md); a span that breaks a rule fails the hook with `internal-error`.
 */
export interface Span {
  start: number;
  end: number;
}

/** One document of a tagger, extractor, fixer or scorer request. */
export type Document = wire.PluginDocument;

/** A finding the user selected, sent to a fixer or a scorer. Its span is in string indices. */
export type Finding = Omit<wire.PluginFinding, "span"> & { span: Span };

/** A context tag from a tagger. */
export type Tag = Omit<wire.Tag, "span"> & { span: Span };

/** A prose segment from an extractor, in source order. */
export type Segment = Omit<wire.Segment, "span"> & { span: Span };

/** An edit from a fixer: it names a selected finding and lies inside that finding's span. */
export type Edit = Omit<wire.FixEdit, "span"> & { span: Span };

/** The output of a reporter. `media_type` defaults to `text/plain`. */
export type Rendered = Omit<wire.RenderResult, "media_type"> & { media_type?: string };

/** The lint report a reporter renders, schema version 3 (the lint-report schema). */
export type Report = wire.RenderParams["report"] & Record<string, unknown>;

/** Settings from the config, for a reporter or a recipe. */
export type Options = Record<string, unknown>;

/** One item of a provider request. */
export type Item = wire.CompleteParams["items"][number];

/** The review task of a provider request. */
export type Task = wire.CompleteParams["task"];

/** A provider's answer for one item. `model` names the model that answered; not empty. */
export interface Completion {
  text: string;
  model: string;
}

/**
 * One file of a recipe plan. The path is relative to the project root. `write` and `merge`
 * carry the file's content, as the contract requires; `remove` needs none.
 */
export type RecipeFile =
  | (Omit<wire.RecipeFile, "action" | "content"> & { action: "write" | "merge"; content: string })
  | (Omit<wire.RecipeFile, "action"> & { action: "remove" });

/** One binary document. `bytes` is the decoded file. */
export type BinaryDocument = Omit<wire.BinaryDocument, "bytes" | "byte_length"> & {
  bytes: Uint8Array;
};

/** A segment of extracted prose. Its span is a byte range into the document's bytes. */
export type BinarySegment = wire.BinarySegment;

/** Content the extractor skipped inside a document it read. */
export type BinaryUnsupported = wire.BinaryUnsupported;

/** The outcome of a binary document the extractor read (section 5.5.4). */
export type BinaryOutcome =
  | { outcome: "extracted"; segments: BinarySegment[]; unsupported?: BinaryUnsupported[] }
  | { outcome: "empty"; unsupported?: BinaryUnsupported[] }
  | { outcome: "no-source" };

/** A budget of section 5.5.5. */
export type BinaryBudget = wire.BinaryBudget;

/** A value, or a Promise of it: every handler may be async. */
export type Awaitable<T> = T | Promise<T>;

/** The view a handler gets of its request and the session. */
export interface Context {
  /** The request id. */
  readonly requestId: number;
  /** Whether the host runs in offline mode. A provider is never called then. */
  readonly offline: boolean;
  /**
   * Whether the host cancelled this request. The driver has then answered it, or answers it
   * with this handler's result, and the handler may stop early. Cancellation is cooperative.
   */
  readonly cancelled: boolean;
  /** Whether the host granted the feature `name`, such as `document-path`. */
  hasFeature(name: string): boolean;
  /** Throw {@link Cancelled} when the host cancelled this request. */
  throwIfCancelled(): void;
}

/** A `tagger` hook: context tags for one document. */
export type TaggerHandler = (doc: Document, ctx: Context) => Awaitable<Tag[]>;
/** An `extractor` hook: prose segments of one document, in source order. */
export type ExtractorHandler = (doc: Document, ctx: Context) => Awaitable<Segment[]>;
/** A `fixer` hook: edits for the selected findings of one document. */
export type FixerHandler = (doc: Document, findings: Finding[], ctx: Context) => Awaitable<Edit[]>;
/** A `scorer` hook: a finite score of 0 or more for one document. */
export type ScorerHandler = (doc: Document, findings: Finding[], ctx: Context) => Awaitable<number>;
/** A `reporter` hook: render one lint report as text. */
export type ReporterHandler = (report: Report, options: Options, ctx: Context) => Awaitable<Rendered>;
/** A `provider` hook: a model's answer for one item. Never called in offline mode. */
export type ProviderHandler = (
  item: Item,
  task: Task,
  model: string,
  ctx: Context,
) => Awaitable<Completion>;
/** A `recipe` hook: the plan of files that set up a harness. It writes nothing itself. */
export type RecipeHandler = (
  harness: string,
  options: Options,
  ctx: Context,
) => Awaitable<RecipeFile[]>;
/** A `binary-extractor` hook: the prose of one binary document. */
export type BinaryExtractorHandler = (
  doc: BinaryDocument,
  ctx: Context,
) => Awaitable<BinaryOutcome>;
