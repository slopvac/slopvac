// The dispatcher: the one function the addon calls, on the JavaScript thread, for each
// handler call. It decodes the input, runs the handler, awaits its result and settles the
// call with the result's JSON or the thrown error's. It never throws back into the addon.

import { Cancelled, encodeThrown, INTERNAL, INTERNAL_ERROR } from "./errors";
import type { NativeCall } from "./native";
import type {
  BinaryExtractorHandler,
  Context,
  Document,
  ExtractorHandler,
  Finding,
  FixerHandler,
  Item,
  Options,
  ProviderHandler,
  RecipeHandler,
  Report,
  ReporterHandler,
  ScorerHandler,
  TaggerHandler,
  Task,
} from "./types";

/** The SDK's diagnostics, by code. Each is fixed text over the hook's declared kind and id,
 * which the driver checked at registration, and never over a value a handler or a document
 * supplies. */
const DIAGNOSTICS = {
  "hook-failed": (hook: Pick<Hook, "kind" | "id">): string =>
    `@slopvac/plugin: the ${hook.kind} hook ${hook.id} failed; answered ${INTERNAL_ERROR.name}\n`,
} as const;

/** A registered hook: its manifest declaration and its handler. */
export type Hook =
  | { kind: "tagger"; id: string; tags: string[]; handler: TaggerHandler }
  | { kind: "extractor"; id: string; suffixes: string[]; handler: ExtractorHandler }
  | { kind: "fixer"; id: string; handler: FixerHandler }
  | { kind: "scorer"; id: string; handler: ScorerHandler }
  | { kind: "reporter"; id: string; handler: ReporterHandler }
  | { kind: "provider"; id: string; handler: ProviderHandler }
  | { kind: "recipe"; id: string; harnesses: string[]; handler: RecipeHandler }
  | { kind: "binary-extractor"; id: string; formats: string[]; handler: BinaryExtractorHandler };

/** The input JSON of each hook kind, as the addon writes it. */
interface Payload {
  document: Document & { format?: string };
  findings: Finding[];
  report: Report;
  options: Options;
  item: Item;
  task: Task;
  model: string;
  harness: string;
}

function context(call: NativeCall): Context {
  return {
    requestId: call.requestId,
    offline: call.offline,
    get cancelled() {
      return call.isCancelled();
    },
    hasFeature: (name) => call.hasFeature(name),
    throwIfCancelled() {
      if (call.isCancelled()) {
        throw new Cancelled();
      }
    },
  };
}

/** What any handler returns. */
type HandlerResult = ReturnType<Hook["handler"]>;

function run(hook: Hook, p: Payload, call: NativeCall, ctx: Context): HandlerResult {
  switch (hook.kind) {
    case "tagger":
    case "extractor":
      return hook.handler(p.document, ctx);
    case "fixer":
    case "scorer":
      return hook.handler(p.document, p.findings, ctx);
    case "reporter":
      return hook.handler(p.report, p.options, ctx);
    case "provider":
      return hook.handler(p.item, p.task, p.model, ctx);
    case "recipe":
      return hook.handler(p.harness, p.options, ctx);
    case "binary-extractor": {
      const { id, format, media_type, path } = p.document;
      const bytes = call.takeBytes() ?? new Uint8Array();
      return hook.handler(
        {
          id,
          format: format as string,
          bytes,
          ...(media_type === undefined ? {} : { media_type }),
          ...(path === undefined ? {} : { path }),
        } as Parameters<BinaryExtractorHandler>[0],
        ctx,
      );
    }
  }
}

/** One line on standard error for a stray throw. It reads nothing of the thrown value: its
 * `name` and `message` can quote document text, and a getter on either can throw. */
function logStray(hook: Hook): void {
  try {
    process.stderr.write(DIAGNOSTICS["hook-failed"](hook));
  } catch {
    // The call is settled already, and standard error is the only place to report to.
  }
}

/** Reject `call` with the JSON of `thrown`, then log a stray throw. Encoding reads the thrown
 * value, which can throw, so any failure there answers `internal-error`; the log comes after
 * the call is settled, so no log failure can leave it unsettled. */
function rejectThrown(call: NativeCall, hook: Hook, thrown: unknown): void {
  let json = INTERNAL;
  try {
    json = encodeThrown(thrown);
  } catch {
    json = INTERNAL;
  }
  call.reject(json);
  if (json === INTERNAL) {
    logStray(hook);
  }
}

/** The dispatcher over `hooks`, indexed as the addon's config lists them. */
export function dispatcher(hooks: readonly Hook[]): (call: NativeCall) => void {
  return (call) => {
    const hook = hooks[call.hook];
    if (hook === undefined) {
      call.reject(INTERNAL);
      return;
    }
    const settle = (thrown: unknown): void => rejectThrown(call, hook, thrown);
    let result: HandlerResult;
    try {
      const payload = JSON.parse(call.payload) as Payload;
      result = run(hook, payload, call, context(call));
    } catch (thrown) {
      settle(thrown);
      return;
    }
    Promise.resolve(result).then(
      (value) => {
        let json: string | undefined;
        try {
          json = JSON.stringify(value);
        } catch (thrown) {
          settle(thrown);
          return;
        }
        // `undefined` has no JSON; the addon refuses the empty answer as a broken result.
        call.resolve(json ?? "");
      },
      settle,
    );
  };
}
