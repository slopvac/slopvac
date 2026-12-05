//! The text of `slopvac plugins new`, `validate`, `test` and `build`: the lines they print and the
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
    /// `plugins build` needs the release time to put in the statement.
    #[code("plugin-build-epoch-required")]
    #[message(
        "plugins build needs {var}, the release time in whole seconds since 1970-01-01 UTC, for the statement's notBefore; for example, set {var} to the output of git log -1 --format=%ct."
    )]
    EpochRequired {
        /// The name of the variable.
        var: String,
    },
    /// The `--to` of `plugins build` is not a repository the artifact can be published to.
    #[code("plugin-destination-invalid")]
    #[message(
        "--to must name a repository as oci://<host>/<namespace>/<name>, with no tag or digest, and a namespace other than core that has only lowercase letters, digits and dashes and starts with a letter."
    )]
    DestinationInvalid,
    /// The `--key-id` of `plugins build` is not a minisign key id.
    #[code("plugin-key-id-invalid")]
    #[message("--key-id must be a minisign key id: 16 hex digits.")]
    KeyIdInvalid,
    /// A plugin directory holds an entry that an artifact cannot carry.
    #[code("plugin-entry-refused")]
    #[message(
        "{path} is a link, has a second hard link, is not a regular file, or its name is not UTF-8; plugins build packs only regular files with one link."
    )]
    EntryRefused {
        /// The entry as shown to the user.
        #[display_path]
        path: String,
    },
    /// The pack layer breaks a rule that sync applies when it extracts an artifact.
    #[code("plugin-layer-refused")]
    #[message("plugins sync would refuse this artifact: {reason}")]
    LayerRefused {
        /// The extraction rule that the layer breaks.
        reason: String,
    },
    /// The output path of `plugins build` holds something that an earlier build did not write.
    #[code("plugin-output-occupied")]
    #[message(
        "{path} is not part of a layout that plugins build wrote, so the build does not replace it; move it out of target/."
    )]
    OutputOccupied {
        /// The entry as shown to the user.
        #[display_path]
        path: String,
    },
    /// A code plugin lacks a file that its artifact needs.
    #[code("plugin-input-missing")]
    #[message(
        "the artifact needs {path}, the command of the plugin or a file of its Python lock, and the plugin directory does not hold it."
    )]
    InputMissing {
        /// The path, relative to the plugin directory.
        path: String,
    },
    /// The plugin version cannot be the tag of the artifact.
    #[code("plugin-version-untaggable")]
    #[message(
        "version {version} cannot be the tag of the artifact, because an OCI tag has at most 128 characters; shorten the prerelease."
    )]
    VersionUntaggable {
        /// The version from the manifest.
        version: String,
    },
    /// The manifest declares a file that `plugins build` leaves out of the artifact.
    #[code("plugin-input-excluded")]
    #[message(
        "{path} is declared in the plugin manifest, but plugins build leaves out target/ and names that start with a dot; move the file."
    )]
    InputExcluded {
        /// The declared path, relative to the plugin directory.
        path: String,
    },
    /// `plugins build` wrote the layout.
    #[code("cli-plugins-built")]
    #[text("built {id} {version} for {destination} in {path}")]
    Built {
        /// The plugin id.
        id: String,
        /// The plugin version.
        version: String,
        /// The repository the artifact is for.
        destination: String,
        /// The layout directory as shown to the user.
        #[display_path]
        path: String,
    },
    /// The last line of `plugins build`.
    #[code("cli-plugins-build-next")]
    #[text("next: sign {statement} with minisign -S, then run slopvac plugins publish")]
    BuildNext {
        /// The statement file as shown to the user.
        #[display_path]
        statement: String,
    },
    /// `plugins build` wrote the new layout and could not remove the earlier one, which it
    /// moved aside.
    #[code("cli-plugins-build-earlier-kept")]
    #[text(
        "warning: the new layout is in place, but the earlier one stays in {path} because the build could not remove it; check what it holds, then delete it."
    )]
    EarlierLayoutKept {
        /// The directory that holds the earlier layout, as shown to the user.
        #[display_path]
        path: String,
    },
}
