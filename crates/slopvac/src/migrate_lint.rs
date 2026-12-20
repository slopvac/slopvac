//! The config resolver that `slopvac migrate` lints each side with: the same path from a
//! config to engine settings that `slopvac lint` takes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Mutex, OnceLock, PoisonError};

use slopvac_config::{ConfigError, LoadedConfig};
use slopvac_engine::{Engine, Input, Settings};
use slopvac_migrate::{
    Configure, DocumentSettings, Error, ExcludeFn, Layers, SettingsOf, TermsText,
};
use slopvac_terms::{Blocklist, TermsFile};

use crate::engine::{block_errors, config_error, file_settings, probe_settings, rel_text};
use crate::errors::CliError;
use crate::lint_settings::{self, DocumentBlocks, DocumentLayers, Overrides};
use crate::lint_terms::{self, TermInputs};
use crate::rule_catalog::{Catalog, Purpose, RunPlugins};
use crate::spelling::Spelling;

/// The file name of a 3.0 config.
const CONFIG_NAME: &str = "slopvac.toml";

/// Resolves each config the way `slopvac lint` does, with no command-line overrides.
#[derive(Debug)]
pub struct MigrateConfigure {
    rules: Catalog,
    /// The shipped rules built for matching, at the first engine and not before.
    matching: OnceLock<Catalog>,
    /// What each engine key stands for: the terms inputs and spelling of its documents.
    engines: Mutex<HashMap<String, (TermInputs, Spelling)>>,
}

impl MigrateConfigure {
    /// A resolver over the shipped rules, built for describing. It resolves settings and
    /// detects genres and matches no text, so its patterns skip the JIT; the rule sets that
    /// match are built by `engine_linter`.
    ///
    /// # Errors
    /// `rules-unavailable` when the shipped rules do not load.
    pub fn load() -> Result<Self, CliError> {
        Ok(Self {
            rules: Catalog::load_for(Purpose::Describe)?,
            matching: OnceLock::new(),
            engines: Mutex::new(HashMap::new()),
        })
    }
}

/// The migrate linter. Its rule sets are built for matching, on the JIT, at the first lint
/// of a document and not before.
///
/// # Errors
/// `rules-unavailable` when the shipped rules do not load for the configure step.
pub(crate) fn engine_linter() -> Result<slopvac_migrate::EngineLinter, CliError> {
    Ok(slopvac_migrate::EngineLinter::deferred(
        Box::new(|| {
            crate::rule_catalog::core(Purpose::Match)
                .map(|set| vec![set])
                .map_err(lint_error)
        }),
        Box::new(MigrateConfigure::load()?),
    ))
}

/// The failure as migrate reports it: the unescaped text, which migrate escapes once.
fn lint_error(err: CliError) -> Error {
    Error::Lint(err.report_message.unwrap_or(err.message))
}

impl MigrateConfigure {
    /// The config of `dir`, from `config`, its text, with everything it extends, each file
    /// read through `layers`.
    fn loaded(
        dir: &Path,
        config: Option<&str>,
        layers: &mut Layers<'_>,
    ) -> Result<LoadedConfig, Error> {
        Self::load_config(dir, config, layers)?.map_err(|e| lint_error(config_error(&e, dir)))
    }

    /// As [`Self::loaded`], with the loader's failure left as the config crate reports it.
    /// The outer `Err` is a file it extends that `layers` refuses, before any read of it.
    fn load_config(
        dir: &Path,
        config: Option<&str>,
        layers: &mut Layers<'_>,
    ) -> Result<Result<LoadedConfig, ConfigError>, Error> {
        match config {
            Some(text) => layers.load_text(
                &dir.join(CONFIG_NAME),
                CONFIG_NAME,
                text.to_owned(),
                lint_settings::presets(),
            ),
            None => Ok(Ok(LoadedConfig::without_files(dir.to_owned()))),
        }
    }
}

impl MigrateConfigure {
    /// The shipped rules built for matching.
    fn matching(&self) -> Result<&Catalog, Error> {
        if let Some(catalog) = self.matching.get() {
            return Ok(catalog);
        }
        let catalog = Catalog::load_for(Purpose::Match).map_err(lint_error)?;
        Ok(self.matching.get_or_init(|| catalog))
    }
}

