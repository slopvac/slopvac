//! The term inputs of an engine: project terms files, the terms files of the listed plugins,
//! blocklists and the term-casing rule pack, from the resolved `terms` settings.
//!
//! `terms.allow` already reaches the engine as `Settings::allowed_words`. `terms.files` and
//! `terms.blocklists` are paths relative to the file that holds the value
//! (docs/contract/config.md), so each is resolved against that file's directory. The terms
//! files of the plugins that the root config lists come with the run's plugins, and they rank
//! after the project's files and before the built-in list. Every engine the CLI builds, for
//! `lint` and for the language server, goes through `build_with_entries`, over the entries that
//! `spelling_with_terms` read.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value as Json;
use slopvac_config::{ConfigLayer, Resolved, UpgradeHelp};
use slopvac_engine::{CORE_PACK, Engine, Settings, terms_rule_set};
use slopvac_messages::Catalog as _;
use slopvac_model::{PackId, SchemaVersion};
use slopvac_plugin_loader::LoadedPack;
use slopvac_rules::RuleSet;
use slopvac_terms::{
    Blocklist, MAX_TERMS_FILE_BYTES, TermEntry, TermPattern, TermSet, TermsError, TermsFile,
};

use crate::errors::CliError;
use crate::spelling::Spelling;

pub(crate) mod messages;
use messages::TermsMessage;

/// An error with the code and text of `message`.
fn refusal(message: &TermsMessage) -> CliError {
    CliError::from_catalog(message)
}

/// An `engine-unavailable` error whose detail is `detail`.
pub(crate) fn engine_unavailable(detail: String) -> CliError {
    refusal(&TermsMessage::EngineUnavailable { detail })
}

/// The files that feed an engine's term checks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TermInputs {
    /// `terms.files`, in priority order.
    pub files: Vec<PathBuf>,
    /// `terms.blocklists`, in priority order.
    pub blocklists: Vec<PathBuf>,
    /// The entries of the listed plugins' terms files. They rank after `files` and before the
    /// built-in list.
    pub plugins: PluginTerms,
    /// The help of a refusal for a terms file or blocklist newer than this build.
    pub upgrade: UpgradeHelp,
}

impl TermInputs {
    /// These inputs with `upgrade` as the help of a refusal for a file newer than this build.
    #[must_use]
    pub(crate) fn with_upgrade(mut self, upgrade: UpgradeHelp) -> Self {
        self.upgrade = upgrade;
        self
    }

    /// These inputs with `plugins` as the entries of the listed plugins' terms files.
    #[must_use]
    pub(crate) fn with_plugins(mut self, plugins: PluginTerms) -> Self {
        self.plugins = plugins;
        self
    }
}

/// What terms files declare: the terms, and the patterns whose matches exempt their span.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct TermDecls {
    /// The terms, in rank order.
    pub terms: Vec<TermEntry>,
    /// The patterns, in rank order. Each passed [`slopvac_engine::check_term_pattern`].
    pub patterns: Vec<TermPattern>,
}

impl TermDecls {
    /// Whether the files declare nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty() && self.patterns.is_empty()
    }

    /// Add the declarations of `file`, shown as `shown`, after checking each pattern as the
    /// engine compiles it.
    ///
    /// # Errors
    /// What `refuse` makes of the refusal of the first pattern the engine refuses.
    fn extend_checked(
        &mut self,
        shown: &str,
        file: TermsFile,
        refuse: impl Fn(&TermsError) -> CliError,
    ) -> Result<(), CliError> {
        check_patterns(shown, &file).map_err(|e| refuse(&e))?;
        self.terms.extend(file.terms);
        self.patterns.extend(file.patterns);
        Ok(())
    }
}

/// Check each pattern of `file`, shown as `shown`, as the engine compiles it.
///
/// # Errors
/// The refusal of the first pattern the engine refuses, by its place in `patterns`.
fn check_patterns(shown: &str, file: &TermsFile) -> Result<(), TermsError> {
    for (i, p) in file.patterns.iter().enumerate() {
        slopvac_engine::check_term_pattern(&p.pattern)
            .map_err(|problem| TermsError::pattern(shown, i + 1, problem))?;
    }
    Ok(())
}

