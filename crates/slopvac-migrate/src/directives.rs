//! Inline directive ids: `<!-- slopvac-allow: rule=<id> reason=<name> -->`.

use std::ops::Range;

use frontmatter_spans::LineIndex;
use slopvac_parse::code_ranges;

use crate::RenameTable;

/// A directive rule id that the rename table does not know.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownId {
    /// The 2.x id as written.
    pub id: String,
    /// One-based line of the directive.
    pub line: usize,
}

/// A directive for a rule that 3.0 removed. The rewrite deletes the directive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovedId {
    /// The 2.x id as written.
    pub id: String,
    /// One-based line of the directive.
    pub line: usize,
}

/// Ids found while rewriting directives.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    /// Ids that the rename table does not know; those directives stay unchanged.
    pub unknown: Vec<UnknownId>,
    /// Ids of removed rules; those directives are deleted.
    pub removed: Vec<RemovedId>,
    /// One-based start lines of comma-list directives and of directives whose comment
    /// ends on a later line. 2.x took one id per directive and read each directive on one
    /// line, so 2.x rejects these too. They stay as written.
    pub invalid: Vec<usize>,
    /// One-based lines of directives whose id was renamed.
    pub renamed: Vec<usize>,
}

/// Rewrite 2.x rule ids in `slopvac-allow` directives to 3.0 qualified ids.
///
/// Directives inside fenced code or inline code spans are documentation and stay as
/// they are. The second value lists ids that the rename table does not know (those
/// directives are left unchanged) and ids of removed rules (those directives are
/// deleted). A deleted directive alone on its line leaves an empty comment there, so the
/// line still ends the block above it and no other directive covers more text.
///
/// A line ends with LF, CRLF or a lone CR, and a document reads the same with any of them.
#[must_use]
pub fn rewrite_directives(text: &str, renames: &RenameTable) -> (String, Found) {
    rewrite_with(text, renames, Removed::Delete)
}

/// `text` with each 2.x directive in its 3.0 form, for the before side of the lint.
///
/// A renamed id is qualified as in [`rewrite_directives`]. A directive of a removed rule
/// becomes an empty comment in place of being deleted, so the document keeps its block
/// structure and no other directive covers more text than it does in the file on disk.
pub(crate) fn before_directives(text: &str, renames: &RenameTable) -> String {
    rewrite_with(text, renames, Removed::Blank).0
}

/// What happens to a directive of a removed rule.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Removed {
    /// Delete it inside a line of text, and replace it with [`BLANK_COMMENT`] when it
    /// stands alone on its line.
    Delete,
    /// Replace it with [`BLANK_COMMENT`].
    Blank,
}

/// An HTML comment that is no directive.
const BLANK_COMMENT: &str = "<!-- -->";

fn rewrite_with(text: &str, renames: &RenameTable, removed: Removed) -> (String, Found) {
    let mut found = Found::default();
    let code = coalesced(code_ranges(text));
    let spans = inline_spans(text, &code);
    let index = LineIndex::new(text);
    let mut out = String::with_capacity(text.len());
    let mut consumed = 0;
    let mut from = 0;
    // Forward cursors into `code` and `spans`; openers ascend, so each moves one way.
    let (mut in_code, mut in_span) = (0, 0);
    while let Some(i) = text[from..].find("<!--") {
        let start = from + i;
        // Opened inside code: nothing in that code opens a comment, so resume after it.
        // This test comes before the search for `-->`, so a quoted opener scans nothing.
        let quoted = cursor_end(&code, &mut in_code, start, |r| (r.start, r.end))
            .or_else(|| cursor_end(&spans, &mut in_span, start, |&(a, b)| (a, b)));
        if let Some(quoted_end) = quoted {
            from = quoted_end.max(start + "<!--".len());
            continue;
        }
        // A backslash escapes the `<`, so the text is prose and opens no comment.
        if escaped(text, start) {
            from = start + "<!--".len();
            continue;
        }
        let found_end = text[start..].find("-->");
        #[cfg(test)]
        closer_scan::add(found_end.map_or(text.len() - start, |n| n + 3));
        let Some(end_rel) = found_end else {
            break;
        };
        let end = start + end_rel + 3;
        let comment = &text[start..end];
        // An ordinary comment runs to its first `-->`; a directive inside it is text.
        if !is_directive(comment) {
            from = end;
            continue;
        }
        out.push_str(&text[consumed..start]);
        consumed = end;
        from = end;
        let line = index.line_col(start).line;
        if comment.contains(['\n', '\r']) {
            found.invalid.push(line);
            out.push_str(comment);
        } else if let Some(new) = rewrite_comment(comment, line, renames, &mut found) {
            out.push_str(&new);
        } else {
            let line_start = out.rfind(['\n', '\r']).map_or(0, |n| n + 1);
            let rest = &text[end..];
            let line_end = rest.find(['\n', '\r']).unwrap_or(rest.len());
            let alone = out[line_start..].trim().is_empty() && rest[..line_end].trim().is_empty();
            // A directive alone on its line leaves an empty comment, so the blocks
            // around it stay apart.
            if removed == Removed::Blank || alone {
                out.push_str(BLANK_COMMENT);
            }
        }
    }
    out.push_str(&text[consumed..]);
    (out, found)
}

