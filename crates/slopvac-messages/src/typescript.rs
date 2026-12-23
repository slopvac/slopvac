//! Export of catalog entries as a TypeScript module, for an SDK that renders its messages in
//! JavaScript, before or without the Rust core.
//!
//! The module holds each template already split into literal text and named parameters, so
//! it carries no template parser, and one function, `message(code, params)`, that renders the
//! way [`render`](crate::render) does.

use std::fmt::Write as _;

use crate::entry::{Entry, ParamKind};
use crate::template::{Segment, segments};

/// Write `entries` as a TypeScript module, in the given order.
///
/// Each line of `header` opens the module as a `//` comment. The module exports the interface
/// `MessageParams`, which types the parameters of each code, and the function `message`, which
/// joins the literal parts of a template with the parameters between them. A placeholder
/// that names no parameter of its entry stays literal text, as [`render`](crate::render)
/// leaves it.
#[must_use]
pub fn to_typescript(header: &str, entries: &[Entry]) -> String {
    let mut out = String::new();
    for line in header.lines() {
        let _ = writeln!(out, "{}", format!("// {line}").trim_end());
    }
    out.push_str("\n/** The parameters of each message, by code. */\n");
    out.push_str("export interface MessageParams {\n");
    for entry in entries {
        let _ = writeln!(out, "  /** {} */", entry.summary.replace("*/", "*\\/"));
        // ast-grep-ignore: user-text-literal
        let _ = writeln!(out, "  readonly {}: {};", string(entry.code), params(entry));
    }
    out.push_str("}\n\n");
    out.push_str(
        "/** The text of each message: literal parts, and the parameters between them. */\n",
    );
    out.push_str("const TEMPLATES: {\n");
    out.push_str(
        "  readonly [C in keyof MessageParams]: readonly (string | { readonly param: keyof MessageParams[C] })[];\n",
    );
    out.push_str("} = {\n");
    for entry in entries {
        let _ = writeln!(out, "  {}: [{}],", string(entry.code), parts(entry));
    }
    out.push_str("};\n\n");
    out.push_str(concat!(
        "/** The text of the message `code`, with `params` in its placeholders. */\n",
        "export function message<C extends keyof MessageParams>(code: C, params: MessageParams[C]): string {\n",
        "  let text = \"\";\n",
        "  for (const part of TEMPLATES[code]) {\n",
        "    text += typeof part === \"string\" ? part : String(params[part.param]);\n",
        "  }\n",
        "  return text;\n",
        "}\n",
    ));
    out
}

/// The object type of `entry`'s parameters.
fn params(entry: &Entry) -> String {
    if entry.params.is_empty() {
        return "Record<never, never>".to_owned();
    }
    let fields: Vec<String> = entry
        .params
        .iter()
        .map(|param| {
            let kind = match param.kind {
                ParamKind::Text | ParamKind::Path => "string",
                ParamKind::Count => "number",
            };
            // ast-grep-ignore: user-text-literal
            format!("readonly {}: {kind}", param.name)
        })
        .collect();
    format!("{{ {} }}", fields.join("; "))
}

/// The parts of `entry`'s template: literal strings, and `{ param: name }` for each
/// placeholder that names one of its parameters.
fn parts(entry: &Entry) -> String {
    let mut literal = String::new();
    let mut out: Vec<String> = Vec::new();
    for segment in segments(entry.template) {
        match segment {
            Segment::Placeholder(name) if entry.params.iter().any(|p| p.name == name) => {
                if !literal.is_empty() {
                    out.push(string(&std::mem::take(&mut literal)));
                }
                // ast-grep-ignore: user-text-literal
                out.push(format!("{{ param: {} }}", string(name)));
            }
            Segment::Placeholder(name) => {
                let _ = write!(literal, "{{{name}}}");
            }
            Segment::Literal(text) => literal.push_str(text),
        }
    }
    if !literal.is_empty() {
        out.push(string(&literal));
    }
    out.join(", ")
}

/// `text` as a double-quoted JavaScript string literal.
fn string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() || c == '\u{2028}' || c == '\u{2029}' => {
                let _ = write!(out, "\\u{{{:x}}}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
