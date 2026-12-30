//! Inline directives: `slopvac-allow`, `slopvac-disable-next-line` and the
//! `slopvac-disable` / `slopvac-enable` pair. A port of `slopvac.suppression`.
//!
//! An `allow` names a rule and one exception from that rule's own closed list:
//!
//! ```text
//! <!-- slopvac-allow: rule=<plugin>:<category>.<id> reason=<exception> -->
//! ```
//!
//! The 3.0 rule id carries its plugin. A 2.x id has none and is reported with a pointer to
//! `slopvac migrate`; there is no compatibility mode. A directive that names no reason, a
//! reason the rule does not list, or an unknown rule is reported and does not suppress.
//! Directives written inside code blocks, front matter or inline code are examples and do
//! nothing.

use std::collections::{BTreeSet, HashMap, HashSet};

use slopvac_model::Span;
use slopvac_parse::{BlockKind, Document};

// The pieces of the directive syntax. They are literals so that `concat!` can build the
// fixed directives at compile time. The parser and the formatters both read them.
macro_rules! open {
    () => {
        "<!--"
    };
}
macro_rules! close {
    () => {
        "-->"
    };
}
macro_rules! allow_keyword {
    () => {
        "slopvac-allow"
    };
}
macro_rules! disable_keyword {
    () => {
        "slopvac-disable"
    };
}
macro_rules! enable_keyword {
    () => {
        "slopvac-enable"
    };
}
macro_rules! disable_next_line_keyword {
    () => {
        "slopvac-disable-next-line"
    };
}
macro_rules! allow_separator {
    () => {
        ":"
    };
}
macro_rules! rule_key {
    () => {
        "rule="
    };
}
macro_rules! reason_key {
    () => {
        "reason="
    };
}

/// Returns the directive `<!-- slopvac-allow: rule={rule} reason={reason} -->`, with no
/// line break at the end.
///
/// The function trusts its arguments and checks neither of them. `rule` is a qualified
/// rule id, such as `core:orwell.stale-figure`, and `reason` is one exception from the
/// closed list of that rule. The engine reads the directive back only when both arguments
/// are non-empty.
/// `rule` may hold only alphanumeric characters, as Unicode defines them, and `_`, `.`,
/// `:` and `-`, and `reason` only alphanumeric characters, `_` and `-`. Any other
/// character in an argument, white space and `-->` included, can make the directive
/// unreadable or change what the engine reads back.
#[must_use]
pub fn allow_directive(rule: &str, reason: &str) -> String {
    [
        concat!(
            open!(),
            " ",
            allow_keyword!(),
            allow_separator!(),
            " ",
            rule_key!()
        ),
        rule,
        concat!(" ", reason_key!()),
        reason,
        concat!(" ", close!()),
    ]
    .concat()
}

/// Returns [`allow_directive`] for `rule` and `reason`, or `None` when the parser would
/// not read the directive back as exactly that rule and reason.
#[must_use]
pub fn checked_allow_directive(rule: &str, reason: &str) -> Option<String> {
    let directive = allow_directive(rule, reason);
    (parse_allow(&directive) == Some((rule.to_owned(), Some(reason.to_owned()))))
        .then_some(directive)
}

/// Returns the directive `<!-- slopvac-disable -->`, with no line break at the end.
#[must_use]
pub fn disable_directive() -> &'static str {
    concat!(open!(), " ", disable_keyword!(), " ", close!())
}

/// Returns the directive `<!-- slopvac-enable -->`, with no line break at the end.
#[must_use]
pub fn enable_directive() -> &'static str {
    concat!(open!(), " ", enable_keyword!(), " ", close!())
}

/// Returns the directive `<!-- slopvac-disable-next-line -->`, with no line break at the
/// end.
#[must_use]
pub fn disable_next_line_directive() -> &'static str {
    concat!(open!(), " ", disable_next_line_keyword!(), " ", close!())
}

/// The lines of a source text. Line numbers start at 1.
pub(crate) struct Lines<'a> {
    source: &'a str,
    /// `(start, end of content)` per line.
    spans: Vec<(usize, usize)>,
}

impl<'a> Lines<'a> {
    pub(crate) fn new(source: &'a str) -> Self {
        let bytes = source.as_bytes();
        let mut spans = Vec::new();
        let (mut start, mut i) = (0, 0);
        while i < bytes.len() {
            match bytes[i] {
                b'\n' => {
                    spans.push((start, i));
                    start = i + 1;
                }
                b'\r' => {
                    spans.push((start, i));
                    if bytes.get(i + 1) == Some(&b'\n') {
                        i += 1;
                    }
                    start = i + 1;
                }
                _ => {}
            }
            i += 1;
        }
        if start < bytes.len() {
            spans.push((start, bytes.len()));
        }
        Self { source, spans }
    }

