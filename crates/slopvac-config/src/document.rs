//! The settings a document carries itself: its `slopvac:` front-matter block and its inline
//! directives. `lint`, `--explain-config`, the language server and the offline accuracy
//! harness read a document's own block and its declared genre through here, so they agree.

use crate::frontmatter::{self, Policy, Read};

/// What a document's own `slopvac:` front-matter block and inline directives read as, with
/// their diagnostics.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Blocks {
    /// The `slopvac:` front-matter block.
    pub front_matter: Read,
    /// The inline directives.
    pub directives: Read,
}

impl Blocks {
    /// Read the document `text`, shown as `shown`, under `policy`. With `front_matter` false
    /// the front matter is not read, as for a standalone HTML file, where a block at the top
    /// is prose: only the inline directives count.
    #[must_use]
    pub fn read(text: &str, shown: &str, front_matter: bool, policy: &Policy) -> Self {
        Self {
            front_matter: if front_matter {
                frontmatter::read(text, shown, policy)
            } else {
                Read::default()
            },
            directives: crate::directives::read(text, shown, policy),
        }
    }

    /// The genre the document declares for itself: see [`declared_genre`].
    #[must_use]
    pub fn declared_genre(&self) -> Option<String> {
        declared_genre(&self.front_matter, &self.directives)
    }
}

/// The genre that `front_matter` and `directives` declare. An inline directive outranks the
/// front matter, as the layers do (docs/contract/config.md, section 1.1), and the last
/// `genre` of a layer wins. A block with a diagnostic declares nothing.
#[must_use]
pub fn declared_genre(front_matter: &Read, directives: &Read) -> Option<String> {
    [directives, front_matter].iter().find_map(|read| {
        read.settings
            .iter()
            .rfind(|s| s.path == ["genre"])
            .and_then(|s| s.value.as_str().map(str::to_owned))
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
mod tests {
    use super::*;

    #[test]
    fn a_directive_outranks_the_front_matter() {
        let text = "---\nslopvac:\n  v: 3\n  genre: tutorial\n---\n\n\
                    <!-- slopvac: genre=change-comms -->\n\nText.\n";
        let blocks = Blocks::read(text, "doc.md", true, &Policy::core());
        assert_eq!(blocks.declared_genre().as_deref(), Some("change-comms"));
    }

    #[test]
    fn unread_front_matter_declares_nothing() {
        let text = "---\nslopvac:\n  v: 3\n  genre: tutorial\n---\n\nText.\n";
        let read = Blocks::read(text, "doc.html", false, &Policy::core());
        assert_eq!(read.declared_genre(), None);
        let read = Blocks::read(text, "doc.md", true, &Policy::core());
        assert_eq!(read.declared_genre().as_deref(), Some("tutorial"));
    }
}
