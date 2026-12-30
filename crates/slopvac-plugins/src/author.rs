//! The artifact of a plugin as `plugins build` writes it: a plugin layer that the same files
//! always turn into the same bytes, the manifest without its signature layers, and the
//! statement that the publisher signs (threat model, section 5.1).
//!
//! The build writes them as an OCI image layout, so a publish step reads them back without
//! the plugin's source files.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::path::Path;

use cap_fs_ext::{DirExt as _, FollowSymlinks, OpenOptionsFollowExt as _};
use cap_std::fs::{Dir, OpenOptions};
use flate2::{Compression, GzBuilder};
use serde::Serialize;

use crate::extract::{ExtractError, Limits};
use crate::messages::author as messages;
use crate::oci::{
    Descriptor, Digest, Index, MAX_BLOB_BYTES, MAX_MANIFEST_BYTES, MEDIA_EMPTY, MEDIA_INDEX,
    MEDIA_MANIFEST, Manifest,
};
use crate::pyenv::{LOCK_FILE, PyEnvError, PyLock};
use crate::sign::{ANNOTATION_ID, ANNOTATION_VERSION, Statement};
use crate::sync::MEDIA_PLUGIN_LAYER;

/// The directory of the plugin that holds build output.
pub const TARGET_DIR: &str = "target";
/// The name of the layout in [`TARGET_DIR`].
pub const LAYOUT_NAME: &str = "plugin";
/// Where the build writes the layout, relative to the plugin directory.
pub const LAYOUT_DIR: &str = "target/plugin";
/// The file of the layout that holds the canonical statement to sign.
pub const STATEMENT_FILE: &str = "statement.json";
/// The annotation of the layout's index entry that names the repository to publish to.
pub const ANNOTATION_DESTINATION: &str = "dev.slopvac.destination";
/// The annotation of the layout's index entry that names its tag, from the OCI image spec.
pub const ANNOTATION_REF_NAME: &str = "org.opencontainers.image.ref.name";
/// The config blob of a plugin artifact: the OCI empty descriptor's content.
const EMPTY_CONFIG: &[u8] = b"{}";
/// The `operating_system` byte of the gzip header that RFC 1952 calls unknown.
const GZIP_OS_UNKNOWN: u8 = 255;
/// The marker file of an OCI image layout.
const MARKER_FILE: &str = "oci-layout";
/// The index of an OCI image layout.
const INDEX_FILE: &str = "index.json";
/// The directory of the blobs, and its one subdirectory, for sha256 digests.
const BLOBS_DIR: &str = "blobs";
const SHA256_DIR: &str = "sha256";
/// The files at the top of a layout that the build writes.
const LAYOUT_FILES: [&str; 3] = [MARKER_FILE, INDEX_FILE, STATEMENT_FILE];
/// The name prefixes, in [`TARGET_DIR`], of a layout being written and of an earlier one being
/// removed.
const STAGING_PREFIX: &str = ".plugin-new-";
const ASIDE_PREFIX: &str = ".plugin-old-";

/// Why the library cannot plugin, check or write the artifact of a plugin.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AuthorError {
    /// A file system or archive operation failed.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// Sync would refuse to extract the layer.
    #[error(transparent)]
    Layer(#[from] ExtractError),
    /// The output path holds something that is not the layout of an earlier build, so the
    /// build would delete it. `entry` is relative to the plugin directory.
    #[error("{}", messages::occupied(.entry))]
    Occupied {
        /// The entry, such as `target/plugin/notes.txt`.
        entry: String,
    },
    /// A file that the artifact needs is not among the plugin's files.
    #[error("{}", messages::input_missing(.path))]
    InputMissing {
        /// The path, relative to the plugin directory.
        path: String,
    },
    /// The Python lock of the plugin is invalid, or a wheel differs from it.
    #[error(transparent)]
    Lock(PyEnvError),
    /// The version cannot be the tag of the artifact.
    #[error("{}", messages::untaggable(.version))]
    Untaggable {
        /// The plugin version.
        version: String,
    },
}

/// The result of an artifact operation, with [`AuthorError`] by default.
pub type Result<T, E = AuthorError> = std::result::Result<T, E>;

/// Whether `version` can be the tag of the artifact: an OCI tag of at most 128 characters,
/// checked as [`crate::oci::Reference::parse`] checks a tag. A semantic version can have a longer
/// prerelease.
#[must_use]
pub fn is_tag(version: &str) -> bool {
    crate::oci::valid_tag(version)
}

/// Check the inputs of a Python plugin among `files`, the plugin's files by relative path, as
/// sync reads them to build its environment: the `pylock.toml` at the root, parsed as sync
/// parses it, and each wheel that it locks. The wheels get the checks that sync runs before it
/// installs them, [`PyLock::verify_wheel_bytes`]: the sha256 against the lock, the archive and
/// its entry names, and the bounds of the environment.
///
/// # Errors
/// [`AuthorError::InputMissing`] for the lock or a wheel that `files` lacks, and
/// [`AuthorError::Lock`] for a lock that does not parse or a wheel that sync refuses.
pub fn check_python_inputs(files: &BTreeMap<String, Vec<u8>>) -> Result<()> {
    let missing = |path: &str| AuthorError::InputMissing {
        path: path.to_owned(),
    };
    let lock = files.get(LOCK_FILE).ok_or_else(|| missing(LOCK_FILE))?;
    let lock = PyLock::from_bytes(lock.clone()).map_err(AuthorError::Lock)?;
    if let Some(wheel) = lock
        .packages
        .iter()
        .flat_map(|package| &package.wheels)
        .find(|wheel| !files.contains_key(&wheel.path))
    {
        return Err(missing(&wheel.path));
    }
    lock.verify_wheel_bytes(files).map_err(AuthorError::Lock)
}

