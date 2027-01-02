#![expect(
    clippy::unnecessary_wraps,
    reason = "every builder has the type of `Artifact::build`, and only `genre` can fail"
)]

use schemars::generate::Contract;
use schemars::{JsonSchema, SchemaGenerator};
use serde_json::{Map, Value};
use slopvac_model::{
    ApiVersion, CategoryId, ConfigSource, ContextTag, Edit, ExternalPluginId, LineCol, PluginId,
    Report, RuleId, RuleProvenance, SchemaVersion, Severity, Span, schema_settings,
};
use slopvac_rules::{Category, RuleFile, schema_generator};

use crate::error::{Error, Result};
use crate::plugin_files::{PluginIndex, PluginsLock};

/// One generated file in `schemas/v3`.
#[derive(Debug, Clone, Copy)]
pub struct Artifact {
    /// File name, such as `common.schema.json`. The `$id` is the publishing base plus this.
    pub file: &'static str,
    /// The `title` keyword.
    pub title: &'static str,
    /// The `description` keyword, when the root type's doc comment does not supply it.
    pub description: Option<&'static str>,
    /// Files whose `$defs` this one references. Each shared definition is published once, by
    /// the imported file that defines it, and referenced from here.
    pub imports: &'static [&'static str],
    /// Local definitions written in place instead of under `$defs`, because another file
    /// publishes a definition of the same name. A `$defs` name means one thing across
    /// `schemas/v3`. Each copy must equal the definition the other file publishes, and
    /// generation fails when it does not. A boolean definition cannot be inlined.
    pub inline: &'static [&'static str],
    /// Definitions that stay under `$defs` although nothing in the file refers to them,
    /// because another file's schema does. The build must generate each one, unless an
    /// imported file publishes it: the file then keeps a `$ref`-only alias to that definition,
    /// so a reference to the name in this file keeps resolving.
    pub keep: &'static [&'static str],
    /// Build the schema: a root type's schema with its `$defs`, or `$defs` alone.
    pub build: fn() -> Result<Value>,
}

