//! Digests, descriptors and manifests (OCI image spec v1.1 subset).

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

use super::OciError;
use crate::messages::transport::TransportText;

/// OCI image manifest media type.
pub const MEDIA_MANIFEST: &str = "application/vnd.oci.image.manifest.v1+json";
/// OCI image index media type.
pub const MEDIA_INDEX: &str = "application/vnd.oci.image.index.v1+json";
/// Media type of the empty config blob.
pub const MEDIA_EMPTY: &str = "application/vnd.oci.empty.v1+json";

/// Largest manifest or index body the client reads (threat model N2).
pub const MAX_MANIFEST_BYTES: usize = 4 << 20;
/// Largest blob the client reads (threat model N1).
pub const MAX_BLOB_BYTES: u64 = 256 << 20;

/// A `sha256:<64 lowercase hex>` content digest.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub struct Digest(String);

impl Digest {
    /// Parse and validate a digest string.
    ///
    /// # Errors
    /// [`OciError::Invalid`] unless the string is `sha256:` plus 64 lowercase hex digits.
    pub fn parse(s: &str) -> Result<Self, OciError> {
        Self::parse_raw(s).map_err(OciError::Invalid)
    }

    /// Like [`Digest::parse`], with the reason as raw text for a caller that
    /// builds a larger message and escapes it once.
    pub(crate) fn parse_raw(s: &str) -> Result<Self, String> {
        let hex = s.strip_prefix("sha256:").ok_or_else(|| {
            TransportText::OciDigestAlgorithm {
                digest: s.to_owned(),
            }
            .to_string()
        })?;
        if hex.len() != 64 || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(TransportText::OciDigestHex {
                digest: s.to_owned(),
            }
            .to_string());
        }
        Ok(Self(s.to_owned()))
    }

    /// Digest of `bytes`.
    #[must_use]
    pub fn of(bytes: &[u8]) -> Self {
        use sha2::{Digest as _, Sha256};
        Self::from_hasher(Sha256::new_with_prefix(bytes))
    }

    pub(crate) fn from_hasher(h: sha2::Sha256) -> Self {
        use sha2::Digest as _;
        let out = h.finalize();
        let mut s = String::with_capacity(71);
        s.push_str("sha256:");
        for b in out {
            s.push(char::from(b"0123456789abcdef"[usize::from(b >> 4)]));
            s.push(char::from(b"0123456789abcdef"[usize::from(b & 15)]));
        }
        Self(s)
    }

    /// The full `sha256:...` string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Only the hex part.
    #[must_use]
    pub fn hex(&self) -> &str {
        &self.0[7..]
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Digest({})", self.0)
    }
}

impl<'de> Deserialize<'de> for Digest {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::parse_raw(&s).map_err(serde::de::Error::custom)
    }
}

/// A content descriptor.
///
/// Unknown fields: ignored. Registries add fields such as `platform`, `urls` and the inline
/// `data` of an empty config. The host trusts a descriptor only through its digest and size.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Descriptor {
    /// Media type of the content.
    pub media_type: String,
    /// Content digest.
    pub digest: Digest,
    /// Content size in bytes.
    pub size: u64,
    /// Artifact type, when the descriptor points at a manifest that has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_type: Option<String>,
    /// Free-form annotations.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub annotations: BTreeMap<String, String>,
}

impl Descriptor {
    /// Descriptor for `bytes` with the given media type.
    #[must_use]
    pub fn for_bytes(media_type: &str, bytes: &[u8]) -> Self {
        Self {
            media_type: media_type.to_owned(),
            digest: Digest::of(bytes),
            size: bytes.len() as u64,
            artifact_type: None,
            annotations: BTreeMap::new(),
        }
    }
}

/// An image manifest, used here as an artifact manifest.
///
/// Unknown fields: ignored. The client hashes the raw bytes it fetched (`Fetched`), so the digest
/// also covers the fields this struct drops.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    /// Always 2.
    pub schema_version: u32,
    /// `application/vnd.oci.image.manifest.v1+json`.
    #[serde(default)]
    pub media_type: Option<String>,
    /// The artifact type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_type: Option<String>,
    /// The config descriptor.
    pub config: Descriptor,
    /// The layers, in order.
    pub layers: Vec<Descriptor>,
    /// The manifest this one refers to, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<Descriptor>,
    /// Free-form annotations.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub annotations: BTreeMap<String, String>,
}