/// The plugin layer for `files`, keyed by their relative paths with `/` separators.
///
/// The archive holds one regular-file entry per file, in path order, with mode 0644, owner
/// and group 0, no user or group name and a modification time of 0. The gzip header has a
/// modification time of 0 and no file name. So the same files give the same bytes, whatever
/// their times, owners and modes on disk. Sync sets the executable bits from the plugin's
/// manifest, not from the archive.
///
/// # Errors
/// [`AuthorError::Io`] from the archive writer, such as for a path the tar format cannot hold.
pub fn plugin_layer(files: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>> {
    let mut tar = tar::Builder::new(Vec::new());
    for (path, data) in files {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Regular);
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_uid(0);
        header.set_gid(0);
        header.set_mtime(0);
        tar.append_data(&mut header, path, data.as_slice())?;
    }
    let archive = tar.into_inner()?;
    let mut gz = GzBuilder::new()
        .mtime(0)
        .operating_system(GZIP_OS_UNKNOWN)
        .write(Vec::new(), Compression::default());
    gz.write_all(&archive)?;
    Ok(gz.finish()?)
}

/// Check `layer` as sync checks a fetched plugin layer before it installs it: the extractor's
/// own pass over the archive, with the limits that sync uses, and nothing written. It refuses
/// what sync would refuse, such as an entry name with a colon, two names that collide, too
/// many entries, or a layer over the compressed size, expanded size or ratio limit.
///
/// # Errors
/// [`AuthorError::Layer`] with the [`ExtractError`] that extraction of the layer would give.
pub fn check_layer(layer: &[u8]) -> Result<()> {
    crate::extract::scan_targz(layer, Limits::default())?.finish()?;
    Ok(())
}

/// The signed fields of a statement that the plugin and the build options give.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct Subject<'a> {
    /// The plugin id from its manifest.
    pub id: &'a str,
    /// The plugin version from its manifest.
    pub version: &'a str,
    /// The owner segment of the repository the artifact is for.
    pub namespace: &'a str,
    /// The `artifactType` of the plugin's kind.
    pub artifact_type: &'a str,
    /// The id of the minisign key that signs the statement: 16 uppercase hex digits.
    pub key_id: &'a str,
    /// `YYYY-MM-DDTHH:MM:SSZ`.
    pub not_before: &'a str,
    /// The `package_description` of the manifest, which a third-party package page shows.
    pub description: Option<&'a str>,
    /// The `package_source` of the manifest, the repository that a third-party package page links.
    pub source: Option<&'a str>,
}

impl<'a> Subject<'a> {
    /// The subject with the publisher's own `package_description` and `package_source`. A first-party
    /// destination ignores them.
    #[must_use]
    pub const fn with_listing(
        mut self,
        description: Option<&'a str>,
        source: Option<&'a str>,
    ) -> Self {
        self.description = description;
        self.source = source;
        self
    }

    /// The subject with these fields.
    #[must_use]
    pub const fn new(
        id: &'a str,
        version: &'a str,
        namespace: &'a str,
        artifact_type: &'a str,
        key_id: &'a str,
        not_before: &'a str,
    ) -> Self {
        Self {
            id,
            version,
            namespace,
            artifact_type,
            key_id,
            not_before,
            description: None,
            source: None,
        }
    }
}

/// A plugin artifact before it is signed: the manifest without the two signature layers,
/// the blobs it names and the canonical statement for it. [`unsigned`] makes one.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Unsigned {
    /// The manifest, with the config and the plugin layer.
    pub manifest: Manifest,
    /// The config blob and the plugin layer, by digest.
    pub blobs: BTreeMap<Digest, Vec<u8>>,
    /// The canonical statement, the bytes that the publisher signs.
    pub statement: Vec<u8>,
}

/// The standard annotation a registry page shows as the package description.
const ANNOTATION_DESCRIPTION: &str = "org.opencontainers.image.description";
/// The standard annotation that links a registry package page to its repository.
const ANNOTATION_SOURCE: &str = "org.opencontainers.image.source";
/// The repository that a first-party plugin package page links.
const SOURCE_URL: &str = "https://github.com/slopvac/slopvac";
/// The registry host of first-party plugins.
const FIRST_PARTY_REGISTRY: &str = "ghcr.io";
/// The namespace of first-party plugins.
const FIRST_PARTY_NAMESPACE: &str = "slopvac";

