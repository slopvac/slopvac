// The plugin builder: identity, limits and hooks, then `run()`.

import { dispatcher, type Hook } from "./dispatch";
import type { Addon } from "./native";
import type {
  BinaryExtractorHandler,
  ExtractorHandler,
  FixerHandler,
  ProviderHandler,
  RecipeHandler,
  ReporterHandler,
  ScorerHandler,
  TaggerHandler,
} from "./types";

/** A plugin's identity and limits. */
export interface PluginOptions {
  /** The plugin name, as the manifest gives it. */
  name: string;
  /** The plugin version. */
  version: string;
  /** Whether the plugin may open connections. It must equal the manifest's `network`. */
  network?: boolean;
  /** Features the host must grant, such as `document-path`. */
  requiredFeatures?: string[];
  /** Features the plugin can do without; see {@link Context.hasFeature}. */
  optionalFeatures?: string[];
  /** How many hook requests may be pending at once, 1 to 16. Default 1. */
  maxInFlight?: number;
  /** The largest message body, 64 KiB or more. Default 16 MiB; the host's lower proposal wins. */
  maxMessageBytes?: number;
  /** The most documents in one request, 1 or more. Default 64. */
  maxBatchDocuments?: number;
}

/**
 * A plugin: register its hooks, then call {@link Plugin.run}.
 *
 * ```ts
 * import { Plugin } from "@slopvac/plugin";
 *
 * new Plugin({ name: "fence-tagger", version: "1.0.0" })
 *   .tagger("fences", ["code"], (doc) =>
 *     [...doc.text.matchAll(/```/g)].map((m) => ({
 *       kind: "code",
 *       span: { start: m.index, end: m.index + 3 },
 *       confidence: 1,
 *       evidence: "fence",
 *     })),
 *   )
 *   .run();
 * ```
 *
 * The Rust driver of `slopvac-plugin` serves the protocol on native threads: it reads and
 * answers `initialize`, cancels, `shutdown`, `exit` and end of input while handlers run, and
 * ends the process when the host is done. Handlers run on the JavaScript thread, one call at a
 * time unless they are async. The builder checks nothing itself: `run()` throws the driver's
 * refusal of an invalid id, value or limit.
 */
export class Plugin {
  readonly #options: PluginOptions;
  readonly #hooks: Hook[] = [];
  readonly #addon: () => Addon;

  /** @internal The addon comes from the package entry point. */
  constructor(options: PluginOptions, addon?: () => Addon) {
    this.#options = options;
    this.#addon = addon ?? defaultAddon;
  }

  /** Register a tagger that emits the context `tags` its manifest entry lists. */
  tagger(id: string, tags: string[], handler: TaggerHandler): this {
    this.#hooks.push({ kind: "tagger", id, tags, handler });
    return this;
  }

  /** Register an extractor for the file `suffixes` its manifest entry lists, such as `.adoc`. */
  extractor(id: string, suffixes: string[], handler: ExtractorHandler): this {
    this.#hooks.push({ kind: "extractor", id, suffixes, handler });
    return this;
  }

  /** Register a fixer. */
  fixer(id: string, handler: FixerHandler): this {
    this.#hooks.push({ kind: "fixer", id, handler });
    return this;
  }

  /** Register a scorer. */
  scorer(id: string, handler: ScorerHandler): this {
    this.#hooks.push({ kind: "scorer", id, handler });
    return this;
  }

  /** Register a reporter. */
  reporter(id: string, handler: ReporterHandler): this {
    this.#hooks.push({ kind: "reporter", id, handler });
    return this;
  }

  /** Register a provider. A plugin with a provider usually sets `network`. */
  provider(id: string, handler: ProviderHandler): this {
    this.#hooks.push({ kind: "provider", id, handler });
    return this;
  }

  /** Register a recipe for the `harnesses` its manifest entry lists. */
  recipe(id: string, harnesses: string[], handler: RecipeHandler): this {
    this.#hooks.push({ kind: "recipe", id, harnesses, handler });
    return this;
  }

  /** Register a binary extractor for `formats`, ids from the list of section 5.5.1. */
  binaryExtractor(id: string, formats: string[], handler: BinaryExtractorHandler): this {
    this.#hooks.push({ kind: "binary-extractor", id, formats, handler });
    return this;
  }

  /** The JSON config the addon takes. */
  config(): string {
    const hooks = this.#hooks.map((hook) =>
      Object.fromEntries(Object.entries(hook).filter(([key]) => key !== "handler")),
    );
    return JSON.stringify({ ...this.#options, hooks });
  }

  /**
   * Serve on the process's standard streams. It returns at once. When the host is done, the
   * process exits on this thread with the driver's status, 0 after `shutdown` and 1 otherwise,
   * without waiting for a handler that awaits. The exit is immediate: `process.on("exit")`
   * listeners do not run, so none can change the status. A handler that blocks the thread
   * holds the exit for at most half a second; the driver then ends the process itself with the
   * same status.
   *
   * @throws Error when the driver refuses the plugin's name, an id, a value or a limit.
   */
  run(): void {
    const addon = this.#addon();
    // The status argument is the driver's, for information: the native exit takes no status,
    // so no code here can change it.
    addon.serve(this.config(), dispatcher([...this.#hooks]), () => addon.exitProcess());
  }
}

let loaded: Addon | undefined;

/** Set the addon the entry point loaded. */
export function useAddon(addon: Addon): void {
  loaded = addon;
}

function defaultAddon(): Addon {
  if (loaded === undefined) {
    throw new Error("@slopvac/plugin: import the package entry point, not its modules");
  }
  return loaded;
}
