//! The config resolver that `slopvac migrate` lints each side with: the same path from a
//! config to engine settings that `slopvac lint` takes.

use std::path::Path;

use slopvac_config::{ConfigError, LoadedConfig};
use slopvac_engine::{Engine, Input};
use slopvac_migrate::{Configure, DocumentSettings, Error, Layers, SettingsOf};

use crate::engine::{block_errors, config_error, file_settings, probe_settings, rel_text};
use crate::errors::CliError;
use crate::lint_settings::{self, DocumentBlocks, DocumentLayers, Overrides};
use crate::rule_catalog::{Catalog, Purpose, RunPlugins};

/// The file name of a 3.0 config.
const CONFIG_NAME: &str = "slopvac.toml";

/// Resolves each config the way `slopvac lint` does, with no command-line overrides.
#[derive(Debug)]
pub struct MigrateConfigure {
    rules: Catalog,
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

impl Configure for MigrateConfigure {
    fn check_root(
        &self,
        root: &Path,
        config: Option<&str>,
        layers: &mut Layers<'_>,
    ) -> Result<(), Error> {
        // Migrate refuses to compare through a symlink, and lint follows it. `layers` checks
        // each file of the root config's `extends` chain, and every link on the way to it,
        // before it reads the file, so such a link, a dangling one included, stops the
        // comparison as incomplete and names the link.
        let loaded = Self::loaded(root, config, layers)?;
        // A lint run loads the plugins that its root config lists (config.md, section 1.3.1),
        // and the comparison loads none, so it cannot resolve genres, styles and rules as that
        // run does. It stops as incomplete instead of reading the documents with the core packs
        // alone. A nested config's list does not count, since lint reads plugins from the run
        // root only.
        let plugins = RunPlugins::of(Some(&loaded)).map_err(lint_error)?;
        if plugins.is_empty() {
            return Ok(());
        }
        // The file that supplied the list: the root config, or a file it extends.
        let file = loaded
            .project_setting(&["plugins"])
            .and_then(|s| lint_settings::redacted(&s.source, root).file)
            .unwrap_or_else(|| CONFIG_NAME.to_owned());
        Err(slopvac_migrate::plugins_not_loaded(&file))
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
        let probe = Engine::new_shared(self.rules.shared_sets(), settings)
            .map_err(|e| Error::Lint(e.to_string()))?;
        let root = dir.to_path_buf();
        Ok(Box::new(move |rel, text| {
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
            file_settings(&self.rules, &loaded, rel, &Overrides::default(), &layers)
                .map(|(settings, _)| DocumentSettings::new(settings).with_declared_genre(declared))
                .map_err(lint_error)
        }))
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
    /// the alias is pointed at a directory outside the repository that holds a file at the
    /// same spelled path. The comparison refuses the alias and opens nothing outside the
    /// repository: an inotify watch on that file sees no open and no read.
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
        write(&outside, "schema_version = 3\n");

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
}