/// The unsigned artifact of `subject` with the plugin layer `layer`, for a repository on the
/// registry host `registry`. Only a first-party destination, a repository under
/// `ghcr.io/slopvac/`, gets the fixed description and source values: they link this project
/// and name `plugins add`, which would be wrong on another publisher's package page. Another
/// destination gets the annotations only from the `package_description` and `package_source`
/// that the publisher's manifest gives.
#[must_use]
pub fn unsigned(subject: &Subject<'_>, registry: &str, layer: Vec<u8>) -> Unsigned {
    let config = Descriptor::for_bytes(MEDIA_EMPTY, EMPTY_CONFIG);
    let layer_descriptor = Descriptor::for_bytes(MEDIA_PLUGIN_LAYER, &layer);
    let mut annotations = BTreeMap::from([
        (ANNOTATION_ID.to_owned(), subject.id.to_owned()),
        (ANNOTATION_VERSION.to_owned(), subject.version.to_owned()),
    ]);
    if registry == FIRST_PARTY_REGISTRY && subject.namespace == FIRST_PARTY_NAMESPACE {
        annotations.insert(
            ANNOTATION_DESCRIPTION.to_owned(),
            messages::package_description(subject.id),
        );
        annotations.insert(ANNOTATION_SOURCE.to_owned(), SOURCE_URL.to_owned());
    } else {
        // A third party names its own page: only what its manifest gives, never a default.
        for (key, value) in [
            (ANNOTATION_DESCRIPTION, subject.description),
            (ANNOTATION_SOURCE, subject.source),
        ] {
            if let Some(value) = value {
                annotations.insert(key.to_owned(), value.to_owned());
            }
        }
    }
    let manifest = Manifest {
        schema_version: 2,
        media_type: Some(MEDIA_MANIFEST.to_owned()),
        artifact_type: Some(subject.artifact_type.to_owned()),
        config: config.clone(),
        layers: vec![layer_descriptor.clone()],
        subject: None,
        annotations,
    };
    let statement = Statement::for_manifest(
        subject.namespace,
        subject.id,
        subject.version,
        subject.key_id,
        subject.not_before,
        &manifest,
    )
    .canonical_bytes();
    let blobs = BTreeMap::from([
        (config.digest, EMPTY_CONFIG.to_vec()),
        (layer_descriptor.digest, layer),
    ]);
    Unsigned {
        manifest,
        blobs,
        statement,
    }
}

/// The `oci-layout` file of an OCI image layout.
#[derive(Serialize)]
struct LayoutMarker {
    #[serde(rename = "imageLayoutVersion")]
    image_layout_version: &'static str,
}

fn json<T: Serialize>(value: &T) -> io::Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(io::Error::other)
}

/// An [`AuthorError::Occupied`] for `entry`, a path below [`TARGET_DIR`] or [`TARGET_DIR`]
/// itself.
fn occupied(entry: &str) -> AuthorError {
    AuthorError::Occupied {
        entry: entry.to_owned(),
    }
}

/// The error for an entry `name` of the directory `shown` that the build creates, which is
/// [`AuthorError::Occupied`] when the entry is already there.
fn created(name: &str, shown: &str) -> impl FnOnce(io::Error) -> AuthorError {
    move |e| {
        if e.kind() == io::ErrorKind::AlreadyExists {
            occupied(&format!("{shown}/{name}"))
        } else {
            e.into()
        }
    }
}

/// Create the directory `name` in `dir`, the directory `shown`. It must not exist.
fn create_dir_new(dir: &Dir, name: &str, shown: &str) -> Result<()> {
    dir.create_dir(name).map_err(created(name, shown))
}

/// Write `bytes` to a new file `name` in `dir`, the directory `shown`, and run `written` once the
/// file exists. The file is created exclusively and a link there is not followed, so the write
/// never reaches a file that another process put in its place, such as a hard link to a file
/// outside the plugin.
fn write_new(
    dir: &Dir,
    name: &str,
    shown: &str,
    bytes: &[u8],
    written: impl FnOnce(),
) -> Result<()> {
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create_new(true)
        .follow(FollowSymlinks::No);
    let mut file = dir
        .open_with(name, &options)
        .map_err(created(name, shown))?;
    written();
    #[cfg(test)]
    if tests::partial_write_due() {
        file.write_all(&bytes[..bytes.len() / 2])?;
        return Err(io::Error::other("injected short write").into());
    }
    Ok(file.write_all(bytes)?)
}

/// The directory `name` in `parent`, opened without following a link, or `None` when there is
/// no entry `name`. Anything there that is not a directory is [`AuthorError::Occupied`] for
/// `shown`.
fn open_existing_dir(parent: &Dir, name: &str, shown: &str) -> Result<Option<Dir>> {
    match parent.symlink_metadata(name) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
        Ok(meta) if !meta.is_dir() => Err(occupied(shown)),
        Ok(_) => Ok(Some(parent.open_dir_nofollow(name)?)),
    }
}

