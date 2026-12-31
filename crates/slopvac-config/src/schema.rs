//! Structural validation of `slopvac.toml` and the front-matter `slopvac:` block.
//!
//! The shapes mirror `schemas/v3/config.schema.json`, `schemas/v3/frontmatter.schema.json`
//! and `schemas/v3/style.schema.json`. The conformance corpus under
//! `schemas/v3/conformance/` is the shared test of both.

use std::ops::Range;

use slopvac_messages::closest;

use crate::diag::{Code, Diagnostic};
use crate::messages::{ConfigPhrase, ConfigText};
use crate::tree::{Entry, Node, Value};
use crate::version::SUPPORTED;
use slopvac_model::{RESERVED_ID, RESERVED_NAMESPACES, is_reserved_namespace, is_slug};

/// The shape a value must have.
#[derive(Debug, Clone)]
pub enum Shape {
    /// A string with at least one character.
    NonEmptyStr,
    /// A string that `check` accepts. `name` completes "a valid ...".
    Pattern {
        /// Name of the accepted form, such as "plugin id".
        name: &'static str,
        /// The accept test.
        check: fn(&str) -> bool,
    },
    /// A boolean.
    Bool,
    /// A string that `fault` accepts by returning `None`. Otherwise `fault` returns the reason.
    /// The diagnostic names the field and the reason and never the value, because the value
    /// may carry a credential.
    Source {
        /// Why a string is refused, or `None` when it is fine.
        fault: fn(&str) -> Option<&'static str>,
    },
    /// An integer within optional bounds.
    Int {
        /// Inclusive lower bound.
        min: Option<i64>,
        /// Inclusive upper bound.
        max: Option<i64>,
    },
    /// A density budget: a non-negative number, or `none` to clear the budget of a lower layer.
    Budget,
    /// A finite number above 0, such as a metric rule's threshold.
    Positive,
    /// An integer or float within optional bounds.
    Num {
        /// Inclusive lower bound.
        min: Option<f64>,
        /// Inclusive upper bound.
        max: Option<f64>,
    },
    /// One of a closed set of strings.
    Choice {
        /// The accepted strings.
        values: &'static [&'static str],
        /// Advice when a table appears where a bare value belongs.
        table_help: Option<&'static str>,
    },
    /// The schema version, which must be 3.
    Version,
    /// A list of at most `max_items` entries, checked as `list`.
    Capped {
        /// Most entries the list may hold.
        max_items: usize,
        /// The list shape.
        list: Box<Shape>,
    },
    /// A list of one item shape.
    List {
        /// Shape of each item.
        item: Box<Shape>,
        /// Minimum item count.
        min_items: usize,
        /// Whether items must differ.
        unique: bool,
        /// A key of table items that must differ between items, such as `id`.
        unique_key: Option<&'static str>,
    },
    /// A closed table.
    Table(TableShape),
    /// A table whose keys are data, such as the rule names under `rules`.
    Map {
        /// Accept test for a key.
        key: fn(&str) -> bool,
        /// Name of the accepted key form.
        key_name: &'static str,
        /// Shape of each value.
        value: Box<Shape>,
    },
    /// Any table, whatever its keys and values, such as the options of a hook, which only the
    /// hook reads.
    AnyTable,
    /// The `scalar` shape for a non-table value, the `table` shape for a table.
    Either {
        /// Shape of a non-table value.
        scalar: Box<Shape>,
        /// Shape of a table.
        table: Box<Shape>,
    },
}

