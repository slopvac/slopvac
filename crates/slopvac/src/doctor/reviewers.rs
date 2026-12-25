//! The reviewer agent files that `slopvac setup` wrote, read from `slopvac-agents`, for the
//! report's `reviewers` (doctor.md, section 2.6).

use std::path::Path;

use super::{ReviewerLine, ReviewerProbe};

/// Reads the managed reviewer agent files of the project.
#[derive(Debug, Clone, Copy, Default)]
pub struct InstalledReviewers;

impl ReviewerProbe for InstalledReviewers {
    /// A project root the agents library refuses, or a file it cannot read, gives no reviewers:
    /// doctor reports what it can read and changes nothing.
    fn reviewers(&self, project_root: &Path) -> Vec<ReviewerLine> {
        slopvac_agents::reviewers::reviewer_agents(project_root).map_or_else(
            |_| Vec::new(),
            |found| {
                found
                    .into_iter()
                    .map(|agent| ReviewerLine {
                        harness: agent.harness,
                        path: agent.path,
                        model: agent.model,
                    })
                    .collect()
            },
        )
    }
}