/// Check that `layout`, the directory at `shown`, holds only what an earlier build wrote, and
/// return those entries for removal. They are the files of [`LAYOUT_FILES`], `blobs/sha256/`,
/// and in it the blobs that the layout's `index.json` names and that the manifests it names refer
/// to. Each blob is read without following a link, as a regular file with one link, and must
/// match its digest. Each part may be missing.
///
/// # Errors
/// [`AuthorError::Occupied`] naming the first entry that the check cannot prove the build wrote:
/// an entry with another name or type, an `index.json` that does not parse as an index, a blob
/// that the index does not reach, or a blob whose bytes differ from its digest.
/// [`AuthorError::Io`] when the file system fails.
fn check_layout(layout: &Dir, shown: &str) -> Result<Written> {
    let mut owned = Written::default();
    for entry in layout.entries()? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let kind = entry.file_type()?;
        match LAYOUT_FILES.iter().find(|file| **file == name) {
            Some(file) if kind.is_file() => owned.files.push(file),
            None if name == BLOBS_DIR && kind.is_dir() => owned.blobs_dir = true,
            _ => return Err(occupied(&format!("{shown}/{name}"))),
        }
    }
    if !owned.blobs_dir {
        return Ok(owned);
    }
    let blobs_shown = format!("{shown}/{BLOBS_DIR}");
    let blobs = layout.open_dir_nofollow(BLOBS_DIR)?;
    for entry in blobs.entries()? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name != SHA256_DIR || !entry.file_type()?.is_dir() {
            return Err(occupied(&format!("{blobs_shown}/{name}")));
        }
        owned.digests_dir = true;
    }
    if !owned.digests_dir {
        return Ok(owned);
    }
    let mut digests = Blobs {
        dir: blobs.open_dir_nofollow(SHA256_DIR)?,
        shown: format!("{blobs_shown}/{SHA256_DIR}"),
        present: BTreeSet::new(),
    };
    for entry in digests.dir.entries()? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !entry.file_type()?.is_file() {
            return Err(occupied(&format!("{}/{name}", digests.shown)));
        }
        digests.present.insert(name);
    }
    let manifests = if owned.files.contains(&INDEX_FILE) {
        let index_shown = format!("{shown}/{INDEX_FILE}");
        let bytes = read_owned(layout, INDEX_FILE, MAX_MANIFEST_BYTES as u64, &index_shown)?;
        serde_json::from_slice::<Index>(&bytes)
            .map_err(|_| occupied(&index_shown))?
            .manifests
    } else {
        Vec::new()
    };
    for descriptor in &manifests {
        let cap = MAX_MANIFEST_BYTES as u64;
        let Some(bytes) = digests.claim(descriptor, cap, &mut owned)? else {
            continue;
        };
        // A manifest that does not parse names no blob, so only its own file is owned.
        if let Ok(manifest) = serde_json::from_slice::<Manifest>(&bytes) {
            for blob in std::iter::once(&manifest.config).chain(&manifest.layers) {
                digests.claim(blob, MAX_BLOB_BYTES, &mut owned)?;
            }
        }
    }
    if let Some(name) = digests.present.iter().find(|n| !owned.blobs.contains(*n)) {
        return Err(occupied(&format!("{}/{name}", digests.shown)));
    }
    Ok(owned)
}

/// The `blobs/sha256/` directory of an earlier layout, as [`check_layout`] reads it.
struct Blobs {
    /// The handle on the directory.
    dir: Dir,
    /// The directory, relative to the plugin directory.
    shown: String,
    /// The names of the regular files that it lists.
    present: BTreeSet<String>,
}

impl Blobs {
    /// The bytes of the blob that `descriptor` names, of at most `cap` bytes, once they match its
    /// digest and `owned` records the blob. `None` when the directory lists no such blob.
    ///
    /// # Errors
    /// [`AuthorError::Occupied`] for a blob that is not a regular file with one link, that is
    /// larger than its descriptor or `cap`, or whose bytes have another digest.
    fn claim(
        &self,
        descriptor: &Descriptor,
        cap: u64,
        owned: &mut Written,
    ) -> Result<Option<Vec<u8>>> {
        let name = descriptor.digest.hex();
        if !self.present.contains(name) {
            return Ok(None);
        }
        let shown = format!("{}/{name}", self.shown);
        let bytes = read_owned(&self.dir, name, descriptor.size.min(cap), &shown)?;
        if Digest::of(&bytes) != descriptor.digest {
            return Err(occupied(&shown));
        }
        owned.blobs.insert(name.to_owned());
        Ok(Some(bytes))
    }
}

/// The bytes of the file `name` in `dir`, the entry `shown`, read without following a link.
///
/// # Errors
/// [`AuthorError::Occupied`] for a file that is gone, is not a regular file with one link, or
/// holds more than `cap` bytes, and [`AuthorError::Io`] when the read fails.
fn read_owned(dir: &Dir, name: &str, cap: u64, shown: &str) -> Result<Vec<u8>> {
    slopvac_fs::read_capped_regular_in(dir, Path::new(name), cap).map_err(|e| {
        match e.input_kind() {
            Some(slopvac_fs::InputKind::Io) | None => AuthorError::Io(io::Error::other(e)),
            Some(_) => occupied(shown),
        }
    })
}

/// The entries of a layout that a build wrote: recorded as it creates them, or as
/// [`check_layout`] proves them in an earlier layout. A removal deletes these and nothing else,
/// so an entry that another process adds stays.
#[derive(Debug, Default)]
struct Written {
    /// The files of [`LAYOUT_FILES`] at the top of the layout.
    files: Vec<&'static str>,
    /// Whether the layout has `blobs/`.
    blobs_dir: bool,
    /// Whether `blobs/` has `sha256/`.
    digests_dir: bool,
    /// The blobs, by their names in `blobs/sha256/`.
    blobs: BTreeSet<String>,
}

/// Whether the entry `name` of `digests` still reads as the blob that the build wrote: a regular
/// file with one link whose bytes have the digest that `name` spells. A blob that is gone, is
/// not a regular file, has more than one hard link or is otherwise unreadable does not, so its
/// removal is skipped. This is a best-effort content recheck, not an atomic one: a replacement
/// that is a regular file with one link and the same bytes is removed, and a different
/// replacement that arrives after this read can still be removed.
fn still_the_blob(digests: &Dir, name: &str) -> bool {
    slopvac_fs::read_capped_regular_in(digests, Path::new(name), MAX_BLOB_BYTES)
        .is_ok_and(|bytes| Digest::of(&bytes).hex() == name)
}