    pub(crate) fn len(&self) -> usize {
        self.spans.len()
    }

    /// The whole source text.
    pub(crate) const fn source(&self) -> &'a str {
        self.source
    }

    pub(crate) fn text(&self, line: usize) -> &'a str {
        let (s, e) = self.spans[line - 1];
        &self.source[s..e]
    }

    pub(crate) fn start(&self, line: usize) -> usize {
        self.spans[line - 1].0
    }

    /// The byte offset where `line` starts, or the length of the source for a line past the
    /// last one, such as the empty line after a final terminator.
    pub(crate) fn start_or_end(&self, line: usize) -> usize {
        line.checked_sub(1)
            .and_then(|i| self.spans.get(i))
            .map_or(self.source.len(), |&(start, _)| start)
    }

    /// The one-based line holding `offset`.
    pub(crate) fn line_of(&self, offset: usize) -> usize {
        self.spans
            .partition_point(|&(s, _)| s <= offset)
            .max(1)
            .min(self.spans.len().max(1))
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (usize, &'a str)> + '_ {
        (1..=self.len()).map(|n| (n, self.text(n)))
    }
}

/// What the engine knows about the rule a directive names.
pub(crate) enum Target<'a> {
    /// No rule has this id.
    Unknown,
    /// The rule exists, and this run does not use it.
    Inactive,
    /// The rule runs. These are the exception names it lists.
    Active(Vec<&'a str>),
}

/// A directive that is not valid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Invalid {
    pub(crate) span: Span,
    pub(crate) message: String,
}

struct Allow {
    rule: String,
    reason: Option<String>,
    /// The reasons the old id of a renamed rule accepted, when the directive wrote that id.
    old_reasons: &'static [&'static str],
}

/// The directives of one document.
#[derive(Default)]
pub(crate) struct Directives {
    allows: HashMap<usize, Vec<Allow>>,
    disabled: HashSet<usize>,
    pub(crate) invalid: Vec<Invalid>,
    /// Allow directives that named a renamed rule id, read as the new id.
    pub(crate) renamed: Vec<Renamed>,
}

/// An allow directive that named a rule id that 3.0 renamed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Renamed {
    /// The span of the id in the directive.
    pub(crate) span: Span,
    /// The id as the directive wrote it.
    pub(crate) from: String,
    /// The id it was read as.
    pub(crate) to: &'static str,
}

impl Directives {
    /// Whether a finding of `rule` on `line` is covered. `exceptions` are the rule's names.
    pub(crate) fn suppressed(&self, rule: &str, exceptions: &[&str], line: usize) -> bool {
        self.disabled.contains(&line)
            || self.allows.get(&line).is_some_and(|entries| {
                entries.iter().any(|e| {
                    e.rule == rule
                        && e.reason.as_deref().is_some_and(|reason| {
                            exceptions.contains(&reason) || e.old_reasons.contains(&reason)
                        })
                })
            })
    }
}

/// Block extents in lines, for the blocks a directive can cover.
fn covered_blocks(doc: &Document, lines: &Lines<'_>) -> Vec<(usize, usize)> {
    doc.blocks
        .iter()
        .filter(|b| {
            !matches!(
                b.kind,
                BlockKind::CodeBlock { .. } | BlockKind::Admonition(_)
            )
        })
        .map(|b| {
            (
                lines.line_of(b.span.start()),
                lines.line_of(b.span.end().saturating_sub(1).max(b.span.start())),
            )
        })
        .collect()
}

/// Lines that hold quoted text: code blocks and front matter.
fn quoted_lines(doc: &Document, lines: &Lines<'_>, front_matter: Option<Span>) -> HashSet<usize> {
    let mut quoted = HashSet::new();
    let mut add = |span: Span| {
        let first = lines.line_of(span.start());
        let last = lines.line_of(span.end().saturating_sub(1).max(span.start()));
        quoted.extend(first..=last);
    };
    for block in &doc.blocks {
        if matches!(block.kind, BlockKind::CodeBlock { .. }) {
            add(block.span);
        }
    }
    if let Some(span) = front_matter.filter(|s| !s.is_empty()) {
        add(span);
    }
    quoted
}