/// The declarations of the terms files of the plugins that the root config lists, in the order
/// the config lists the plugins, then in `provides` order. A run reads and checks them once,
/// when it loads its plugins. The debug form gives only the counts, so an engine key or a log
/// line carries no term and no pattern.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct PluginTerms(Arc<TermDecls>);

impl PluginTerms {
    /// Whether no listed plugin supplies a term or a pattern.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for PluginTerms {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("PluginTerms")
            .field(&self.0.terms.len())
            .field(&self.0.patterns.len())
            .finish()
    }
}

/// The terms of the plugins `listed`, in that order, read from their loaded packs in `packs`.
/// A plugin that the config does not list adds none, even when a listed plugin requires it.
///
/// # Errors
/// `terms-file-too-large` for a file over the terms file cap, and `terms-invalid` for one that
/// is not a valid terms file, with `upgrade` as the help for a file newer than this build.
/// The message names the file as `plugin:<id>/<path>` and holds none of its text.
pub(crate) fn plugin_terms(
    listed: &[PackId],
    packs: &[LoadedPack],
    upgrade: &UpgradeHelp,
) -> Result<PluginTerms, CliError> {
    let mut entries = TermDecls::default();
    for id in listed {
        let Some(pack) = packs.iter().find(|p| &p.manifest().id == id) else {
            continue;
        };
        for (path, text) in pack.terms() {
            let shown = format!("plugin:{id}/{}", path.as_str());
            let what = TermsMessage::LoadTermsFile;
            if text.len() as u64 > MAX_TERMS_FILE_BYTES {
                let error = TermsError::TooLarge {
                    code: slopvac_terms::file_too_large_code(),
                    path: shown.clone(),
                    cap: MAX_TERMS_FILE_BYTES,
                };
                return Err(failed_as(shown, &what, &error, upgrade));
            }
            let file = TermsFile::parse(&shown, text)
                .map_err(|e| failed_as(shown.clone(), &what, &e, upgrade))?;
            entries.extend_checked(&shown, file, |e| {
                failed_as(shown.clone(), &what, e, upgrade)
            })?;
        }
    }
    Ok(PluginTerms(Arc::new(entries)))
}

/// The term-casing rule pack.
///
/// # Errors
/// `engine-unavailable` when the shipped term pack does not load.
pub fn casing_rule_set() -> Result<RuleSet, CliError> {
    terms_rule_set(&PackId::new(CORE_PACK).expect("the core plugin id is valid"))
        .map_err(|e| engine_unavailable(e.to_string()))
}

/// The project terms file that is read when `terms.files` is not set.
const DEFAULT_TERMS_FILE: &str = ".slopvac/terms.toml";

fn paths_at(resolved: &Resolved, key: &str, root: &Path) -> Vec<PathBuf> {
    let path = ["terms", key];
    let Some(list) = resolved.get(&path).and_then(Json::as_array) else {
        return Vec::new();
    };
    // The paths are relative to the file that holds the value: the directory of the config
    // file, or the project root when no file is known. A style lives in a plugin, outside the
    // project root, so a value from the style layer names no files. The layer decides, never
    // the file name: a local config may sit in a directory named `plugin:<id>`.
    let source = resolved.source(&path);
    if source.is_some_and(|s| s.layer == ConfigLayer::Style) {
        return Vec::new();
    }
    let base = match source.and_then(|s| s.file.as_deref()) {
        Some(file) => root
            .join(file)
            .parent()
            .map_or_else(|| root.to_path_buf(), Path::to_path_buf),
        None => root.to_path_buf(),
    };
    list.iter()
        .filter_map(Json::as_str)
        .map(|p| base.join(p))
        .collect()
}

/// The term files and blocklists the resolved settings name. `root` is the directory of the
/// project config, which the config sources are relative to, or `None` for the core defaults
/// of a file under no config: those name no file and read no default terms file, whatever the
/// working directory (config.md, section 2, rule 4). The inputs hold no plugin terms: a run
/// adds the terms of its listed plugins after it loads them.
#[must_use]
pub fn inputs(resolved: &Resolved, root: Option<&Path>) -> TermInputs {
    let Some(root) = root else {
        return TermInputs::default();
    };
    let mut files = paths_at(resolved, "files", root);
    // Without a `terms.files` setting, lint reads the project file `.slopvac/terms.toml` when
    // it exists (plugins.md, README). Any `terms.files` list replaces that default. Only a
    // missing file is skipped: any other failure to reach it, such as a directory on the way
    // that denies traversal, is read like a listed file and so reports the coded `terms-io`.
    if resolved.get(&["terms", "files"]).is_none() {
        let default = root.join(DEFAULT_TERMS_FILE);
        let missing =
            std::fs::metadata(&default).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        if !missing {
            files.push(default);
        }
    }
    TermInputs {
        files,
        blocklists: paths_at(resolved, "blocklists", root),
        plugins: PluginTerms::default(),
        upgrade: UpgradeHelp::default(),
    }
}

