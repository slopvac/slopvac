//! The artifact of a plugin as `plugins build` writes it: a pack layer that the same files
//! always turn into the same bytes, the manifest without its signature layers, and the
//! statement that the publisher signs (threat model, section 5.1).
//!
//! The build writes them as an OCI image layout, so a publish step reads them back without
//! the plugin's source files.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::Path;

use flate2::{Compression, GzBuilder};
use serde::Serialize;

use crate::extract::{ExtractError, Limits};
use crate::oci::{Descriptor, Digest, Index, MEDIA_EMPTY, MEDIA_INDEX, MEDIA_MANIFEST, Manifest};
use crate::sign::{ANNOTATION_ID, ANNOTATION_VERSION, Statement};
use crate::sync::MEDIA_PACK_LAYER;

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

/// Whether `version` can be the tag of the artifact: an OCI tag of at most 128 characters,
/// checked as [`crate::oci::Reference::parse`] checks a tag. SemVer allows a longer prerelease.
#[must_use]
pub fn is_tag(version: &str) -> bool {
    crate::oci::valid_tag(version)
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
/// An I/O error from the archive writer, such as a path the tar format cannot hold.
pub fn pack_layer(files: &BTreeMap<String, Vec<u8>>) -> io::Result<Vec<u8>> {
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
    gz.finish()
}

/// Check `layer` as sync checks a fetched pack layer before it installs it: the extractor's
/// own pass over the archive, with the limits that sync uses, and nothing written. It refuses
/// what sync would refuse, such as an entry name with a colon, two names that collide, too
/// many entries, or a layer over the compressed size, expanded size or ratio limit.
///
/// # Errors
/// The [`ExtractError`] that extraction of the layer would give.
pub fn check_layer(layer: &[u8]) -> Result<(), ExtractError> {
    crate::extract::scan_targz(layer, Limits::default())?
        .finish()
        .map(drop)
}

/// The signed fields of a statement that the plugin and the build options give.
#[derive(Debug, Clone, Copy)]
pub struct Subject<'a> {
    /// The plugin id from its manifest.
    pub id: &'a str,
    /// The plugin version from its manifest.
    pub version: &'a str,
    /// The owner segment of the repository the artifact is for.
    pub namespace: &'a str,
    /// The `artifactType` of the plugin's kind.
    pub artifact_type: &'a str,
    /// The minisign key id that will sign the statement: 16 uppercase hex digits.
    pub key_id: &'a str,
    /// `YYYY-MM-DDTHH:MM:SSZ`.
    pub not_before: &'a str,
}

/// A plugin artifact before it is signed: the manifest without the two signature layers,
/// the blobs it names and the canonical statement for it.
#[derive(Debug, Clone)]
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

fn refuse_link(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            Err(io::Error::from(io::ErrorKind::NotADirectory))
        }
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

impl Unsigned {
    /// The manifest as the registry stores it.
    ///
    /// # Errors
    /// Never in practice: the manifest type always serialises.
    pub fn manifest_bytes(&self) -> io::Result<Vec<u8>> {
        json(&self.manifest)
    }

    /// Write the artifact as an OCI image layout into `layout`, replacing what is there.
    ///
    /// The layout holds `oci-layout`, `index.json`, the blobs under `blobs/sha256/` and the
    /// statement as [`STATEMENT_FILE`]. The index has one entry, the manifest, annotated with
    /// the tag `version` and the repository `destination`. The files are written into a new
    /// directory beside `layout`, which then takes its place, so a failed build leaves the
    /// earlier layout whole. Neither `layout` nor its parent may be a symbolic link.
    ///
    /// # Errors
    /// An I/O error from the file system. A symbolic link gives
    /// [`io::ErrorKind::NotADirectory`].
    pub fn write_layout(&self, layout: &Path, version: &str, destination: &str) -> io::Result<()> {
        let parent = layout
            .parent()
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        refuse_link(parent)?;
        refuse_link(layout)?;
        #[cfg(test)]
        tests::after_check();
        fs::create_dir_all(parent)?;
        let staging = tempfile::Builder::new()
            .prefix(".plugin-")
            .tempdir_in(parent)?;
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
        let root = staging.path();
        let blobs = root.join("blobs/sha256");
        fs::create_dir_all(&blobs)?;
        for (digest, bytes) in &self.blobs {
            fs::write(blobs.join(digest.hex()), bytes)?;
        }
        fs::write(blobs.join(entry.digest.hex()), &manifest)?;
        fs::write(
            root.join("oci-layout"),
            json(&LayoutMarker {
                image_layout_version: "1.0.0",
            })?,
        )?;
        fs::write(root.join("index.json"), json(&index)?)?;
        fs::write(root.join(STATEMENT_FILE), &self.statement)?;
        // The old layout moves aside first, because a rename cannot replace a directory that
        // holds files.
        let old = tempfile::Builder::new()
            .prefix(".plugin-old-")
            .tempdir_in(parent)?;
        let had_layout = layout.exists();
        let aside = old.path().join("plugin");
        if had_layout {
            fs::rename(layout, &aside)?;
        }
        let staged = staging.keep();
        if let Err(e) = fs::rename(&staged, layout) {
            // Put the earlier layout back, and drop the new files, so the failure changes
            // nothing. A failure to restore leaves the earlier layout in `old`, which the
            // drop below removes, so keep it on disk for the author to recover.
            let _ = fs::remove_dir_all(&staged);
            if had_layout && fs::rename(&aside, layout).is_err() {
                let _ = old.keep();
            }
            return Err(e);
        }
        old.close()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let _ = built.write_layout(&plugin.join(LAYOUT_DIR), "0.1.0", "oci://r.example/acme/x");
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
