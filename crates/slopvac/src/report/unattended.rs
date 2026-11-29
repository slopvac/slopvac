//! Unattended filing: `report --gh --unattended` on a release candidate, for a user who turned
//! issue reporting on.
//!
//! Contract: `docs/contract/policies.md`, sections 1.4 and 1.5. The checks run in code before any
//! write or process start, in this order: build channel, consent, CI, `DO_NOT_TRACK`, the
//! configuration and offline mode, the project setting (`guidance.report` in the config of `Deps::cwd`), private data, the rate limit, then the search for an open issue
//! with the same title. A slot of the rate limit is charged just before `gh issue create`.

use slopvac_messages::Catalog as _;
use slopvac_update::messages::UpdateMessage;

use super::Deps;
use super::consent::{ClaimError, Reservation, StateProblem, Store, UNATTENDED_LIMIT, in_ci};
use super::gh::GhError;
use super::issue::Report;
use super::messages::{ReportError, ReportPhrase, ReportText, phrase, say};
use crate::env::Env;
use crate::errors::CliError;

/// Whether a build is a release candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    /// A stable release, a development build or a version that does not parse.
    Stable,
    /// A semantic version with a pre-release part, such as `3.0.0-rc.1`.
    Candidate,
}

impl Channel {
    /// The channel of a build with this version. Only a version that parses as semver with a
    /// non-empty pre-release part is a candidate, the test `self update` uses for a target
    /// (`slopvac-update/src/pipeline.rs`). Anything else, a version that does not parse
    /// included, is stable, so a doubt never turns unattended filing on.
    #[must_use]
    pub fn of(version: &str) -> Self {
        match semver::Version::parse(version) {
            Ok(v) if !v.pre.is_empty() => Self::Candidate,
            _ => Self::Stable,
        }
    }
}

/// What the checks before the report is built found: the record, and the time the checks ran,
/// which the rate-limit check counts from. The slot takes the time of its own claim.
pub(super) struct Armed {
    store: Store,
    now: u64,
}

/// `DO_NOT_TRACK` has a non-empty value, the test the update check uses (`silenced` in
/// `slopvac-update/src/notice.rs`). A value that is not UTF-8 counts as non-empty.
fn do_not_track(env: &dyn Env) -> bool {
    env.var_is_set("DO_NOT_TRACK") && env.var("DO_NOT_TRACK").as_deref() != Some("")
}

/// The checks that need no report, in the order of the contract. Nothing is written or started.
///
/// # Errors
/// The first refusal: `report-unattended-stable`, `report-consent-missing`,
/// `report-state-failed`, `report-ci-refused`, `report-do-not-track`, the error of a
/// configuration that does not resolve, `offline-network-needed` or `report-project-off`.
pub(super) fn gate(deps: &Deps<'_>) -> Result<Armed, CliError> {
    if deps.channel != Channel::Candidate {
        return Err(ReportError::UnattendedStable.into());
    }
    let store = Store::of(deps.env)?;
    if !store.is_on()? {
        return Err(ReportError::ConsentMissing.into());
    }
    if in_ci(deps.env) {
        return Err(ReportError::CiRefused.into());
    }
    if do_not_track(deps.env) {
        return Err(ReportError::DoNotTrack.into());
    }
    // The configuration decides offline mode, so a failure to resolve it ends the run here.
    if let Some(failure) = &deps.config_failure {
        return Err(failure.clone());
    }
    if deps.offline {
        // The code has one home, in the `slopvac-update` catalog, with the command as a parameter.
        let message = UpdateMessage::OfflineNetworkNeeded {
            command: "report --gh --unattended".to_owned(),
        };
        return Err(CliError::new(
            message.code(),
            slopvac_messages::render(&message),
        ));
    }
    // A setting that cannot be read counts as off.
    let project_on = slopvac_agents::guidance::Guidance::load(&deps.cwd, None)
        .is_ok_and(|g| g.topic_enabled("report"));
    if !project_on {
        return Err(ReportError::ProjectOff.into());
    }
    let now = (deps.clock)().ok_or(StateProblem::Clock)?;
    Ok(Armed { store, now })
}

/// A title as the search compares it: trimmed and case folded with the Unicode full case
/// folding, so `ς` and `Σ` meet at `σ` and `ß` at `ss`.
fn normal(title: &str) -> String {
    caseless::default_case_fold_str(title.trim())
}