/// The format of the blocklist at `file`, as its extension names it.
fn blocklist_format(file: &Path) -> String {
    file.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

impl Configure for MigrateConfigure {
    fn check_root(
        &self,
        root: &Path,
        config_dir: &Path,
        config: Option<&str>,
        layers: &mut Layers<'_>,
    ) -> Result<(), Error> {
        // Migrate refuses to compare through a symlink, and lint follows it. `layers` checks
        // each file of the root config's `extends` chain, and every link on the way to it,
        // before it reads the file, so such a link, a dangling one included, stops the
        // comparison as incomplete and names the link.
        let loaded = Self::loaded(config_dir, config, layers)?;
        // A lint run loads the plugins that its root config lists (config.md, section 1.3.1),
        // and the comparison loads none, so it cannot resolve genres, styles and rules as that
        // run does. It stops as incomplete instead of reading the documents with the core packs
        // alone. A nested config's list does not count, since lint reads plugins from the run
        // root only.
        let plugins = RunPlugins::of(Some(&loaded)).map_err(lint_error)?;
        if plugins.is_empty() {
            return Ok(());
        }
        // The file that supplied the list: the root config, or a file it extends. Its path
        // resolves from the config's directory and shows relative to the comparison root, so a
        // config above the project shows as `<external>/slopvac.toml`.
        let file = loaded
            .project_setting(&["plugins"])
            .and_then(|s| s.source.file.clone())
            .unwrap_or_else(|| CONFIG_NAME.to_owned());
        Err(slopvac_migrate::plugins_not_loaded(
            &slopvac_fs::display_under_root(&config_dir.join(file), root),
        ))
    }

    fn load<'a>(
        &'a self,
        dir: &Path,
        config: Option<&str>,
        layers: &mut Layers<'_>,
    ) -> Result<SettingsOf<'a>, Error> {
        let loaded = Self::loaded(dir, config, layers)?;
        // Unknown rule ids only warn in `slopvac lint`, so they do not stop the comparison.
        lint_settings::validate(&loaded, &self.rules).map_err(lint_error)?;
        // The genre of a document follows its content, and the settings follow the genre, so
        // an engine over the settings before any genre layer reads each document first, as a
        // lint run does. It shares the rule sets this resolver already loaded.
        let settings = probe_settings(&self.rules, &loaded, Path::new(""), &Overrides::default())
            .map_err(lint_error)?;
        let probe = Engine::new_shared(self.rules.shared_sets(), settings.clone())
            .map_err(|e| Error::Lint(e.to_string()))?;
        let root = dir.to_path_buf();
        Ok(Box::new(move |rel, text| {
            // Lint leaves an excluded file out before it reads it, so its blocks and
            // directives cannot stop the comparison.
            if loaded.is_excluded(rel) {
                return Ok(DocumentSettings::new(settings.clone()).with_excluded(true));
            }
            let shown = rel.display().to_string();
            let kind = slopvac_lsp::buffer_kind(&shown);
            let blocks = DocumentBlocks::read(text, &shown, kind, Some(&loaded));
            // A block or directive that a lint run reports as an error stops the comparison,
            // as a document that was not checked in full does.
            if let Some(failure) = block_errors(&shown, text, &blocks).into_iter().next() {
                return Err(Error::Lint(format!("{}: {}", failure.code, failure.raw)));
            }
            // Lint refuses a front matter name that no plugin has or that two share.
            lint_settings::validate_front_matter(&blocks, &self.rules, &root)
                .map_err(|e| Error::Lint(format!("{}: {}", e.code, e.message)))?;
            let relative = rel_text(rel);
            let mut input = Input::new(&shown, text)
                .with_kind(kind)
                .with_relative_path(&relative);
            let declared = blocks.declared_genre();
            if let Some(genre) = &declared {
                input = input.with_declared_genre(genre);
            }
            let detected = probe
                .preparse(&input)
                .ok()
                .and_then(|pre| probe.detect_genre(&input, &pre).ok().flatten());
            let layers = DocumentLayers::from_blocks(&blocks).with_detected_genre(detected);
            let (settings, resolved) =
                file_settings(&self.rules, &loaded, rel, &Overrides::default(), &layers)
                    .map_err(lint_error)?;
            // The terms files and blocklists of the config, and the locale, as lint reads them.
            let terms = lint_terms::inputs(&resolved, &loaded.root);
            let spelling = Spelling::of(&resolved, None);
            let key = format!("{terms:?}{spelling:?}");
            self.engines
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(key.clone())
                .or_insert_with(|| (terms, spelling));
            Ok(DocumentSettings::new(settings)
                .with_declared_genre(declared)
                .with_engine_key(key))
        }))
    }

    fn exclude_fn<'a>(
        &'a self,
        dir: &Path,
        config: Option<&str>,
        layers: &mut Layers<'_>,
    ) -> Result<Option<ExcludeFn<'a>>, Error> {
        // The config loads with everything it extends, so each such file goes through
        // `layers`, which refuses a symlink before it reads it.
        let loaded = Self::loaded(dir, config, layers)?;
        Ok(Some(Box::new(move |rel| loaded.is_excluded(rel))))
    }

    fn engine(
        &self,
        key: &str,
        settings: &Settings,
        root: &Path,
        read: &dyn Fn(&Path) -> Result<Rc<TermsText>, Error>,
    ) -> Result<Option<Engine>, Error> {
        let found = self
            .engines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .cloned();
        let Some((terms, spelling)) = found else {
            return Ok(None);
        };
        let catalog = self.matching()?;
        // Each file is read once, through the run's budget, and parsed once from its text,
        // however many names reach it. A failure names the file against the migration root,
        // as a failed read does, so a file outside it shows as `<external>/<name>`.
        let mut texts: HashMap<PathBuf, Rc<TermsText>> = HashMap::new();
        for file in terms.files.iter().chain(&terms.blocklists) {
            if !texts.contains_key(file) {
                texts.insert(file.clone(), read(file)?);
            }
        }
        let (spelling, entries) =
            lint_terms::spelling_with_terms(&spelling, &terms, root, &|file| {
                texts[file].terms(|text| TermsFile::parse(&file.display().to_string(), text))
            })
            .map_err(lint_error)?;
        let sets = catalog.sets_for(&spelling).map_err(lint_error)?;
        lint_terms::build_reading(
            catalog.context(),
            sets,
            settings.clone(),
            &terms,
            entries,
            root,
            &|file| {
                let format = blocklist_format(file);
                texts[file].blocklist(&format, |text| {
                    Blocklist::parse(&file.display().to_string(), &format, text)
                })
            },
        )
        .map(Some)
        .map_err(lint_error)
    }

    fn terms_label(&self, path: &Path) -> Option<String> {
        lint_terms::url_label(path)
    }
}

