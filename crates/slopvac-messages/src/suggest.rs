//! The suggestion a message offers for a misspelled name: the nearest known one.

/// The candidate closest to `word`, when one is close enough to be a typo of it.
///
/// Closeness is the Jaro-Winkler similarity, and a candidate needs at least 0.8.
#[must_use]
pub fn closest<'a>(word: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    candidates
        .into_iter()
        .map(|c| (strsim::jaro_winkler(word, c), c))
        .filter(|(score, _)| *score >= 0.8)
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, c)| c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closest_finds_a_typo_and_ignores_unrelated_words() {
        assert_eq!(closest("severty", ["severity", "weight"]), Some("severity"));
        assert_eq!(closest("zzzzzz", ["severity", "weight"]), None);
    }
}