/// Every generated file, each listed after the files it imports.
pub const ARTIFACTS: &[Artifact] = &[
    Artifact {
        file: "common.schema.json",
        title: "slopvac v3 shared definitions",
        description: Some("Shared $defs used by the v3 schemas."),
        imports: &[],
        inline: &[],
        keep: &[],
        build: common,
    },
    Artifact {
        file: "config.schema.json",
        title: "slopvac v3 configuration (slopvac.toml)",
        description: None,
        imports: &["common.schema.json"],
        inline: &[],
        keep: &[],
        build: config,
    },
    Artifact {
        file: "frontmatter.schema.json",
        title: "slopvac v3 front matter",
        description: None,
        imports: &["common.schema.json", "config.schema.json"],
        inline: &[],
        keep: &[],
        build: frontmatter,
    },
    Artifact {
        file: "terms.schema.json",
        title: "slopvac v3 terms file",
        description: Some(
            "A list of project terms: product names, acronyms and other words that rules must \
             not flag or must spell a fixed way. The project file is .slopvac/terms.toml, and \
             plugins ship more. Semantics are specified in docs/contract/plugins.md.",
        ),
        imports: &["common.schema.json"],
        inline: &[],
        keep: &[],
        build: terms,
    },
    Artifact {
        file: "blocklist.schema.json",
        title: "slopvac v3 word blocklist",
        description: Some(
            "A list of words a project refuses, each with a part of speech and a reason. The \
             opt-in vocabulary rules read it. `terms.blocklists` in slopvac.toml names the \
             files. Naming a file turns no rule on: the vocabulary rules ship off, so a config \
             also sets them on, and one that runs with no blocklist reports \
             `vocabulary-no-blocklist`. The file may be TOML, JSON or YAML (`.toml`, \
             `.json`, `.yml` or `.yaml`); the file suffix picks the format. Semantics are \
             specified in docs/contract/plugins.md.",
        ),
        imports: &["common.schema.json"],
        inline: &[],
        keep: &[],
        build: blocklist,
    },
    Artifact {
        file: "style.schema.json",
        title: "slopvac v3 style preset",
        description: None,
        imports: &["common.schema.json", "config.schema.json"],
        inline: &[],
        keep: &[],
        build: style,
    },
    Artifact {
        file: "rule.schema.json",
        title: "slopvac v3 rule",
        description: Some(
            "One check. The root validates a standalone rule file and requires schema_version. \
             A category file embeds the same shape through $defs/Rule, where schema_version is \
             absent. Semantics are specified in docs/contract/rules.md.",
        ),
        imports: &["common.schema.json"],
        inline: &["AiSignal"],
        keep: &[],
        build: rule,
    },
    Artifact {
        file: "genre.schema.json",
        title: "slopvac v3 genre",
        description: Some(
            "A document purpose class as data. A genre may extend other genres, so a content \
             type such as how-to extends a broader genre. Detection signals score a document, \
             and the genre with the highest score at or above its threshold wins. A config \
             [[genres]] block or front matter overrides detection. Semantics are specified in \
             docs/contract/plugins.md.",
        ),
        imports: &[
            "common.schema.json",
            "rule.schema.json",
            "config.schema.json",
        ],
        inline: &[],
        keep: &[],
        build: genre,
    },
    Artifact {
        file: "category.schema.json",
        title: "slopvac v3 category",
        description: None,
        imports: &["common.schema.json", "rule.schema.json"],
        inline: &["Density"],
        keep: &[],
        build: category,
    },
    Artifact {
        file: "tagger.schema.json",
        title: "slopvac v3 declarative tagger",
        description: Some(
            "A context tagger written as data. It marks text units with a context tag that \
             rules can gate on (rule contexts only and skip). It runs without code and is \
             deterministic. A tag carries a span, a confidence and evidence, like the tags a \
             code tagger returns over the plugin protocol. Semantics are specified in \
             docs/contract/plugins.md. A tagger has either `match` entries, which read the text \
             of one unit, or a `when` object, which reads document structure.",
        ),
        imports: &["common.schema.json", "rule.schema.json"],
        inline: &[],
        keep: &[],
        build: tagger,
    },
    Artifact {
        file: "lint-report.schema.json",
        title: "slopvac v3 lint report",
        description: None,
        imports: &["common.schema.json"],
        inline: &[],
        keep: &["CategoryId"],
        build: lint_report,
    },
    Artifact {
        file: "plugin-manifest.schema.json",
        title: "slopvac v3 plugin manifest",
        description: Some(
            "The slopvac-plugin.toml file at the root of a plugin. A data plugin holds rules \
             (categories), styles, genres, terms, blocklists, taggers, configs and prime \
             snippets, the lists of `provides`, and no code. A code plugin adds \
             one [plugin] table with the command to run and the embedded plugin declaration. The \
             manifest of a code plugin is part of the content hash that `slopvac plugins trust` \
             records. The host refuses a manifest over 256 KiB, a cap JSON Schema cannot express; \
             docs/contract/plugins.md is the authority for the semantics.",
        ),
        imports: &["common.schema.json"],
        inline: &[],
        keep: &[],
        build: manifest,
    },
    Artifact {
        file: "doctor-report.schema.json",
        title: "slopvac v3 doctor report",
        description: Some(
            "The document that `slopvac doctor --format json` prints. It reports the binary, \
             update state, configuration sources, locked plugins, plugin trust and the per-user \
             directories. Doctor reads local files only and never changes them. Paths are \
             relative to the working directory, or `<external>/<name>` outside it (policies.md, \
             section 1.7); a per-user directory outside it is spelled from its source, such as \
             `~/.cache/slopvac`. Unknown keys are errors, and keys that start with `x-` are ignored. \
             Semantics are specified in docs/contract/doctor.md.",
        ),
        imports: &["common.schema.json"],
        inline: &[],
        keep: &[],
        build: doctor_report,
    },
    Artifact {
        file: "plugins-output.schema.json",
        title: "slopvac v3 plugins output",
        description: None,
        // The notices are the lint report's, so this file references its definition.
        imports: &["common.schema.json", "lint-report.schema.json"],
        inline: &[],
        keep: &[],
        build: plugins_output,
    },
    Artifact {
        file: "plugin-index.schema.json",
        title: "slopvac v3 plugin index",
        description: Some(
            "The plugin index document that `slopvac plugins search` reads. Any publisher can \
             serve one. The first-party index is built from the plugins under plugins/ in the \
             slopvac repository and published by the plugin release workflow, when a plugin \
             release tag or a manual dispatch runs it. The index lists plugins \
             for discovery and nothing more: it is not an authority for keys, and `publisher_key` \
             is display-only (threat-model.md, section 5.2). A reader refuses a document over 32 \
             MiB before it parses. Unknown keys are errors, and keys that start with `x-` are \
             ignored. Semantics are specified in docs/contract/plugin-index.md.",
        ),
        imports: &["common.schema.json"],
        inline: &[],
        keep: &[],
        build: plugin_index,
    },
    Artifact {
        file: "plugins-lock.schema.json",
        title: "slopvac v3 plugins lockfile",
        description: Some(
            "The .slopvac/plugins.lock file. `slopvac plugins add` and `plugins update` write \
             it; `plugins sync` installs what it pins, and a run reads it. It pins each data \
             plugin and code plugin to a version and a source. An `oci://`, `https://` or \
             `git+https://` source, and a path to a project archive file, also pin a content \
             digest, so a run on another machine loads the same bytes, and a digest mismatch \
             makes the run fail with exit 2. A path to a project directory pins no content: the \
             lock records the path, and a run reads the directory as it stands, so another \
             machine gets the same plugin only when the directory is committed with the lock. \
             The lockfile records no trust: trust is a separate \
             per-user record. The built-in core plugin is compiled into the binary and never \
             appears here. Semantics are specified in docs/contract/plugins.md. The reader also \
             refuses a file over 1 MiB, and an id, a dependency id or a version over 4096 bytes.",
        ),
        imports: &["common.schema.json"],
        inline: &[],
        keep: &[],
        build: plugins_lock,
    },
    Artifact {
        file: "plugin-protocol-codes.schema.json",
        title: "slopvac v3 plugin protocol codes",
        description: Some(
            "The two error-code tables of plugin-protocol.md section 10, as the data file \
             docs/reference/plugin-protocol-codes.json. The docs site reads this file, not the \
             Markdown. The host's code table in slopvac-plugins is the source, and the file is \
             generated from it.",
        ),
        imports: &[],
        inline: &[],
        keep: &[],
        build: protocol_codes,
    },
    Artifact {
        file: "error-codes.schema.json",
        title: "slopvac v3 error codes",
        description: None,
        imports: &[],
        inline: &[],
        keep: &[],
        build: error_codes,
    },
    Artifact {
        file: "plugin-protocol.schema.json",
        title: "slopvac plugin protocol v1",
        description: Some(
            "One JSON-RPC 2.0 message of plugin protocol v1, as carried in the body of a \
             Content-Length frame. The root validates a whole message: a request or \
             notification is dispatched on method, a response is checked as a success or an \
             error. Result shapes are separate $defs because a response names no method; \
             validate one against the def of the method it answers. No object here sets \
             additionalProperties false: a reader ignores unknown fields, and keys with the \
             prefix x- never carry meaning. Semantics are in \
             docs/contract/plugin-protocol.md.",
        ),
        imports: &["common.schema.json"],
        inline: &[],
        // The result definitions: a response names no method, so no message refers to them.
        keep: &[
            "BinaryExtractResult",
            "CompleteResult",
            "ExtractResult",
            "FixResult",
            "InitializeResult",
            "PluginDeclaration",
            "RecipeResult",
            "RenderResult",
            "ScoreResult",
            "TagResult",
        ],
        build: plugin_protocol,
    },
    Artifact {
        file: "claims.schema.json",
        title: "slopvac v3 claims report",
        description: Some(
            "The document that `slopvac claims` prints by default: the sentences a revision \
             changed or added, and the original sentences it dropped, with the literals and \
             negations that differ. It is public output.",
        ),
        imports: &["common.schema.json"],
        inline: &[],
        keep: &[],
        build: claims_report,
    },
    Artifact {
        file: "review-plan.schema.json",
        title: "slopvac v3 review plan",
        description: Some(
            "The document that `slopvac review` prints: the review type and why, the change \
             stats, the scope budget, the exact payload a provider receives, the model notices \
             and, after a provider call, the provider's report. It is public output.",
        ),
        imports: &["common.schema.json", "lint-report.schema.json"],
        inline: &[],
        keep: &[],
        build: review_plan,
    },
    Artifact {
        file: "migrate-output.schema.json",
        title: "slopvac v3 migrate output",
        description: Some(
            "The document that `slopvac migrate --format json` prints: the files the migration \
             edits, the rules whose finding count changed, and the settings that stop it with \
             the file, line and code of each. It is public output.",
        ),
        imports: &["common.schema.json"],
        inline: &[],
        keep: &[],
        build: migrate_output,
    },
    Artifact {
        file: "setup-output.schema.json",
        title: "slopvac v3 setup output",
        description: Some(
            "The document that `slopvac setup --format json` prints: the harnesses of `--list`, \
             or the files of a plugin recipe's plan, check, apply or removal with the state of \
             each. It is public output.",
        ),
        imports: &["common.schema.json"],
        inline: &[],
        keep: &[],
        build: setup_output,
    },
    Artifact {
        file: "explain-config.schema.json",
        title: "slopvac v3 explain-config",
        description: Some(
            "The document that `slopvac lint --explain-config --format json` prints: for each \
             input, the resolved config with the layer and location that set each value, the \
             rules a layer gave a level and whether the document's front matter and inline \
             directives took part. Paths are relative to the working directory, or \
             `<external>/<name>` outside it (policies.md, section 1.7). It carries no document \
             text beyond the setting values that the front matter and inline directives set. \
             Semantics are specified in docs/contract/config.md, section 1.4.1.",
        ),
        imports: &["common.schema.json", "lint-report.schema.json"],
        inline: &[],
        keep: &[],
        build: explain_config,
    },
    Artifact {
        file: "version.schema.json",
        title: "slopvac v3 version",
        description: Some(
            "The document that `slopvac --version --json` prints: the binary version and how it \
             was installed, the `schema_version` numbers the binary reads or writes for each \
             versioned artifact, the `slopvac_api` numbers it supports, and the update notice \
             when a newer release is known. `slopvac self update` reads the same document from \
             the installed executable, and ignores the members it does not know. This schema is \
             strict about what slopvac writes: it refuses an unknown key, except one that starts \
             with `x-`. Semantics are specified in \
             docs/contract/policies.md, section 3.2.",
        ),
        imports: &["common.schema.json"],
        inline: &[],
        keep: &[],
        build: version_document,
    },
    Artifact {
        file: "rules-output.schema.json",
        title: "slopvac v3 rules output",
        description: Some(
            "The document that `slopvac rules --format json` prints. `slopvac explain RULE \
             --format json` prints one entry of its `rules` list, extended with \
             `schema_version` and, when the rule has an exception, the `suppression` comment: \
             `$defs/ExplainOutput` describes it. Rule entries carry the qualified rule id and the facts the \
             binary adds to the authoring shape in rule.schema.json: the category, the match \
             kind, the documentation link and the severity after the configuration layers. \
             This is an output document, so it is not valid input for a rule or category file. \
             Unknown keys are errors, and keys that start with `x-` are ignored.",
        ),
        // Not lint-report.schema.json: importing it would bring its definitions here too.
        imports: &["common.schema.json", "rule.schema.json"],
        inline: &[],
        keep: &["ExplainOutput"],
        build: rules_output,
    },
];

