//! `slopvac report` dispatch: what the one resolved configuration decides, then the command.

use std::path::PathBuf;

use clap::ArgMatches;

use crate::env::Env;
use crate::errors::CliError;
use crate::preflight::Preflight;
use crate::report::{self, Deps};

/// The parts of a `report` run that touch the process, so a test can stand in for them.
pub(crate) struct Parts<'a> {
    /// `--offline` or `SLOPVAC_OFFLINE` is on.
    pub(crate) offline_flag: bool,
    /// The working directory. Redaction removes it from the report.
    pub(crate) cwd: PathBuf,
    /// Opens a URL in a browser.
    pub(crate) opener: &'a dyn report::github::Opener,
    /// The GitHub CLI.
    pub(crate) gh: &'a dyn report::gh::Gh,
    /// The build channel.
    pub(crate) channel: report::unattended::Channel,
    /// The time in Unix seconds.
    pub(crate) clock: &'a dyn Fn() -> Option<u64>,
}

/// Run `report` with the settings of the preflight snapshot: offline mode, a configuration that
/// does not resolve, and the project setting all come from it, and the command reads no
/// configuration file again.
pub(crate) fn run(
    m: &ArgMatches,
    preflight: &Preflight,
    env: &dyn Env,
    parts: Parts<'_>,
    out: &mut dyn std::io::Write,
    err_out: &mut dyn std::io::Write,
) -> Result<u8, CliError> {
    // policies.md 1.5: while the configuration does not resolve, offline mode is
    // unknown, so `--gh --yes` stops on the failure before it writes or prints.
    let unresolved = preflight.unresolved(&parts.cwd);
    // config.md 2.2: no network action until the config resolves, so `--open`
    // prints the URL as it does offline.
    let offline = parts.offline_flag || unresolved.is_some();
    // An unattended run holds the failure until the step that needs the
    // configuration, so the checks before it refuse first.
    let unattended = m.get_flag("unattended");
    if m.get_flag("yes")
        && !unattended
        && let Some(failure) = &unresolved
    {
        return Err(failure.clone());
    }
    report::run(
        m,
        &Deps {
            env,
            offline,
            cwd: parts.cwd,
            opener: parts.opener,
            gh: parts.gh,
            channel: parts.channel,
            project_reports: !preflight.network().report_off,
            config_failure: unresolved.filter(|_| unattended),
            clock: parts.clock,
        },
        out,
        err_out,
    )
}
#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::path::{Path, PathBuf};

    use rstest::rstest;

    use super::*;
    use crate::env::MapEnv;
    use crate::preflight::Mode;
    use crate::report::gh::{Found, Gh, GhError};
    use crate::report::github::Opener;
    use crate::report::unattended::Channel;

    const CONFIG_OFF: &str = "schema_version = 3\n\n[guidance]\nreport = \"off\"\n";
    const CONFIG_ASK: &str = "schema_version = 3\n\n[guidance]\nreport = \"ask\"\n";
    const RECORD: &str = r#"{"schema":1,"consent":"on","recorded":5,"unattended":[]}"#;
    const FIELDS: [&str; 10] = [
        "agent=Claude Code",
        "model=test-model",
        "harness=test-harness 1.0",
        "latest=Yes",
        "duplicates=true",
        "environment={\"ok\":true}",
        "command=slopvac lint --stdin",
        "what-happened=it crashed",
        "expected=no crash",
        "reporter=true",
    ];

    /// A `gh` that counts what it was asked to do.
    #[derive(Default)]
    struct CountingGh(Cell<usize>);

    impl Gh for CountingGh {
        fn check(&self) -> Result<(), GhError> {
            self.0.set(self.0.get() + 1);
            Ok(())
        }

        fn create(&self, _: &str, _: &Path) -> Result<String, GhError> {
            self.0.set(self.0.get() + 1);
            Ok(String::new())
        }

        fn search(&self, _: &str) -> Result<Vec<Found>, GhError> {
            self.0.set(self.0.get() + 1);
            Ok(Vec::new())
        }
    }

    struct NoBrowser;

    impl Opener for NoBrowser {
        fn open(&self, _: &str) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// A release candidate with consent `on`, a project config and a state directory of its own.
    struct Project {
        work: tempfile::TempDir,
        state: tempfile::TempDir,
        cache: tempfile::TempDir,
        gh: CountingGh,
    }

    impl Project {
        fn new(config: &str) -> Self {
            let project = Self {
                work: tempfile::tempdir().unwrap(),
                state: tempfile::tempdir().unwrap(),
                cache: tempfile::tempdir().unwrap(),
                gh: CountingGh::default(),
            };
            std::fs::write(project.config(), config).unwrap();
            std::fs::create_dir_all(project.record().parent().unwrap()).unwrap();
            std::fs::write(project.record(), RECORD).unwrap();
            project
        }

        fn config(&self) -> PathBuf {
            self.work.path().join("slopvac.toml")
        }

        fn record(&self) -> PathBuf {
            self.state.path().join("slopvac").join("reporting.json")
        }

        fn body(&self) -> PathBuf {
            self.work.path().join("body.md")
        }

        /// The preflight snapshot of the project, as a `report` invocation takes it.
        fn snapshot(&self) -> Preflight {
            Preflight::run(
                Mode::Tolerant,
                self.work.path(),
                None,
                &slopvac_config::UpgradeHelp::default(),
            )
        }

        /// `report bug ... --gh --unattended` as a release candidate, through the dispatch.
        fn file(&self, preflight: &Preflight) -> Result<u8, CliError> {
            let body = self.body().display().to_string();
            let mut args = vec![
                "slopvac",
                "report",
                "bug",
                "--title",
                "crash on empty input",
            ];
            for field in FIELDS {
                args.extend(["--field", field]);
            }
            args.extend(["--body-file", &body, "--gh", "--unattended"]);
            let matches = crate::cli::command().try_get_matches_from(args).unwrap();
            let (_, m) = matches.subcommand().unwrap();
            let state = self.state.path().display().to_string();
            let cache = self.cache.path().display().to_string();
            let env = MapEnv::new(
                &[
                    ("XDG_STATE_HOME", state.as_str()),
                    ("XDG_CACHE_HOME", cache.as_str()),
                ],
                false,
            );
            run(
                m,
                preflight,
                &env,
                Parts {
                    offline_flag: false,
                    cwd: self.work.path().to_path_buf(),
                    opener: &NoBrowser,
                    gh: &self.gh,
                    channel: Channel::Candidate,
                    clock: &|| Some(1_800_000_000),
                },
                &mut Vec::new(),
                &mut Vec::new(),
            )
        }
    }

    /// TM-88: a configuration that does not resolve ends an unattended candidate run at the
    /// configuration step with its own error. The run goes through the dispatch, which takes the
    /// failure from the preflight, so a dispatch that drops it fails here.
    #[test]
    fn a_config_that_does_not_resolve_ends_a_candidate_run_with_its_own_error() {
        let project = Project::new("[guidance\n");
        let preflight = project.snapshot();
        let failure = preflight
            .unresolved(project.work.path())
            .expect("the configuration does not resolve");
        let err = project.file(&preflight).unwrap_err();
        assert_eq!(err, failure);
        assert_eq!(err.code, "config-parse");
        assert_eq!(project.gh.0.get(), 0);
        assert_eq!(std::fs::read_to_string(project.record()).unwrap(), RECORD);
        assert!(!project.body().exists());
    }

    /// The setting is read once, by the preflight. A file that changes after it does not change
    /// the decision.
    #[rstest]
    #[case::off_then_on(CONFIG_OFF, CONFIG_ASK, true)]
    #[case::on_then_off(CONFIG_ASK, CONFIG_OFF, false)]
    fn the_project_setting_follows_the_snapshot_and_not_the_file_after_it(
        #[case] at_preflight: &str,
        #[case] afterwards: &str,
        #[case] refused: bool,
    ) {
        let project = Project::new(at_preflight);
        let preflight = project.snapshot();
        std::fs::write(project.config(), afterwards).unwrap();
        let result = project.file(&preflight);
        if refused {
            assert_eq!(result.unwrap_err().code, "report-project-off");
            assert_eq!(project.gh.0.get(), 0);
        } else {
            assert_eq!(result.map_err(|e| e.code), Ok(0));
            assert!(project.gh.0.get() > 0);
        }
    }
}