/// Sort `ranges` and merge those that overlap or touch, so they ascend and are disjoint.
fn coalesced(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.sort_by_key(|r| (r.start, r.end));
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for r in ranges {
        match merged.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => merged.push(r),
        }
    }
    merged
}

/// The end of the item that holds `at`, in ascending disjoint `items`; `bounds` gives
/// an item's start and end. `cursor` skips the items that end at or before `at`, so
/// calls with ascending `at` walk `items` once.
fn cursor_end<T>(
    items: &[T],
    cursor: &mut usize,
    at: usize,
    bounds: impl Fn(&T) -> (usize, usize),
) -> Option<usize> {
    while items.get(*cursor).is_some_and(|item| bounds(item).1 <= at) {
        *cursor += 1;
    }
    let (start, end) = bounds(items.get(*cursor)?);
    (start <= at).then_some(end)
}

/// Whether an odd run of backslashes ends just before `at`.
fn escaped(text: &str, at: usize) -> bool {
    let run = text.as_bytes()[..at]
        .iter()
        .rev()
        .take_while(|b| **b == b'\\')
        .count();
    run % 2 == 1
}

/// Bytes that the searches for `-->` scan, per thread, for the work-bound test.
#[cfg(test)]
mod closer_scan {
    use std::cell::Cell;

    thread_local! {
        static BYTES: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn add(n: usize) {
        BYTES.with(|b| b.set(b.get() + n));
    }

    pub(super) fn take() -> usize {
        BYTES.with(|b| b.replace(0))
    }
}

/// Byte offset of every line start; a terminator is LF, CRLF or a lone CR.
fn line_starts(text: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    let mut starts = vec![0];
    for (i, b) in bytes.iter().enumerate() {
        let ends = match b {
            b'\n' => true,
            b'\r' => bytes.get(i + 1) != Some(&b'\n'),
            _ => false,
        };
        if ends {
            starts.push(i + 1);
        }
    }
    starts
}

/// Byte ranges of the inline code spans of every paragraph. A paragraph is a run of
/// lines that are neither blank nor code, so a span never crosses a blank line. `code`
/// ascends and is disjoint; one forward cursor walks it beside the lines.
fn inline_spans(text: &str, code: &[Range<usize>]) -> Vec<(usize, usize)> {
    let starts = line_starts(text);
    let mut spans = Vec::new();
    let mut para: Option<usize> = None;
    let mut cursor = 0;
    for (n, &s) in starts.iter().enumerate() {
        let e = starts.get(n + 1).copied().unwrap_or(text.len());
        while code.get(cursor).is_some_and(|r| r.end <= s) {
            cursor += 1;
        }
        let is_code = code.get(cursor).is_some_and(|r| r.start < e);
        let plain = !text[s..e].trim().is_empty() && !is_code;
        match (plain, para) {
            (true, None) => para = Some(s),
            (false, Some(p)) => {
                spans.extend(
                    code_spans(&text[p..s])
                        .into_iter()
                        .map(|(a, b)| (a + p, b + p)),
                );
                para = None;
            }
            _ => {}
        }
    }
    if let Some(p) = para {
        spans.extend(
            code_spans(&text[p..])
                .into_iter()
                .map(|(a, b)| (a + p, b + p)),
        );
    }
    spans
}

/// Byte ranges of the code spans in a paragraph. A span opens at an unescaped
/// backtick run and closes at the next run of the same length, possibly on a later
/// line. Backslashes are literal inside a span, so a closer may follow one. A run
/// with no partner is literal text.
fn code_spans(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    // (start, length, escaped): an odd number of backslashes before a run escapes
    // its first backtick, which is then plain text outside a span.
    let mut runs: Vec<(usize, usize, bool)> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let backslashes = bytes[..start]
                .iter()
                .rev()
                .take_while(|b| **b == b'\\')
                .count();
            runs.push((start, i - start, backslashes % 2 == 1));
        } else {
            i += 1;
        }
    }
    let mut spans = Vec::new();
    let mut k = 0;
    while k < runs.len() {
        let (mut start, mut len, escaped) = runs[k];
        if escaped {
            start += 1;
            len -= 1;
            if len == 0 {
                k += 1;
                continue;
            }
        }
        if let Some(j) = (k + 1..runs.len()).find(|&j| runs[j].1 == len) {
            spans.push((start, runs[j].0 + len));
            k = j + 1;
        } else {
            k += 1;
        }
    }
    spans
}