/// An image index, also the shape of a referrers response.
///
/// Unknown fields: ignored, including the index-level `annotations` of a multi-platform image,
/// which no caller reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Index {
    /// Always 2.
    pub schema_version: u32,
    /// `application/vnd.oci.image.index.v1+json`.
    #[serde(default)]
    pub media_type: Option<String>,
    /// The listed manifests.
    pub manifests: Vec<Descriptor>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const EMPTY_SHA: &str =
        "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

    #[test]
    fn digest_of_empty_input_is_the_known_value() {
        assert_eq!(Digest::of(b"").as_str(), EMPTY_SHA);
        assert_eq!(Digest::of(b"").hex().len(), 64);
    }

    #[test]
    fn digest_parse_rejects_bad_forms() {
        for bad in [
            "sha256:ABC",
            "sha512:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            "sha256:E3B0C44298FC1C149AFBF4C8996FB92427AE41E4649B934CA495991B7852B855",
            "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b85",
            "",
        ] {
            assert!(Digest::parse(bad).is_err(), "{bad}");
        }
        assert!(Digest::parse(EMPTY_SHA).is_ok());
    }

    #[test]
    fn manifest_round_trips_and_ignores_unknown_fields() {
        let json = format!(
            r#"{{"schemaVersion":2,"mediaType":"{MEDIA_MANIFEST}","artifactType":"application/vnd.slopvac.plugin.data.v1",
            "config":{{"mediaType":"{MEDIA_EMPTY}","digest":"{EMPTY_SHA}","size":0,"future":1}},
            "layers":[{{"mediaType":"x","digest":"{EMPTY_SHA}","size":0,"annotations":{{"a":"b"}}}}],"extra":true}}"#
        );
        let m: Manifest = serde_json::from_str(&json).unwrap();
        assert_eq!(m.layers[0].annotations["a"], "b");
        assert_eq!(
            m.artifact_type.as_deref(),
            Some("application/vnd.slopvac.plugin.data.v1")
        );
    }

    // Recorded GHCR responses, 2026-12-01: the `latest` manifest of ghcr.io/slopvac/slopvac-revocations,
    // a referrers tag of ghcr.io/slopvac/oci-client-ci and the 0.9.0 index of ghcr.io/astral-sh/uv.
    const MANIFEST: &str = include_str!("../../tests/fixtures/recorded/ghcr-manifest.json");
    const REFERRERS: &str = include_str!("../../tests/fixtures/recorded/ghcr-referrers-index.json");
    const PLATFORMS: &str = include_str!("../../tests/fixtures/recorded/ghcr-platform-index.json");

    #[test]
    fn a_recorded_ghcr_manifest_decodes_and_drops_the_inline_config_data() {
        let raw: serde_json::Value = serde_json::from_str(MANIFEST).unwrap();
        assert_eq!(
            raw["config"]["data"], "e30=",
            "the recording holds a field the struct lacks"
        );
        let m: Manifest = serde_json::from_str(MANIFEST).unwrap();
        assert_eq!(m.schema_version, 2);
        assert_eq!(
            m.artifact_type.as_deref(),
            Some("application/vnd.slopvac.revocations.v1")
        );
        assert_eq!(m.config.media_type, "application/vnd.oci.empty.v1+json");
        assert_eq!(m.config.size, 2);
        let titles: Vec<&str> = m
            .layers
            .iter()
            .map(|l| l.annotations["org.opencontainers.image.title"].as_str())
            .collect();
        assert_eq!(titles, ["revocations.json", "revocations.json.minisig"]);
        assert!(m.subject.is_none());
        assert_eq!(
            m.annotations["org.opencontainers.image.source"],
            "https://github.com/slopvac/slopvac"
        );
    }

    #[test]
    fn a_recorded_ghcr_referrers_index_decodes_with_the_artifact_type() {
        let index: Index = serde_json::from_str(REFERRERS).unwrap();
        assert_eq!(
            index.media_type.as_deref(),
            Some("application/vnd.oci.image.index.v1+json")
        );
        assert_eq!(index.manifests.len(), 1);
        assert_eq!(
            index.manifests[0].artifact_type.as_deref(),
            Some("application/vnd.slopvac.ci.referrer.v1")
        );
    }

    #[test]
    fn a_recorded_multi_platform_index_decodes_and_drops_platform_and_index_annotations() {
        let raw: serde_json::Value = serde_json::from_str(PLATFORMS).unwrap();
        assert!(raw["annotations"].is_object() && raw["manifests"][0]["platform"].is_object());
        let index: Index = serde_json::from_str(PLATFORMS).unwrap();
        assert_eq!(index.schema_version, 2);
        assert_eq!(index.manifests.len(), 4);
        assert!(
            index
                .manifests
                .iter()
                .all(|d| d.media_type == "application/vnd.oci.image.manifest.v1+json")
        );
        assert_eq!(
            index.manifests[3].annotations["vnd.docker.reference.type"],
            "attestation-manifest"
        );
    }
}