/// A table with named fields. Keys outside `fields` are errors, except `x-` keys.
#[derive(Debug, Clone)]
pub struct TableShape {
    /// The fields.
    pub fields: Vec<(&'static str, Shape)>,
    /// Keys that must be present.
    pub required: Vec<&'static str>,
    /// Where the table sits, when whole-run keys are out of place in it.
    pub scope: Option<&'static str>,
}

/// Keys that apply to the whole run, never to one file.
const PROJECT_WIDE: &[&str] = &[
    "guidance",
    "network",
    "review",
    "plugins",
    "index",
    "formats",
    "hooks",
    "styles",
    "extends",
    "frontmatter",
    "mode",
    "exclude",
];

fn table(fields: Vec<(&'static str, Shape)>, required: &[&'static str]) -> Shape {
    Shape::Table(TableShape {
        fields,
        required: required.to_vec(),
        scope: None,
    })
}

fn scoped(
    scope: &'static str,
    fields: Vec<(&'static str, Shape)>,
    required: &[&'static str],
) -> Shape {
    Shape::Table(TableShape {
        fields,
        required: required.to_vec(),
        scope: Some(scope),
    })
}

fn choice(values: &'static [&'static str]) -> Shape {
    Shape::Choice {
        values,
        table_help: None,
    }
}

fn list(item: Shape) -> Shape {
    Shape::List {
        item: Box::new(item),
        min_items: 0,
        unique: false,
        unique_key: None,
    }
}

fn strings() -> Shape {
    list(Shape::NonEmptyStr)
}

pub(crate) fn is_ref(s: &str) -> bool {
    match s.split_once(':') {
        Some((plugin, name)) => is_slug(plugin) && is_slug(name),
        None => is_slug(s),
    }
}

/// A hook of a `[formats]` mapping: `<plugin>:<hook>`, both slugs. `core:<hook>` names a
/// built-in extractor, because `core` is the id of the built-in plugin.
pub(crate) fn is_hook_ref(s: &str) -> bool {
    s.split_once(':')
        .is_some_and(|(plugin, hook)| is_slug(plugin) && is_slug(hook))
}

/// The JSON Schema pattern that [`is_hook_ref`] implements.
pub(crate) const HOOK_REF_PATTERN: &str = r"^[a-z][a-z0-9-]*:[a-z][a-z0-9-]*(?![\s\S])";

pub(crate) fn is_rule_key(s: &str) -> bool {
    let name = match s.split_once(':') {
        Some((plugin, name)) if is_slug(plugin) => name,
        Some(_) => return false,
        None => s,
    };
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn any_plugin_id() -> Shape {
    Shape::Pattern {
        name: ConfigPhrase::NounAnyPluginId.as_static(),
        check: is_slug,
    }
}

/// The built-in plugin is compiled into the binary, so no config entry may name it.
fn is_plugin_id(s: &str) -> bool {
    is_slug(s) && s != RESERVED_ID
}

fn plugin_id() -> Shape {
    Shape::Pattern {
        name: ConfigPhrase::NounPluginId.as_static(),
        check: is_plugin_id,
    }
}

/// No extra index may take a reserved namespace: `slopvac` names the signed first-party index.
fn is_index_name(s: &str) -> bool {
    is_slug(s) && !is_reserved_namespace(s)
}

/// The JSON Schema pattern that [`is_ref`] implements.
pub(crate) const REF_PATTERN: &str = r"^([a-z][a-z0-9-]*:)?[a-z][a-z0-9-]*(?![\s\S])";

/// The JSON Schema pattern that [`is_rule_key`] implements.
pub(crate) const RULE_KEY_PATTERN: &str =
    r"^([a-z][a-z0-9-]*:)?[A-Za-z0-9][A-Za-z0-9._-]*(?![\s\S])";

/// The JSON Schema pattern that [`is_index_name`] implements: a slug that is not a reserved
/// namespace.
pub(crate) fn index_name_pattern() -> String {
    format!(
        r"^(?!({})(?![\s\S]))[a-z][a-z0-9-]*(?![\s\S])",
        RESERVED_NAMESPACES.join("|")
    )
}

/// The JSON Schema pattern for the scheme, host and user-info checks of [`index_source_fault`].
/// The reader refuses `char::is_whitespace`, Unicode `White_Space`. The engines read `\s`
/// differently (Python adds U+001C to U+001F, ECMA-262 adds U+FEFF), so the set is spelled out
/// in each class.
pub(crate) const INDEX_SOURCE_PATTERN: &str = r"^(oci|https)://[^\x09-\x0D\x20\x85\xA0\u1680\u2000-\u200A\u2028\u2029\u202F\u205F\u3000/?#@]+([/?#][^\x09-\x0D\x20\x85\xA0\u1680\u2000-\u200A\u2028\u2029\u202F\u205F\u3000]*)?(?![\s\S])";

fn index_name() -> Shape {
    Shape::Pattern {
        name: ConfigPhrase::NounIndexName.as_static(),
        check: is_index_name,
    }
}

/// The longest `source` of an extra index, in characters.
pub(crate) const INDEX_SOURCE_MAX: usize = 2048;

/// Why an extra-index source is refused, or `None` for an `oci://` or `https://` source with a
/// host and no user-info, as in the schema's `IndexExtraSource`. An `@` after the host is
/// allowed, because a digest reference uses one. The reason never repeats the source.
fn index_source_fault(s: &str) -> Option<&'static str> {
    let Some(rest) = s
        .strip_prefix("oci://")
        .or_else(|| s.strip_prefix("https://"))
    else {
        return Some(ConfigPhrase::ReasonSourceScheme.as_static());
    };
    if s.chars().count() > INDEX_SOURCE_MAX {
        return Some(ConfigPhrase::ReasonSourceTooLong.as_static());
    }
    if s.contains(char::is_whitespace) {
        return Some(ConfigPhrase::ReasonSourceSpace.as_static());
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') {
        return Some(ConfigPhrase::ReasonSourceUserInfo.as_static());
    }
    authority
        .is_empty()
        .then(|| ConfigPhrase::ReasonSourceHost.as_static())
}

fn index_source() -> Shape {
    Shape::Source {
        fault: index_source_fault,
    }
}

fn index() -> Shape {
    table(
        vec![
            ("default", Shape::Bool),
            (
                "extra",
                Shape::Capped {
                    max_items: crate::MAX_INDEX_EXTRA,
                    list: Box::new(Shape::List {
                        item: Box::new(table(
                            vec![("name", index_name()), ("source", index_source())],
                            &["name", "source"],
                        )),
                        min_items: 0,
                        unique: false,
                        unique_key: Some("name"),
                    }),
                },
            ),
        ],
        &[],
    )
}

/// The `[formats]` table: one optional key per binary format id, each naming the hook that
/// reads the format (plugin-protocol.md section 5.5.1). An id outside the list is an unknown
/// key.
fn formats() -> Shape {
    let hook = || Shape::Pattern {
        name: ConfigPhrase::NounHookRef.as_static(),
        check: is_hook_ref,
    };
    table(
        slopvac_extract::BinaryFormat::ALL
            .iter()
            .map(|format| (format.as_str(), hook()))
            .collect(),
        &[],
    )
}

/// Whether `s` is a key of `[hooks.extractors]`: a dot, then lowercase ASCII letters and
/// digits, in one or more dot-separated segments, at most [`HOOK_SUFFIX_MAX`] bytes. Whether the
/// last segment belongs to a built-in kind is the run's check, which knows the kind table.
pub(crate) fn is_hook_suffix(s: &str) -> bool {
    s.len() <= HOOK_SUFFIX_MAX
        && s.strip_prefix('.').is_some_and(|rest| {
            rest.split('.').all(|segment| {
                !segment.is_empty()
                    && segment
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            })
        })
}

/// The longest key of `[hooks.extractors]`, in bytes.
pub(crate) const HOOK_SUFFIX_MAX: usize = 32;

/// The JSON Schema pattern that [`is_hook_suffix`] implements, with the length cap as
/// `maxLength` beside it.
pub(crate) const HOOK_SUFFIX_PATTERN: &str = r"^\.[a-z0-9]+(\.[a-z0-9]+)*(?![\s\S])";

/// Whether `s` is a rule pattern of a `[[hooks.fixers]]` entry: a rule key, or `<plugin>:*`.
pub(crate) fn is_fixer_rule(s: &str) -> bool {
    s.strip_suffix(":*").map_or_else(|| is_rule_key(s), is_slug)
}

/// The JSON Schema pattern that [`is_fixer_rule`] implements.
pub(crate) const FIXER_RULE_PATTERN: &str =
    r"^(?:[a-z][a-z0-9-]*:\*|(?:[a-z][a-z0-9-]*:)?[A-Za-z0-9][A-Za-z0-9._-]*)(?![\s\S])";

/// The `[hooks]` table: the code hooks that `lint` and `setup` may call (config.md, section
/// 1.3.4). Each list names hooks as `<plugin>:<hook>`, each once. The run checks that each hook
/// exists with the kind its key needs.
fn hooks() -> Shape {
    let hook = || Shape::Pattern {
        name: ConfigPhrase::NounPluginHook.as_static(),
        check: is_hook_ref,
    };
    let hooks = || Shape::List {
        item: Box::new(hook()),
        min_items: 0,
        unique: true,
        unique_key: None,
    };
    table(
        vec![
            ("taggers", hooks()),
            (
                "extractors",
                Shape::Map {
                    key: is_hook_suffix,
                    key_name: ConfigPhrase::NounHookSuffix.as_static(),
                    value: Box::new(hook()),
                },
            ),
            (
                "scorers",
                Shape::List {
                    item: Box::new(table(
                        vec![
                            ("hook", hook()),
                            (
                                "min",
                                Shape::Num {
                                    min: Some(0.0),
                                    max: None,
                                },
                            ),
                        ],
                        &["hook"],
                    )),
                    min_items: 0,
                    unique: false,
                    unique_key: Some("hook"),
                },
            ),
            (
                "fixers",
                list(table(
                    vec![
                        ("hook", hook()),
                        (
                            "rules",
                            Shape::List {
                                item: Box::new(Shape::Pattern {
                                    name: ConfigPhrase::NounFixerRule.as_static(),
                                    check: is_fixer_rule,
                                }),
                                min_items: 1,
                                unique: true,
                                unique_key: None,
                            },
                        ),
                    ],
                    &["hook", "rules"],
                )),
            ),
            ("reporters", hooks()),
            ("recipes", hooks()),
            (
                "options",
                Shape::Map {
                    key: is_hook_ref,
                    key_name: ConfigPhrase::NounPluginHook.as_static(),
                    value: Box::new(Shape::AnyTable),
                },
            ),
        ],
        &[],
    )
}

fn reference() -> Shape {
    Shape::Pattern {
        name: ConfigPhrase::NounReference.as_static(),
        check: is_ref,
    }
}

/// The levels a rule or category reports at.
pub(crate) const LEVELS: &[&str] = crate::level::NAMES;
/// The built-in strictness tiers.
pub(crate) const PROFILES: &[&str] = &["strict", "normal", "relaxed"];
/// The profile when no layer sets `profile.name`. One of [`PROFILES`].
pub(crate) const DEFAULT_PROFILE: &str = "normal";
/// The paths no layer has to exclude by hand: the built-in `exclude` list. A `**/<name>/**`
/// entry names a directory that a directory walk leaves out without opening it, unless the
/// config that governs the walk re-includes it (`docs/contract/config.md`, section 4).
pub(crate) const DEFAULT_EXCLUDE: &[&str] = &[
    "**/node_modules/**",
    "**/apm_modules/**",
    "**/.venv/**",
    "**/venv/**",
    "**/dist/**",
    "**/build/**",
    "**/vendor/**",
    "**/target/**",
    "**/__pycache__/**",
    "**/CHANGELOG.md",
    "**/.git/**",
];
/// The spelling targets.
pub(crate) const LOCALES: &[&str] = &["en-US", "en-GB", "und"];
/// The spelling target when no layer sets `locale`.
pub(crate) const DEFAULT_LOCALE: &str = "en-US";
/// The input surfaces.
pub(crate) const MODES: &[&str] = &["prose", "code-comments"];
/// The detail levels of the rendered `prime` topics.
pub(crate) const GUIDANCE_LEVELS: &[&str] = &["brief", "standard", "full"];
/// The values of `guidance.write`.
pub(crate) const GUIDANCE_WRITE: &[&str] = &["auto", "off"];
/// The values of `guidance.review`.
pub(crate) const GUIDANCE_REVIEW: &[&str] = &["auto", "ask", "off"];
/// The values of `guidance.review_depth`.
pub(crate) const GUIDANCE_DEPTHS: &[&str] = &["self", "subagent", "adversary"];
/// The values of `guidance.report`.
pub(crate) const GUIDANCE_REPORT: &[&str] = &["ask", "off"];
/// The fields of a front-matter block, and the values `[frontmatter] allow` takes.
pub(crate) const SETTINGS_KEYS: &[&str] = &[
    "genre",
    "profile",
    "locale",
    "thresholds",
    "categories",
    "rules",
    "rule_thresholds",
    "terms",
];
/// The fields a document may set when its project config says nothing.
pub(crate) const DEFAULT_ALLOW: &[&str] = &["genre", "locale", "terms"];
/// Bounds of `profile.severity_shift`, in steps.
pub(crate) const SHIFT_MIN: i64 = -2;
/// Bounds of `profile.severity_shift`, in steps.
pub(crate) const SHIFT_MAX: i64 = 2;
/// Bounds of `thresholds.min_score`.
pub(crate) const SCORE_MAX: u32 = 100;
/// The least value of a count, a weight or a density budget.
pub(crate) const MINIMUM: u32 = 0;
/// The fewest entries in a `files` list.
pub(crate) const MIN_FILES: usize = 1;
/// The fewest characters in a string that may not be empty.
pub(crate) const MIN_STRING: usize = 1;
/// The category budget that clears a budget a lower layer set.
pub(crate) const BUDGET_NONE: &str = "none";
/// The default of `mode`.
pub(crate) const DEFAULT_MODE: &str = "prose";
/// The default of `guidance.level`.
pub(crate) const DEFAULT_GUIDANCE_LEVEL: &str = "standard";
/// The default of `guidance.write`.
pub(crate) const DEFAULT_GUIDANCE_WRITE: &str = "auto";
/// The default of `guidance.review`.
pub(crate) const DEFAULT_GUIDANCE_REVIEW: &str = "auto";
/// The default of `guidance.review_depth`.
pub(crate) const DEFAULT_GUIDANCE_DEPTH: &str = "subagent";
/// The default of `guidance.report`.
pub(crate) const DEFAULT_GUIDANCE_REPORT: &str = "ask";
/// The default of `frontmatter.enabled`.
pub(crate) const DEFAULT_FRONTMATTER_ENABLED: bool = true;
/// The default of a style's `genre_settings`.
pub(crate) const DEFAULT_GENRE_SETTINGS: bool = true;
/// The default of `network.offline`.
pub(crate) const DEFAULT_OFFLINE: bool = false;
/// The default of `network.update_check`.
pub(crate) const DEFAULT_UPDATE_CHECK: bool = true;
/// The default of `index.default`.
pub(crate) const DEFAULT_INDEX_DEFAULT: bool = true;

fn level() -> Shape {
    choice(LEVELS)
}

fn rule_level() -> Shape {
    Shape::Choice {
        values: LEVELS,
        table_help: Some(ConfigPhrase::HelpBareLevel.as_static()),
    }
}

fn profile() -> Shape {
    Shape::Either {
        scalar: Box::new(choice(PROFILES)),
        table: Box::new(table(
            vec![
                ("name", choice(PROFILES)),
                (
                    "severity_shift",
                    Shape::Int {
                        min: Some(SHIFT_MIN),
                        max: Some(SHIFT_MAX),
                    },
                ),
            ],
            &[],
        )),
    }
}

fn non_negative() -> Shape {
    Shape::Num {
        min: Some(f64::from(MINIMUM)),
        max: None,
    }
}

fn thresholds() -> Shape {
    let count = Shape::Int {
        min: Some(i64::from(MINIMUM)),
        max: None,
    };
    table(
        vec![
            ("max_total_per_100_words", non_negative()),
            ("max_errors", count.clone()),
            ("max_warnings", count.clone()),
            (
                "min_score",
                Shape::Num {
                    min: Some(f64::from(MINIMUM)),
                    max: Some(f64::from(SCORE_MAX)),
                },
            ),
            ("max_unicode_dashes", count),
        ],
        &[],
    )
}

fn category_settings() -> Shape {
    Shape::Either {
        scalar: Box::new(level()),
        table: Box::new(table(
            vec![
                ("severity", level()),
                ("minimum_severity", level()),
                ("max_per_100_words", Shape::Budget),
                ("weight", non_negative()),
            ],
            &[],
        )),
    }
}

fn keyed(value: Shape) -> Shape {
    Shape::Map {
        key: is_rule_key,
        key_name: ConfigPhrase::NounRuleKey.as_static(),
        value: Box::new(value),
    }
}

fn terms() -> Shape {
    table(
        vec![
            ("allow", strings()),
            ("files", strings()),
            ("blocklists", strings()),
        ],
        &[],
    )
}

fn settings_fields() -> Vec<(&'static str, Shape)> {
    vec![
        ("profile", profile()),
        ("locale", choice(LOCALES)),
        ("thresholds", thresholds()),
        ("categories", keyed(category_settings())),
        ("rules", keyed(rule_level())),
        ("rule_thresholds", keyed(Shape::Positive)),
        ("terms", terms()),
    ]
}

fn files() -> Shape {
    Shape::List {
        item: Box::new(Shape::NonEmptyStr),
        min_items: MIN_FILES,
        unique: false,
        unique_key: None,
    }
}

/// The pattern of an environment variable name that a plugin entry may allow, the same as the
/// manifest's `env` names: uppercase ASCII letters, digits and underscores, not starting with a
/// digit.
pub(crate) const ENV_NAME_PATTERN: &str = r"^[A-Z_][A-Z0-9_]*(?![\s\S])";

fn is_env_name(s: &str) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_uppercase() || c == '_')
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

fn env_names() -> Shape {
    Shape::List {
        item: Box::new(Shape::Pattern {
            name: ConfigPhrase::NounEnvName.as_static(),
            check: is_env_name,
        }),
        min_items: 0,
        unique: true,
        unique_key: None,
    }
}

fn source() -> Shape {
    table(
        vec![
            ("id", plugin_id()),
            ("source", Shape::NonEmptyStr),
            ("version", Shape::NonEmptyStr),
            ("env", env_names()),
        ],
        &["id", "source"],
    )
}

/// The shape of `slopvac.toml`.
#[must_use]
pub fn config_shape() -> Shape {
    let mut override_fields = settings_fields();
    override_fields.push(("files", files()));
    let mut genre_fields = settings_fields();
    genre_fields.push(("files", files()));
    genre_fields.push(("genre", reference()));
    table(
        vec![
            ("schema_version", Shape::Version),
            ("mode", choice(MODES)),
            ("extends", strings()),
            ("styles", list(reference())),
            ("exclude", strings()),
            (
                "plugins",
                Shape::List {
                    item: Box::new(source()),
                    min_items: 0,
                    unique: false,
                    unique_key: Some("id"),
                },
            ),
            ("index", index()),
            ("formats", formats()),
            ("hooks", hooks()),
            (
                "genres",
                list(scoped(
                    ConfigPhrase::ScopeGenreBlock.as_static(),
                    genre_fields,
                    &["genre", "files"],
                )),
            ),
            (
                "frontmatter",
                table(
                    vec![
                        ("enabled", Shape::Bool),
                        (
                            "allow",
                            Shape::List {
                                item: Box::new(choice(SETTINGS_KEYS)),
                                min_items: 0,
                                unique: true,
                                unique_key: None,
                            },
                        ),
                    ],
                    &[],
                ),
            ),
            (
                "guidance",
                table(
                    vec![
                        ("level", choice(GUIDANCE_LEVELS)),
                        ("write", choice(GUIDANCE_WRITE)),
                        ("review", choice(GUIDANCE_REVIEW)),
                        ("review_depth", choice(GUIDANCE_DEPTHS)),
                        ("report", choice(GUIDANCE_REPORT)),
                    ],
                    &[],
                ),
            ),
            (
                "overrides",
                list(scoped(
                    ConfigPhrase::ScopeOverride.as_static(),
                    override_fields,
                    &["files"],
                )),
            ),
            (
                "network",
                table(
                    vec![("offline", Shape::Bool), ("update_check", Shape::Bool)],
                    &[],
                ),
            ),
            (
                "review",
                table(
                    vec![
                        ("provider", any_plugin_id()),
                        ("model", Shape::NonEmptyStr),
                        ("author_model", Shape::NonEmptyStr),
                    ],
                    &[],
                ),
            ),
        ]
        .into_iter()
        .chain(settings_fields())
        .collect(),
        &["schema_version"],
    )
}

/// The pattern of a path relative to the file that names it, as the style schema publishes it:
/// no leading slash or backslash, no drive letter, no backslash and no `..` segment. A property
/// test in `schema/patterns.rs` holds `is_rel_path` and this pattern to one verdict.
pub(crate) const REL_PATH_PATTERN: &str =
    r"^(?![/\\])(?![A-Za-z]:)(?!.*\\)(?!(.*/)?\.\.(/|(?![\s\S])))";

/// Whether `s` has at least [`MIN_STRING`] characters. Only that many are counted, so a long
/// string costs nothing extra. This is the one length check for a string that may not be empty.
pub(crate) fn has_min_length(s: &str) -> bool {
    s.chars().take(MIN_STRING).count() >= MIN_STRING
}

fn is_rel_path(s: &str) -> bool {
    let drive = s.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && s.as_bytes().get(1) == Some(&b':');
    has_min_length(s)
        && !s.starts_with(['/', '\\'])
        && !drive
        && !s.contains('\\')
        && !s.split('/').any(|seg| seg == "..")
}

/// The shape of a style preset file that the core plugin ships.
#[must_use]
pub fn style_shape() -> Shape {
    table(
        vec![
            ("schema_version", Shape::Version),
            ("description", Shape::NonEmptyStr),
            (
                "extends",
                Shape::List {
                    item: Box::new(reference()),
                    min_items: 0,
                    unique: true,
                    unique_key: None,
                },
            ),
            (
                "conflicts",
                Shape::List {
                    item: Box::new(reference()),
                    min_items: 0,
                    unique: true,
                    unique_key: None,
                },
            ),
            ("categories", keyed(category_settings())),
            ("rules", keyed(rule_level())),
            ("genre_settings", Shape::Bool),
            (
                "terms",
                table(
                    vec![
                        ("allow", strings()),
                        (
                            "blocklists",
                            list(Shape::Pattern {
                                name: ConfigPhrase::NounRelativePath.as_static(),
                                check: is_rel_path,
                            }),
                        ),
                    ],
                    &[],
                ),
            ),
        ],
        &["schema_version"],
    )
}

/// The shape of a style preset file that a plugin ships: the core shape without the core-only
/// key `genre_settings`, which the checker then reports as an unknown key.
fn plugin_style_shape() -> Shape {
    let mut shape = style_shape();
    if let Shape::Table(t) = &mut shape {
        t.fields.retain(|(name, _)| *name != "genre_settings");
    }
    shape
}

/// The shape of the `slopvac:` block of a document's front matter.
#[must_use]
pub fn block_shape() -> Shape {
    scoped(
        ConfigPhrase::ScopeFrontMatter.as_static(),
        vec![
            ("v", Shape::Version),
            ("genre", reference()),
            ("profile", profile()),
            ("locale", choice(LOCALES)),
            ("thresholds", thresholds()),
            ("categories", keyed(category_settings())),
            ("rules", keyed(rule_level())),
            ("rule_thresholds", keyed(Shape::Positive)),
            ("terms", table(vec![("allow", strings())], &[])),
        ],
        &["v"],
    )
}

/// The shape of an inline directive: the front-matter fields, with no version.
#[must_use]
pub fn directive_shape() -> Shape {
    let Shape::Table(mut t) = block_shape() else {
        unreachable!("the block shape is a table");
    };
    t.fields.retain(|(name, _)| *name != "v");
    t.required.clear();
    t.scope = Some(ConfigPhrase::ScopeDirective.as_static());
    Shape::Table(t)
}

struct Ctx<'a> {
    text: &'a str,
    out: Vec<Diagnostic>,
}