/// The lines one annotation on `annotation_line` applies to: the next line that can carry a
/// finding, skipping blank lines and further comments. A table start covers every row.
fn annotation_targets(lines: &Lines<'_>, annotation_line: usize) -> Vec<usize> {
    let mut index = annotation_line + 1;
    while index <= lines.len() {
        let stripped = lines.text(index).trim();
        if !stripped.is_empty() && !stripped.starts_with(open!()) {
            break;
        }
        index += 1;
    }
    if index > lines.len() {
        return Vec::new();
    }
    if !lines.text(index).trim_start().starts_with('|') {
        return vec![index];
    }
    let mut last = index;
    while last < lines.len() && lines.text(last + 1).trim_start().starts_with('|') {
        last += 1;
    }
    (index..=last).collect()
}

fn expand_block_targets(
    blocks: &[(usize, usize)],
    targets: Vec<usize>,
    annotation_line: usize,
) -> Vec<usize> {
    let same_line: Vec<_> = blocks.iter().filter(|b| b.0 == annotation_line).collect();
    if !same_line.is_empty() {
        return same_line.iter().flat_map(|b| b.0..=b.1).collect();
    }
    let mut expanded: BTreeSet<usize> = targets.into_iter().collect();
    for &(first, last) in blocks {
        if expanded.contains(&first) {
            expanded.extend(first..=last);
        }
    }
    expanded.into_iter().collect()
}

/// The backtick run lengths still open after `text[..end]`.
fn runs_toggled(open: &BTreeSet<usize>, text: &str, end: usize) -> BTreeSet<usize> {
    let mut state = open.clone();
    let bytes = &text.as_bytes()[..end];
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let len = i - start;
            if !state.remove(&len) {
                state.insert(len);
            }
        } else {
            i += 1;
        }
    }
    state
}

/// Whether the directive at `at` is written in prose and not quoted in a code span.
fn written(open: &BTreeSet<usize>, line: &str, at: usize) -> bool {
    runs_toggled(open, line, at).is_empty()
}

/// The first `<!-- name -->` in `line`, as the byte offset of its `<!--`.
fn find_plain(line: &str, name: &str) -> Option<usize> {
    line.match_indices(open!()).map(|(i, _)| i).find(|&i| {
        line[i + open!().len()..]
            .trim_start()
            .strip_prefix(name)
            .is_some_and(|rest| rest.trim_start().starts_with(close!()))
    })
}

/// Every `<!-- slopvac-allow` in `line`, as the byte offset of its `<!--`.
fn find_attempts(line: &str) -> Vec<usize> {
    line.match_indices(open!())
        .map(|(i, _)| i)
        .filter(|&i| {
            line[i + open!().len()..]
                .trim_start()
                .strip_prefix(allow_keyword!())
                .is_some_and(|rest| !rest.chars().next().is_some_and(is_word))
        })
        .collect()
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Parse a whole `<!-- slopvac-allow: rule=<id> [reason=<name>] -->`.
fn parse_allow(text: &str) -> Option<(String, Option<String>)> {
    let rest = text
        .strip_prefix(open!())?
        .trim_start()
        .strip_prefix(concat!(allow_keyword!(), allow_separator!()))?
        .trim_start()
        .strip_prefix(rule_key!())?;
    let id_len = rest
        .find(|c: char| !(is_word(c) || matches!(c, '.' | ':' | '-')))
        .unwrap_or(rest.len());
    if id_len == 0 {
        return None;
    }
    let (mut rule, mut rest) = rest.split_at(id_len);
    // The id class holds `-`, so `rule=a.b-->` swallowed the dashes of the close. Give
    // them back, as a backtracking match would.
    let (dashes, tip) = close!().split_at(close!().len() - 1);
    if rest.starts_with(tip) && rule.ends_with(dashes) && rule.len() > dashes.len() {
        let keep = rule.len() - dashes.len();
        rest = &text[text.len() - rest.len() - dashes.len()..];
        rule = &rule[..keep];
    }
    let trimmed = rest.trim_start();
    if rest.len() != trimmed.len()
        && let Some(after) = trimmed.strip_prefix(reason_key!())
    {
        let len = after
            .find(|c: char| !(is_word(c) || c == '-'))
            .unwrap_or(after.len());
        if len == 0 {
            return None;
        }
        let (reason, tail) = after.split_at(len);
        return (tail.trim_start() == close!()).then(|| (rule.to_owned(), Some(reason.to_owned())));
    }
    (trimmed == close!()).then(|| (rule.to_owned(), None))
}

/// Scan `source` for directives.
///
/// `lookup` classifies the rule a directive names. `front_matter` is the span of the front
/// matter, which holds no directives.
pub(crate) fn scan<'a>(
    doc: &Document,
    lines: &Lines<'_>,
    front_matter: Option<Span>,
    lookup: impl Fn(&str) -> Target<'a>,
) -> Directives {
    let quoted = quoted_lines(doc, lines, front_matter);
    let blocks = covered_blocks(doc, lines);
    let targets_for =
        |number: usize| expand_block_targets(&blocks, annotation_targets(lines, number), number);
    scan_lines(lines, &quoted, &targets_for, lookup)
}

