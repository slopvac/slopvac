//! A signed plugin artifact, and a cache filled the way a successful sync leaves it.
//!
//! The two signing keys are fixed and made for tests only: they sign nothing outside this
//! repository's tests, and no policy outside a test pins them.

#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
#![allow(dead_code, reason = "each test binary uses part of it")]

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{Cursor, Write};
use std::path::Path;

use flate2::Compression;
use flate2::write::GzEncoder;
use slopvac_plugins::oci::{Descriptor, Digest, MEDIA_MANIFEST, Manifest};
use slopvac_plugins::sign::{
    ANNOTATION_ID, ANNOTATION_VERSION, MEDIA_MINISIG, MEDIA_STATEMENT, PublicKey, Statement,
};
use slopvac_plugins::sync::MEDIA_PLUGIN_LAYER;

/// The `artifactType` of a data plugin, as the threat model gives it.
pub(crate) const DATA_TYPE: &str = "application/vnd.slopvac.plugin.data.v1";
/// The `artifactType` of a code plugin, as the threat model gives it.
pub(crate) const CODE_TYPE: &str = "application/vnd.slopvac.plugin.code.v1";

/// Test-only key 1, unencrypted.
const PRIMARY_SECRET: &str = "untrusted comment: rsign encrypted secret key\nRWQAAEIyAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAcSmBZoUzk5QeROUkudieeZc7nGt0evMg2KDkVzViXMS5p26iDyQMrF4dZfQiksjUwa9hMA1yuN35jOIAQKIimPtv5bjRXTEY1wOfrE8MkYgXtjWcs/PtbNg/ZKoiEo+AYIRTPbrwI4k=\n";
const PRIMARY_PUBLIC: &str = "RWRxKYFmhTOTlF4dZfQiksjUwa9hMA1yuN35jOIAQKIimPtv5bjRXTEY";
/// Test-only key 2, unencrypted.
const SECONDARY_SECRET: &str = "untrusted comment: rsign encrypted secret key\nRWQAAEIyAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAUSCIB0INYM37tQy2CwO88yGZqZTfbBfvm3z/tjbarwwDbtnXa+uB/QLcqtxsaLPEIESQOk6K95Uu4Hzms+lijW6eYTQpVaLvAaYFDt610Lhn6NULfE7VbD7vvizTDf/Bn7Q+huIiemc=\n";
const SECONDARY_PUBLIC: &str = "RWRRIIgHQg1gzQLcqtxsaLPEIESQOk6K95Uu4Hzms+lijW6eYTQpVaLv";

/// A key pair that signs test artifacts.
pub(crate) struct Key {
    pk: minisign::PublicKey,
    sk: minisign::SecretKey,
}

impl Key {
    fn fixed(secret: &str, public: &str) -> Self {
        Self {
            pk: minisign::PublicKey::from_base64(public).unwrap(),
            sk: minisign::SecretKeyBox::from_string(secret)
                .unwrap()
                .into_unencrypted_secret_key()
                .unwrap(),
        }
    }

    /// The first test-only key.
    pub(crate) fn primary() -> Self {
        Self::fixed(PRIMARY_SECRET, PRIMARY_PUBLIC)
    }

    /// The second test-only key, for tests that need a key that is not the first.
    pub(crate) fn secondary() -> Self {
        Self::fixed(SECONDARY_SECRET, SECONDARY_PUBLIC)
    }

    pub(crate) fn public(&self) -> PublicKey {
        PublicKey::from_base64(&self.pk.to_base64()).unwrap()
    }

    pub(crate) fn sign(&self, bytes: &[u8]) -> String {
        minisign::sign(Some(&self.pk), &self.sk, Cursor::new(bytes), None, None)
            .unwrap()
            .to_string()
    }
}

/// A signed artifact: its manifest, the digest of the manifest and every blob it names.
pub(crate) struct Published {
    pub(crate) digest: String,
    pub(crate) key_id: String,
    pub(crate) manifest: Vec<u8>,
    pub(crate) blobs: HashMap<String, Vec<u8>>,
}

pub(crate) fn targz(files: &[(&str, &[u8])]) -> Vec<u8> {
    targz_with_modes(files, &[])
}

/// As [`targz`], with mode 0755 in the tar header of each file named in `executable`.
pub(crate) fn targz_with_modes(files: &[(&str, &[u8])], executable: &[&str]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (name, data) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(if executable.contains(name) {
            0o755
        } else {
            0o644
        });
        header.set_entry_type(tar::EntryType::Regular);
        builder.append_data(&mut header, name, *data).unwrap();
    }
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(&builder.into_inner().unwrap()).unwrap();
    gz.finish().unwrap()
}

