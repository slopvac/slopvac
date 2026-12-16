//! Which parts of raw HTML can supply proper-noun evidence.
//!
//! Only the text content of an element counts. Tags with their attributes, comments,
//! doctypes, and the contents of `script`, `style`, `pre` and `code` do not. The HTML
//! tokenizer of `html5gum` reads the markup, so a tag or comment that spans lines is one
//! token, and the work stays linear in the input.

use std::ops::Range;

use html5gum::Tokenizer;
use html5gum::emitters::callback::{CallbackEmitter, CallbackEvent};

/// Elements whose text is not prose.
const OPAQUE: [&[u8]; 4] = [b"script", b"style", b"pre", b"code"];

/// The text-content ranges of `html` (offsets into `html`) and the number of opaque elements
/// still open at its end, given `open` at its start.
fn scan(html: &str, open: usize) -> (Vec<Range<usize>>, usize) {
    let mut depth = open;
    let emitter = CallbackEmitter::<_, Range<usize>, usize>::new(
        |event: CallbackEvent<'_>, span: html5gum::Span<usize>| match event {
            CallbackEvent::OpenStartTag { name } if OPAQUE.contains(&name) => {
                depth += 1;
                None
            }
            CallbackEvent::EndTag { name } if OPAQUE.contains(&name) => {
                depth = depth.saturating_sub(1);
                None
            }
            CallbackEvent::String { .. } if depth == 0 => Some(span.start..span.end),
            _ => None,
        },
    );
    let mut emitter = emitter;
    emitter.naively_switch_states(true);
    let texts = Tokenizer::new_with_emitter(html, emitter)
        .filter_map(Result::ok)
        .map(|r| r.start.min(html.len())..r.end.min(html.len()))
        .filter(|r| r.start < r.end)
        .collect();
    (texts, depth)
}

/// The parts of `html_ranges` of `text` that are not evidence: everything but element text,
/// plus the text between two ranges while an opaque element stays open. Ranges ascend.
pub(crate) fn non_evidence(text: &str, html_ranges: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = html_ranges
        .iter()
        .map(|r| r.start..r.end.min(text.len()))
        .filter(|r| {
            r.start < r.end && text.is_char_boundary(r.start) && text.is_char_boundary(r.end)
        })
        .collect();
    ranges.sort_by_key(|r| r.start);
    let mut out = Vec::new();
    let mut open = 0;
    let mut previous_end = 0;
    for r in ranges {
        if open > 0 && previous_end < r.start {
            out.push(previous_end..r.start);
        }
        let (texts, depth) = scan(&text[r.clone()], open);
        open = depth;
        let mut cursor = r.start;
        for t in texts {
            let (start, end) = (r.start + t.start, r.start + t.end);
            if start > cursor {
                out.push(cursor..start);
            }
            cursor = cursor.max(end);
        }
        if cursor < r.end {
            out.push(cursor..r.end);
        }
        previous_end = previous_end.max(r.end);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::non_evidence;

    /// The text that stays evidence in `html`, taken as one range.
    fn kept(html: &str) -> String {
        let whole = 0..html.len();
        let hidden = non_evidence(html, std::slice::from_ref(&whole));
        let mut out = String::new();
        let mut at = 0;
        for r in hidden {
            out.push_str(&html[at..r.start]);
            at = r.end;
        }
        out.push_str(&html[at..]);
        out
    }

    #[test]
    fn element_text_stays() {
        assert_eq!(kept("<div>Zorblax here</div>"), "Zorblax here");
    }

    #[test]
    fn comment_tag_attributes_and_doctype_go() {
        assert_eq!(kept("<!-- Zorblax -->"), "");
        assert_eq!(kept("<div\n class=\"Zorblax\">x</div>"), "x");
        assert_eq!(kept("<!DOCTYPE html><?php Zorblax ?>"), "");
    }

    #[test]
    fn opaque_element_contents_go() {
        for tag in ["script", "style", "pre", "code"] {
            assert_eq!(kept(&format!("<{tag}>Zorblax</{tag}>after")), "after");
        }
    }

    #[test]
    fn open_opaque_element_hides_the_gap_between_ranges() {
        let text = "<code> Zorblax </code>";
        let hidden = non_evidence(text, &[0..6, 15..text.len()]);
        assert!(hidden.contains(&(6..15)));
    }
}