/// The producer contract: what the generated reference file holds.
fn protocol_codes() -> Result<Value> {
    Ok(schema_settings(Contract::Serialize)
        .into_generator()
        .into_root_schema_for::<slopvac_plugins::ProtocolCodes>()
        .to_value())
}

/// The code list of the message registry, as the generated file `docs/reference/error-codes.json`.
fn error_codes() -> Result<Value> {
    Ok(schema_settings(Contract::Serialize)
        .into_generator()
        .into_root_schema_for::<slopvac_cli::messages::CodeList>()
        .to_value())
}

/// The plugin index. Both the index and the lockfile are read and written by slopvac, so the
/// output rule applies to them.
fn plugin_index() -> Result<Value> {
    Ok(schema_settings(Contract::Deserialize)
        .into_generator()
        .into_root_schema_for::<PluginIndex>()
        .to_value())
}

fn plugins_lock() -> Result<Value> {
    Ok(schema_settings(Contract::Deserialize)
        .into_generator()
        .into_root_schema_for::<PluginsLock>()
        .to_value())
}

/// One message of the plugin protocol. Both sides read and write messages, so the schema holds
/// what a reader accepts.
fn plugin_protocol() -> Result<Value> {
    Ok(schema_settings(Contract::Deserialize)
        .into_generator()
        .into_root_schema_for::<slopvac_plugins::ProtocolMessage>()
        .to_value())
}

