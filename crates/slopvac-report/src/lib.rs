//! Finding output formats.
//!
//! One [`Report`] renders to every format. A format that needs a
//! column in another unit than code points reads the original text through [`Sources`].

mod buffer;
mod checkstyle;
mod codeclimate;
mod escape;
mod full;
mod github;
mod html;
mod junit;
mod locate;
mod markdown;
mod messages;
mod origin;
mod pretty;
mod rdjsonl;
mod sarif;
mod text;

use std::collections::HashMap;

use slopvac_model::Report;

pub use locate::{Located, Pos};
pub use messages::{RenderError, entries as message_entries};

/// An output format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// Human-readable lines.
    Text,
    /// Findings grouped under a header per document, for a person at a terminal.
    Pretty,
    /// The `pretty` layout with the source line of each finding quoted under a caret.
    Full,
    /// The v3 lint report.
    Json,
    /// GitHub Actions annotations.
    Github,
    /// SARIF 2.1.0.
    Sarif,
    /// reviewdog diagnostics, one JSON object per line.
    Rdjsonl,
    /// Code Climate issues.
    CodeClimate,
    /// `JUnit` XML.
    Junit,
    /// Checkstyle XML.
    Checkstyle,
    /// A Markdown summary.
    Markdown,
    /// A standalone HTML page.
    Html,
}

impl Format {
    /// Every format, in help order.
    pub const ALL: [Self; 12] = [
        Self::Text,
        Self::Pretty,
        Self::Full,
        Self::Json,
        Self::Github,
        Self::Sarif,
        Self::Rdjsonl,
        Self::CodeClimate,
        Self::Junit,
        Self::Checkstyle,
        Self::Markdown,
        Self::Html,
    ];

    /// The name used with `--format`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Pretty => "pretty",
            Self::Full => "full",
            Self::Json => "json",
            Self::Github => "github",
            Self::Sarif => "sarif",
            Self::Rdjsonl => "rdjsonl",
            Self::CodeClimate => "codeclimate",
            Self::Junit => "junit",
            Self::Checkstyle => "checkstyle",
            Self::Markdown => "markdown",
            Self::Html => "html",
        }
    }

    /// Parse a `--format` value.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.name() == name)
    }

    /// Whether the format is laid out for a person, which gets no `--<name>` shorthand:
    /// `--format` covers it.
    #[must_use]
    pub const fn is_human(self) -> bool {
        matches!(self, Self::Text | Self::Pretty | Self::Full)
    }

    /// Whether the format styles its text when [`HumanStyle::with_color`] turns colour on.
    /// Only a styled format writes escape sequences of its own.
    #[must_use]
    pub const fn is_styled(self) -> bool {
        matches!(self, Self::Pretty | Self::Full)
    }
}

/// Original document text, by the path a document has in the report.
pub trait Sources {
    /// The text of `path`, when the caller has it.
    fn text(&self, path: &str) -> Option<&str>;
}

impl<S: std::hash::BuildHasher> Sources for HashMap<String, String, S> {
    fn text(&self, path: &str) -> Option<&str> {
        self.get(path).map(String::as_str)
    }
}

/// No source text. Formats that need byte or UTF-16 columns fail for findings with a span.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoSources;

impl Sources for NoSources {
    fn text(&self, _: &str) -> Option<&str> {
        None
    }
}

/// Options that change rendered output without changing its structure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderOptions {
    /// Base URL of the published docs, ending in `/` (for example `https://host/slopvac/`).
    /// Rule pages of the `core` plugin sit at `<base>v3/rules/<category>/<rule>/`. `None` omits
    /// rule links.
    pub docs_base: Option<String>,
}

impl Default for RenderOptions {
    /// The docs address from `docs/site.toml` at build time, or none when the file is absent.
    fn default() -> Self {
        Self {
            docs_base: option_env!("SLOPVAC_DOCS_BASE").map(str::to_owned),
        }
    }
}

/// The width a human format lays out to when the caller sets none.
pub const DEFAULT_WIDTH: u16 = 80;

/// How a human format paints, fits and details its output. [`render_human`] takes it.
///
/// - `text` uses [`HumanStyle::verbose`] only: no colour, no padding, no width.
/// - `pretty` and `full` use every setting: colour, terminal, width and verbosity.
/// - The machine-readable formats ignore it.
///
/// Build it from [`HumanStyle::default`] and the `with_` methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HumanStyle {
    /// Whether a human format styles its text with ANSI escape sequences.
    color: bool,
    /// Whether the output is a terminal.
    terminal: bool,
    /// The width, in columns, that a human format lays its text out to.
    width: u16,
    /// Whether a human format lists the categories that have no findings.
    verbose: bool,
}

impl Default for HumanStyle {
    /// Colour off, not a terminal, and [`DEFAULT_WIDTH`] columns.
    fn default() -> Self {
        Self {
            color: false,
            terminal: false,
            width: DEFAULT_WIDTH,
            verbose: false,
        }
    }
}

impl HumanStyle {
    /// This style with colour on or off. With colour off, no format writes an escape
    /// sequence of its own.
    #[must_use]
    pub const fn with_color(mut self, color: bool) -> Self {
        self.color = color;
        self
    }

    /// This style for output that goes to a terminal, or not.
    #[must_use]
    pub const fn with_terminal(mut self, terminal: bool) -> Self {
        self.terminal = terminal;
        self
    }