/// A terms error as a message that holds no word, term or key from the file, and a path that is
/// safe to show. The file's text never reaches stderr, a report or the language server: only
/// the entry number and the kind of failure do.
/// A URL named as a file shows as its redacted URL, kept out of the path form that would fold
/// its `://` to `:/`. Any other file resolves physically, so a link out of the root shows as
/// `<external>/<file name>` (config.md, 1.4.1). A file newer than this build is refused with
/// `upgrade` as the help.
fn failed(
    path: &Path,
    what: &TermsMessage,
    error: &TermsError,
    cwd: &Path,
    upgrade: &UpgradeHelp,
) -> CliError {
    let shown = url_label(path).unwrap_or_else(|| crate::redact::shown_path(path, cwd));
    failed_as(shown, what, error, upgrade)
}

/// A URL that a config named as a terms file or blocklist, as it shows: redacted, and kept
/// out of the path form that would fold its `://` to `:/`. `None` for any other path.
#[must_use]
pub fn url_label(path: &Path) -> Option<String> {
    let raw = path.to_string_lossy();
    let at = raw.find("://")?;
    // `paths_at` joined the URL onto the config file's directory, which ends at a `/`.
    let start = raw[..at].rfind('/').map_or(0, |slash| slash + 1);
    Some(crate::redact::redact_embedded_urls(&raw[start..]))
}

/// [`failed`] for a file shown as `shown`.
fn failed_as(
    shown: String,
    what: &TermsMessage,
    error: &TermsError,
    upgrade: &UpgradeHelp,
) -> CliError {
    let version = || SchemaVersion::VALUE.to_string();
    let say = slopvac_messages::render;
    let detail = match error {
        TermsError::Io { .. } => say(&TermsMessage::NotReadable),
        TermsError::TooLarge { cap, .. } => say(&TermsMessage::TooLarge { cap: *cap }),
        TermsError::Parse { .. } => say(&TermsMessage::Malformed),
        TermsError::MissingSchemaVersion { .. } => {
            say(&TermsMessage::NoSchemaVersion { version: version() })
        }
        TermsError::SchemaVersion { .. } if error.is_newer_version() => {
            say(&TermsMessage::SchemaVersionNewer {
                supported: version(),
                help: upgrade.text().to_owned(),
            })
        }
        TermsError::SchemaVersion { .. } => {
            say(&TermsMessage::SchemaVersionUnsupported { version: version() })
        }
        TermsError::UnknownKey { .. } => say(&TermsMessage::UnknownKey),
        TermsError::Entry {
            number: Some(number),
            problem,
            ..
        } => say(&TermsMessage::EntryNumbered {
            number: *number,
            problem: problem.describe().to_owned(),
        }),
        TermsError::Entry { problem, .. } => say(&TermsMessage::EntryUnnumbered {
            problem: problem.describe().to_owned(),
        }),
    };
    refused_as(shown, what, &detail, error)
}

/// The refusal of the file shown as `shown`, with `detail`, one of the `cli-terms-*` sentences,
/// as the reason. Its code is `terms-io` for a file that cannot be read, `terms-file-too-large`
/// for one over the cap, and `terms-invalid` for anything else.
fn refused_as(shown: String, what: &TermsMessage, detail: &str, error: &TermsError) -> CliError {
    let say = slopvac_messages::render;
    // The path is the user's own text, so it is escaped for the terminal. The report keeps it raw.
    let invalid = |shown: String| TermsMessage::Invalid {
        shown,
        what: say(what),
        detail: detail.to_owned(),
    };
    let on_terminal = invalid(slopvac_sanitize::line(&shown));
    // The catalog entry owns the wording; the code is the one the contract gives the cause.
    let code = match error {
        TermsError::Io { .. } => crate::owners::terms_io_code(),
        TermsError::TooLarge { code, .. } => code,
        TermsError::Parse { .. }
        | TermsError::MissingSchemaVersion { .. }
        | TermsError::SchemaVersion { .. }
        | TermsError::UnknownKey { .. }
        | TermsError::Entry { .. } => on_terminal.code(),
    };
    CliError::under_code(code, &on_terminal).with_report_message(&say(&invalid(shown)))
}