/// The producer contract: what `slopvac rules --format json` serializes, and, as
/// `$defs/ExplainOutput`, what `slopvac explain --format json` serializes. It uses the rule
/// schema's generator, so the definitions that both files share come out equal.
fn rules_output() -> Result<Value> {
    let mut generator = schema_generator();
    generator.subschema_for::<slopvac_cli::inspect_output::ExplainOutput<'static>>();
    Ok(generator
        .root_schema_for::<slopvac_cli::inspect_output::RulesOutput<'static>>()
        .to_value())
}

/// The producer contract: what `slopvac claims` serializes.
fn claims_report() -> Result<Value> {
    Ok(schema_settings(Contract::Serialize)
        .into_generator()
        .into_root_schema_for::<slopvac_agents::claims::Report>()
        .to_value())
}

/// The producer contract: what `slopvac review` serializes.
fn review_plan() -> Result<Value> {
    Ok(schema_settings(Contract::Serialize)
        .into_generator()
        .into_root_schema_for::<slopvac_agents::review::Plan>()
        .to_value())
}

/// The producer contract: what `slopvac migrate --format json` serializes.
fn migrate_output() -> Result<Value> {
    Ok(schema_settings(Contract::Serialize)
        .into_generator()
        .into_root_schema_for::<slopvac_migrate::Output>()
        .to_value())
}