#[cfg(test)]
#[cfg(target_os = "linux")]
mod tests {
    use std::fs;
    use std::path::Path;

    use rustix::fs::inotify;
    use slopvac_migrate::{Linter as _, Options, Phase, RenameTable};

    use super::engine_linter;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// The root config extends a file in the repository through an alias outside the project
    /// that resolves to an ancestor of the root, so the plan reads it. Before the comparison,
    /// the alias is pointed at a directory outside the repository that holds an entry at the
    /// same spelled path. The comparison refuses the alias and opens nothing outside the
    /// repository: an inotify watch on that entry sees no open and no read.
    ///
    /// inotify reports the opens of every process on the host, not only this one, and an
    /// on-access scanner opens new files soon after they appear, so a watched file flaked
    /// whenever that open landed after the watch started. Each watched entry is therefore an
    /// empty directory outside the tree that the comparison walks: a scanner has nothing in it
    /// to read, and the comparison, had it followed the link, would still open it.
    #[test]
    fn the_comparison_reads_no_extends_file_outside_the_repository_after_an_alias_changes() {
        let dir = tempfile::tempdir().unwrap();
        let top = fs::canonicalize(dir.path()).unwrap();
        fs::create_dir_all(top.join("repo/.git")).unwrap();
        let root = top.join("repo/proj");
        let alias = top.join("alias");
        std::os::unix::fs::symlink(top.join("repo"), &alias).unwrap();
        let base = alias.join("proj/shared/base.toml");
        write(
            &root.join("slopvac.toml"),
            &format!(
                "schema_version = 3\nextends = [{:?}]\n",
                base.to_str().unwrap()
            ),
        );
        write(&root.join("shared/base.toml"), "schema_version = 3\n");
        write(&root.join("doc.md"), "Plain text.\n");
        let outside = top.join("elsewhere/proj/shared/base.toml");
        fs::create_dir_all(&outside).unwrap();

        let plan = slopvac_migrate::plan(
            &root,
            &RenameTable::bundled(),
            Options::default(),
            "<!-- slopvac:begin -->\nnew\n<!-- slopvac:end -->\n",
        )
        .expect("the plan reads the extended file through the ancestor alias");

        fs::remove_file(&alias).unwrap();
        std::os::unix::fs::symlink(top.join("elsewhere"), &alias).unwrap();
        let watch =
            inotify::init(inotify::CreateFlags::NONBLOCK | inotify::CreateFlags::CLOEXEC).unwrap();
        inotify::add_watch(
            &watch,
            &outside,
            inotify::WatchFlags::OPEN | inotify::WatchFlags::ACCESS,
        )
        .unwrap();

        let error = engine_linter()
            .unwrap()
            .lint_selected(&root, Phase::Before, &plan.overlay(&root), &plan.documents)
            .expect_err("the changed alias stops the comparison");

        let mut events = [0_u8; 4096];
        let seen = match rustix::io::read(&watch, &mut events) {
            Ok(n) => n,
            Err(e) if e == rustix::io::Errno::AGAIN => 0,
            Err(e) => panic!("reading the inotify watch: {e}"),
        };
        assert_eq!(
            seen, 0,
            "the comparison opened a file outside the repository"
        );
        assert!(
            error
                .to_string()
                .contains("<external>/alias: this path is a symlink"),
            "{error}"
        );
    }