impl Armed {
    /// The checks that need the cleaned report, still before anything is written or filed: the
    /// private-data gate, the rate limit, then the search for an open issue with the same title.
    ///
    /// # Errors
    /// `report-private-data`, `report-rate-limited`, the `gh` refusals, `report-search-failed`
    /// or `report-duplicate`.
    pub(super) fn vet(&self, deps: &Deps<'_>, report: &Report) -> Result<(), CliError> {
        if !report.hits.is_empty() {
            return Err(ReportError::PrivateData {
                found: report.hits.join(", "),
            }
            .into());
        }
        if self.store.recent(self.now)? >= UNATTENDED_LIMIT {
            return Err(ReportError::RateLimited.into());
        }
        super::check_gh(deps)?;
        let found = deps.gh.search(&report.title).map_err(|e| {
            CliError::from(ReportError::SearchFailed {
                reason: match e {
                    GhError::Failed(Some(code)) => say(&ReportText::GhExit {
                        code: code.to_string(),
                    }),
                    GhError::Unreadable => phrase(ReportPhrase::GhFailedUnreadable),
                    GhError::Undecodable(cause) => {
                        format!("{} ({cause})", phrase(ReportPhrase::GhFailedUnreadable))
                    }
                    GhError::Missing => phrase(ReportPhrase::GhMissingShort),
                    GhError::NotLoggedIn => phrase(ReportPhrase::GhNotLoggedInShort),
                    GhError::Failed(None) => phrase(ReportPhrase::GhTimedOut),
                },
            })
        })?;
        let wanted = normal(&report.title);
        match found.iter().find(|f| normal(&f.title) == wanted) {
            Some(same) => Err(ReportError::Duplicate {
                url: same.url.clone(),
            }
            .into()),
            None => Ok(()),
        }
    }

    /// Reserve one slot of the rate limit, just before `gh issue create`, at the time of the
    /// claim. The slot is written by `Reservation::record`, after the body file is in place,
    /// so a refusal before the create takes none. A create that fails afterwards keeps its slot.
    ///
    /// # Errors
    /// `report-rate-limited` when another run took the last slot, or `report-state-failed`.
    pub(super) fn reserve(&self, deps: &Deps<'_>) -> Result<Reservation, CliError> {
        self.store.reserve(deps.clock).map_err(|e| match e {
            ClaimError::Limited => ReportError::RateLimited.into(),
            ClaimError::NoConsent => ReportError::ConsentMissing.into(),
            ClaimError::Problem(problem) => problem.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::path::Path;

    use super::*;
    use crate::env::MapEnv;
    use crate::preflight::{Mode, Preflight};
    use crate::report::gh::{Found, Gh};
    use crate::report::github::Opener;
    use rstest::rstest;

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

    #[test]
    fn a_config_that_does_not_resolve_ends_a_candidate_run_with_its_own_error() {
        let work = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(work.path().join("slopvac.toml"), "[guidance\n").unwrap();
        let record_dir = state.path().join("slopvac");
        std::fs::create_dir_all(&record_dir).unwrap();
        let record = record_dir.join("reporting.json");
        let on = r#"{"schema":1,"consent":"on","recorded":5,"unattended":[]}"#;
        std::fs::write(&record, on).unwrap();
        // The failure the binary holds: the real resolution of the real file.
        let failure = Preflight::run(Mode::Tolerant, work.path(), None)
            .unresolved(work.path())
            .expect("the configuration does not resolve");
        let state_dir = state.path().display().to_string();
        let env = MapEnv::new(&[("XDG_STATE_HOME", state_dir.as_str())], false);
        let gh = CountingGh::default();
        let deps = Deps {
            env: &env,
            // The binary reports offline mode while the configuration does not resolve.
            offline: true,
            cwd: work.path().to_path_buf(),
            opener: &NoBrowser,
            gh: &gh,
            channel: Channel::Candidate,
            config_failure: Some(failure.clone()),
            clock: &|| Some(1_800_000_000),
        };
        let Err(err) = gate(&deps) else {
            panic!("the run was not refused");
        };
        assert_eq!(err, failure);
        assert!(!err.code.starts_with("report-"), "{err}");
        assert_eq!(gh.0.get(), 0);
        assert_eq!(std::fs::read_to_string(&record).unwrap(), on);
    }

    #[rstest]
    #[case::rc("3.0.0-rc.1", Channel::Candidate)]
    #[case::alpha("3.1.0-alpha", Channel::Candidate)]
    #[case::stable("3.0.0", Channel::Stable)]
    #[case::development("0.0.0", Channel::Stable)]
    #[case::build_metadata_only("3.0.0+abc", Channel::Stable)]
    #[case::garbage("garbage", Channel::Stable)]
    #[case::empty("", Channel::Stable)]
    fn only_a_version_with_a_pre_release_part_is_a_candidate(
        #[case] version: &str,
        #[case] want: Channel,
    ) {
        assert_eq!(Channel::of(version), want);
    }
}
