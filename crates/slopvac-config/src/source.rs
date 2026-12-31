//! Where a setting came from, and the settings a layer contributes.

use std::num::NonZeroUsize;

use serde_json::Value as Json;
use slopvac_model::{ConfigLayer, ConfigSource};

/// A source with no file, such as `core`, `cli` or `env`.
#[must_use]
pub fn bare_source(layer: ConfigLayer) -> ConfigSource {
    ConfigSource {
        layer,
        file: None,
        line: None,
        column: None,
    }
}

/// Qualify a bare `categories`, `rules` or `rule_thresholds` key in a setting `path` to
/// `plugin`; see
/// [`Setting::qualify_to`].
pub fn qualify_path(path: &mut [String], plugin: &str) {
    if let [head, key, ..] = path
        && (head == "categories" || crate::flatten::is_rule_map(head))
        && !key.contains(':')
    {
        *key = format!("{plugin}:{key}");
    }
}

/// The `categories`, `rules` or `rule_thresholds` key in a setting `path` when it is qualified
/// to a plugin other
/// than `plugin`; see [`Setting::foreign_key`].
#[must_use]
pub fn foreign_path_key<'a>(path: &'a [String], plugin: &str) -> Option<&'a str> {
    match path {
        [head, key, ..]
            if (head == "categories" || crate::flatten::is_rule_map(head))
                && key
                    .split_once(':')
                    .is_some_and(|(owner, _)| owner != plugin) =>
        {
            Some(key)
        }
        _ => None,
    }
}

/// A source at a file position. `line` and `column` are one-based; a zero leaves that part out.
#[must_use]
pub fn located_source(
    layer: ConfigLayer,
    file: Option<String>,
    line: usize,
    column: usize,
) -> ConfigSource {
    ConfigSource {
        layer,
        file,
        line: NonZeroUsize::new(line),
        column: NonZeroUsize::new(column),
    }
}

/// The name used in reports and `--explain` output, such as `front-matter`.
#[must_use]
pub fn layer_name(layer: ConfigLayer) -> &'static str {
    match layer {
        ConfigLayer::Core => "core",
        ConfigLayer::Style => "style",
        ConfigLayer::Genre => "genre",
        ConfigLayer::Extends => "extends",
        ConfigLayer::Project => "project",
        ConfigLayer::Override => "override",
        ConfigLayer::FrontMatter => "front-matter",
        ConfigLayer::Directive => "directive",
        ConfigLayer::Cli => "cli",
        ConfigLayer::Env => "env",
    }
}

/// One leaf value a layer sets: a scalar, or a list that replaces the lower list.
#[derive(Debug, Clone, PartialEq)]
pub struct Setting {
    /// Key path from the document root, such as `["thresholds", "min_score"]`.
    pub path: Vec<String>,
    /// The value.
    pub value: Json,
    /// Where it came from.
    pub source: ConfigSource,
    /// Set when the layer wrote an old rule id (`slopvac_model::RENAMED_RULES`).
    pub renamed: Option<Renamed>,
}

/// A `rules` key that a layer wrote as an id that 3.0 renamed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Renamed {
    /// The key as the layer wrote it.
    pub from: String,
    /// The key that won when one table spells the same rule more than one way, and so this
    /// entry applies to nothing. `None` when the entry applies.
    pub lost_to: Option<String>,
}

impl Setting {
    /// A setting with no file, for core defaults, flags and environment switches.
    #[must_use]
    pub fn bare(layer: ConfigLayer, path: &[&str], value: Json) -> Self {
        Self {
            path: path.iter().map(|s| (*s).to_owned()).collect(),
            value,
            source: bare_source(layer),
            renamed: None,
        }
    }

    /// Qualify a bare `categories`, `rules` or `rule_thresholds` key of this setting to
    /// `plugin`, the plugin that
    /// supplies the preset layer it belongs to. A key written `<plugin>:<key>` keeps its plugin,
    /// and a setting under any other table is unchanged.
    pub fn qualify_to(&mut self, plugin: &str) {
        qualify_path(&mut self.path, plugin);
    }

    /// The `categories`, `rules` or `rule_thresholds` key of this setting when it is
    /// qualified to a plugin other
    /// than `plugin`, core included. A plugin's preset layer may set only its own plugin's keys
    /// (threat-model.md, X6).
    #[must_use]
    pub fn foreign_key(&self, plugin: &str) -> Option<&str> {
        foreign_path_key(&self.path, plugin)
    }

    /// The dotted key of this setting when it sits under `terms`, such as `terms.allow`. Terms
    /// settings reach the whole run, core rules included, so a plugin's preset layer may not set
    /// them (threat-model.md, X6).
    #[must_use]
    pub fn global_key(&self) -> Option<String> {
        match self.path.as_slice() {
            [head, ..] if head == "terms" => Some(display_path(&self.path)),
            _ => None,
        }
    }
}

/// The path as dotted text, quoting segments that hold a dot or colon.
#[must_use]
pub fn display_path(path: &[String]) -> String {
    path.iter()
        .map(|seg| {
            if seg.contains(['.', ':', ' ']) {
                format!("\"{seg}\"")
            } else {
                seg.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(".")
}
