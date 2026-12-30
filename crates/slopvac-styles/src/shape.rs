//! A style preset file, as `schemas/v3/style.schema.json` defines it.

use std::collections::BTreeMap;

use serde::Deserialize;
use slopvac_config::flatten::{Origin, flatten};
use slopvac_config::tree::{Node, parse_toml};
use slopvac_config::{
    Code, ConfigLayer, DEFAULT_GENRE_SETTINGS, Diagnostic, Setting, SourceFile, render,
    validate_plugin_style, validate_style, version,
};

use crate::StyleError;
use crate::messages::StyleMessage;
use crate::types::{CategoryPatch, Level, Terms};

/// Where a style file sits: the plugin that ships it and the file's path inside that plugin,
/// with forward slashes. A value of the style names it as `plugin:<id>/<path>`
/// (docs/contract/config.md, section 1.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct StyleFile<'a> {
    /// The id of the plugin that ships the style, `core` for the built-in core.
    pub plugin: &'a str,
    /// The style file's path inside the plugin.
    pub path: &'a str,
}

impl<'a> StyleFile<'a> {
    /// The style file at `path` inside plugin `plugin`.
    #[must_use]
    pub const fn new(plugin: &'a str, path: &'a str) -> Self {
        Self { plugin, path }
    }

    /// The file that the style's values name: `plugin:<id>/<path>`.
    fn origin(self) -> String {
        format!("plugin:{}/{}", self.plugin, self.path)
    }
}

/// The path of the built-in style `name` inside the core.
fn core_path(name: &str) -> String {
    format!("styles/{name}.toml")
}

const fn default_genre_settings() -> bool {
    DEFAULT_GENRE_SETTINGS
}

/// A style preset as written in a data plugin.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Style {
    /// One-line description.
    pub description: Option<String>,
    /// Styles resolved before this one, in order.
    #[serde(default)]
    pub extends: Vec<String>,
    /// Styles that this one cannot sit beside without a declared winner.
    #[serde(default)]
    pub conflicts: Vec<String>,
    /// Category dials by category key.
    #[serde(default)]
    pub categories: BTreeMap<String, CategoryPatch>,
    /// Rule levels by rule key.
    #[serde(default)]
    pub rules: BTreeMap<String, Level>,
    /// Terms the style brings.
    #[serde(default)]
    pub terms: Terms,
    /// Whether the genre chain adds its settings. `false` empties the genre layer for every
    /// document while a config lists the style (config.md, section 1.1). Only a core style may
    /// set it: [`Style::parse_plugin`] refuses the key.
    #[serde(default = "default_genre_settings")]
    pub genre_settings: bool,
    /// The style's own settings as a config layer. Each value names the style file as
    /// `plugin:<id>/<path>` and the line of its key.
    #[serde(skip)]
    settings: Vec<Setting>,
}

impl Style {
    /// Parse and validate the style `name` of the built-in core, whose file is
    /// `styles/<name>.toml` in the core. Unknown keys that do not start with `x-` are errors.
    ///
    /// # Errors
    /// [`StyleError::Parse`] for bad TOML and [`StyleError::Invalid`] for a file that breaks
    /// the schema, including a `schema_version` other than 3.
    pub fn parse(name: &str, text: &str) -> Result<Self, StyleError> {
        let path = core_path(name);
        Self::parse_at(name, StyleFile::new("core", &path), text)
    }

    /// As [`Style::parse`], for a core style at `file`.
    ///
    /// # Errors
    /// As [`Style::parse`].
    pub fn parse_at(name: &str, file: StyleFile<'_>, text: &str) -> Result<Self, StyleError> {
        Self::parse_with(name, &file.origin(), text, validate_style)
    }

    /// Parse and validate a style file that a plugin ships at `file`. As [`Style::parse`],
    /// except that `genre_settings` is a core-only key, so a plugin style that sets it fails as
    /// a style with an unknown key fails.
    ///
    /// # Errors
    /// As [`Style::parse`].
    pub fn parse_plugin(name: &str, file: StyleFile<'_>, text: &str) -> Result<Self, StyleError> {
        Self::parse_with(name, &file.origin(), text, validate_plugin_style)
    }