/// A code plugin artifact of plugin `style` at 1.2.0 whose layer marks the files named in
/// `executable` as mode 0755.
pub(crate) fn publish_code_with_modes(
    key: &Key,
    namespace: &str,
    not_before: &str,
    files: &[(&str, &[u8])],
    executable: &[&str],
) -> Published {
    let key_id = key.public().key_id();
    sign_layer(
        CODE_TYPE,
        MEDIA_PLUGIN_LAYER,
        targz_with_modes(files, executable),
        key,
        &key_id,
        namespace,
        "style",
        "1.2.0",
        not_before,
    )
}

/// Sign a data plugin artifact of plugin `id` at `version` in `namespace` with `key`.
pub(crate) fn publish(
    key: &Key,
    namespace: &str,
    id: &str,
    version: &str,
    not_before: &str,
    files: &[(&str, &[u8])],
) -> Published {
    publish_as(DATA_TYPE, key, namespace, id, version, not_before, files)
}

/// As [`publish`], with `artifact_type` as the manifest's and the statement's `artifactType`.
pub(crate) fn publish_as(
    artifact_type: &str,
    key: &Key,
    namespace: &str,
    id: &str,
    version: &str,
    not_before: &str,
    files: &[(&str, &[u8])],
) -> Published {
    let key_id = key.public().key_id();
    publish_claiming_as(
        artifact_type,
        key,
        &key_id,
        namespace,
        id,
        version,
        not_before,
        files,
    )
}

/// As [`publish`], with a statement whose `keyId` is `key_id`, whatever key signs it.
pub(crate) fn publish_claiming(
    key: &Key,
    key_id: &str,
    namespace: &str,
    id: &str,
    version: &str,
    not_before: &str,
    files: &[(&str, &[u8])],
) -> Published {
    publish_claiming_as(
        DATA_TYPE, key, key_id, namespace, id, version, not_before, files,
    )
}

/// As [`publish_claiming`], with `artifact_type` as the manifest's and the statement's
/// `artifactType`.
#[expect(
    clippy::too_many_arguments,
    reason = "test fixture: one argument per signed field"
)]
pub(crate) fn publish_claiming_as(
    artifact_type: &str,
    key: &Key,
    key_id: &str,
    namespace: &str,
    id: &str,
    version: &str,
    not_before: &str,
    files: &[(&str, &[u8])],
) -> Published {
    sign_artifact(
        artifact_type,
        MEDIA_PLUGIN_LAYER,
        key,
        key_id,
        namespace,
        id,
        version,
        not_before,
        files,
    )
}

/// As [`publish`], with `layer_type` as the media type of the content layer. The statement
/// signs the layer with that type, so only the layer check can refuse it.
pub(crate) fn publish_with_layer(
    layer_type: &str,
    key: &Key,
    namespace: &str,
    not_before: &str,
    files: &[(&str, &[u8])],
) -> Published {
    let key_id = key.public().key_id();
    sign_artifact(
        DATA_TYPE, layer_type, key, &key_id, namespace, "style", "1.2.0", not_before, files,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "test fixture: one argument per signed field"
)]
fn sign_artifact(
    artifact_type: &str,
    layer_type: &str,
    key: &Key,
    key_id: &str,
    namespace: &str,
    id: &str,
    version: &str,
    not_before: &str,
    files: &[(&str, &[u8])],
) -> Published {
    sign_layer(
        artifact_type,
        layer_type,
        targz(files),
        key,
        key_id,
        namespace,
        id,
        version,
        not_before,
    )
}

/// The default plugin index at `version`, whose one content layer is `document`, signed by
/// `key` for `slopvac/plugin-index` (plugin-index.md, section 5.1).
pub(crate) fn publish_index(key: &Key, version: &str, document: &[u8]) -> Published {
    use slopvac_plugins::index::{ARTIFACT_TYPE_INDEX, INDEX_ARTIFACT_ID, MEDIA_PLUGIN_INDEX};
    let key_id = key.public().key_id();
    sign_layer(
        ARTIFACT_TYPE_INDEX,
        MEDIA_PLUGIN_INDEX,
        document.to_vec(),
        key,
        &key_id,
        "slopvac",
        INDEX_ARTIFACT_ID,
        version,
        "2026-11-01T00:00:00Z",
    )
}

