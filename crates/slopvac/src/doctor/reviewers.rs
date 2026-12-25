//! The reviewer agent files that `slopvac setup` wrote, read from `slopvac-agents`, for the
//! report's `reviewers` (doctor.md, section 2.6).

use std::path::Path;

use super::{ReviewerLine, ReviewerProbe, Reviewers, UnreadableReviewer};

/// Reads the managed reviewer agent files of the project.
#[derive(Debug, Clone, Copy, Default)]
pub struct InstalledReviewers;

impl ReviewerProbe for InstalledReviewers {
    /// A project root the agents library refuses gives no reviewers. A file it cannot read is
    /// listed as unreadable and hides no other reviewer. Doctor reports what it can read and
    /// changes nothing.
    fn reviewers(&self, project_root: &Path) -> Reviewers {
        let Ok(scan) = slopvac_agents::reviewers::reviewer_agents(project_root) else {
            return Reviewers::default();
        };
        Reviewers {
            lines: scan
                .agents
                .into_iter()
                .map(|agent| ReviewerLine {
                    harness: agent.harness,
                    path: agent.path,
                    model: agent.model,
                })
                .collect(),
            unreadable: scan
                .unreadable
                .into_iter()
                .map(|u| UnreadableReviewer {
                    harness: u.harness,
                    path: u.path,
                })
                .collect(),
        }
    }
}
