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
    /// The `--to` of `plugins build` or `plugins publish` is not a repository the artifact can
    /// be published to.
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
    /// The manifest selects a file that `plugins build` leaves out of the artifact.
    #[code("plugin-input-excluded")]
    #[message(
        "{path} is selected by the plugin manifest, but the artifact leaves out target/ and names that start with a dot; move the file."
    )]
    InputExcluded {
        /// The selected path, relative to the plugin directory.
        path: String,
    },
    /// The check of a manifest glob under `target/` and dot directories ran past its limits.
    #[code("plugin-input-scan-limit")]
    #[message(
        "the check that {glob} selects no file under target/ or a name that starts with a dot stopped at its limit of {budget} entries or {depth} levels; narrow the glob."
    )]
    InputScanLimit {
        /// The glob as the manifest writes it.
        glob: String,
        /// The most entries the check visits under excluded entries.
        budget: usize,
        /// The most levels the check descends.
        depth: usize,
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
    /// The plugin has no layout that `plugins publish` can read.
    #[code("cli-plugins-layout-missing")]
    #[text("there is no build output in {path}; run slopvac plugins build first")]
    LayoutMissing {
        /// The layout directory as shown to the user.
        #[display_path]
        path: String,
    },
    /// The layout is not what `plugins build` writes.
    #[code("cli-plugins-layout-damaged")]
    #[text("the build output in {path} is damaged or incomplete; run slopvac plugins build again")]
    LayoutDamaged {
        /// The layout directory as shown to the user.
        #[display_path]
        path: String,
    },
    /// The `--signature` file of `plugins publish` cannot be read or is not a signature.
    #[code("cli-plugins-signature-unreadable")]
    #[text("cannot read {path} as a minisign signature ({kind})")]
    SignatureUnreadable {
        /// The signature file as shown to the user.
        #[display_path]
        path: String,
        /// What went wrong, such as `not found`.
        kind: String,
    },
    /// The tag of the version names another artifact, before the push or after it.
    #[code("plugin-version-exists")]
    #[message("{detail}; a published version never changes, so raise the version and build again.")]
    VersionExists {
        /// [`AuthorText::VersionTagged`] or [`AuthorText::VersionRaced`], rendered.
        detail: String,
    },
    /// The tag named another artifact before `plugins publish` pushed.
    #[code("cli-plugins-version-tagged")]
    #[text("{destination}:{version} already names another artifact, {existing}")]
    VersionTagged {
        /// The repository, as `oci://<host>/<repository>`.
        destination: String,
        /// The version tag.
        version: String,
        /// The digest that the tag names.
        existing: String,
    },
    /// The read of the tag after the push names another artifact than the one this publish
    /// wrote. It reports what the read saw, not who wrote the tag: OCI has no create-only tag.
    #[code("cli-plugins-version-raced")]
    #[text(
        "after the push, {destination}:{version} names {existing}, not the artifact that this publish wrote; the tag changed while this publish ran"
    )]
    VersionRaced {
        /// The repository, as `oci://<host>/<repository>`.
        destination: String,
        /// The version tag.
        version: String,
        /// The digest that the tag names now.
        existing: String,
    },
    /// The registry refused the credentials with 401 or 403 (threat model TM-42).
    #[code("registry-write-denied")]
    #[message(
        "the registry refused to store the artifact in {destination}; publishing needs credentials with write access to it, such as a GitHub token with the write:packages scope."
    )]
    WriteDenied {
        /// The repository, as `oci://<host>/<repository>`.
        destination: String,
    },
    /// Any other registry failure of `plugins publish`.
    #[code("plugin-publish-failed")]
    #[message("publishing to {destination} failed: {reason}")]
    PublishFailed {
        /// The repository, as `oci://<host>/<repository>`.
        destination: String,
        /// The registry failure, with any URL redacted.
        reason: String,
    },
    /// `plugins publish` is about to push.
    #[code("cli-plugins-publishing")]
    #[text("publishing {id} {version} to {destination}")]
    Publishing {
        /// The plugin id.
        id: String,
        /// The plugin version.
        version: String,
        /// The repository, as `oci://<host>/<repository>`.
        destination: String,
    },
    /// `plugins publish` pushed the artifact and the tag.
    #[code("cli-plugins-published")]
    #[text("published {destination}:{version} as {digest}")]
    Published {
        /// The repository, as `oci://<host>/<repository>`.
        destination: String,
        /// The version tag.
        version: String,
        /// The digest of the signed manifest.
        digest: String,
    },
    /// The tag already names this artifact.
    #[code("cli-plugins-publish-unchanged")]
    #[text("{destination}:{version} already names {digest}; nothing to push")]
    PublishUnchanged {
        /// The repository, as `oci://<host>/<repository>`.
        destination: String,
        /// The version tag.
        version: String,
        /// The digest of the signed manifest.
        digest: String,
    },
    /// `plugins publish` refused a signature by a key that the trust store does not pin. The
    /// pin command names the namespace of `--to`, never a value of the unverified statement.
    #[code("cli-plugins-publish-pin-key")]
    #[text(
        "{refusal}; pin the publisher's key for {namespace} with `slopvac plugins pin {namespace} <fingerprint> --key <file>`"
    )]
    PinKey {
        /// The redacted refusal.
        refusal: String,
        /// The namespace of `--to`.
        namespace: String,
    },
    /// As [`AuthorText::PinKey`], for a `--to` on a registry other than the default host.
    #[code("cli-plugins-publish-pin-key-registry")]
    #[text(
        "{refusal}; pin the publisher's key for {namespace} with `slopvac plugins pin {namespace} <fingerprint> --key <file> --registry {registry}`"
    )]
    PinKeyOn {
        /// The redacted refusal.
        refusal: String,
        /// The namespace of `--to`.
        namespace: String,
        /// The registry host of `--to`.
        registry: String,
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
