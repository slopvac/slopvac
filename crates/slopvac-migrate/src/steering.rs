//! Managed steering blocks between `<!-- slopvac:begin -->` and `<!-- slopvac:end -->`.

use slopvac_parse::{IndentedCode, marker_lines};

use crate::messages::MigratePhrase;

const BEGIN: &str = "<!-- slopvac:begin -->";
const END: &str = "<!-- slopvac:end -->";

/// Replace the managed block with `block`, the text `slopvac setup` writes.
///
/// The caller passes the block in because `slopvac-agents` depends on this crate; it
/// cannot be imported here without a cycle. Pass `slopvac_agents::content::steering_block`
/// output so migrate and setup write the same bytes.
///
/// Returns `None` when the text has no managed block. Markers shown inside fenced
/// or indented code, including a fence inside a raw HTML block, do not count. A begin without a matching end, or the reverse, is left
/// alone and reported through `Err` so the user repairs it.
pub fn rewrite_steering(text: &str, block: &str) -> Result<Option<String>, String> {
    match marker_lines(text, &[BEGIN, END], IndentedCode::Skip).as_slice() {
        [] => Ok(None),
        [begin, end] if begin.marker == BEGIN && end.marker == END => {
            let (start, end) = (begin.start, end.end);
            let old = &text[start..end];
            // The document's own terminator: CRLF, a lone CR or LF.
            let newline = if old.contains("\r\n") {
                "\r\n"
            } else if old.contains('\r') {
                "\r"
            } else {
                "\n"
            };
            let mut block = block.replace('\n', newline);
            if !old.ends_with(['\n', '\r']) {
                block.truncate(block.trim_end_matches(['\r', '\n']).len());
            }
            let mut out = String::with_capacity(text.len());
            out.push_str(&text[..start]);
            out.push_str(&block);
            out.push_str(&text[end..]);
            Ok(Some(out))
        }
        _ => Err(MigratePhrase::SteeringMarkers.as_static().to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NEW: &str = "<!-- slopvac:begin -->\n## Slopvac\n\nnew\n<!-- slopvac:end -->\n";

    fn rewrite(text: &str) -> Result<Option<String>, String> {
        rewrite_steering(text, NEW)
    }

    #[test]
    fn replaces_the_block_and_keeps_the_rest() {
        let text = format!("# Title\n\n{BEGIN}\nold\n{END}\n\nTail\n");
        let out = rewrite(&text).unwrap().unwrap();
        assert!(out.starts_with("# Title\n\n<!-- slopvac:begin -->\n## Slopvac\n\nnew"));
        assert!(!out.contains("old"));
        assert!(out.ends_with("<!-- slopvac:end -->\n\nTail\n"));
    }

    #[test]
    fn no_markers_is_none() {
        assert_eq!(rewrite("plain\n").unwrap(), None);
    }

    #[test]
    fn markers_in_fenced_code_are_ignored() {
        let text = format!("```\n{BEGIN}\n{END}\n```\n");
        assert_eq!(rewrite(&text).unwrap(), None);
    }

    #[test]
    fn a_fence_like_line_with_an_info_string_does_not_close_a_fence() {
        let text = format!("```\n```md\n{BEGIN}\nx\n{END}\n```\n");
        assert_eq!(rewrite(&text).unwrap(), None);
    }

    #[test]
    fn unpaired_marker_is_an_error() {
        assert!(rewrite(&format!("{BEGIN}\nx\n")).is_err());
    }

    #[test]
    fn migrating_twice_changes_nothing() {
        let text = format!("{BEGIN}\nold\n{END}\n");
        let once = rewrite(&text).unwrap().unwrap();
        assert_eq!(rewrite(&once).unwrap().unwrap(), once);
    }

    #[test]
    fn a_lone_cr_pair_keeps_its_terminator_and_the_prose_after_it() {
        let text = format!("{BEGIN}\rold\r{END}\rtail\r");
        let out = rewrite(&text).unwrap().unwrap();
        assert!(!out.contains('\n'), "{out:?}");
        assert!(out.ends_with("<!-- slopvac:end -->\rtail\r"), "{out:?}");
        // The next scan still sees the pair.
        assert_eq!(rewrite(&out).unwrap().unwrap(), out);
    }

    #[test]
    fn a_closed_lone_cr_fence_before_a_real_pair_is_skipped() {
        let text = format!("```\r{BEGIN}\r{END}\r```\r{BEGIN}\rold\r{END}\r");
        let out = rewrite(&text).unwrap().unwrap();
        assert!(
            out.starts_with(&format!("```\r{BEGIN}\r{END}\r```\r")),
            "{out:?}"
        );
        assert!(!out.contains("old"), "{out:?}");
    }

    #[test]
    fn a_fence_in_an_html_block_is_code() {
        // No blank line after `<div>`: CommonMark reads the fence as HTML.
        let text = format!("<div>\n```\n{BEGIN}\nx\n{END}\n```\n</div>\n");
        assert_eq!(rewrite(&text).unwrap(), None);
        let with_pair = format!("{text}\n{BEGIN}\nold\n{END}\n");
        let out = rewrite(&with_pair).unwrap().unwrap();
        assert!(out.starts_with(&text), "{out:?}");
        assert!(!out.contains("old"));
    }

    #[test]
    fn markers_in_indented_code_are_ignored() {
        let text = format!("para\n\n    {BEGIN}\n    {END}\n");
        assert_eq!(rewrite(&text).unwrap(), None);
    }
}