/// Scan `lines` for directives. `quoted` holds the lines whose text is an example, and
/// `targets_for` gives the lines a directive on one line applies to.
pub(crate) fn scan_lines<'a>(
    lines: &Lines<'_>,
    quoted: &HashSet<usize>,
    targets_for: &dyn Fn(usize) -> Vec<usize>,
    lookup: impl Fn(&str) -> Target<'a>,
) -> Directives {
    let mut out = Directives::default();
    let mut block_disabled = false;
    let mut open: BTreeSet<usize> = BTreeSet::new();
    for (number, line) in lines.iter() {
        if quoted.contains(&number) || line.trim().is_empty() {
            open.clear();
            if block_disabled {
                out.disabled.insert(number);
            }
            continue;
        }
        if find_plain(line, disable_keyword!()).is_some_and(|at| written(&open, line, at)) {
            block_disabled = true;
        }
        if find_plain(line, enable_keyword!()).is_some_and(|at| written(&open, line, at)) {
            block_disabled = false;
        }
        if block_disabled {
            out.disabled.insert(number);
        }
        if find_plain(line, disable_next_line_keyword!()).is_some_and(|at| written(&open, line, at))
        {
            out.disabled.extend(targets_for(number));
        }
        let attempts: Vec<usize> = find_attempts(line)
            .into_iter()
            .filter(|&at| written(&open, line, at))
            .collect();
        open = runs_toggled(&open, line, line.len());
        for at in attempts {
            let end = line[at..]
                .find(close!())
                .map_or(line.len(), |c| at + c + close!().len());
            let raw = line[at..end].trim();
            let span = Span::new(
                lines.start(number) + at,
                lines.start(number) + at + raw.len(),
            )
            .expect("a directive ends after it starts");
            let mut invalid = |message: String| out.invalid.push(Invalid { span, message });
            let Some((rule, reason)) = parse_allow(raw) else {
                invalid(crate::messages::EnginePhrase::SuppressionSyntax.text());
                continue;
            };
            // A renamed id is read as the new one, so the directive suppresses the rule as it did.
            // Only the qualified form counts: a directive never takes a bare id.
            let old_reasons = slopvac_model::renamed_rule_allow_reasons(&rule);
            let rule = match slopvac_model::renamed_rule(&rule).filter(|_| rule.contains(':')) {
                Some(to) => {
                    // The notice points at the id, which follows the first `rule=`.
                    let at = raw.find(rule_key!()).map_or(0, |i| i + rule_key!().len());
                    let id = Span::new(span.start() + at, span.start() + at + rule.len())
                        .expect("an id ends after it starts");
                    out.renamed.push(Renamed {
                        span: id,
                        from: rule,
                        to,
                    });
                    to.to_owned()
                }
                None => rule,
            };
            for target in targets_for(number) {
                out.allows.entry(target).or_default().push(Allow {
                    rule: rule.clone(),
                    reason: reason.clone(),
                    old_reasons,
                });
            }
            if !rule.contains(':') {
                invalid(crate::messages::EngineDetails::SuppressionLegacy { rule }.to_string());
                continue;
            }
            let exceptions = match lookup(&rule) {
                Target::Unknown => {
                    invalid(
                        crate::messages::EngineDetails::SuppressionUnknown { rule }.to_string(),
                    );
                    continue;
                }
                Target::Inactive => continue,
                Target::Active(exceptions) => exceptions,
            };
            if let Some(message) = reason_problem(rule, reason, &exceptions, old_reasons) {
                invalid(message);
            }
        }
    }
    out
}