impl Ctx<'_> {
    fn push(
        &mut self,
        code: Code,
        span: Range<usize>,
        path: &[String],
        message: String,
        label: String,
        help: Option<String>,
    ) {
        self.out.push(Diagnostic {
            code,
            message,
            label,
            span,
            help,
            path: path.to_vec(),
            excerpt: true,
            located: true,
            data: None,
        });
    }

    fn type_error(&mut self, node: &Node, path: &[String], expected: &str, help: Option<String>) {
        let found = node.kind();
        self.push(
            Code::InvalidType,
            node.span.clone(),
            path,
            ConfigText::TypeMismatch {
                expected: expected.to_owned(),
                found: found.to_owned(),
            }
            .to_string(),
            ConfigText::FoundHere {
                found: found.to_owned(),
            }
            .to_string(),
            help,
        );
    }

    fn value_error(
        &mut self,
        node: &Node,
        path: &[String],
        message: String,
        label: String,
        help: Option<String>,
    ) {
        self.push(
            Code::InvalidValue,
            node.span.clone(),
            path,
            message,
            label,
            help,
        );
    }

    /// The first line of a node, so a missing key points at a header and not at a whole file.
    fn head(&self, node: &Node) -> Range<usize> {
        let start = node.span.start.min(self.text.len());
        let end = self.text[start..]
            .find('\n')
            .map_or(node.span.end, |i| start + i)
            .min(node.span.end.max(start));
        start..end
    }
}

