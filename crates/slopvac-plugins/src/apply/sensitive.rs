//! The sensitive-path deny list (O7) and agent-harness marks (O8).
//!
//! Matching is case-insensitive on every platform, so the list fails closed on
//! case-insensitive file systems. Paths are root-relative with `/` separators.

use crate::extract::collision_keys;
use crate::messages::transport::TransportPhrase;

/// The path components of each equivalence key of `path`, from the one shared
/// fold in `extract.rs`. A key is the canonical caseless match or the NTFS
/// uppercase form; each is ASCII-lowercased to meet the deny list constants.
fn key_parts(path: &str) -> Vec<Vec<String>> {
    collision_keys(path)
        .iter()
        .map(|key| {
            let body = key.split_once(':').map_or(key.as_str(), |(_, rest)| rest);
            body.split('/').map(str::to_ascii_lowercase).collect()
        })
        .collect()
}

/// Why `path` is on the deny list, or `None`.
///
/// The list is the one in threat O7: `.git/` and `.slopvac/` at any depth
/// (hooks included), CI configuration at the root only (`.github/workflows/`,
/// `.github/actions/`, `.circleci/`, `.gitlab-ci.yml`, `azure-pipelines.yml`),
/// `.husky/` and `.pre-commit-config.yaml` at any depth, anything named
/// `.env*`, `.gitmodules`, `.gitattributes`, `slopvac.toml` and `.slopvac.toml`
/// at any depth, `.mise.toml`, `.envrc` and `.vscode/tasks.json`. `mise.toml` is
/// also listed, because mise reads it like `.mise.toml`.
///
/// Names match by case-fold equivalence, so `.ſlopvac` and `.SlopVac` are
/// `.slopvac`. A name is denied when either the canonical fold or the NTFS
/// comparison puts it on the list. The match is the same on every platform, so
/// the list fails closed on case-insensitive file systems.
#[must_use]
pub fn deny_reason(path: &str) -> Option<&'static str> {
    key_parts(path).iter().find_map(|parts| classify(parts))
}

/// The deny list over components already folded to lowercase.
fn classify(p: &[String]) -> Option<&'static str> {
    let name = p.last().map_or("", String::as_str);
    if p.iter().any(|c| c == ".git") {
        Some(TransportPhrase::ApplyGitDirectory.as_static())
    } else if p.iter().any(|c| c == ".slopvac") {
        Some(TransportPhrase::ApplyState.as_static())
    } else if is_root_ci_config(p) {
        Some(TransportPhrase::ApplyCiWorkflow.as_static())
    } else if p.iter().any(|c| c == ".husky") || name == ".pre-commit-config.yaml" {
        Some(TransportPhrase::ApplyToolConfig.as_static())
    } else if p.iter().any(|c| c.starts_with(".env")) {
        Some(TransportPhrase::ApplyEnvironment.as_static())
    } else if matches!(name, ".gitmodules" | ".gitattributes") {
        Some(TransportPhrase::ApplyGitConfig.as_static())
    } else if matches!(
        name,
        "slopvac.toml" | ".slopvac.toml" | ".mise.toml" | "mise.toml"
    ) {
        Some(TransportPhrase::ApplyToolConfig.as_static())
    } else if p.len() >= 2 && p[p.len() - 2] == ".vscode" && name == "tasks.json" {
        Some(TransportPhrase::ApplyEditorTask.as_static())
    } else {
        None
    }
}

/// The default CI configuration locations, matched at the project root only and
/// in any letter case: `.github/workflows/` and `.github/actions/` (below the
/// directory), `.circleci/` (below the directory), `.gitlab-ci.yml`,
/// `.gitlab-ci.yaml`, `azure-pipelines.yml` and `azure-pipelines.yaml`. The
/// list does not follow a workflow's `uses: ./dir` to a local action or a CI
/// host's custom config path.
fn is_root_ci_config(p: &[String]) -> bool {
    let first = p.first().map_or("", String::as_str);
    match first {
        ".github" => p.len() > 2 && matches!(p[1].as_str(), "workflows" | "actions"),
        ".circleci" => p.len() > 1,
        ".gitlab-ci.yml" | ".gitlab-ci.yaml" | "azure-pipelines.yml" | "azure-pipelines.yaml" => {
            p.len() == 1
        }
        _ => false,
    }
}

/// A mark on a plan entry that writes something an agent harness will read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HarnessWarning {
    /// An instruction file such as `AGENTS.md` or `CLAUDE.md`.
    InstructionFile,
    /// A file under an agent directory such as `.claude/` or `.opencode/`.
    AgentDirectory,
    /// The content declares a hook.
    Hook,
    /// The content declares an MCP server entry.
    McpServer,
}

const INSTRUCTION_FILES: [&str; 5] = [
    "agents.md",
    "claude.md",
    "gemini.md",
    ".cursorrules",
    ".github/copilot-instructions.md",
];