/// Remove what `written` records of the layout `name` in `target`, through handles and without
/// following a link: the files, then the directories. A blob is removed only while its bytes
/// still have the digest in its name when `recheck` is set, as for an earlier layout that other
/// processes may have touched. A staging directory is this build's own, and a blob that a short
/// write left never matched its digest, so `recheck` is unset there and every recorded file is
/// removed. An entry that is already gone is passed over. A directory that holds another entry
/// stays, and the removal fails with [`io::ErrorKind::DirectoryNotEmpty`].
fn remove_written(target: &Dir, name: &str, written: &Written, recheck: bool) -> io::Result<()> {
    let ignore_missing = |r: io::Result<()>| match r {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => r,
    };
    let layout = target.open_dir_nofollow(name)?;
    for file in &written.files {
        ignore_missing(layout.remove_file(file))?;
    }
    if written.blobs_dir {
        let blobs = layout.open_dir_nofollow(BLOBS_DIR)?;
        if written.digests_dir {
            let digests = blobs.open_dir_nofollow(SHA256_DIR)?;
            for blob in &written.blobs {
                if !recheck || still_the_blob(&digests, blob) {
                    ignore_missing(digests.remove_file(blob))?;
                }
            }
            ignore_missing(blobs.remove_dir(SHA256_DIR))?;
        }
        ignore_missing(layout.remove_dir(BLOBS_DIR))?;
    }
    target.remove_dir(name)
}

/// What [`Unsigned::write_layout`] leaves beside the new layout.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
#[must_use]
pub struct LayoutWritten {
    /// The directory, relative to the plugin directory, that still holds the earlier layout,
    /// such as `target/.plugin-old-<suffix>`, when the build could not remove it after the new
    /// layout took its place. It keeps every entry that the build did not prove it wrote, such
    /// as a file that another process added after the second check. `None` when there was no
    /// earlier layout or the build removed it.
    pub leftover: Option<String>,
}

/// A name for a directory beside the layout that no other build picks.
fn unique_suffix() -> io::Result<String> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(crate::extract::hex(&bytes))
}

impl Unsigned {
    /// The manifest as the registry stores it.
    ///
    /// # Errors
    /// [`AuthorError::Io`], never in practice: the manifest type always serialises.
    pub fn manifest_bytes(&self) -> Result<Vec<u8>> {
        Ok(json(&self.manifest)?)
    }

    /// Write the files of the layout into `dir`, a new empty directory that is `shown` relative to
    /// the plugin directory, and record each entry in `written` once it exists. Each file and
    /// directory is created new, through the handle on its directory and without following a
    /// link, so an entry that another process puts there first stops the write with
    /// [`AuthorError::Occupied`] instead of taking the bytes.
    fn fill(
        &self,
        dir: &Dir,
        shown: &str,
        version: &str,
        destination: &str,
        written: &mut Written,
    ) -> Result<()> {
        let manifest = self.manifest_bytes()?;
        let mut entry = Descriptor::for_bytes(MEDIA_MANIFEST, &manifest);
        entry.artifact_type.clone_from(&self.manifest.artifact_type);
        entry.annotations = BTreeMap::from([
            (ANNOTATION_DESTINATION.to_owned(), destination.to_owned()),
            (ANNOTATION_REF_NAME.to_owned(), version.to_owned()),
        ]);
        let index = Index {
            schema_version: 2,
            media_type: Some(MEDIA_INDEX.to_owned()),
            manifests: vec![entry.clone()],
        };
        let blobs_shown = format!("{shown}/{BLOBS_DIR}");
        let digests_shown = format!("{blobs_shown}/{SHA256_DIR}");
        create_dir_new(dir, BLOBS_DIR, &blobs_shown)?;
        written.blobs_dir = true;
        let blobs = dir.open_dir_nofollow(BLOBS_DIR)?;
        create_dir_new(&blobs, SHA256_DIR, &digests_shown)?;
        written.digests_dir = true;
        let digests = blobs.open_dir_nofollow(SHA256_DIR)?;
        let blob_files = self
            .blobs
            .iter()
            .map(|(digest, bytes)| (digest.hex(), bytes.as_slice()))
            .chain([(entry.digest.hex(), manifest.as_slice())]);
        for (name, bytes) in blob_files {
            write_new(&digests, name, &digests_shown, bytes, || {
                written.blobs.insert(name.to_owned());
            })?;
        }
        let marker = json(&LayoutMarker {
            image_layout_version: "1.0.0",
        })?;
        let index = json(&index)?;
        let top = [
            (MARKER_FILE, marker.as_slice()),
            (INDEX_FILE, index.as_slice()),
            (STATEMENT_FILE, self.statement.as_slice()),
        ];
        for (name, bytes) in top {
            write_new(dir, name, shown, bytes, || written.files.push(name))?;
        }
        Ok(())
    }