/// Why `reason` does not suppress `rule`, which lists `exceptions`: it is absent, or neither
/// the rule nor the old id the directive wrote (`old_reasons`) accepts it.
fn reason_problem(
    rule: String,
    reason: Option<String>,
    exceptions: &[&str],
    old_reasons: &[&str],
) -> Option<String> {
    let mut accepted = exceptions.to_vec();
    accepted.extend(old_reasons.iter().filter(|r| !exceptions.contains(r)));
    let valid = if accepted.is_empty() {
        crate::messages::EnginePhrase::NoExceptions.text()
    } else {
        accepted.join(", ")
    };
    let details = match reason {
        None => crate::messages::EngineDetails::SuppressionNoReason { rule, valid },
        Some(reason) if !accepted.contains(&reason.as_str()) => {
            crate::messages::EngineDetails::SuppressionReason {
                reason,
                rule,
                valid,
            }
        }
        Some(_) => return None,
    };
    Some(details.to_string())
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    #[rstest]
    #[case::stale_figure("core:orwell.stale-figure", "dead-metaphor")]
    #[case::slop_lexicon("core:prose-inflation.slop-lexicon", "quotation")]
    #[case::frozen_verb("core:prose-discipline.frozen-verb", "identifier-fidelity")]
    #[case::plugin_rule("acme:house-style.no-jargon", "domain-term")]
    fn an_allow_directive_parses_back_to_its_rule_and_reason(
        #[case] rule: &str,
        #[case] reason: &str,
    ) {
        assert_eq!(
            parse_allow(&allow_directive(rule, reason)),
            Some((rule.to_owned(), Some(reason.to_owned())))
        );
    }

    #[rstest]
    #[case::stale_figure("core:orwell.stale-figure", "dead-metaphor", true)]
    #[case::plugin_rule("acme:house-style.no-jargon", "domain-term", true)]
    #[case::empty_rule("", "quotation", false)]
    #[case::empty_reason("core:a.b", "", false)]
    #[case::spaced_reason("core:a.b", "two words", false)]
    #[case::closing_reason("core:a.b", "x -->", false)]
    #[case::dotted_reason("core:a.b", "a.b", false)]
    #[case::spaced_rule("core:a b", "quotation", false)]
    fn a_checked_directive_exists_exactly_when_the_parser_reads_it_back(
        #[case] rule: &str,
        #[case] reason: &str,
        #[case] accepted: bool,
    ) {
        let checked = checked_allow_directive(rule, reason);
        assert_eq!(checked.is_some(), accepted);
        if let Some(directive) = checked {
            assert_eq!(
                parse_allow(&directive),
                Some((rule.to_owned(), Some(reason.to_owned())))
            );
        }
    }

    #[rstest]
    #[case::disable(disable_directive(), "slopvac-disable")]
    #[case::enable(enable_directive(), "slopvac-enable")]
    #[case::disable_next_line(disable_next_line_directive(), "slopvac-disable-next-line")]
    fn a_fixed_directive_is_found_at_the_start_of_its_line(
        #[case] line: &str,
        #[case] keyword: &str,
    ) {
        assert_eq!(find_plain(line, keyword), Some(0));
    }

    #[test]
    fn a_disable_next_line_directive_is_not_read_as_disable() {
        assert_eq!(
            find_plain(disable_next_line_directive(), disable_keyword!()),
            None
        );
    }

    #[rstest]
    #[case::allow(
        allow_directive("core:orwell.stale-figure", "dead-metaphor"),
        "<!-- slopvac-allow: rule=core:orwell.stale-figure reason=dead-metaphor -->"
    )]
    #[case::disable(disable_directive().to_owned(), "<!-- slopvac-disable -->")]
    #[case::enable(enable_directive().to_owned(), "<!-- slopvac-enable -->")]
    #[case::disable_next_line(
        disable_next_line_directive().to_owned(),
        "<!-- slopvac-disable-next-line -->"
    )]
    fn a_formatter_writes_the_exact_directive(#[case] written: String, #[case] expected: &str) {
        assert_eq!(written, expected);
    }

    #[test]
    fn parse_allow_reads_a_namespaced_id_and_a_reason() {
        assert_eq!(
            parse_allow(
                "<!-- slopvac-allow: rule=core:orwell.stale-figure reason=dead-metaphor -->"
            ),
            Some((
                "core:orwell.stale-figure".to_owned(),
                Some("dead-metaphor".to_owned())
            ))
        );
    }

    #[test]
    fn parse_allow_reads_a_directive_with_no_reason() {
        assert_eq!(
            parse_allow("<!--slopvac-allow:rule=core:a.b-->"),
            Some(("core:a.b".to_owned(), None))
        );
    }

    #[test]
    fn parse_allow_rejects_trailing_words_and_a_bare_reason_key() {
        for bad in [
            "<!-- slopvac-allow: rule=core:a.b because -->",
            "<!-- slopvac-allow: rule=core:a.b reason= -->",
            "<!-- slopvac-allow: rule= -->",
            "<!-- slopvac-allow: core:a.b -->",
        ] {
            assert_eq!(parse_allow(bad), None, "{bad}");
        }
    }
}
