//! The `patterns` of the terms files: PCRE2 patterns whose matches exempt their span from the
//! lexical rules, as an occurrence of a term does (`docs/contract/plugins.md`, section 6).
//!
//! A pattern is checked at load as an authored plugin pattern is: a length cap, a compile under
//! the `slopvac-pcre2` limits, and the refusal of a repeat whose scan the match limit does not
//! bound. It is also refused when it can match an empty string. A match that consumes no text,
//! which `\K` or a lookaround can still give, exempts nothing.

use std::ops::Range;
use std::sync::Arc;

use slopvac_rules::MAX_AUTHORED_PATTERN_BYTES;
use slopvac_terms::{EntryProblem, TermPattern};
use slopvac_text::{Pattern, TextError};

// The problem text of `slopvac-terms` names the cap.
const _: () = assert!(MAX_AUTHORED_PATTERN_BYTES == 8192);

/// Compile one pattern of a terms file, or say why it is refused.
///
/// # Errors
/// The [`EntryProblem`] of the refusal: too long, invalid, unbounded or able to match an empty
/// string.
pub fn check_term_pattern(source: &str) -> Result<Pattern, EntryProblem> {
    if source.len() > MAX_AUTHORED_PATTERN_BYTES {
        return Err(EntryProblem::PatternTooLong);
    }
    let pattern = Pattern::new(source, false).map_err(|_| EntryProblem::PatternInvalid)?;
    if slopvac_rules::scan_refusal(source).is_some() {
        return Err(EntryProblem::PatternUnbounded);
    }
    if pattern.may_match_empty() {
        return Err(EntryProblem::PatternEmptyMatch);
    }
    Ok(pattern)
}

/// The compiled patterns of an engine's terms files.
#[derive(Clone, Default)]
pub(crate) struct TermPatterns(Arc<[Pattern]>);

impl TermPatterns {
    /// Compile `patterns`. The first refused one fails the whole set with its place, one-based,
    /// and its problem.
    pub(crate) fn compile(patterns: &[TermPattern]) -> Result<Self, (usize, EntryProblem)> {
        patterns
            .iter()
            .enumerate()
            .map(|(i, p)| check_term_pattern(&p.pattern).map_err(|problem| (i + 1, problem)))
            .collect::<Result<Vec<_>, _>>()
            .map(|compiled| Self(compiled.into()))
    }

    /// The byte ranges of the matches in `text` that consume text, in no particular order.
    ///
    /// # Errors
    /// A match error, such as a match limit. The caller must not read the scan as complete.
    pub(crate) fn spans(&self, text: &str) -> Result<Vec<Range<usize>>, TextError> {
        let mut out = Vec::new();
        for pattern in self.0.iter() {
            out.extend(
                pattern
                    .find_all(text)?
                    .into_iter()
                    .filter(|r| r.start < r.end),
            );
        }
        Ok(out)
    }
}

impl std::fmt::Debug for TermPatterns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("TermPatterns").field(&self.0.len()).finish()
    }
}