/// Read and check the terms file, or with `blocklist` the blocklist, at `path` as a run reads
/// it, for `slopvac validate`. `cwd` is the directory the message shows the path relative to.
///
/// # Errors
/// For a file that could not be read, the read refusal under the code that the contract and
/// `slopvac terms` give it, `terms-io` or `terms-file-too-large`, with `true`. For a malformed
/// file, the `terms-invalid` refusal that a run gives it, with `false`; a file newer than this
/// build has `upgrade` as its help.
pub(crate) fn check_file(
    path: &Path,
    blocklist: bool,
    cwd: &Path,
    upgrade: &UpgradeHelp,
) -> Result<(), (CliError, bool)> {
    let (what, loaded) = if blocklist {
        (TermsMessage::LoadBlocklist, Blocklist::load(path).map(drop))
    } else {
        let shown = path.display().to_string();
        let loaded = TermsFile::load(path).and_then(|file| check_patterns(&shown, &file));
        (TermsMessage::LoadTermsFile, loaded)
    };
    loaded.map_err(|e| {
        if read_refused(&e) {
            (crate::owners::terms_error(&e, upgrade), true)
        } else {
            (failed(path, &what, &e, cwd, upgrade), false)
        }
    })
}

/// Whether `error` is a refusal of the read itself, not of the file's content. Every read
/// refusal of a terms file exits 2 (policies.md, section 1.9): a file over the cap, and an I/O
/// failure of any refusal kind, `not-utf8` and `symlink` included, which the terms crate
/// reports as [`TermsError::Io`].
const fn read_refused(error: &TermsError) -> bool {
    match error {
        TermsError::Io { .. } | TermsError::TooLarge { .. } => true,
        TermsError::Parse { .. }
        | TermsError::MissingSchemaVersion { .. }
        | TermsError::SchemaVersion { .. }
        | TermsError::UnknownKey { .. }
        | TermsError::Entry { .. } => false,
    }
}

/// How a terms file is read. Production passes [`TermsFile::load`]; a test passes a reader that
/// changes the file after the read.
pub(crate) type ReadTerms<'a> = dyn Fn(&Path) -> Result<TermsFile, TermsError> + 'a;

/// The entries of `terms.files`, then the plugins' entries, in rank order. Each file is read
/// once, and the engine gets the entries that passed validation. A second read by the engine
/// could fail with a message that holds the file's text.
///
/// # Errors
/// `terms-io` for a terms file that cannot be read, `terms-file-too-large` for one over the cap,
/// and `terms-invalid` for one that is malformed.
pub(crate) fn read_entries(
    terms: &TermInputs,
    cwd: &Path,
    read_terms: &ReadTerms<'_>,
) -> Result<TermDecls, CliError> {
    let mut entries = TermDecls::default();
    let what = TermsMessage::LoadTermsFile;
    for file in &terms.files {
        let refuse = |e: &TermsError| failed(file, &what, e, cwd, &terms.upgrade);
        let loaded = read_terms(file).map_err(|e| refuse(&e))?;
        entries.extend_checked(&file.display().to_string(), loaded, refuse)?;
    }
    // The plugins' entries come after the project's, so a project term wins over a plugin term
    // with the same text, and both win over the built-in list.
    entries.terms.extend(terms.plugins.0.terms.iter().cloned());
    entries
        .patterns
        .extend(terms.plugins.0.patterns.iter().cloned());
    Ok(entries)
}

/// The terms entries of `terms` and `spelling` with the declared single-word spellings added to
/// the words that skip the check. Every surface that builds the spelling rule (`slopvac lint`,
/// `slopvac rules`, `slopvac explain` and the language server) selects it through here, so
/// they agree on which words the rule flags.
///
/// # Errors
/// As [`read_entries`].
pub(crate) fn spelling_with_terms(
    spelling: &Spelling,
    terms: &TermInputs,
    cwd: &Path,
    read_terms: &ReadTerms<'_>,
) -> Result<(Spelling, TermDecls), CliError> {
    let entries = read_entries(terms, cwd, read_terms)?;
    let spelling = spelling.with_terms(&TermSet::new(entries.terms.iter().cloned()));
    Ok((spelling, entries))
}