/// The producer contract: what `slopvac setup --format json` serializes.
fn setup_output() -> Result<Value> {
    Ok(schema_settings(Contract::Serialize)
        .into_generator()
        .into_root_schema_for::<slopvac_agents::setup_output::Output>()
        .to_value())
}

/// The producer contract: what `slopvac lint --explain-config --format json` serializes.
fn explain_config() -> Result<Value> {
    Ok(schema_settings(Contract::Serialize)
        .into_generator()
        .into_root_schema_for::<slopvac_cli::explain_config::Document>()
        .to_value())
}

/// The producer contract: what `slopvac --version --json` serializes.
fn version_document() -> Result<Value> {
    Ok(schema_settings(Contract::Serialize)
        .into_generator()
        .into_root_schema_for::<slopvac_update::document::Document>()
        .to_value())
}

/// The producer contract: what `slopvac plugins sync`, `add`, `update`, `outdated`, `search`
/// and `publish` print with `--format json`.
fn plugins_output() -> Result<Value> {
    Ok(schema_settings(Contract::Serialize)
        .into_generator()
        .into_root_schema_for::<slopvac_plugins::PluginsOutput>()
        .to_value())
}

/// The producer contract: what the doctor report serializes.
fn doctor_report() -> Result<Value> {
    Ok(schema_settings(Contract::Serialize)
        .into_generator()
        .into_root_schema_for::<slopvac_cli::doctor::Report>()
        .to_value())
}

fn manifest() -> Result<Value> {
    Ok(schema_settings(Contract::Deserialize)
        .into_generator()
        .into_root_schema_for::<slopvac_plugin_loader::Manifest>()
        .to_value())
}

fn common() -> Result<Value> {
    let mut generator = schema_settings(Contract::Deserialize).into_generator();
    let defs = [
        define::<Span>,
        define::<LineCol>,
        define::<Edit>,
        define::<PluginId>,
        define::<ExternalPluginId>,
        define::<Semver>,
        define::<RuleId>,
        define::<Severity>,
        define::<RuleProvenance>,
        define::<ConfigSource>,
        define::<ContextTag>,
        define::<SchemaVersion>,
        define::<ApiVersion>,
        define::<CategoryId>,
    ];
    for define in defs {
        define(&mut generator);
    }
    let mut root = Map::new();
    root.insert(
        "$defs".into(),
        Value::Object(generator.take_definitions(true)),
    );
    Ok(Value::Object(root))
}

