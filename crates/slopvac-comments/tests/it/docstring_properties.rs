//! Property tests: Elixir and Julia docstring extraction keeps the position contract on
//! any input built from docstring-shaped pieces.

use proptest::prelude::*;
use slopvac_comments::{CommentKind, Language, TokenKind, extract};

/// Every span sits on code point boundaries inside the source, every identity token is
/// the source text it claims, and a docstring's span opens with a quote, a sigil or a
/// string prefix.
fn check(language: Language, source: &str) -> Result<(), TestCaseError> {
    let fragments =
        extract(language, source).map_err(|error| TestCaseError::fail(error.to_string()))?;
    for fragment in &fragments {
        let span = fragment.comment_span();
        prop_assert!(span.end() <= source.len());
        prop_assert!(source.is_char_boundary(span.start()));
        prop_assert!(source.is_char_boundary(span.end()));
        if fragment.kind() == CommentKind::Doc {
            let first = source.as_bytes()[span.start()];
            prop_assert!(
                matches!(first, b'"' | b'\'' | b'~' | b'r' | b'd'),
                "{source:?}"
            );
        }
        for token in fragment.projection().tokens() {
            prop_assert!(token.src.end() <= source.len());
            if token.kind == TokenKind::Identity {
                prop_assert_eq!(
                    source.get(token.src.start()..token.src.end()),
                    Some(token.text.as_str())
                );
            }
        }
    }
    Ok(())
}

const PIECES: &str = "(@doc |@moduledoc |@typedoc |~S|~s|raw|doc|\"\"\"|'''|\"|'|\\n|\\r\\n|\\r|# c|#=|=#|;|\\(|\\)|\\[|\\]|end|function f\\(\\)|module M|struct S|f\\(\\) = 1|x = |\\|> |é|😀| |a){0,40}";

proptest! {
    #[test]
    fn heavy_elixir_docstrings_keep_the_position_contract(source in PIECES) {
        check(Language::Elixir, &source)?;
    }

    #[test]
    fn heavy_julia_docstrings_keep_the_position_contract(source in PIECES) {
        check(Language::Julia, &source)?;
    }
}
