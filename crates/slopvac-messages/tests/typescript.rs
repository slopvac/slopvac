//! The TypeScript export: each template split into literal parts and parameters, which joined
//! give the text that `render` gives.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use slopvac_messages::{Catalog, render, to_typescript};

#[derive(Debug, Catalog)]
enum Sample {
    /// A count, a path and escaped braces, with characters a string literal must escape.
    #[code("sample-mixed")]
    #[text("{{kept}} \"{count}\" in {path}\nthen\\done")]
    Mixed {
        #[count]
        count: usize,
        #[display_path]
        path: String,
    },
    /// Text with no parameter.
    #[expect(dead_code, reason = "the test exports the entry and never renders it")]
    #[code("sample-plain")]
    #[text("plain */ text")]
    Plain,
}

const MODULE: &str = r#"// Generated: do not edit.
//
// Second line.

/** The parameters of each message, by code. */
export interface MessageParams {
  /** A count, a path and escaped braces, with characters a string literal must escape. */
  readonly "sample-mixed": { readonly count: number; readonly path: string };
  /** Text with no parameter. */
  readonly "sample-plain": Record<never, never>;
}

/** The text of each message: literal parts, and the parameters between them. */
const TEMPLATES: {
  readonly [C in keyof MessageParams]: readonly (string | { readonly param: keyof MessageParams[C] })[];
} = {
  "sample-mixed": ["{kept} \"", { param: "count" }, "\" in ", { param: "path" }, "\nthen\\done"],
  "sample-plain": ["plain */ text"],
};

/** The text of the message `code`, with `params` in its placeholders. */
export function message<C extends keyof MessageParams>(code: C, params: MessageParams[C]): string {
  let text = "";
  for (const part of TEMPLATES[code]) {
    text += typeof part === "string" ? part : String(params[part.param]);
  }
  return text;
}
"#;

#[test]
fn the_module_holds_each_template_as_literal_parts_and_parameters() {
    let module = to_typescript("Generated: do not edit.\n\nSecond line.", Sample::entries());
    assert_eq!(module, MODULE);
}

#[test]
fn the_parts_joined_with_the_parameters_give_the_rendered_text() {
    // The parts of `sample-mixed` above, joined with these values.
    let joined = ["{kept} \"", "3", "\" in ", "a.md", "\nthen\\done"].concat();
    let rendered = render(&Sample::Mixed {
        count: 3,
        path: "a.md".to_owned(),
    });
    assert_eq!(rendered, joined);
}