fn define<T: JsonSchema>(generator: &mut SchemaGenerator) {
    generator.subschema_for::<T>();
}

/// Semantic version 2.0.0 without build metadata. Numeric prerelease identifiers have no
/// leading zeros. Major, minor and patch run from 0 to 18446744073709551615, the bound that the
/// `semver` parser enforces.
#[derive(JsonSchema)]
// Schema only, like `ExternalPluginId`. The plugin manifest and lock readers check the value
// themselves. The definition lives here, not in the manifest schema, because the lock and
// the index are read and written by slopvac, and a definition they share must sit in a file
// that follows the output rule.
#[schemars(with = "String", transform = semver_pattern)]
pub(crate) struct Semver;

/// The `Semver` pattern, with the `u64` bound on each of the three numbers.
fn semver_pattern(schema: &mut schemars::Schema) {
    let n = format!("({})", slopvac_model::number_at_most(u64::MAX));
    let pre = r"(0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*)";
    schema.insert(
        "pattern".into(),
        Value::String(format!(r"^{n}\.{n}\.{n}(-{pre}(\.{pre})*)?(?![\s\S])")),
    );
}

/// The project config, which the reader accepts as input. The types are schema-only
/// (`slopvac_config::config_schema`), and the reader validates with its own shape tree.
fn config() -> Result<Value> {
    Ok(slopvac_config::config_schema())
}

/// The front-matter block, which the reader accepts as input. Its settings refer to the
/// config schema, which `slopvac-schemas` links.
fn frontmatter() -> Result<Value> {
    Ok(slopvac_config::frontmatter_schema())
}

/// The terms file, which the reader accepts as input. The types are schema-only
/// (`slopvac_terms::terms_schema`), and the reader validates the file itself.
fn terms() -> Result<Value> {
    Ok(slopvac_terms::terms_schema())
}

/// The word blocklist, which the reader accepts as input, in the same way.
fn blocklist() -> Result<Value> {
    Ok(slopvac_terms::blocklist_schema())
}

/// A style preset, which the readers accept as input. Its levels, names and category dials
/// refer to the config schema, which `slopvac-schemas` links.
fn style() -> Result<Value> {
    Ok(slopvac_config::style_schema())
}

/// A genre file, which the reader accepts as input. The types are schema-only
/// (`slopvac_context::genre_schema`), and the reader checks the file itself.
///
/// A schema that cannot be built is an [`Error::Build`] that keeps the typed cause.
fn genre() -> Result<Value> {
    genre_from(slopvac_context::genre_schema)
}

/// [`genre`], with the schema source handed in so a test can make it fail. This is the one
/// place that maps a [`slopvac_context::GenreSchemaError`] to an [`Error::Build`].
pub(crate) fn genre_from(
    source: impl FnOnce() -> std::result::Result<schemars::Schema, slopvac_context::GenreSchemaError>,
) -> Result<Value> {
    source()
        .map(schemars::Schema::to_value)
        .map_err(|source| Error::Build {
            file: "genre.schema.json",
            source: Box::new(source),
        })
}

fn rule() -> Result<Value> {
    Ok(schema_generator()
        .into_root_schema_for::<RuleFile>()
        .to_value())
}

/// A declarative tagger file, which the reader accepts as input.
fn tagger() -> Result<Value> {
    Ok(schema_generator()
        .into_root_schema_for::<slopvac_context::TaggerSpec>()
        .to_value())
}

fn category() -> Result<Value> {
    Ok(schema_generator()
        .into_root_schema_for::<Category>()
        .to_value())
}

/// The producer contract: what `Report` serializes, so a member the producer always writes
/// stays required even where `Deserialize` would accept it absent.
fn lint_report() -> Result<Value> {
    Ok(schema_settings(Contract::Serialize)
        .into_generator()
        .into_root_schema_for::<Report>()
        .to_value())
}
