//! The text of `slopvac plugins new`, `validate` and `test`: the lines they print and the
//! messages of their refusals.

use slopvac_messages::Catalog;

/// What the authoring commands print and why they stop.
#[derive(Debug, Catalog)]
pub(super) enum AuthorText {
    /// The plugin directory does not exist, is not a directory, or cannot be read.
    #[code("plugin-dir-unreadable")]
    #[message("{path}: cannot read the plugin directory ({kind}).")]
    DirUnreadable {
        /// The directory as shown to the user.
        #[display_path]
        path: String,
        /// What went wrong, such as `not found`.
        kind: String,
    },
    /// A file of the plugin breaks its schema or a rule of the plugins contract.
    #[code("plugin-invalid")]
    #[message("{path}: {reason}")]
    Invalid {
        /// The plugin directory as shown to the user.
        #[display_path]
        path: String,
        /// The first problem the loader found.
        reason: String,
    },
    /// `plugins new` would write into a directory that already holds files.
    #[code("plugin-dir-exists")]
    #[message("{path} already exists and is not empty; choose another directory with --dir.")]
    DirExists {
        /// The directory as shown to the user.
        #[display_path]
        path: String,
    },
    /// `plugins new --kind` names a kind that `new` cannot create yet.
    #[code("plugin-kind-unsupported")]
    #[message(
        "plugins new creates data plugins only; write the manifest of a {kind} plugin by hand."
    )]
    KindUnsupported {
        /// The kind that was asked for.
        kind: String,
    },
    /// The name given to `plugins new` is not a plugin id.
    #[code("plugin-id-invalid")]
    #[message(
        "{id} is not a plugin id: use lowercase letters, digits and dashes, starting with a letter, and not core."
    )]
    IdInvalid {
        /// The name as given.
        id: String,
    },
    /// A file of the new plugin could not be written.
    #[code("plugin-write-failed")]
    #[message("cannot write {path} ({kind}).")]
    WriteFailed {
        /// The file as shown to the user.
        #[display_path]
        path: String,
        /// What went wrong, such as `permission denied`.
        kind: String,
    },
    /// The case runner could not run the plugin's rules.
    #[code("plugin-test-not-run")]
    #[message("{path}: the test cases could not run: {reason}")]
    TestNotRun {
        /// The plugin directory as shown to the user.
        #[display_path]
        path: String,
        /// Why the runner stopped.
        reason: String,
    },
    /// `plugins test` found no rule in the plugin, so no rule ran. The run is complete.
    #[code("plugin-test-no-rules")]
    #[notice("plugin `{id}` has no rules, so no rule ran and no test case was checked")]
    TestNoRules {
        /// The plugin id, escaped for one line.
        id: String,
    },
    /// A report line could not be written to the output.
    #[code("cli-plugins-author-output-failed")]
    #[text("cannot write output: {kind}")]
    OutputFailed {
        /// What went wrong, such as `broken pipe`.
        kind: String,
    },
    /// Two configs of a plugin have the same file stem, so `<plugin>:<name>` reaches only the
    /// first of them.
    #[code("cli-plugins-config-name-taken")]
    #[text("{first} and {second} are both the config {name}; give each config its own file name.")]
    ConfigNameTaken {
        /// The first config with the name.
        first: String,
        /// The next config with the same name.
        second: String,
        /// The name a project extends: `<plugin>:<stem>`.
        name: String,
    },
    /// `plugins new` wrote a file.
    #[code("cli-plugins-new-wrote")]
    #[text("wrote {path}")]
    Wrote {
        /// The file as shown to the user.
        #[display_path]
        path: String,
    },
    /// The last line of `plugins new`.
    #[code("cli-plugins-new-next")]
    #[text("next: slopvac plugins test {path}")]
    NewNext {
        /// The plugin directory as shown to the user.
        #[display_path]
        path: String,
    },
    /// `plugins validate` found no problem.
    #[code("cli-plugins-valid")]
    #[text("{id} {version} ({kind}) is valid; rules: {rules}.")]
    Valid {
        /// The plugin id.
        id: String,
        /// The plugin version.
        version: String,
        /// `data` or `code`.
        kind: String,
        /// The number of rules the plugin supplies.
        #[count]
        rules: usize,
    },
    /// The start of a line that reports a problem.
    #[code("cli-plugins-author-problem")]
    #[text("error[{code}]: {message}")]
    Problem {
        /// The stable code of the problem.
        code: String,
        /// The message of the problem.
        message: String,
    },
}
