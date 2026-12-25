//! Installed reviewer agent files and the model each one sets.

use std::path::{Path, PathBuf};

use crate::content::INHERIT;
use crate::error::AgentsError;
use crate::fsx::Project;
use crate::harness::HARNESSES;
use crate::managed::has_marker;

/// The largest reviewer agent file the scan reads. Setup writes a few KiB, so a larger file
/// is not one it wrote and is skipped unread.
pub const MAX_AGENT_BYTES: u64 = 1 << 20;

/// One reviewer agent file that setup wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewerAgent {
    /// The harness name.
    pub harness: &'static str,
    /// The file, relative to the project root.
    pub path: PathBuf,
    /// The `model:` the file sets. `None` when the line is absent, commented out or
    /// `inherit`, so the harness picks the model.
    pub model: Option<String>,
}

/// A managed reviewer agent path that holds something the scan could not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadableAgent {
    /// The harness name.
    pub harness: &'static str,
    /// The file, relative to the project root.
    pub path: PathBuf,
}

/// What a scan of the reviewer agent files found, in harness order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReviewerScan {
    /// The reviewer agent files that slopvac manages.
    pub agents: Vec<ReviewerAgent>,
    /// The paths that hold something the scan could not read: a link, a file that is not
    /// regular, a file with more than one hard link, or a file a read fails on. Each one hides
    /// no other reviewer.
    pub unreadable: Vec<UnreadableAgent>,
}

/// Find the reviewer agent files under `root` that slopvac manages.
///
/// A file without the slopvac marker belongs to the user and is skipped, as is a
/// file that is not UTF-8 or that is over [`MAX_AGENT_BYTES`]. A path the scan cannot read
/// is listed in [`ReviewerScan::unreadable`], and the scan goes on with the next harness.
///
/// # Errors
/// The project root is unsafe.
pub fn reviewer_agents(root: &Path) -> Result<ReviewerScan, AgentsError> {
    let project = Project::open(root)?;
    let mut scan = ReviewerScan::default();
    for h in &HARNESSES {
        let Some(path) = h.agent_path()? else {
            continue;
        };
        let bytes = match project.read_at_most(&path, MAX_AGENT_BYTES) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => continue,
            Err(_) => {
                scan.unreadable.push(UnreadableAgent {
                    harness: h.name,
                    path,
                });
                continue;
            }
        };
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        if !has_marker(&text) {
            continue;
        }
        scan.agents.push(ReviewerAgent {
            harness: h.name,
            path,
            model: front_matter_model(&text),
        });
    }
    Ok(scan)
}

/// The front matter fields this module reads.
#[derive(serde::Deserialize)]
struct FrontMatter {
    model: Option<String>,
}

/// Read `model:` from the YAML front matter. A file whose front matter does not parse
/// has no readable model, so it reads as unset.
fn front_matter_model(text: &str) -> Option<String> {
    let mut lines = text.lines();
    if lines.next()? != "---" {
        return None;
    }
    let yaml: Vec<&str> = lines.take_while(|l| *l != "---").collect();
    let front: FrontMatter = serde_saphyr::from_str(&yaml.join("\n")).ok()?;
    front
        .model
        .map(|m| m.trim().to_owned())
        .filter(|m| !m.is_empty() && m != INHERIT)
}
