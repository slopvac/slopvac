import type { NativeCall } from "./native";
import type { BinaryExtractorHandler, ExtractorHandler, FixerHandler, ProviderHandler, RecipeHandler, ReporterHandler, ScorerHandler, TaggerHandler } from "./types";
/** A registered hook: its manifest declaration and its handler. */
export type Hook = {
    kind: "tagger";
    id: string;
    tags: string[];
    handler: TaggerHandler;
} | {
    kind: "extractor";
    id: string;
    suffixes: string[];
    handler: ExtractorHandler;
} | {
    kind: "fixer";
    id: string;
    handler: FixerHandler;
} | {
    kind: "scorer";
    id: string;
    handler: ScorerHandler;
} | {
    kind: "reporter";
    id: string;
    handler: ReporterHandler;
} | {
    kind: "provider";
    id: string;
    handler: ProviderHandler;
} | {
    kind: "recipe";
    id: string;
    harnesses: string[];
    handler: RecipeHandler;
} | {
    kind: "binary-extractor";
    id: string;
    formats: string[];
    handler: BinaryExtractorHandler;
};
/** The dispatcher over `hooks`, indexed as the addon's config lists them. */
export declare function dispatcher(hooks: readonly Hook[]): (call: NativeCall) => void;