fn child(path: &[String], seg: &str) -> Vec<String> {
    let mut p = path.to_vec();
    p.push(seg.to_owned());
    p
}

fn check(ctx: &mut Ctx<'_>, node: &Node, shape: &Shape, path: &[String]) {
    match shape {
        Shape::NonEmptyStr => match &node.value {
            Value::Str(s) if !has_min_length(s) => {
                ctx.value_error(
                    node,
                    path,
                    ConfigPhrase::EmptyString.text(),
                    ConfigPhrase::LabelEmptyString.text(),
                    None,
                );
            }
            Value::Str(_) => {}
            _ => ctx.type_error(node, path, ConfigPhrase::KindString.as_static(), None),
        },
        Shape::Pattern { name, check } => match &node.value {
            Value::Str(s) if check(s) => {}
            Value::Str(s) => ctx.value_error(
                node,
                path,
                ConfigText::NotValid {
                    value: s.clone(),
                    name: (*name).to_owned(),
                }
                .to_string(),
                ConfigPhrase::LabelNotValidHere.text(),
                None,
            ),
            _ => ctx.type_error(node, path, ConfigPhrase::KindString.as_static(), None),
        },
        Shape::Source { fault } => check_source(ctx, node, *fault, path),
        Shape::Bool => {
            if !matches!(node.value, Value::Bool(_)) {
                ctx.type_error(node, path, ConfigPhrase::KindBoolean.as_static(), None);
            }
        }
        Shape::Int { min, max } => check_int(ctx, node, *min, *max, path),
        Shape::Budget => match &node.value {
            Value::Str(s) if s == BUDGET_NONE => {}
            Value::Str(s) => ctx.value_error(
                node,
                path,
                ConfigText::NotBudget { value: s.clone() }.to_string(),
                ConfigPhrase::LabelNotAccepted.text(),
                Some(ConfigPhrase::HelpBudget.text()),
            ),
            _ => check_num(ctx, node, Some(f64::from(MINIMUM)), None, path),
        },
        Shape::Num { min, max } => check_num(ctx, node, *min, *max, path),
        Shape::Positive => check_positive(ctx, node, path),
        Shape::Choice { values, table_help } => check_choice(ctx, node, values, *table_help, path),
        Shape::Version => check_version_value(ctx, node, path),
        Shape::Capped { max_items, list } => check_capped(ctx, node, *max_items, list, path),
        Shape::List {
            item,
            min_items,
            unique,
            unique_key,
        } => check_list(ctx, node, item, *min_items, (*unique, *unique_key), path),
        Shape::Table(t) => check_table(ctx, node, t, path),
        Shape::Map {
            key,
            key_name,
            value,
        } => check_map(ctx, node, (*key, key_name), value, path),
        Shape::AnyTable => {
            if !matches!(node.value, Value::Table(_)) {
                ctx.type_error(node, path, ConfigPhrase::KindTable.as_static(), None);
            }
        }
        Shape::Either { scalar, table } => {
            if matches!(node.value, Value::Table(_)) {
                check(ctx, node, table, path);
            } else {
                check(ctx, node, scalar, path);
            }
        }
    }
}

