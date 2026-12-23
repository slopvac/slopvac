/** The parameters of each message, by code. */
export interface MessageParams {
    /** A handler threw a value the SDK does not map to a protocol error. The line names only the hook's declared kind and id and the code it answered, never the thrown value. */
    readonly "plugins-sdk-ts-hook-failed": {
        readonly kind: string;
        readonly id: string;
        readonly code: string;
    };
    /** No addon is installed for the platform the plugin runs on. */
    readonly "plugins-sdk-ts-addon-missing": {
        readonly target: string;
    };
}
/** The text of the message `code`, with `params` in its placeholders. */
export declare function message<C extends keyof MessageParams>(code: C, params: MessageParams[C]): string;
