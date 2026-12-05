//! The artifact of a plugin as `plugins build` writes it: a pack layer that the same files
//! always turn into the same bytes, the manifest without its signature layers, and the
//! statement that the publisher signs (threat model, section 5.1).
//!
//! The build writes them as an OCI image layout, so a publish step reads them back without
//! the plugin's source files.

use std::collections::BTreeMap;
use std::io::{self, Write};

use cap_fs_ext::DirExt as _;
use cap_std::fs::Dir;
use flate2::{Compression, GzBuilder};
use serde::Serialize;

use crate::extract::{ExtractError, Limits};
use crate::messages::author as messages;
use crate::messages::pyenv::PyenvText;
use crate::oci::{Descriptor, Digest, Index, MEDIA_EMPTY, MEDIA_INDEX, MEDIA_MANIFEST, Manifest};
use crate::pyenv::{LOCK_FILE, PyEnvError, PyLock};
use crate::sign::{ANNOTATION_ID, ANNOTATION_VERSION, Statement};
use crate::sync::MEDIA_PACK_LAYER;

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

/// Why the library cannot pack, check or write the artifact of a plugin.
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
/// parses it, and each wheel that it locks, whose sha256 must match. Sync checks the content of
/// each wheel when it builds the environment.
///
/// # Errors
/// [`AuthorError::InputMissing`] for the lock or a wheel that `files` lacks, and
/// [`AuthorError::Lock`] for a lock that does not parse or a wheel with another sha256.
pub fn check_python_inputs(files: &BTreeMap<String, Vec<u8>>) -> Result<()> {
    let missing = |path: &str| AuthorError::InputMissing {
        path: path.to_owned(),
    };
    let lock = files.get(LOCK_FILE).ok_or_else(|| missing(LOCK_FILE))?;
    let lock = PyLock::from_bytes(lock.clone()).map_err(AuthorError::Lock)?;
    for package in &lock.packages {
        for wheel in &package.wheels {
            let bytes = files.get(&wheel.path).ok_or_else(|| missing(&wheel.path))?;
            let actual = Digest::of(bytes).hex().to_owned();
            if actual != wheel.sha256 {
                return Err(AuthorError::Lock(PyEnvError::Wheel {
                    package: package.name.clone(),
                    why: PyenvText::WheelHashMismatch {
                        path: wheel.path.clone(),
                        actual,
                        pinned: wheel.sha256.clone(),
                    }
                    .to_string(),
                }));
            }
        }
    }
    Ok(())
}

/// The pack layer for `files`, keyed by their relative paths with `/` separators.
///
/// The archive holds one regular-file entry per file, in path order, with mode 0644, owner
/// and group 0, no user or group name and a modification time of 0. The gzip header has a
/// modification time of 0 and no file name. So the same files give the same bytes, whatever
/// their times, owners and modes on disk. Sync sets the executable bits from the plugin's
/// manifest, not from the archive.
///
/// # Errors
/// [`AuthorError::Io`] from the archive writer, such as for a path the tar format cannot hold.
pub fn pack_layer(files: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>> {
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

/// Check `layer` as sync checks a fetched pack layer before it installs it: the extractor's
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
}

impl<'a> Subject<'a> {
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
        }
    }
}

/// A plugin artifact before it is signed: the manifest without the two signature layers,
/// the blobs it names and the canonical statement for it. [`unsigned`] makes one.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Unsigned {
    /// The manifest, with the config and the pack layer.
    pub manifest: Manifest,
    /// The config blob and the pack layer, by digest.
    pub blobs: BTreeMap<Digest, Vec<u8>>,
    /// The canonical statement, the bytes that the publisher signs.
    pub statement: Vec<u8>,
}