/// An artifact whose one content layer is `layer`, of `layer_type`, signed by `key`.
#[expect(
    clippy::too_many_arguments,
    reason = "test fixture: one argument per signed field"
)]
fn sign_layer(
    artifact_type: &str,
    layer_type: &str,
    layer: Vec<u8>,
    key: &Key,
    key_id: &str,
    namespace: &str,
    id: &str,
    version: &str,
    not_before: &str,
) -> Published {
    let mut manifest = Manifest {
        schema_version: 2,
        media_type: Some(MEDIA_MANIFEST.into()),
        artifact_type: Some(artifact_type.into()),
        config: Descriptor::for_bytes("application/vnd.oci.empty.v1+json", b"{}"),
        layers: vec![Descriptor::for_bytes(layer_type, &layer)],
        subject: None,
        annotations: BTreeMap::from([
            (ANNOTATION_ID.to_owned(), id.to_owned()),
            (ANNOTATION_VERSION.to_owned(), version.to_owned()),
        ]),
    };
    let key_id = key_id.to_owned();
    let statement = Statement::for_manifest(namespace, id, version, &key_id, not_before, &manifest)
        .canonical_bytes();
    let minisig = key.sign(&statement);
    manifest
        .layers
        .push(Descriptor::for_bytes(MEDIA_STATEMENT, &statement));
    manifest
        .layers
        .push(Descriptor::for_bytes(MEDIA_MINISIG, minisig.as_bytes()));
    let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
    let mut blobs = HashMap::new();
    blobs.insert(Digest::of(&layer).to_string(), layer);
    blobs.insert(Digest::of(&statement).to_string(), statement);
    blobs.insert(
        Digest::of(minisig.as_bytes()).to_string(),
        minisig.into_bytes(),
    );
    blobs.insert(Digest::of(b"{}").to_string(), b"{}".to_vec());
    Published {
        digest: Digest::of(&manifest_bytes).to_string(),
        key_id,
        manifest: manifest_bytes,
        blobs,
    }
}

impl Published {
    /// This artifact with the statement and signature layers of `other` in place of its own:
    /// a signature that verifies for the key that made it, over a statement that lists the
    /// layers of `other`. The blobs of both signature layers are kept, so every cached file
    /// matches its name.
    pub(crate) fn signed_as(&self, other: &Self) -> Self {
        let mut manifest: Manifest = serde_json::from_slice(&self.manifest).unwrap();
        let theirs: Manifest = serde_json::from_slice(&other.manifest).unwrap();
        let mut blobs = self.blobs.clone();
        for layer in &mut manifest.layers {
            if layer.media_type != MEDIA_STATEMENT && layer.media_type != MEDIA_MINISIG {
                continue;
            }
            let swap = theirs
                .layers
                .iter()
                .find(|t| t.media_type == layer.media_type)
                .unwrap();
            let key = swap.digest.to_string();
            blobs.insert(key.clone(), other.blobs[&key].clone());
            *layer = swap.clone();
        }
        let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
        Self {
            digest: Digest::of(&manifest_bytes).to_string(),
            key_id: other.key_id.clone(),
            manifest: manifest_bytes,
            blobs,
        }
    }

    /// Write the manifest and every blob into the store at `root`, under their digests.
    pub(crate) fn cache_into(&self, root: &Path) {
        let blobs = root.join("blobs");
        fs::create_dir_all(&blobs).unwrap();
        let hex = |digest: &str| digest.split_once(':').unwrap().1.to_owned();
        fs::write(blobs.join(hex(&self.digest)), &self.manifest).unwrap();
        for (digest, bytes) in &self.blobs {
            fs::write(blobs.join(hex(digest)), bytes).unwrap();
        }
    }
}

/// Write a revocation cache at `file`, the way a verified refresh leaves it: a list issued on
/// 2026-11-10 and valid for 30 days that names `keys` and `digests`, signed by `root`. Each
/// list must be sorted.
pub(crate) fn cache_revocations(file: &Path, root: &Key, keys: &[&str], digests: &[&str]) {
    let quoted = |v: &[&str]| {
        v.iter()
            .map(|s| format!("\"{s}\""))
            .collect::<Vec<_>>()
            .join(",")
    };
    let statement = format!(
        "{{\"digests\":[{}],\"expires\":\"2026-12-10T00:00:00Z\",\"issued\":\"2026-11-10T00:00:00Z\",\"keys\":[{}],\"schema_version\":1,\"type\":\"revocations\"}}",
        quoted(digests),
        quoted(keys)
    );
    let doc = serde_json::json!({
        "schema_version": 1,
        "fetched_at": "2026-11-10T00:00:00Z",
        "statement": statement,
        "minisig": root.sign(statement.as_bytes()),
    });
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, serde_json::to_vec(&doc).unwrap()).unwrap();
}