fn check_map(
    ctx: &mut Ctx<'_>,
    node: &Node,
    (key, key_name): (fn(&str) -> bool, &str),
    value: &Shape,
    path: &[String],
) {
    let Value::Table(entries) = &node.value else {
        ctx.type_error(node, path, ConfigPhrase::KindTable.as_static(), None);
        return;
    };
    for e in entries {
        let p = child(path, &e.key);
        if !key(&e.key) {
            ctx.push(
                Code::InvalidValue,
                e.key_span.clone(),
                &p,
                ConfigText::NotValid {
                    value: e.key.clone(),
                    name: key_name.to_owned(),
                }
                .to_string(),
                ConfigPhrase::LabelNotValidHere.text(),
                Some(ConfigPhrase::HelpReferenceKey.text()),
            );
        }
        check(ctx, &e.node, value, &p);
    }
}

fn check_version_value(ctx: &mut Ctx<'_>, node: &Node, path: &[String]) {
    match node.value {
        Value::Int(n) if n == SUPPORTED => {}
        Value::Int(n) if n > SUPPORTED => ctx.value_error(
            node,
            path,
            ConfigText::VersionNewer {
                version: n.to_string(),
            }
            .to_string(),
            ConfigText::LabelReadsSupportedVersion {
                supported: SUPPORTED.to_string(),
            }
            .to_string(),
            Some(ConfigPhrase::HelpUpgrade.text()),
        ),
        Value::Int(n) => ctx.value_error(
            node,
            path,
            ConfigText::VersionUnsupported {
                version: n.to_string(),
                supported: SUPPORTED.to_string(),
            }
            .to_string(),
            ConfigText::LabelMustBeSupportedVersion {
                supported: SUPPORTED.to_string(),
            }
            .to_string(),
            Some(ConfigPhrase::HelpMigrateVersion.text()),
        ),
        _ => ctx.type_error(
            node,
            path,
            &ConfigText::KindSupportedVersion {
                supported: SUPPORTED.to_string(),
            }
            .to_string(),
            None,
        ),
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "schema numbers are far below 2^53"
)]
fn as_f64(i: i64) -> f64 {
    i as f64
}