const AGENT_DIRS: [&str; 6] = [
    ".claude/",
    ".opencode/",
    ".cursor/",
    ".codex/",
    ".gemini/",
    ".windsurf/",
];

/// The hook and MCP marks that the content alone decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BodyMarks {
    hook: bool,
    mcp: bool,
}

impl BodyMarks {
    /// Lowercases `content` once and searches it for the usual key names.
    fn scan(content: &str) -> Self {
        let body = content.to_lowercase();
        Self {
            hook: body.contains("\"hooks\"") || body.contains("[hooks") || body.contains("hooks:"),
            mcp: body.contains("mcpservers")
                || body.contains("mcp_servers")
                || body.contains("\"mcp\"")
                || body.contains("[mcp"),
        }
    }
}

/// Marks for writing `content` to `path`.
///
/// The path decides whether the file is a harness file. Only then is the
/// content lowercased, once, and scanned for hook and MCP entries. The scan is a text match on
/// the usual key names. It is a warning for a person to read and not a boundary.
///
/// Names match through the same equivalence keys as the deny list, so a parent
/// spelled with a default-ignorable code point or another case still marks.
#[must_use]
pub fn harness_warnings(path: &str, content: Option<&str>) -> Vec<HarnessWarning> {
    // Scanned on the first key that names a harness file, then reused.
    let mut body: Option<BodyMarks> = None;
    let mut flags = [false; 4];
    for parts in key_parts(path) {
        let lower = parts.join("/");
        let file = parts.last().map_or("", String::as_str);
        let instruction = INSTRUCTION_FILES
            .iter()
            .any(|f| lower == *f || (!f.contains('/') && file == *f));
        let in_dir = AGENT_DIRS.iter().any(|d| lower.starts_with(d));
        let mcp_file = file == ".mcp.json" || (in_dir && file.starts_with("mcp"));
        if !(instruction || in_dir || mcp_file) {
            continue;
        }
        let marks = *body.get_or_insert_with(|| BodyMarks::scan(content.unwrap_or("")));
        let hook = marks.hook || lower.contains("/hooks/") || lower.contains("/plugin");
        let mcp = marks.mcp || mcp_file;
        for (flag, on) in flags
            .iter_mut()
            .zip([instruction, in_dir || mcp_file, hook, mcp])
        {
            *flag |= on;
        }
    }
    [
        HarnessWarning::InstructionFile,
        HarnessWarning::AgentDirectory,
        HarnessWarning::Hook,
        HarnessWarning::McpServer,
    ]
    .into_iter()
    .zip(flags)
    .filter_map(|(w, on)| on.then_some(w))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_marks_scan_reads_hook_and_mcp_keys_case_insensitively() {
        assert_eq!(
            BodyMarks::scan("{\"Hooks\": {}, \"mcpServers\": {}}"),
            BodyMarks {
                hook: true,
                mcp: true
            }
        );
        assert_eq!(
            BodyMarks::scan("plain text"),
            BodyMarks {
                hook: false,
                mcp: false
            }
        );
    }

    #[test]
    fn deny_list_matches_each_threat_o7_entry_in_any_case() {
        for p in [
            ".git/config",
            ".GIT/hooks/pre-commit",
            "sub/.git/HEAD",
            ".slopvac/plugins.lock",
            "a/.\u{17f}lopvac/x",
            ".g\u{131}t/config",
            ".slopvac.toml",
            "a/.SLOPVAC.TOML",
            ".github/workflows/ci.yml",
            ".GitHub/Workflows/ci.yml",
            ".github/actions/setup/action.yml",
            ".GitHub/Actions/setup/action.yml",
            ".gitlab-ci.yml",
            ".circleci/config.yml",
            "azure-pipelines.yml",
            ".pre-commit-config.yaml",
            "pkg/.pre-commit-config.yaml",
            ".husky/pre-commit",
            "pkg/.husky/_/husky.sh",
            ".env",
            ".env.local",
            "app/.envrc",
            ".gitmodules",
            "x/.gitattributes",
            "slopvac.toml",
            "pkg/Slopvac.toml",
            ".mise.toml",
            "mise.toml",
            ".vscode/tasks.json",
        ] {
            assert!(deny_reason(p).is_some(), "{p} should be denied");
        }
    }

    #[test]
    fn deny_list_leaves_ordinary_files_alone() {
        for p in [
            "README.md",
            "docs/git.md",
            ".github/CODEOWNERS",
            ".github/actions",
            "a/.github/actions/x/action.yml",
            "a/.gitlab-ci.yml",
            "a/.circleci/config.yml",
            "docs/azure-pipelines.yml",
            ".github/workflows",
            ".vscode/settings.json",
            "src/environment.rs",
            "my.git/x",
        ] {
            assert_eq!(deny_reason(p), None, "{p} should be allowed");
        }
    }
}