/// Build the engine for `sets` and `settings` with the project's terms and blocklists, over
/// entries that [`read_entries`] already read.
pub(crate) fn build_with_entries(
    context: Option<&crate::rule_catalog::RunContext>,
    sets: Vec<Arc<RuleSet>>,
    settings: Settings,
    terms: &TermInputs,
    entries: TermDecls,
    cwd: &Path,
) -> Result<Engine, CliError> {
    build_reading(context, sets, settings, terms, entries, cwd, &|file| {
        Blocklist::load(file)
    })
}

/// How a blocklist is read. A run passes [`Blocklist::load`]; `slopvac migrate` passes a reader
/// that answers from the files it would write.
pub(crate) type ReadBlocklist<'a> = dyn Fn(&Path) -> Result<Blocklist, TermsError> + 'a;

/// [`build_with_entries`] with the blocklists read through `read_blocklist`.
pub(crate) fn build_reading(
    context: Option<&crate::rule_catalog::RunContext>,
    sets: Vec<Arc<RuleSet>>,
    settings: Settings,
    terms: &TermInputs,
    entries: TermDecls,
    cwd: &Path,
    read_blocklist: &ReadBlocklist<'_>,
) -> Result<Engine, CliError> {
    let mut blocklist = Blocklist::default();
    for file in &terms.blocklists {
        let loaded = read_blocklist(file)
            .map_err(|e| failed(file, &TermsMessage::LoadBlocklist, &e, cwd, &terms.upgrade))?;
        blocklist.merge(loaded);
    }
    let unavailable = |e: slopvac_engine::EngineError| engine_unavailable(e.to_string());
    let mut engine = crate::rule_catalog::engine(context, sets, settings).map_err(unavailable)?;
    if !terms.files.is_empty() || !terms.plugins.is_empty() {
        engine = engine
            .with_term_entries(entries.terms)
            .with_term_patterns(&entries.patterns)
            .map_err(unavailable)?;
    }
    if !blocklist.is_empty() {
        // The engine's message can quote a word of the blocklist, so it is not forwarded.
        engine = engine.with_blocklist(&blocklist).map_err(|_| {
            engine_unavailable(slopvac_messages::render(
                &TermsMessage::BlocklistUncompilable,
            ))
        })?;
    }
    Ok(engine)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lint_settings::{self, Overrides};
    use crate::rule_catalog::Catalog;
    use slopvac_config::LoadedConfig;
    use slopvac_engine::Input;

    const SENTINEL: &str = "SENTINEL-NOT-A-TERMS-FILE {{{";

    /// A local config in a directory named `plugin:local` names its files on disk, so its
    /// `terms.files` and `terms.blocklists` stay, resolved against that directory. Its
    /// `ConfigSource.file` starts with `plugin:`, the form a plugin file also takes.
    #[cfg(unix)]
    #[test]
    fn a_local_config_under_a_plugin_colon_directory_keeps_its_terms() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical root");
        let base = root.join("plugin:local");
        std::fs::create_dir(&base).expect("base dir");
        std::fs::write(
            base.join("base.toml"),
            "schema_version = 3\n\n[terms]\nfiles = [\"terms.toml\"]\nblocklists = [\"block.toml\"]\n",
        )
        .expect("base config");
        let config = root.join("slopvac.toml");
        std::fs::write(
            &config,
            format!(
                "schema_version = 3\nextends = [\"{}\"]\n",
                base.join("base.toml").display()
            ),
        )
        .expect("config");
        let loaded =
            slopvac_config::load(&config, lint_settings::presets()).expect("the config loads");
        let resolved = lint_settings::resolve(
            &loaded,
            Path::new("doc.md"),
            &lint_settings::DocumentLayers::default(),
            lint_settings::presets(),
        );
        let file = resolved
            .source(&["terms", "files"])
            .and_then(|s| s.file.clone());
        assert_eq!(file.as_deref(), Some("plugin:local/base.toml"));
        assert_eq!(
            inputs(&resolved, Some(&root)),
            TermInputs {
                files: vec![base.join("terms.toml")],
                blocklists: vec![base.join("block.toml")],
                plugins: PluginTerms::default(),
                upgrade: UpgradeHelp::default(),
            }
        );
    }

    /// Presets with one style, `house`, whose `terms.files` and `terms.blocklists` come from a
    /// style file inside a plugin, in layer `style`.
    struct HouseStyle;

    impl slopvac_config::Presets for HouseStyle {
        fn style(&self, name: &str) -> Option<Vec<slopvac_config::Setting>> {
            let setting = |key: &str, value: &str| slopvac_config::Setting {
                path: vec!["terms".to_owned(), key.to_owned()],
                value: serde_json::json!([value]),
                source: slopvac_config::ConfigSource {
                    layer: ConfigLayer::Style,
                    file: Some("plugin:acme/styles/house.toml".to_owned()),
                    line: std::num::NonZeroUsize::new(1),
                    column: std::num::NonZeroUsize::new(1),
                },
                renamed: None,
            };
            (name == "house").then(|| {
                vec![
                    setting("files", "terms.toml"),
                    setting("blocklists", "block.toml"),
                ]
            })
        }

        fn genre_chain(&self, _name: &str) -> Vec<Vec<slopvac_config::Setting>> {
            Vec::new()
        }

        fn pack_config(&self, _name: &str) -> Option<slopvac_config::PackFile> {
            None
        }
    }

    /// A style lives in a plugin, outside the project root, so the `terms.files` and
    /// `terms.blocklists` that a style sets name no files.
    #[test]
    fn the_terms_files_and_blocklists_of_a_style_are_skipped() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical root");
        let config = root.join("slopvac.toml");
        std::fs::write(&config, "schema_version = 3\nstyles = [\"house\"]\n").expect("config");
        let presets = HouseStyle;
        let loaded = slopvac_config::load(&config, &presets).expect("the config loads");
        let resolved = loaded.resolve(
            Path::new("doc.md"),
            &slopvac_config::Inputs {
                presets: &presets,
                front_matter: &[],
                directives: &[],
                cli: &[],
                env: &[],
            },
        );
        for key in ["files", "blocklists"] {
            let source = resolved.source(&["terms", key]).expect("the style sets it");
            assert_eq!(source.layer, ConfigLayer::Style, "terms.{key}");
        }
        assert_eq!(inputs(&resolved, Some(&root)), TermInputs::default());
    }

    #[test]
    fn a_validated_terms_file_is_not_read_again() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("terms.toml");
        std::fs::write(
            &file,
            "schema_version = 3\n\n[[terms]]\nterm = \"Zorblax\"\n",
        )
        .expect("terms");
        let config = LoadedConfig::without_files(dir.path().to_path_buf());
        let resolved = lint_settings::resolve(
            &config,
            Path::new("doc.md"),
            &lint_settings::DocumentLayers::default(),
            lint_settings::presets(),
        );
        let catalog = Catalog::load().expect("the rules load");
        let settings = lint_settings::build(&catalog, &resolved, Vec::new(), &Overrides::default())
            .expect("settings");
        let inputs = TermInputs {
            files: vec![file.clone()],
            blocklists: Vec::new(),
            plugins: PluginTerms::default(),
            upgrade: UpgradeHelp::default(),
        };
        // The one read returns the valid file, then the file on disk becomes unreadable
        // content. Anything that read the path again would fail on the sentinel.
        let read_once = |path: &Path| {
            let loaded = TermsFile::load(path);
            std::fs::write(path, SENTINEL).expect("replace the file");
            loaded
        };
        let engine = catalog
            .engine_reading(
                &Spelling::of(&resolved, None),
                settings,
                &inputs,
                dir.path(),
                &read_once,
            )
            .unwrap_or_else(|e| panic!("the validated entries govern the engine: {e}"));
        let doc = engine
            .lint(&Input::markdown(
                "doc.md",
                "The team deploys zorblax today.\n",
            ))
            .expect("lint");
        let matched: Vec<&str> = doc
            .findings
            .iter()
            .filter(|f| f.rule_id().as_str() == "core:terms.casing")
            .map(slopvac_model::Finding::matched_text)
            .collect();
        assert_eq!(matched, ["zorblax"]);
    }
}
