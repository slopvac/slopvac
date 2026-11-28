//! Unattended filing: `report --gh --unattended` on a release candidate, for a user who turned
//! issue reporting on.
//!
//! Contract: `docs/contract/policies.md`, sections 1.4 and 1.5. The checks run in code before any
//! write or process start, in this order: build channel, consent, CI, `DO_NOT_TRACK`, offline
//! mode, the project setting, private data, the rate limit, then the search for an open issue
//! with the same title. A slot of the rate limit is charged just before `gh issue create`.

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

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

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
