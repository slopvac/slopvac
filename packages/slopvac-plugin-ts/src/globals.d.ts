// The few Node and Bun globals the SDK uses. The package declares them itself instead of
// depending on @types/node.

declare function require(id: string): unknown;

declare const process: {
  readonly platform: string;
  readonly arch: string;
  readonly stderr: { write(chunk: string): boolean };
  exit(code: number): never;
  readonly report?: {
    getReport(): { readonly header?: { readonly glibcVersionRuntime?: string } };
  };
};
