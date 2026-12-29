//! Messages of the plugin artifact that `plugins build` writes: why the library refuses to write
//! the layout or to accept the files of a plugin. The published codes of these refusals belong
//! to the authoring commands of the binary.

use slopvac_messages::{Catalog, Entry};

/// Sentences of the artifact writer.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum AuthorText {
    /// The output path holds something that is not the layout of an earlier build.
    #[code("plugins-author-output-occupied")]
    #[text("{entry} is not part of a layout that plugins build wrote")]
    Occupied {
        #[display_path]
        entry: String,
    },
    /// A file that the artifact needs is not among the plugin's files.
    #[code("plugins-author-input-missing")]
    #[text("the artifact needs {path}, and the plugin's files do not hold it")]
    InputMissing {
        #[display_path]
        path: String,
    },
    /// The version cannot be the tag of the artifact.
    #[code("plugins-author-version-untaggable")]
    #[text("version {version} is longer than the 128 characters of an OCI tag")]
    Untaggable { version: String },
    /// The description that a registry page shows for a published plugin.
    #[code("plugins-author-package-description")]
    #[text("A slopvac plugin. Install with: slopvac plugins add {name}")]
    PackageDescription { name: String },
}

/// The sentence of [`AuthorText::PackageDescription`].
pub(crate) fn package_description(name: &str) -> String {
    AuthorText::PackageDescription {
        name: name.to_owned(),
    }
    .to_string()
}

/// The sentence of [`AuthorText::Occupied`].
pub(crate) fn occupied(entry: &str) -> String {
    AuthorText::Occupied {
        entry: entry.to_owned(),
    }
    .to_string()
}

/// The sentence of [`AuthorText::InputMissing`].
pub(crate) fn input_missing(path: &str) -> String {
    AuthorText::InputMissing {
        path: path.to_owned(),
    }
    .to_string()
}

/// The sentence of [`AuthorText::Untaggable`].
pub(crate) fn untaggable(version: &str) -> String {
    AuthorText::Untaggable {
        version: version.to_owned(),
    }
    .to_string()
}

/// The entries of the artifact writer's catalog.
pub(super) fn entries() -> Vec<Entry> {
    [AuthorText::entries()].concat()
}
