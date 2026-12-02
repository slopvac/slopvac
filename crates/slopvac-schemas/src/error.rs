use std::path::PathBuf;

/// Why generating, writing or checking the schemas failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// A schema file could not be read or written.
    #[error("cannot access {path}")]
    Io {
        /// The file.
        path: PathBuf,
        /// The cause.
        #[source]
        source: std::io::Error,
    },
    /// A data file could not be serialized.
    #[error("cannot serialize {file}")]
    Serialize {
        /// The file name.
        file: &'static str,
        /// The cause.
        #[source]
        source: serde_json::Error,
    },
    /// An artifact's builder failed.
    #[error("cannot build the schema for {file}")]
    Build {
        /// The artifact file name.
        file: &'static str,
        /// The cause.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// A type's schema is not a JSON object.
    #[error("the generated schema for {file} is not an object")]
    NotAnObject {
        /// The artifact file name.
        file: &'static str,
    },
    /// Two imported files both define a `$defs` entry of this name.
    #[error("{file}: `$defs/{def}` is defined by both {first} and {second}")]
    AmbiguousOwner {
        /// The artifact being generated.
        file: &'static str,
        /// The definition name.
        def: String,
        /// One owner.
        first: &'static str,
        /// The other owner.
        second: &'static str,
    },
    /// A definition generated for one file differs from the one its owner publishes, so two
    /// Rust types share a schema name.
    #[error("{file}: `$defs/{def}` differs from the definition {owner} publishes")]
    SharedDefDiffers {
        /// The artifact being generated.
        file: &'static str,
        /// The definition name.
        def: String,
        /// The file that owns the definition.
        owner: &'static str,
    },
    /// An artifact imports a file that is not generated before it.
    #[error("{file} imports {import}, which is not generated before it")]
    UnknownImport {
        /// The artifact being generated.
        file: &'static str,
        /// The imported file.
        import: &'static str,
    },
    /// An artifact asks to inline a definition it does not generate.
    #[error("{file} inlines `$defs/{def}`, which it does not generate")]
    UnknownInline {
        /// The artifact being generated.
        file: &'static str,
        /// The definition name.
        def: String,
    },
    /// An artifact asks to keep a definition that it does not generate.
    #[error("{file} keeps `$defs/{def}`, which it does not generate")]
    UnknownKeep {
        /// The artifact being generated.
        file: &'static str,
        /// The definition name.
        def: String,
    },
    /// An artifact keeps a definition that an imported file already publishes.
    #[error("{file} keeps `$defs/{def}`, which {owner} publishes")]
    KeptDefPublished {
        /// The artifact being generated.
        file: &'static str,
        /// The definition name.
        def: String,
        /// The imported file that publishes it.
        owner: &'static str,
    },
    /// A reference points inside a definition that is being inlined.
    #[error("{file} references inside `$defs/{def}`, which is inlined")]
    InlinePointer {
        /// The artifact being generated.
        file: &'static str,
        /// The definition name.
        def: String,
    },
    /// An artifact asks to inline a boolean schema. Written in place of a `$ref`, `false`
    /// would leave an empty schema that accepts everything.
    #[error("{file} inlines `$defs/{def}`, which is a boolean schema")]
    InlineBoolean {
        /// The artifact being generated.
        file: &'static str,
        /// The definition name.
        def: String,
    },
    /// An artifact inlines a definition that reaches itself through the references it writes
    /// in place, so writing it in place would never end.
    #[error("{file} inlines `$defs/{def}`, which refers to itself through inlined definitions")]
    InlineRecursive {
        /// The artifact being generated.
        file: &'static str,
        /// The definition name.
        def: String,
    },
    /// A definition an artifact writes in place differs from the one another artifact
    /// publishes under the same name, so the two copies have drifted.
    #[error("{file} inlines `$defs/{def}`, which differs from the definition {owner} publishes")]
    InlinedDefDiffers {
        /// The artifact that inlines the definition.
        file: &'static str,
        /// The definition name.
        def: String,
        /// The file that publishes it.
        owner: &'static str,
    },
    /// Two generated files publish a definition of the same name.
    #[error("`$defs/{def}` is published by both {first} and {second}")]
    DuplicateDef {
        /// The definition name.
        def: String,
        /// One file.
        first: &'static str,
        /// The other file.
        second: &'static str,
    },
}

/// The result of a generator operation.
pub type Result<T> = std::result::Result<T, Error>;