/// The text after `slopvac-allow:` when the comment is a directive: it starts with
/// `slopvac-allow:` and its first attribute is `rule=`. Prose that only mentions the
/// directive is not one.
fn directive_body(comment: &str) -> Option<&str> {
    let inner = comment.strip_prefix("<!--")?;
    let inner = inner.strip_suffix("-->").unwrap_or(inner);
    let body = inner.trim_start().strip_prefix("slopvac-allow:")?;
    body.trim_start().starts_with("rule=").then_some(body)
}

fn is_directive(comment: &str) -> bool {
    directive_body(comment).is_some()
}

/// Rewrite the id of one directive. `None` means the rule was removed and the
/// directive should go. A comma list was invalid in 2.x (one id per directive), so it
/// is reported and left as written.
fn rewrite_comment(
    comment: &str,
    line: usize,
    renames: &RenameTable,
    found: &mut Found,
) -> Option<String> {
    let Some(pos) = comment.find("rule=") else {
        return Some(comment.to_owned());
    };
    let value_start = pos + "rule=".len();
    let tail = &comment[value_start..];
    let mut value_len = tail.find(char::is_whitespace).unwrap_or(tail.len());
    if tail[..value_len].ends_with("-->") {
        value_len -= 3;
    }
    let id = &tail[..value_len];
    if id.contains(',') {
        found.invalid.push(line);
        return Some(comment.to_owned());
    }
    if id.contains(':') {
        return Some(comment.to_owned());
    }
    if renames.is_removed(id) {
        found.removed.push(RemovedId {
            id: id.to_owned(),
            line,
        });
        return None;
    }
    if let Some(new) = renames.rule(id) {
        found.renamed.push(line);
        return Some(format!(
            "{}{new}{}",
            &comment[..value_start],
            &tail[value_len..]
        ));
    }
    found.unknown.push(UnknownId {
        id: id.to_owned(),
        line,
    });
    Some(comment.to_owned())
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    fn run(text: &str) -> (String, Vec<UnknownId>) {
        let (out, found) = rewrite_directives(text, &RenameTable::bundled());
        (out, found.unknown)
    }

    const GONE: &str = "ste-sentences.vertical-list-item-punctuation";
    const GONE2: &str = "ste-words.inconsistent-term-for-same-thing";

    fn rewrite(text: &str) -> (String, Found) {
        rewrite_directives(text, &RenameTable::bundled())
    }

    fn removed_ids(found: &Found) -> Vec<&str> {
        found.removed.iter().map(|r| r.id.as_str()).collect()
    }

    #[test]
    fn a_directive_for_a_removed_rule_alone_on_its_line_leaves_an_empty_comment() {
        let text = format!("Intro\n<!-- slopvac-allow: rule={GONE} reason=x -->\nBody\n");
        let (out, found) = rewrite(&text);
        assert_eq!(out, "Intro\n<!-- -->\nBody\n");
        assert_eq!(
            found.removed,
            vec![RemovedId {
                id: GONE.to_owned(),
                line: 2
            }]
        );
        assert_eq!(found.unknown, Vec::<UnknownId>::new());
    }

    #[test]
    fn an_inline_directive_keeps_the_text_around_it() {
        let text = format!("Body <!-- slopvac-allow: rule={GONE2} reason=x --> end.\n");
        let (out, found) = rewrite(&text);
        assert_eq!(out, "Body  end.\n");
        assert_eq!(removed_ids(&found), vec![GONE2]);
    }

    #[test]
    fn an_indented_or_trailing_space_directive_keeps_its_line() {
        let text = format!("A\n   <!-- slopvac-allow: rule={GONE} reason=x -->  \nB\n");
        let (out, _) = rewrite(&text);
        assert_eq!(out, "A\n   <!-- -->  \nB\n");
    }

    #[test]
    fn a_comma_list_stays_as_written_and_is_reported() {
        let lists = [
            "prose-format.no-unicode-dash,prose-craft.latinisms".to_owned(),
            format!("{GONE},prose-format.no-unicode-dash"),
            format!("prose-format.no-unicode-dash,{GONE}"),
            format!("core:prose-format.no-unicode-dash,{GONE},prose-craft.latinisms"),
        ];
        for value in lists {
            let text = format!("A\n  <!-- slopvac-allow: rule={value} reason=x -->\nB\n");
            let (out, found) = rewrite(&text);
            assert_eq!(out, text, "{value}");
            assert_eq!(found.invalid, vec![2], "{value}");
            assert_eq!(found.removed, Vec::<RemovedId>::new(), "{value}");
            assert_eq!(found.unknown, Vec::<UnknownId>::new(), "{value}");
        }
    }

    /// 2.x reads a directive on one line, so one whose comment ends on a later line was
    /// already invalid there.
    #[rstest]
    #[case::removed_lf(GONE, "\n")]
    #[case::renamed_lf("prose-format.no-unicode-dash", "\n")]
    #[case::removed_cr(GONE, "\r")]
    #[case::renamed_cr("prose-format.no-unicode-dash", "\r")]
    #[case::removed_crlf(GONE, "\r\n")]
    #[case::renamed_crlf("prose-format.no-unicode-dash", "\r\n")]
    fn a_directive_over_more_than_one_line_stays_as_written_and_is_reported(
        #[case] id: &str,
        #[case] nl: &str,
    ) {
        let text = format!("A{nl}<!-- slopvac-allow: rule={id} reason=x{nl}-->{nl}B{nl}");
        let (out, found) = rewrite(&text);
        assert_eq!(out, text);
        assert_eq!(found.invalid, vec![2]);
        assert_eq!(found.removed, Vec::<RemovedId>::new());
        assert_eq!(found.renamed, Vec::<usize>::new());
    }

    #[rstest]
    #[case::lf("\n")]
    #[case::cr("\r")]
    #[case::crlf("\r\n")]
    fn a_directive_is_reported_on_its_line_whatever_ends_the_lines(#[case] nl: &str) {
        let text = format!("A{nl}B{nl}<!-- slopvac-allow: rule={GONE} reason=x -->{nl}C{nl}");
        let (_, found) = rewrite(&text);
        assert_eq!(found.removed[0].line, 3);
    }

    #[test]
    fn a_comment_that_only_mentions_a_removed_rule_stays() {
        let text = format!(
            "<!-- note: the slopvac-allow rule={GONE} comment was removed -->\n<!-- see slopvac-allow: rule={GONE2} -->\n"
        );
        let (out, found) = rewrite(&text);
        assert_eq!(out, text);
        assert_eq!(found, Found::default());
    }
    #[test]
    fn qualifies_a_bare_rule_id() {
        let (out, unknown) = run(
            "<!-- slopvac-allow: rule=prose-format.no-unicode-dash reason=quotation -->\nText.\n",
        );
        assert_eq!(
            out,
            "<!-- slopvac-allow: rule=core:prose-format.no-unicode-dash reason=quotation -->\nText.\n"
        );
        assert_eq!(unknown, Vec::<UnknownId>::new());
    }

    #[test]
    fn leaves_fenced_and_inline_examples_alone() {
        let text = "```md\n<!-- slopvac-allow: rule=orwell.not-un reason=x -->\n```\nUse `<!-- slopvac-allow: rule=orwell.not-un reason=x -->` here.\n";
        assert_eq!(run(text).0, text);
    }

    #[test]
    fn double_backtick_span_holding_a_single_backtick_is_quoted() {
        let text = "Write ``a ` <!-- slopvac-allow: rule=orwell.not-un reason=x -->`` here.\n";
        assert_eq!(run(text).0, text);
    }

    #[test]
    fn code_span_that_wraps_across_lines_is_quoted() {
        let text =
            "Use `the directive\n<!-- slopvac-allow: rule=orwell.not-un reason=x --> in` prose.\n";
        assert_eq!(run(text).0, text);
    }

    #[test]
    fn unmatched_backtick_does_not_quote_the_directive() {
        let (out, _) = run("A stray ` tick <!-- slopvac-allow: rule=orwell.not-un reason=x -->\n");
        assert_eq!(
            out,
            "A stray ` tick <!-- slopvac-allow: rule=core:orwell.not-un reason=x -->\n"
        );
    }

    #[test]
    fn a_blank_line_ends_a_code_span() {
        let (out, _) = run("Open `tick\n\n<!-- slopvac-allow: rule=orwell.not-un reason=x --> `\n");
        assert_eq!(
            out,
            "Open `tick\n\n<!-- slopvac-allow: rule=core:orwell.not-un reason=x --> `\n"
        );
    }

    #[test]
    fn indented_code_is_left_alone() {
        let text = "    <!-- slopvac-allow: rule=orwell.not-un reason=x -->\n";
        assert_eq!(run(text).0, text);
    }

    #[test]
    fn longer_fence_is_not_closed_by_a_shorter_one() {
        let text = "````md\n```\n<!-- slopvac-allow: rule=orwell.not-un reason=x -->\n````\n";
        assert_eq!(run(text).0, text);
    }

    #[test]
    fn a_backslash_before_the_closing_backtick_does_not_escape_it() {
        // `a\` is a complete code span, so the directive after it is prose.
        let (out, _) = run("`a\\` x <!-- slopvac-allow: rule=orwell.not-un reason=x --> `\n");
        assert_eq!(
            out,
            "`a\\` x <!-- slopvac-allow: rule=core:orwell.not-un reason=x --> `\n"
        );
    }

    #[test]
    fn a_backslash_escapes_an_opening_backtick_outside_a_span() {
        let text =
            "\\`not a span <!-- slopvac-allow: rule=orwell.not-un reason=x --> still prose`\n";
        let (out, _) = run(text);
        assert_eq!(
            out,
            "\\`not a span <!-- slopvac-allow: rule=core:orwell.not-un reason=x --> still prose`\n"
        );
    }

    #[test]
    fn qualified_ids_stay() {
        let text = "<!-- slopvac-allow: rule=core:orwell.not-un reason=x -->\n";
        assert_eq!(run(text).0, text);
    }

    #[test]
    fn id_ending_the_comment_without_reason() {
        let (out, _) = run("<!-- slopvac-allow: rule=orwell.not-un-->\n");
        assert_eq!(out, "<!-- slopvac-allow: rule=core:orwell.not-un-->\n");
    }

    #[test]
    fn unknown_ids_are_reported_with_their_line_and_kept() {
        let text = "Intro\n\n<!-- slopvac-allow: rule=prose-craft.no-such-rule reason=x -->\n\
                    text\n<!-- slopvac-allow: rule=orwell.gone reason=x -->\n";
        let (out, unknown) = run(text);
        assert_eq!(out, text);
        assert_eq!(
            unknown,
            vec![
                UnknownId {
                    id: "prose-craft.no-such-rule".to_owned(),
                    line: 3
                },
                UnknownId {
                    id: "orwell.gone".to_owned(),
                    line: 5
                },
            ]
        );
    }

    #[test]
    fn disable_comments_have_no_id_and_stay() {
        let text = "<!-- slopvac-disable -->\ntext\n<!-- slopvac-enable -->\n";
        assert_eq!(run(text).0, text);
    }

    /// Each quoted opener is skipped before any search for `-->`, so the searches scan
    /// each byte at most once.
    #[test]
    fn quoted_openers_cost_no_closer_search() {
        let text = format!(
            "{}<!-- slopvac-allow: rule=prose-format.no-unicode-dash reason=x -->\n",
            "`<!--`\n\n".repeat(20_000)
        );
        closer_scan::take();
        let (_, found) = rewrite(&text);
        assert_eq!(found.renamed, vec![40_001]);
        let scanned = closer_scan::take();
        assert!(scanned <= text.len(), "{scanned} > {}", text.len());
    }

    #[test]
    fn an_escaped_opener_does_not_hide_a_later_directive() {
        let text = "Write \\<!-- here.\n\n<!-- slopvac-allow: rule=orwell.not-un reason=x -->\n";
        let (out, found) = rewrite(text);
        assert_eq!(
            out,
            "Write \\<!-- here.\n\n<!-- slopvac-allow: rule=core:orwell.not-un reason=x -->\n"
        );
        assert_eq!(found.renamed, vec![3]);
        // Two backslashes escape each other, so the comment opens and ends at its
        // first `-->`; the multiline warning still holds.
        let text = "\\\\<!-- slopvac-allow: rule=orwell.not-un\nreason=x -->\n";
        let (out, found) = rewrite(text);
        assert_eq!(out, text);
        assert_eq!(found.invalid, vec![1]);
    }
}
