/** One handler call, as the addon hands it to the dispatcher. */
export interface NativeCall {
    readonly hook: number;
    readonly payload: string;
    readonly requestId: number;
    readonly offline: boolean;
    takeBytes(): Uint8Array | null;
    isCancelled(): boolean;
    hasFeature(name: string): boolean;
    resolve(json: string): void;
    reject(json: string): void;
}
/** The addon's exports. */
export interface Addon {
    takeStdout(): void;
    serve(config: string, dispatch: (call: NativeCall) => void): void;
}
/** The addon: the checkout build if there is one, else the platform package. */
export declare function load(): Addon;