    /// Write the artifact as an OCI image layout at [`LAYOUT_DIR`] in `plugin`, a handle on the
    /// plugin directory, replacing the layout of an earlier build.
    ///
    /// The layout holds `oci-layout`, `index.json`, the blobs under `blobs/sha256/` and the
    /// statement as [`STATEMENT_FILE`]. The index has one entry, the manifest, annotated with
    /// the tag `version` and the repository `destination`.
    ///
    /// Every step goes through a handle on [`TARGET_DIR`], opened once without following a
    /// link, so a `target` that is replaced while the build runs cannot move a write elsewhere.
    /// The files are written into a new directory beside the layout, which then takes its
    /// place, so a failed build leaves the earlier layout whole. An earlier layout is replaced
    /// only when a check proves that a build wrote everything it holds, checked before
    /// anything is written and again once it is moved aside. The files that the second check
    /// proves are then removed, a blob only after a best-effort content recheck that skips it
    /// when the read fails or its bytes no longer have its digest, and nothing else. The recheck
    /// is not atomic: a single-link regular replacement with the same bytes is removed, and a
    /// different one that arrives after the re-read can still be removed. When the moved-aside directory then still holds
    /// an entry, or a removal fails, it stays, and [`LayoutWritten::leftover`] names it.
    ///
    /// # Errors
    /// [`AuthorError::Untaggable`] for a `version` that cannot be a tag,
    /// [`AuthorError::Occupied`] when `target` or the layout path is not a directory or holds
    /// an entry that a build does not write, and [`AuthorError::Io`] from the file system.
    pub fn write_layout(
        &self,
        plugin: &Dir,
        version: &str,
        destination: &str,
    ) -> Result<LayoutWritten> {
        if !is_tag(version) {
            return Err(AuthorError::Untaggable {
                version: version.to_owned(),
            });
        }
        match plugin.create_dir(TARGET_DIR) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e.into()),
            _ => {}
        }
        let target = open_existing_dir(plugin, TARGET_DIR, TARGET_DIR)?
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let had_layout = match open_existing_dir(&target, LAYOUT_NAME, LAYOUT_DIR)? {
            Some(old) => {
                check_layout(&old, LAYOUT_DIR)?;
                true
            }
            None => false,
        };
        let suffix = unique_suffix()?;
        let staged = format!("{STAGING_PREFIX}{suffix}");
        target.create_dir(&staged)?;
        #[cfg(test)]
        tests::seam(tests::Seam::Staged);
        let mut written = Written::default();
        // The failure that stopped the build is the one to report. The removal leaves what the
        // build did not write, and then the staging directory too.
        let discard = |written: &Written, e: AuthorError| {
            let _ = remove_written(&target, &staged, written, false);
            e
        };
        let stage = target
            .open_dir_nofollow(&staged)
            .map_err(|e| discard(&written, e.into()))?;
        let filled = self.fill(
            &stage,
            &format!("{TARGET_DIR}/{staged}"),
            version,
            destination,
            &mut written,
        );
        filled.map_err(|e| discard(&written, e))?;
        let discard = |e: AuthorError| discard(&written, e);
        if !had_layout {
            target
                .rename(&staged, &target, LAYOUT_NAME)
                .map_err(|e| discard(e.into()))?;
            return Ok(LayoutWritten::default());
        }
        // The earlier layout moves aside first, because a rename cannot replace a directory
        // that holds files.
        let aside = format!("{ASIDE_PREFIX}{suffix}");
        target
            .rename(LAYOUT_NAME, &target, &aside)
            .map_err(|e| discard(e.into()))?;
        let restore = |e: AuthorError| {
            // A failure to restore leaves the earlier layout aside for the author to recover.
            let _ = target.rename(&aside, &target, LAYOUT_NAME);
            discard(e)
        };
        // Another process can add an entry between the first check and the move, so the moved
        // directory, which only this build names, is checked again.
        let old = target
            .open_dir_nofollow(&aside)
            .map_err(|e| restore(e.into()))?;
        let owned = check_layout(&old, LAYOUT_DIR).map_err(restore)?;
        #[cfg(test)]
        tests::seam(tests::Seam::Rechecked);
        target
            .rename(&staged, &target, LAYOUT_NAME)
            .map_err(|e| restore(e.into()))?;
        // The new layout is in place, so a removal that fails leaves the earlier one aside.
        let removed = remove_written(&target, &aside, &owned, true);
        Ok(LayoutWritten {
            leftover: removed.err().map(|_| format!("{TARGET_DIR}/{aside}")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// The points of [`Unsigned::write_layout`] where a test can act as another process would.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub(super) enum Seam {
        /// The staging directory exists and is empty.
        Staged,
        /// The earlier layout is aside and checked again, and the new one is not in its place.
        Rechecked,
    }

    thread_local! {
        /// Whether the next file write on this thread stops after half its bytes.
        static PARTIAL_WRITE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// Whether this write is the one that a test set to fail; clears the setting.
    pub(super) fn partial_write_due() -> bool {
        PARTIAL_WRITE.with(std::cell::Cell::take)
    }

    /// A hook that a test sets for one seam.
    type Hook = (Seam, Box<dyn FnOnce()>);

    thread_local! {
        /// What the next layout write runs at a seam.
        static HOOKS: std::cell::RefCell<Vec<Hook>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }

    /// Run `hook` once, when the next layout write on this thread reaches `at`.
    fn at(at: Seam, hook: impl FnOnce() + 'static) {
        HOOKS.with(|h| h.borrow_mut().push((at, Box::new(hook))));
    }

    /// A seam of [`Unsigned::write_layout`]: runs the hooks set for `here`.
    pub(super) fn seam(here: Seam) {
        let due: Vec<_> = HOOKS.with(|h| {
            let mut hooks = h.borrow_mut();
            let (due, rest) = hooks.drain(..).partition(|(s, _)| *s == here);
            *hooks = rest;
            due
        });
        for (_, hook) in due {
            hook();
        }
    }

    /// The one entry of `target` whose name starts with `prefix`.
    fn only_entry(target: &std::path::Path, prefix: &str) -> std::path::PathBuf {
        let found: Vec<_> = fs::read_dir(target)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with(prefix))
            .collect();
        assert_eq!(found.len(), 1, "{found:?}");
        found.into_iter().next().unwrap()
    }

    fn handle(path: &std::path::Path) -> Dir {
        Dir::open_ambient_dir(path, cap_std::ambient_authority()).unwrap()
    }

    fn built() -> Unsigned {
        unsigned(
            &subject(),
            "r.example",
            plugin_layer(&files(&[("a.json", "{}")])).unwrap(),
        )
    }

    /// A blob name that no layout of [`built`] holds: the digest of other bytes.
    fn foreign_digest() -> String {
        Digest::of(b"not a blob of the build").hex().to_owned()
    }

    /// A write that stops after part of a blob fails the build with that error and leaves no
    /// staging directory: the partial blob never had its digest, and cleanup still removes it.
    #[test]
    fn a_short_blob_write_leaves_no_staging_directory_and_returns_the_write_error() {
        let tmp = tempfile::tempdir().unwrap();
        let plugin = handle(tmp.path());
        PARTIAL_WRITE.with(|p| p.set(true));
        let err = built()
            .write_layout(&plugin, "0.1.0", "oci://r.example/acme/x")
            .unwrap_err();
        assert!(
            matches!(&err, AuthorError::Io(e) if e.to_string().contains("injected short write")),
            "{err:?}"
        );
        let left: Vec<_> = fs::read_dir(tmp.path().join(TARGET_DIR))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }

    /// A file named like a blob that another process adds to the earlier layout between the
    /// first check and the move aside stops the build at the second check. The earlier layout
    /// is back in place, and the file keeps its bytes.
    #[test]
    fn a_digest_named_file_added_before_the_second_check_stops_the_build_and_stays() {
        let tmp = tempfile::tempdir().unwrap();
        let plugin = handle(tmp.path());
        let layout = tmp.path().join(LAYOUT_DIR);
        let _ = built()
            .write_layout(&plugin, "0.1.0", "oci://r.example/acme/x")
            .unwrap();
        let planted = layout
            .join(BLOBS_DIR)
            .join(SHA256_DIR)
            .join(foreign_digest());
        let file = planted.clone();
        at(Seam::Staged, move || fs::write(&file, "planted").unwrap());
        let err = built()
            .write_layout(&plugin, "0.2.0", "oci://r.example/acme/x")
            .unwrap_err();
        let AuthorError::Occupied { entry } = &err else {
            panic!("{err:?}");
        };
        assert_eq!(
            *entry,
            format!("{LAYOUT_DIR}/{BLOBS_DIR}/{SHA256_DIR}/{}", foreign_digest())
        );
        assert_eq!(fs::read_to_string(&planted).unwrap(), "planted");
        let index = fs::read_to_string(layout.join(INDEX_FILE)).unwrap();
        assert!(index.contains("\"0.1.0\""), "{index}");
    }

    /// A blob that another process replaces in the moved-aside layout after the second check
    /// keeps its new bytes. The new layout takes its place, and the result names the directory
    /// that still holds the replacement.
    #[test]
    fn a_blob_replaced_after_the_second_check_stays_and_its_directory_is_named() {
        let tmp = tempfile::tempdir().unwrap();
        let plugin = handle(tmp.path());
        let target = tmp.path().join(TARGET_DIR);
        let _ = built()
            .write_layout(&plugin, "0.1.0", "oci://r.example/acme/x")
            .unwrap();
        let swapped = std::rc::Rc::new(std::cell::RefCell::new(None));
        let (t, seen) = (target.clone(), std::rc::Rc::clone(&swapped));
        at(Seam::Rechecked, move || {
            let digests = only_entry(&t, ASIDE_PREFIX)
                .join(BLOBS_DIR)
                .join(SHA256_DIR);
            let blob = fs::read_dir(&digests)
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path();
            fs::remove_file(&blob).unwrap();
            fs::write(&blob, "replaced").unwrap();
            *seen.borrow_mut() = Some(blob);
        });
        let wrote = built()
            .write_layout(&plugin, "0.2.0", "oci://r.example/acme/x")
            .unwrap();
        let blob = swapped.borrow().clone().unwrap();
        let aside = blob.ancestors().nth(3).unwrap().file_name().unwrap();
        assert_eq!(
            wrote.leftover,
            Some(format!("{TARGET_DIR}/{}", aside.to_string_lossy()))
        );
        assert_eq!(fs::read_to_string(&blob).unwrap(), "replaced");
    }

    /// A file that another process adds to the moved-aside layout after the second check is
    /// left in place with its bytes. The new layout takes its place, and the result names the
    /// directory that still holds the earlier one.
    #[test]
    fn a_file_added_after_the_second_check_stays_and_its_directory_is_named() {
        let tmp = tempfile::tempdir().unwrap();
        let plugin = handle(tmp.path());
        let target = tmp.path().join(TARGET_DIR);
        let _ = built()
            .write_layout(&plugin, "0.1.0", "oci://r.example/acme/x")
            .unwrap();
        let planted = std::rc::Rc::new(std::cell::RefCell::new(None));
        let (t, seen) = (target.clone(), std::rc::Rc::clone(&planted));
        at(Seam::Rechecked, move || {
            let file = only_entry(&t, ASIDE_PREFIX).join("notes.txt");
            fs::write(&file, "planted").unwrap();
            *seen.borrow_mut() = Some(file);
        });
        let wrote = built()
            .write_layout(&plugin, "0.2.0", "oci://r.example/acme/x")
            .unwrap();
        let file = planted.borrow().clone().unwrap();
        let aside = file
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy();
        assert_eq!(wrote.leftover, Some(format!("{TARGET_DIR}/{aside}")));
        assert_eq!(fs::read_to_string(&file).unwrap(), "planted");
        let index = fs::read_to_string(target.join(LAYOUT_NAME).join(INDEX_FILE)).unwrap();
        assert!(index.contains("\"0.2.0\""), "{index}");
    }

    /// A file that another process puts in the staging directory before the build writes the
    /// same name stops the build, and keeps its bytes.
    #[test]
    fn a_file_planted_in_the_staging_directory_stops_the_build_and_keeps_its_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("target");
        fs::create_dir(&target).unwrap();
        let planted = std::rc::Rc::new(std::cell::RefCell::new(None));
        let (t, seen) = (target.clone(), std::rc::Rc::clone(&planted));
        at(Seam::Staged, move || {
            let file = only_entry(&t, STAGING_PREFIX).join(MARKER_FILE);
            fs::write(&file, "planted").unwrap();
            *seen.borrow_mut() = Some(file);
        });
        let err = built()
            .write_layout(&handle(tmp.path()), "0.1.0", "oci://r.example/acme/x")
            .unwrap_err();
        let file = planted.borrow().clone().unwrap();
        let AuthorError::Occupied { entry } = &err else {
            panic!("{err:?}");
        };
        assert!(
            entry.starts_with(&format!("{TARGET_DIR}/{STAGING_PREFIX}"))
                && entry.ends_with(&format!("/{MARKER_FILE}")),
            "{entry}"
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), "planted");
        assert!(!target.join(LAYOUT_NAME).exists());
    }

    fn subject() -> Subject<'static> {
        Subject {
            id: "acme",
            version: "0.1.0",
            namespace: "acme",
            artifact_type: crate::sync::ARTIFACT_TYPE_DATA,
            key_id: "0123456789ABCDEF",
            not_before: "2023-11-14T22:13:20Z",
            description: None,
            source: None,
        }
    }

    fn files(entries: &[(&str, &str)]) -> BTreeMap<String, Vec<u8>> {
        entries
            .iter()
            .map(|(p, d)| ((*p).to_owned(), d.as_bytes().to_vec()))
            .collect()
    }

    /// A third-party destination gets each annotation that the manifest gives and no other, so a
    /// `package_source` alone publishes no description.
    #[test]
    fn a_third_party_source_alone_publishes_no_description() {
        let subject = subject().with_listing(None, Some("https://example.com/acme"));
        let unsigned = unsigned(&subject, "ghcr.io", Vec::new());
        assert_eq!(
            unsigned
                .manifest
                .annotations
                .get(ANNOTATION_SOURCE)
                .map(String::as_str),
            Some("https://example.com/acme")
        );
        assert!(
            !unsigned
                .manifest
                .annotations
                .contains_key(ANNOTATION_DESCRIPTION)
        );
    }

    /// Two names that a case-insensitive file system holds as one file would collide when sync
    /// extracts the layer, so the check refuses them, and the message names both.
    #[test]
    fn a_layer_with_two_names_that_collide_is_refused() {
        let layer =
            plugin_layer(&files(&[("rules/A.json", "{}"), ("rules/a.json", "{}")])).unwrap();
        let err = check_layer(&layer).unwrap_err();
        assert!(matches!(err, AuthorError::Layer(_)), "{err:?}");
        let text = err.to_string();
        assert!(
            text.contains("rules/A.json") && text.contains("rules/a.json"),
            "{text}"
        );
    }

    #[test]
    fn the_same_files_give_the_same_layer_in_any_insertion_order() {
        let a = files(&[("b.json", "{}"), ("a/x.toml", "id = 1")]);
        let b = files(&[("a/x.toml", "id = 1"), ("b.json", "{}")]);
        assert_eq!(plugin_layer(&a).unwrap(), plugin_layer(&b).unwrap());
    }

    #[test]
    fn the_layer_holds_regular_files_with_fixed_metadata_in_path_order() {
        let layer = plugin_layer(&files(&[("z.json", "1"), ("a/b.json", "22")])).unwrap();
        assert_eq!(&layer[4..8], &[0, 0, 0, 0], "gzip mtime");
        assert_eq!(layer[9], GZIP_OS_UNKNOWN);
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(layer.as_slice()));
        let seen: Vec<_> = tar
            .entries()
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                let h = e.header();
                (
                    e.path().unwrap().to_string_lossy().into_owned(),
                    h.entry_type(),
                    h.mode().unwrap(),
                    h.uid().unwrap(),
                    h.gid().unwrap(),
                    h.mtime().unwrap(),
                )
            })
            .collect();
        let regular = tar::EntryType::Regular;
        assert_eq!(
            seen,
            [
                ("a/b.json".to_owned(), regular, 0o644, 0, 0, 0),
                ("z.json".to_owned(), regular, 0o644, 0, 0, 0),
            ]
        );
    }
}
