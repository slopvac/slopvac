//! A [`Configure`] double for tests that lint projects without a config.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::path::Path;

use slopvac_engine::Settings;
use slopvac_migrate::{Configure, DocumentSettings, Error, Layers, SettingsOf};
use slopvac_model::{GenreRef, GenreResult, GenreSource, NonEmptyString};

/// Gives every document the core defaults: profile `normal` and the default genre
/// `reference`. The before side hands it the 2.x default for a document under no config;
/// any other config it is handed fails the load, since these tests have none.
pub(crate) struct NoConfig;

/// The 2.x default that the before side reads a document under no config with, as
/// `slopvac_migrate::lint` defines it. If the two drift, every before-side load fails.
const LEGACY_DEFAULT: &str = "schema_version = 3\nprofile = \"normal\"\nstyles = [\"core:legacy-normal\"]\n\n[terms]\nfiles = []\n";

impl Configure for NoConfig {
    fn check_root(
        &self,
        _root: &Path,
        _config_dir: &Path,
        _config: Option<&str>,
        _layers: &mut Layers<'_>,
    ) -> Result<(), Error> {
        Ok(())
    }

    fn load<'a>(
        &'a self,
        _dir: &Path,
        config: Option<&str>,
        _layers: &mut Layers<'_>,
    ) -> Result<SettingsOf<'a>, Error> {
        if config.is_some_and(|text| text != LEGACY_DEFAULT) {
            return Err(Error::Lint("this double reads no config".into()));
        }
        let failed = |e: &dyn std::fmt::Display| Error::Lint(e.to_string());
        Ok(Box::new(move |_, _| {
            Ok(DocumentSettings::new(Settings::new(
                NonEmptyString::new("normal").map_err(|e| failed(&e))?,
                GenreResult {
                    id: GenreRef::new("reference").map_err(|e| failed(&e))?,
                    source: GenreSource::Default,
                    reasons: Vec::new(),
                },
            )))
        }))
    }
}