fn check_int(ctx: &mut Ctx<'_>, node: &Node, min: Option<i64>, max: Option<i64>, path: &[String]) {
    let Value::Int(i) = node.value else {
        ctx.type_error(node, path, ConfigPhrase::KindInteger.as_static(), None);
        return;
    };
    if min.is_some_and(|m| i < m) || max.is_some_and(|m| i > m) {
        ctx.value_error(
            node,
            path,
            ConfigText::OutOfRange {
                value: i.to_string(),
            }
            .to_string(),
            range_label(min.map(as_f64), max.map(as_f64)),
            None,
        );
    }
}

fn check_num(ctx: &mut Ctx<'_>, node: &Node, min: Option<f64>, max: Option<f64>, path: &[String]) {
    let n = match node.value {
        Value::Int(i) => as_f64(i),
        Value::Float(f) => f,
        _ => {
            ctx.type_error(node, path, ConfigPhrase::KindNumber.as_static(), None);
            return;
        }
    };
    if !n.is_finite() {
        ctx.value_error(
            node,
            path,
            ConfigText::NotFinite {
                value: n.to_string(),
            }
            .to_string(),
            ConfigPhrase::LabelMustBeFinite.text(),
            None,
        );
    } else if min.is_some_and(|m| n < m) || max.is_some_and(|m| n > m) {
        ctx.value_error(
            node,
            path,
            ConfigText::OutOfRange {
                value: n.to_string(),
            }
            .to_string(),
            range_label(min, max),
            None,
        );
    }
}