    /// This style with the whole per-document category table, zero rows included, on or off.
    /// `text`, `pretty` and `full` print it under each document.
    #[must_use]
    pub const fn with_verbose(mut self, verbose: bool) -> Self {
        self.verbose = verbose;
        self
    }

    /// Whether a human format lists the categories that have no findings.
    #[must_use]
    pub const fn verbose(&self) -> bool {
        self.verbose
    }

    /// This style with a layout width of `width` columns.
    #[must_use]
    pub const fn with_width(mut self, width: u16) -> Self {
        self.width = width;
        self
    }

    /// Whether colour is on.
    #[must_use]
    pub const fn color(&self) -> bool {
        self.color
    }

    /// Whether the output goes to a terminal.
    #[must_use]
    pub const fn terminal(&self) -> bool {
        self.terminal
    }

    /// The layout width in columns.
    #[must_use]
    pub const fn width(&self) -> u16 {
        self.width
    }
}

impl RenderOptions {
    /// The page for a rule, when a docs address is set.
    ///
    /// `local` is the part of the rule ID after the plugin, which has the form
    /// `<category>.<name>` (`core:orwell.not-un` is `orwell.not-un`). The page is
    /// `<base>v3/rules/<category>/<name>/`, so the category appears once.
    #[must_use]
    pub fn rule_url(&self, category: &str, local: &str) -> Option<String> {
        let base = self.docs_base.as_deref()?.trim_end_matches('/');
        let name = local
            .strip_prefix(category)
            .and_then(|rest| rest.strip_prefix('.'))
            .unwrap_or(local);
        Some(format!("{base}/{API_VERSION}/rules/{category}/{name}/"))
    }

    /// The page for the rule `id`, when a docs address is set and the rule has a page.
    ///
    /// Only the rules of the built-in plugin `core` have pages (`docs/site.md`). A rule of
    /// another plugin has none, so this returns `None` for it. `category` is the bare category
    /// id of the rule, which is how a report names a category of `core`.
    #[must_use]
    pub fn rule_page(&self, id: &slopvac_model::RuleId, category: &str) -> Option<String> {
        if id.plugin() != slopvac_model::RESERVED_ID {
            return None;
        }
        self.rule_url(category, id.local())
    }
}

/// The docs path segment for this schema line.
pub const API_VERSION: &str = "v3";

/// Render one notice as the text format shows it in a report, without a trailing newline.
#[must_use]
pub fn render_notice(notice: &slopvac_model::Notice) -> String {
    text::notice_line(notice)
}

/// Render `report` in `format` with default options. Output ends with one newline, or is empty (no findings in a line format).
pub fn render(
    format: Format,
    report: &Report,
    sources: &dyn Sources,
) -> Result<String, RenderError> {
    render_with(format, report, sources, &RenderOptions::default())
}

/// Render `report` in `format`. A human format gets [`HumanStyle::default`].
pub fn render_with(
    format: Format,
    report: &Report,
    sources: &dyn Sources,
    options: &RenderOptions,
) -> Result<String, RenderError> {
    render_human(format, report, sources, options, HumanStyle::default())
}

/// `report` with the `help_url` of each finding of a rule that has a page, as SARIF's
/// `helpUri` names it. The shared link policy decides, even when it returns none: a stored
/// `help_url` does not survive a render with no docs address or for a rule without a page.
/// A rule id has one link: the category of its first finding in the report decides it, as it
/// does for SARIF's one `helpUri` per rule, even when a stored report repeats the id in
/// another category.
fn with_help_urls(report: &Report, options: &RenderOptions) -> Report {
    let mut report = report.clone();
    let mut by_rule: std::collections::HashMap<String, Option<slopvac_model::NonEmptyString>> =
        std::collections::HashMap::new();
    for document in &mut report.documents {
        document.findings = std::mem::take(&mut document.findings)
            .into_iter()
            .map(|f| {
                let url = by_rule
                    .entry(f.rule_id().as_str().to_owned())
                    .or_insert_with(|| {
                        options
                            .rule_page(f.rule_id(), f.category().as_str())
                            .and_then(|u| slopvac_model::NonEmptyString::new(u).ok())
                    })
                    .clone();
                f.with_help_url(url)
            })
            .collect();
    }
    report
}

/// Render `report` in `format`, with `style` for a human format that lays text out for a
/// person. Every other format renders as [`render_with`] does.
pub fn render_human(
    format: Format,
    report: &Report,
    sources: &dyn Sources,
    options: &RenderOptions,
    style: HumanStyle,
) -> Result<String, RenderError> {
    let mut out = match format {
        Format::Text => text::render(report, style),
        Format::Pretty => pretty::render(report, style),
        Format::Full => full::render(report, style, sources),
        Format::Json => serde_json::to_string_pretty(&with_help_urls(report, options))
            .map(slopvac_sanitize::json_document)?,
        Format::Github => github::render(report),
        Format::Sarif => sarif::render(report, sources, options)?,
        Format::Rdjsonl => rdjsonl::render(report, sources, options)?,
        Format::CodeClimate => codeclimate::render(report, sources)?,
        Format::Junit => junit::render(report),
        Format::Checkstyle => checkstyle::render(report),
        Format::Markdown => markdown::render(report),
        Format::Html => html::render(report),
    };
    let trimmed = out.trim_end_matches('\n').len();
    out.truncate(trimmed);
    if !out.is_empty() {
        out.push('\n');
    }
    Ok(out)
}
