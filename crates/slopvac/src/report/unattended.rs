//! Unattended filing: `report --gh --unattended` on a release candidate, for a user who turned
//! issue reporting on.
//!
//! Contract: `docs/contract/policies.md`, sections 1.4 and 1.5. The checks run in code before any
//! write or process start, in this order: build channel, consent, CI, `DO_NOT_TRACK`, the
//! configuration and offline mode, the project setting (`guidance.report` in the resolved configuration), private data, the rate limit, then the search for an open issue
//! with the same title. A slot of the rate limit is charged just before `gh issue create`.

use std::path::Path;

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
    // The setting comes from the snapshot that decided offline mode: no second read of the file.
    if !deps.project_reports {
        return Err(ReportError::ProjectOff.into());
    }
    let now = (deps.clock)().ok_or(StateProblem::Clock)?;
    Ok(Armed { store, now })
}

/// The reason a failed search gives. A cause that is not a plain status carries its redacted
/// detail (an I/O kind or code, a UTF-8 position, a JSON position) and none of the answer.
fn search_reason(error: GhError) -> String {
    match error {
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
    }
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
                reason: search_reason(e),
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

    /// Refuse a body file that is the record of the report settings or its guard file, before
    /// anything is written.
    ///
    /// # Errors
    /// `report-body-file`.
    pub(super) fn refuse_state_file(&self, path: &Path) -> Result<(), CliError> {
        if self.store.is_state_file(path) {
            return Err(ReportError::BodyFile {
                reason: phrase(ReportPhrase::BodyFileState),
            }
            .into());
        }
        Ok(())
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
    use std::io::{Error, ErrorKind};

    use super::*;
    use crate::report::gh::Decode;
    use rstest::rstest;

    fn bad_utf8(bytes: &[u8]) -> std::str::Utf8Error {
        std::str::from_utf8(bytes).unwrap_err()
    }

    /// What the refusal says for each failure of the search. The detail is a kind, a code or a
    /// position, and the answer never reaches it.
    #[rstest]
    #[case::wait(
        GhError::Undecodable(Decode::io("wait", &Error::from_raw_os_error(32))),
        "wait failed: broken pipe (OS error 32)"
    )]
    #[case::read(
        GhError::Undecodable(Decode::io("read", &Error::from(ErrorKind::UnexpectedEof))),
        "read failed: unexpected end of file (OS error none)"
    )]
    #[case::no_answer(
        GhError::Undecodable(Decode::unfinished()),
        "read failed: no answer in time (OS error none)"
    )]
    #[case::utf8(
        GhError::Undecodable(Decode::utf8(&bad_utf8(&[b'a', b'b', 0xff]))),
        "not UTF-8: valid up to byte 2, bad sequence length 1"
    )]
    #[case::utf8_cut_off(
        GhError::Undecodable(Decode::utf8(&bad_utf8(&[b'a', b'b', 0xe2, 0x82]))),
        "not UTF-8: valid up to byte 2, bad sequence length cut off at the end"
    )]
    fn a_search_that_could_not_be_used_names_the_step_and_its_cause(
        #[case] failure: GhError,
        #[case] detail: &str,
    ) {
        let reason = search_reason(failure);
        assert!(
            reason.starts_with(&phrase(ReportPhrase::GhFailedUnreadable)),
            "{reason}"
        );
        assert!(reason.ends_with(&format!("({detail})")), "{reason}");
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