    /// With no root config, `sub/slopvac.toml` governs `sub/doc.md` and extends `base.toml`.
    /// After the plan, `base.toml` is replaced by a symlink to `real.toml`, an empty directory
    /// outside the project for the reason the test above gives. The exclusion check of that
    /// config, which runs before the document is read, refuses the link by name and never
    /// opens its target: an inotify watch on `real.toml` sees no open and no read.
    #[test]
    fn the_exclusion_check_of_a_nested_config_refuses_an_extends_symlink_unopened() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        write(
            &root.join("sub/slopvac.toml"),
            "schema_version = 3\nextends = [\"base.toml\"]\n",
        );
        write(&root.join("sub/base.toml"), "schema_version = 3\n");
        write(&root.join("sub/doc.md"), "Plain text.\n");

        let plan = slopvac_migrate::plan(
            &root,
            &RenameTable::bundled(),
            Options::default(),
            "<!-- slopvac:begin -->\nnew\n<!-- slopvac:end -->\n",
        )
        .expect("the plan reads the regular extended file");
        assert!(
            plan.documents.iter().any(|d| d.ends_with("sub/doc.md")),
            "{:?}",
            plan.documents
        );

        let elsewhere = tempfile::tempdir().unwrap();
        let real = fs::canonicalize(elsewhere.path())
            .unwrap()
            .join("real.toml");
        fs::create_dir(&real).unwrap();
        fs::remove_file(root.join("sub/base.toml")).unwrap();
        std::os::unix::fs::symlink(&real, root.join("sub/base.toml")).unwrap();
        let watch =
            inotify::init(inotify::CreateFlags::NONBLOCK | inotify::CreateFlags::CLOEXEC).unwrap();
        inotify::add_watch(
            &watch,
            &real,
            inotify::WatchFlags::OPEN | inotify::WatchFlags::ACCESS,
        )
        .unwrap();

        let error = engine_linter()
            .unwrap()
            .lint_selected(&root, Phase::Before, &plan.overlay(&root), &plan.documents)
            .expect_err("the symlinked extends file stops the comparison");

        let mut events = [0_u8; 4096];
        let seen = match rustix::io::read(&watch, &mut events) {
            Ok(n) => n,
            Err(e) if e == rustix::io::Errno::AGAIN => 0,
            Err(e) => panic!("reading the inotify watch: {e}"),
        };
        assert_eq!(seen, 0, "the comparison opened the link's target");
        assert_eq!(error.code(), "migrate-lint-failed", "{error}");
        assert!(
            error.to_string().contains(
                "sub/base.toml: this path is a symlink, and migrate refuses the comparison through one"
            ),
            "{error}"
        );
    }
}
