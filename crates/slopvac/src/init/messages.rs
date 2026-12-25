//! The text of `slopvac init`: the lines it prints and the messages of its refusals.

use slopvac_messages::Catalog;

/// What `slopvac init` prints and why it stops.
#[derive(Debug, Catalog)]
pub(super) enum InitText {
    /// The config file was written.
    #[code("cli-init-wrote")]
    #[text("wrote {path}")]
    Wrote {
        /// The path as shown to the user.
        #[display_path]
        path: String,
    },
    /// A config file was already there and `--force` was not set.
    #[code("cli-init-kept")]
    #[text("{path} exists; keeping it.")]
    Kept {
        /// The path as shown to the user.
        #[display_path]
        path: String,
    },
    /// A house style detected in the project.
    #[code("cli-init-house-style")]
    #[text("house style: {description}")]
    HouseStyle {
        /// The detector's own description of the style.
        description: String,
    },
    /// The harnesses init sets up.
    #[code("cli-init-harnesses")]
    #[text("harnesses: {names}")]
    Harnesses {
        /// The harness names, comma separated.
        names: String,
    },
    /// The last line of a successful run.
    #[code("cli-init-next")]
    #[text("next: slopvac prime")]
    Next,
    /// `--path` names a directory.
    #[code("cli-init-directory-path")]
    #[text("--path {path} is a directory.")]
    DirectoryPath {
        /// The path as shown to the user.
        #[display_path]
        path: String,
    },
    /// `--skip-agents` was given with an option that sets up agents.
    #[code("cli-init-skip-agents-conflict")]
    #[text("--skip-agents writes no steering; drop --harness and --no-skills.")]
    SkipAgentsConflict,
    /// The config file is a file that a harness writes.
    #[code("cli-init-config-is-harness-file")]
    #[text("--path {path} is a file that harness {harness} writes.")]
    ConfigIsHarnessFile {
        /// The config path, as shown to the user.
        #[display_path]
        path: String,
        /// The harness that writes it.
        harness: String,
    },
    /// A file that init writes is a directory that a harness writes into.
    #[code("cli-init-layout-conflict")]
    #[text("{path} cannot be a file: harness {harness} writes {target} under it.")]
    LayoutConflict {
        /// The file, as shown to the user.
        #[display_path]
        path: String,
        /// The harness that writes under it.
        harness: String,
        /// The file that harness writes, as shown to the user.
        #[display_path]
        target: String,
    },
    /// Two harness files of different roles are one file.
    #[code("cli-init-role-conflict")]
    #[text(
        "{path} and {other} are one file: harness {harness} writes it as its {role} and harness {other_harness} as its {other_role}."
    )]
    RoleConflict {
        /// The first file, as shown to the user.
        #[display_path]
        path: String,
        /// The harness that writes the first file.
        harness: String,
        /// What the first file is for.
        role: String,
        /// The second file, as shown to the user.
        #[display_path]
        other: String,
        /// The harness that writes the second file.
        other_harness: String,
        /// What the second file is for.
        other_role: String,
    },
    /// A symlink on the way to a harness file names no file.
    #[code("cli-init-dangling-link")]
    #[text(
        "{link} is a symlink to a missing file, on the way to {path}; fix or remove it, then run init again."
    )]
    DanglingLink {
        /// The symlink, as shown to the user.
        #[display_path]
        link: String,
        /// The harness file, as shown to the user.
        #[display_path]
        path: String,
    },
    /// The role of the config in a refusal.
    #[code("cli-init-role-config")]
    #[text("config")]
    RoleConfig,
    /// The role of a steering file in a refusal.
    #[code("cli-init-role-steering")]
    #[text("steering file")]
    RoleSteering,
    /// The role of a skill in a refusal.
    #[code("cli-init-role-skill")]
    #[text("skill")]
    RoleSkill,
    /// The role of a reviewer agent file in a refusal.
    #[code("cli-init-role-agent")]
    #[text("agent file")]
    RoleAgent,
    /// The config file could not be written.
    #[code("cli-init-write-failed")]
    #[text("{path}: cannot write: {kind}")]
    WriteFailed {
        /// The path as shown to the user.
        #[display_path]
        path: String,
        /// The kind of the I/O error.
        kind: String,
    },
    /// A line could not be written to the output stream.
    #[code("cli-init-output-failed")]
    #[text("cannot write output: {kind}")]
    OutputFailed {
        /// The kind of the I/O error.
        kind: String,
    },
}