    fn parse_with(
        name: &str,
        file: &str,
        text: &str,
        validate: fn(&Node, &str) -> Vec<Diagnostic>,
    ) -> Result<Self, StyleError> {
        let root = parse_toml(text).map_err(|e| StyleError::Parse {
            style: name.to_owned(),
            message: render(
                SourceFile { name: file, text },
                &[Diagnostic {
                    code: Code::Parse,
                    message: StyleMessage::TomlInvalid { reason: e.message }.to_string(),
                    label: StyleMessage::TomlLabel.to_string(),
                    span: e.span.unwrap_or(0..0),
                    help: None,
                    path: Vec::new(),
                    data: None,
                    excerpt: true,
                    located: true,
                }],
            ),
        })?;
        let mut diagnostics = version::check_version(&root, text)
            .err()
            .into_iter()
            .collect::<Vec<_>>();
        if diagnostics.is_empty() {
            diagnostics = validate(&root, text);
        }
        if !diagnostics.is_empty() {
            return Err(StyleError::Invalid {
                style: name.to_owned(),
                problems: diagnostics
                    .iter()
                    .map(|d| (d.code.as_str().to_owned(), d.pointer()))
                    .collect(),
                rendered: render(SourceFile { name: file, text }, &diagnostics),
            });
        }
        let mut style: Self =
            serde_json::from_value(root.to_json()).map_err(|e| StyleError::Parse {
                style: name.to_owned(),
                message: e.to_string(),
            })?;
        style.settings = flatten(
            &root,
            Origin {
                layer: ConfigLayer::Style,
                file,
                text,
            },
            &[
                "schema_version",
                "description",
                "extends",
                "conflicts",
                "genre_settings",
            ],
        );
        Ok(style)
    }

    /// The style's own settings as a layer of the config stack, lowest layer first among
    /// the style layers when several apply.
    #[must_use]
    pub fn layer(&self) -> &[Setting] {
        &self.settings
    }

    /// This style with each bare `categories` and `rules` key of its layer qualified to
    /// `plugin`, the plugin that supplies it (see [`Setting::qualify_to`]).
    #[must_use]
    pub fn qualified_to(mut self, plugin: &str) -> Self {
        for setting in &mut self.settings {
            setting.qualify_to(plugin);
        }
        self
    }

    /// [`Style::qualified_to`] `plugin`, without the settings whose key names another plugin,
    /// which a plugin's style may not set (see [`Setting::foreign_key`]).
    #[must_use]
    pub fn scoped_to(self, plugin: &str) -> Self {
        let mut style = self.qualified_to(plugin);
        style.settings.retain(|s| s.foreign_key(plugin).is_none());
        style
    }

    /// [`Style::scoped_to`] `plugin`, for a style that plugin `plugin` supplies: it also drops
    /// the `terms` settings, which reach the whole run (see [`Setting::global_key`]).
    /// [`Style::ignored_keys`] lists every setting it drops.
    #[must_use]
    pub fn scoped_to_plugin(self, plugin: &str) -> Self {
        let mut style = self.qualified_to(plugin);
        style.settings.retain(|s| ignored_key(s, plugin).is_none());
        style.terms = Terms::default();
        style
    }

    /// The keys of this style, as plugin `plugin` supplies it, that a plugin's style may not set,
    /// in file order: a `categories` or `rules` key of another plugin, `core` included, with a
    /// bare key qualified to `plugin`, and a `terms` key such as `terms.allow`.
    #[must_use]
    pub fn ignored_keys(&self, plugin: &str) -> Vec<String> {
        self.settings
            .iter()
            .filter_map(|s| {
                let mut qualified = s.clone();
                qualified.qualify_to(plugin);
                ignored_key(&qualified, plugin)
            })
            .collect()
    }
}

/// The key of `setting`, already qualified to `plugin`, when a style that `plugin` supplies may
/// not set it (threat-model.md, X6).
fn ignored_key(setting: &Setting, plugin: &str) -> Option<String> {
    setting
        .foreign_key(plugin)
        .map(str::to_owned)
        .or_else(|| setting.global_key())
}