/// The unsigned artifact of `subject` with the pack layer `layer`.
#[must_use]
pub fn unsigned(subject: &Subject<'_>, layer: Vec<u8>) -> Unsigned {
    let config = Descriptor::for_bytes(MEDIA_EMPTY, EMPTY_CONFIG);
    let layer_descriptor = Descriptor::for_bytes(MEDIA_PACK_LAYER, &layer);
    let manifest = Manifest {
        schema_version: 2,
        media_type: Some(MEDIA_MANIFEST.to_owned()),
        artifact_type: Some(subject.artifact_type.to_owned()),
        config: config.clone(),
        layers: vec![layer_descriptor.clone()],
        subject: None,
        annotations: BTreeMap::from([
            (ANNOTATION_ID.to_owned(), subject.id.to_owned()),
            (ANNOTATION_VERSION.to_owned(), subject.version.to_owned()),
        ]),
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

/// An [`AuthorError::Occupied`] for `entry`, a path below [`LAYOUT_DIR`] or `LAYOUT_DIR` itself.
fn occupied(entry: &str) -> AuthorError {
    AuthorError::Occupied {
        entry: entry.to_owned(),
    }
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

/// Check that `layout`, the directory at `shown`, holds only what the build writes: the files
/// [`LAYOUT_FILES`], and `blobs/sha256/` with regular files named by a sha256 digest in
/// lowercase hex. Each part may be missing. Nothing is followed through a link.
///
/// # Errors
/// [`AuthorError::Occupied`] naming the first entry that the build did not write.
fn check_layout(layout: &Dir, shown: &str) -> Result<()> {
    for entry in layout.entries()? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = format!("{shown}/{name}");
        let kind = entry.file_type()?;
        if LAYOUT_FILES.contains(&name.as_str()) && kind.is_file() {
            continue;
        }
        if name != BLOBS_DIR || !kind.is_dir() {
            return Err(occupied(&path));
        }
        let blobs = layout.open_dir_nofollow(BLOBS_DIR)?;
        for entry in blobs.entries()? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name != SHA256_DIR || !entry.file_type()?.is_dir() {
                return Err(occupied(&format!("{path}/{name}")));
            }
        }
        let Some(digests) = open_existing_dir(&blobs, SHA256_DIR, &path)? else {
            continue;
        };
        for entry in digests.entries()? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_digest =
                name.len() == 64 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
            if !is_digest || !entry.file_type()?.is_file() {
                return Err(occupied(&format!("{path}/{SHA256_DIR}/{name}")));
            }
        }
    }
    Ok(())
}