/// A finite number above 0. A number of another kind is refused as [`check_num`] refuses it.
fn check_positive(ctx: &mut Ctx<'_>, node: &Node, path: &[String]) {
    let n = match node.value {
        Value::Int(i) => as_f64(i),
        Value::Float(f) if f.is_finite() => f,
        _ => return check_num(ctx, node, None, None, path),
    };
    if n <= 0.0 {
        ctx.value_error(
            node,
            path,
            ConfigText::OutOfRange {
                value: n.to_string(),
            }
            .to_string(),
            ConfigText::RangeAbove {
                min: f64::from(MINIMUM).to_string(),
            }
            .to_string(),
            None,
        );
    }
}

fn check_choice(
    ctx: &mut Ctx<'_>,
    node: &Node,
    values: &[&str],
    table_help: Option<&str>,
    path: &[String],
) {
    let expected = ConfigText::ExpectedOneOf {
        values: join_ticks(values),
    }
    .to_string();
    match &node.value {
        Value::Str(s) if values.contains(&s.as_str()) => {}
        Value::Str(s) => {
            let help = closest(s, values.iter().copied()).map_or_else(
                || {
                    ConfigText::UseOneOf {
                        expected: expected.clone(),
                    }
                    .to_string()
                },
                |c| {
                    ConfigText::DidYouMean {
                        suggestion: c.to_owned(),
                    }
                    .to_string()
                },
            );
            ctx.value_error(
                node,
                path,
                ConfigText::NotAccepted { value: s.clone() }.to_string(),
                ConfigPhrase::LabelNotAccepted.text(),
                Some(help),
            );
        }
        Value::Table(_) => ctx.type_error(node, path, &expected, table_help.map(str::to_owned)),
        _ => ctx.type_error(node, path, &expected, None),
    }
}

