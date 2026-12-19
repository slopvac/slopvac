//! Line scanners that the Mermaid and `PlantUML` readers share.

/// The byte offset of the first `:` that is not inside a double-quoted span.
///
/// A `"` toggles the quoted state; there is no escape character, because neither syntax
/// defines one for labels.
pub(crate) fn colon_outside_quotes(t: &str) -> Option<usize> {
    let mut quoted = false;
    for (i, c) in t.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ':' if !quoted => return Some(i),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::colon_outside_quotes;

    #[test]
    fn finds_the_first_unquoted_colon() {
        assert_eq!(colon_outside_quotes("a: b: c"), Some(1));
    }

    #[test]
    fn skips_a_colon_inside_quotes() {
        assert_eq!(colon_outside_quotes("\"a:b\" : c"), Some(6));
    }

    #[test]
    fn none_without_an_unquoted_colon() {
        assert_eq!(colon_outside_quotes("\"a:b\""), None);
        assert_eq!(colon_outside_quotes(""), None);
    }
}