/// Remove the layout `name` in `target`, through handles and without following a link: the
/// files that the build writes, then the directories. A directory that holds another entry
/// stays, and the removal fails.
fn remove_layout(target: &Dir, name: &str) -> io::Result<()> {
    let ignore_missing = |r: io::Result<()>| match r {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => r,
    };
    let layout = target.open_dir_nofollow(name)?;
    for file in LAYOUT_FILES {
        ignore_missing(layout.remove_file(file))?;
    }
    if let Ok(blobs) = layout.open_dir_nofollow(BLOBS_DIR) {
        if let Ok(digests) = blobs.open_dir_nofollow(SHA256_DIR) {
            for entry in digests.entries()? {
                let entry = entry?;
                if entry.file_type()?.is_file() {
                    digests.remove_file(entry.file_name())?;
                }
            }
            ignore_missing(blobs.remove_dir(SHA256_DIR))?;
        }
        ignore_missing(layout.remove_dir(BLOBS_DIR))?;
    }
    target.remove_dir(name)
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

    /// Write the files of the layout into `dir`, a new empty directory.
    fn fill(&self, dir: &Dir, version: &str, destination: &str) -> Result<()> {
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
        dir.create_dir(BLOBS_DIR)?;
        let blobs = dir.open_dir_nofollow(BLOBS_DIR)?;
        blobs.create_dir(SHA256_DIR)?;
        let digests = blobs.open_dir_nofollow(SHA256_DIR)?;
        for (digest, bytes) in &self.blobs {
            digests.write(digest.hex(), bytes)?;
        }
        digests.write(entry.digest.hex(), &manifest)?;
        dir.write(
            MARKER_FILE,
            json(&LayoutMarker {
                image_layout_version: "1.0.0",
            })?,
        )?;
        dir.write(INDEX_FILE, json(&index)?)?;
        Ok(dir.write(STATEMENT_FILE, &self.statement)?)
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
    /// only when it holds nothing but what a build writes, checked before anything is written
    /// and again once it is moved aside. Its files are then removed one by one.
    ///
    /// # Errors
    /// [`AuthorError::Untaggable`] for a `version` that cannot be a tag,
    /// [`AuthorError::Occupied`] when `target` or the layout path is not a directory or holds
    /// an entry that a build does not write, and [`AuthorError::Io`] from the file system.
    pub fn write_layout(&self, plugin: &Dir, version: &str, destination: &str) -> Result<()> {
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
        #[cfg(test)]
        tests::after_check();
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
        let discard = |e: AuthorError| {
            // The failure that stopped the build is the one to report.
            let _ = remove_layout(&target, &staged);
            e
        };
        let stage = target
            .open_dir_nofollow(&staged)
            .map_err(|e| discard(e.into()))?;
        self.fill(&stage, version, destination).map_err(discard)?;
        if !had_layout {
            return target
                .rename(&staged, &target, LAYOUT_NAME)
                .map_err(|e| discard(e.into()));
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
        check_layout(&old, LAYOUT_DIR).map_err(restore)?;
        target
            .rename(&staged, &target, LAYOUT_NAME)
            .map_err(|e| restore(e.into()))?;
        Ok(remove_layout(&target, &aside)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    thread_local! {
        /// What the next layout write runs once its output checks are done.
        static AFTER_CHECK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
            const { std::cell::RefCell::new(None) };
    }

    /// The seam of [`Unsigned::write_layout`] after its output checks.
    pub(super) fn after_check() {
        if let Some(hook) = AFTER_CHECK.with(|h| h.borrow_mut().take()) {
            hook();
        }
    }

    fn subject() -> Subject<'static> {
        Subject {
            id: "acme",
            version: "0.1.0",
            namespace: "acme",
            artifact_type: crate::sync::ARTIFACT_TYPE_DATA,
            key_id: "0123456789ABCDEF",
            not_before: "2023-11-14T22:13:20Z",
        }
    }

    /// A `target` that is swapped for a link to another directory after the checks still gets
    /// the layout, and the other directory gets nothing.
    #[cfg(unix)]
    #[test]
    fn a_target_swapped_for_a_link_after_the_checks_gets_no_write_outside_the_plugin() {
        let tmp = tempfile::tempdir().unwrap();
        let plugin = tmp.path().join("plugin");
        let outside = tmp.path().join("outside");
        fs::create_dir_all(plugin.join("target")).unwrap();
        fs::create_dir(&outside).unwrap();
        let (p, o) = (plugin.clone(), outside.clone());
        AFTER_CHECK.with(|h| {
            *h.borrow_mut() = Some(Box::new(move || {
                fs::rename(p.join("target"), p.join("moved")).unwrap();
                std::os::unix::fs::symlink(&o, p.join("target")).unwrap();
            }));
        });
        let built = unsigned(&subject(), pack_layer(&files(&[("a.json", "{}")])).unwrap());
        let handle = Dir::open_ambient_dir(&plugin, cap_std::ambient_authority()).unwrap();
        let _ = built.write_layout(&handle, "0.1.0", "oci://r.example/acme/x");
        assert_eq!(
            fs::read_dir(&outside).unwrap().count(),
            0,
            "a write outside"
        );
        assert!(plugin.join("moved/plugin/index.json").is_file());
    }

    fn files(entries: &[(&str, &str)]) -> BTreeMap<String, Vec<u8>> {
        entries
            .iter()
            .map(|(p, d)| ((*p).to_owned(), d.as_bytes().to_vec()))
            .collect()
    }

    /// Two names that a case-insensitive file system holds as one file would collide when sync
    /// extracts the layer, so the check refuses them, and the message names both.
    #[test]
    fn a_layer_with_two_names_that_collide_is_refused() {
        let layer = pack_layer(&files(&[("rules/A.json", "{}"), ("rules/a.json", "{}")])).unwrap();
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
        assert_eq!(pack_layer(&a).unwrap(), pack_layer(&b).unwrap());
    }

    #[test]
    fn the_layer_holds_regular_files_with_fixed_metadata_in_path_order() {
        let layer = pack_layer(&files(&[("z.json", "1"), ("a/b.json", "22")])).unwrap();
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