fn check_list(
    ctx: &mut Ctx<'_>,
    node: &Node,
    item: &Shape,
    min_items: usize,
    (unique, unique_key): (bool, Option<&'static str>),
    path: &[String],
) {
    let Value::Array(items) = &node.value else {
        ctx.type_error(node, path, ConfigPhrase::KindArray.as_static(), None);
        return;
    };
    if items.len() < min_items {
        ctx.value_error(
            node,
            path,
            ConfigText::ListTooShort { min_items }.to_string(),
            ConfigPhrase::LabelEmptyList.text(),
            None,
        );
    }
    for (i, it) in items.iter().enumerate() {
        check(ctx, it, item, &child(path, &i.to_string()));
        if unique && items[..i].iter().any(|prev| prev.to_json() == it.to_json()) {
            ctx.value_error(
                it,
                &child(path, &i.to_string()),
                ConfigPhrase::ListRepeats.text(),
                ConfigPhrase::LabelRepeated.text(),
                None,
            );
        }
        if let Some(key) = unique_key {
            check_unique_key(ctx, &items[..i], it, key, &child(path, &i.to_string()));
        }
    }
}

/// Flags `item` when an earlier item holds the same string under `key`.
fn check_unique_key(ctx: &mut Ctx<'_>, earlier: &[Node], item: &Node, key: &str, path: &[String]) {
    let Some(value) = item.get(key) else { return };
    let Some(text) = value.as_str() else { return };
    if earlier
        .iter()
        .any(|prev| prev.get(key).and_then(Node::as_str) == Some(text))
    {
        ctx.value_error(
            value,
            &child(path, key),
            ConfigText::KeyRepeated {
                value: text.to_owned(),
                key: key.to_owned(),
            }
            .to_string(),
            ConfigPhrase::LabelRepeated.text(),
            Some(
                ConfigText::HelpRemoveRepeatedKey {
                    key: key.to_owned(),
                }
                .to_string(),
            ),
        );
    }
}

fn check_table(ctx: &mut Ctx<'_>, node: &Node, shape: &TableShape, path: &[String]) {
    let Value::Table(entries) = &node.value else {
        ctx.type_error(node, path, ConfigPhrase::KindTable.as_static(), None);
        return;
    };
    for e in entries {
        check_entry(ctx, e, shape, path);
    }
    for req in &shape.required {
        if node.entry(req).is_none() {
            ctx.push(
                Code::MissingKey,
                ctx.head(node),
                path,
                ConfigText::MissingKeyMessage {
                    key: (*req).to_owned(),
                }
                .to_string(),
                ConfigText::MissingKeyLabel {
                    key: (*req).to_owned(),
                }
                .to_string(),
                None,
            );
        }
    }
}

fn check_entry(ctx: &mut Ctx<'_>, e: &Entry, shape: &TableShape, path: &[String]) {
    let p = child(path, &e.key);
    if let Some((_, field)) = shape.fields.iter().find(|(name, _)| *name == e.key) {
        check(ctx, &e.node, field, &p);
        return;
    }
    if e.key.starts_with("x-") {
        return;
    }
    let (message, help) = match shape.scope {
        Some(scope) if PROJECT_WIDE.contains(&e.key.as_str()) => (
            ConfigText::ProjectWideKey {
                key: e.key.clone(),
                scope: scope.to_owned(),
            }
            .to_string(),
            Some(ConfigText::ProjectWideHelp { key: e.key.clone() }.to_string()),
        ),
        _ if path.is_empty()
            && e.key == "root"
            && shape.fields.iter().any(|(n, _)| *n == "plugins") =>
        {
            (
                ConfigText::UnknownKeyMessage { key: e.key.clone() }.to_string(),
                Some(ConfigText::RootKeyHelp.to_string()),
            )
        }
        _ => (
            ConfigText::UnknownKeyMessage { key: e.key.clone() }.to_string(),
            closest(&e.key, shape.fields.iter().map(|(n, _)| *n)).map(|c| {
                ConfigText::DidYouMean {
                    suggestion: c.to_owned(),
                }
                .to_string()
            }),
        ),
    };
    ctx.push(
        Code::UnknownKey,
        e.key_span.clone(),
        &p,
        message,
        ConfigPhrase::LabelNotKnownKey.text(),
        help,
    );
}

/// A key path as a person writes it: `index.extra[0].source`.
fn field_name(path: &[String]) -> String {
    let mut out = String::new();
    for seg in path {
        if seg.bytes().all(|b| b.is_ascii_digit()) {
            out.push('[');
            out.push_str(seg);
            out.push(']');
        } else {
            if !out.is_empty() {
                out.push('.');
            }
            out.push_str(seg);
        }
    }
    out
}

/// A string whose refusal names the field and the reason and never the value.
fn check_source(
    ctx: &mut Ctx<'_>,
    node: &Node,
    fault: fn(&str) -> Option<&'static str>,
    path: &[String],
) {
    let Value::Str(s) = &node.value else {
        ctx.type_error(node, path, ConfigPhrase::KindString.as_static(), None);
        return;
    };
    if let Some(reason) = fault(s) {
        ctx.value_error(
            node,
            path,
            ConfigText::SourceRefused {
                field: field_name(path),
                reason: reason.to_owned(),
            }
            .to_string(),
            ConfigPhrase::LabelNotValidHere.text(),
            None,
        );
    }
}

/// A list that holds at most `max_items` entries, then the checks of `list`.
fn check_capped(ctx: &mut Ctx<'_>, node: &Node, max_items: usize, list: &Shape, path: &[String]) {
    if matches!(&node.value, Value::Array(items) if items.len() > max_items) {
        ctx.value_error(
            node,
            path,
            ConfigText::ListTooLong { max_items }.to_string(),
            ConfigPhrase::LabelNotValidHere.text(),
            None,
        );
    } else {
        check(ctx, node, list, path);
    }
}

fn join_ticks(values: &[&str]) -> String {
    values
        .iter()
        .map(|v| format!("`{v}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn range_label(min: Option<f64>, max: Option<f64>) -> String {
    match (min, max) {
        (Some(lo), Some(hi)) => ConfigText::RangeBetween {
            min: lo.to_string(),
            max: hi.to_string(),
        }
        .to_string(),
        (Some(lo), None) => ConfigText::RangeAtLeast {
            min: lo.to_string(),
        }
        .to_string(),
        (None, Some(hi)) => ConfigText::RangeAtMost {
            max: hi.to_string(),
        }
        .to_string(),
        (None, None) => ConfigPhrase::LabelOutOfRange.text(),
    }
}

/// Check a parsed `slopvac.toml` against the config schema.
#[must_use]
pub fn validate_config(root: &Node, text: &str) -> Vec<Diagnostic> {
    let mut ctx = Ctx {
        text,
        out: Vec::new(),
    };
    check(&mut ctx, root, &config_shape(), &[]);
    ctx.out
}

/// Check a parsed style preset that the core plugin ships against the style schema.
#[must_use]
pub fn validate_style(root: &Node, text: &str) -> Vec<Diagnostic> {
    let mut ctx = Ctx {
        text,
        out: Vec::new(),
    };
    check(&mut ctx, root, &style_shape(), &[]);
    ctx.out
}

/// As [`validate_style`], for a style preset that a plugin ships. `genre_settings` is a
/// core-only key, so a plugin style that sets it gets the error of an unknown key.
#[must_use]
pub fn validate_plugin_style(root: &Node, text: &str) -> Vec<Diagnostic> {
    let mut ctx = Ctx {
        text,
        out: Vec::new(),
    };
    check(&mut ctx, root, &plugin_style_shape(), &[]);
    ctx.out
}

/// Check the `slopvac:` block of a parsed front-matter mapping.
///
/// The front matter must be a mapping, so a sequence, a scalar or an empty document is an
/// error at the root. A mapping without a `slopvac` key has nothing to check. A caller that
/// treats an empty front-matter block as absent skips it before calling this.
#[must_use]
pub fn validate_frontmatter(root: &Node, text: &str) -> Vec<Diagnostic> {
    let mut ctx = Ctx {
        text,
        out: Vec::new(),
    };
    if !matches!(root.value, Value::Table(_)) {
        let mut shown = root.clone();
        if shown.span.is_empty() {
            shown.span = 0..text.find('\n').unwrap_or(text.len());
        }
        ctx.type_error(&shown, &[], ConfigPhrase::KindMapping.as_static(), None);
        return ctx.out;
    }
    let Some(block) = root.get("slopvac") else {
        return Vec::new();
    };
    check(&mut ctx, block, &block_shape(), &["slopvac".to_owned()]);
    ctx.out
}

/// Check the fields of one inline directive, parsed into a table.
#[must_use]
pub fn validate_directive(node: &Node, text: &str) -> Vec<Diagnostic> {
    let mut ctx = Ctx {
        text,
        out: Vec::new(),
    };
    check(
        &mut ctx,
        node,
        &directive_shape(),
        &["directive".to_owned()],
    );
    ctx.out
}

#[cfg(test)]
mod patterns;

#[cfg(test)]
mod tests {
    #[test]
    fn the_default_locale_is_a_locale() {
        assert!(super::LOCALES.contains(&super::DEFAULT_LOCALE));
    }
}
