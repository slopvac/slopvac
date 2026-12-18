//! A small OCI distribution client over blocking `ureq`, no async runtime.
//!
//! Scope: pull and push of artifacts, referrers with the tag-schema fallback and
//! tag listing, against GHCR and any compliant registry. Limits and behaviours
//! follow the threat model (`docs/contract/threat-model.md`, section 6.4):
//!
//! - manifests and indexes are capped at 4 MiB, blobs at the descriptor size and
//!   256 MiB, and every blob is hashed while it streams;
//! - redirects are followed by hand, at most 5, over HTTPS only, and
//!   `Authorization` is dropped when the host changes. Plain HTTP exists only in
//!   the `#[doc(hidden)]` test constructor `Client::with_loopback_http_for_tests`;
//! - a token `realm` must be HTTPS on the registry's exact origin (scheme, host and
//!   port) or on a token service listed for that registry (Docker Hub's
//!   `auth.docker.io`), and cached tokens are keyed by registry origin and scope;
//! - TLS uses rustls with the platform verifier and has no switch to turn it off.

mod auth;
mod client;
mod http;
mod process;
mod reference;
mod types;

pub use auth::{
    Anonymous, Challenge, Credential, CredentialSource, DefaultCredentials, EnvCredentials,
    RegistryEnv, registry_env_key,
};
pub(crate) use client::manifest_within_cap;
pub use client::{Client, Fetched, HelperFallback};
pub(crate) use process::Contained;
pub use reference::{Reference, Target};
pub(crate) use reference::{valid_registry, valid_tag};
pub use types::{
    Descriptor, Digest, Index, MAX_BLOB_BYTES, MAX_MANIFEST_BYTES, MEDIA_EMPTY, MEDIA_INDEX,
    MEDIA_MANIFEST, Manifest,
};

use slopvac_messages::Catalog;
use thiserror::Error;

use crate::messages::transport::{self as messages, TransportMessage};

/// Redirects followed per request.
pub const MAX_REDIRECTS: usize = 5;

/// Everything that can go wrong in the OCI client. URLs in messages carry no
/// credentials or query strings.
#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum OciError {
    /// A reference, digest or descriptor is malformed.
    #[error("{}", messages::oci_invalid(.0))]
    Invalid(String),
    /// The transport failed.
    #[error("{}", messages::oci_network(.url, .message))]
    Network {
        /// Redacted URL.
        url: String,
        /// What failed.
        message: String,
    },
    /// The URL would send data over plain HTTP or to a host the rules forbid.
    #[error("{}", messages::oci_insecure_url(.0))]
    InsecureUrl(String),
    /// A redirect broke a rule.
    #[error("{}", messages::oci_bad_redirect(.url, .why))]
    BadRedirect {
        /// Redacted URL.
        url: String,
        /// The rule.
        why: String,
        /// Raw bytes read from the socket before the refusal, for callers that
        /// keep a shared byte budget. Zero when nothing was read.
        wire_bytes: u64,
    },
    /// The token realm is not on the registry's origin or a listed token service.
    #[error("{}", messages::oci_realm_rejected(.0))]
    RealmRejected(String),
    /// Credentials could not be read.
    #[error("{}", messages::oci_credential(.0))]
    Credential(String),
    /// A credential helper exists only in a directory that is not trusted.
    #[error("{}", messages::helper_untrusted(.program, .dir))]
    HelperUntrusted {
        /// The helper program name.
        program: String,
        /// The directory that holds it, already redacted for display: relative
        /// to the project, or `<external>/<directory name>` outside it.
        dir: String,
    },
    /// A credential helper was not run because the project directory is unknown,
    /// so slopvac cannot tell whether the helper lies inside it.
    #[error("{}", messages::helper_project_unknown(.0))]
    HelperProjectUnknown(String),
    /// The registry answered 401 or 403. A private or missing package looks like this on GHCR.
    #[error("{}", messages::oci_denied(.0))]
    Denied(String),
    /// The token endpoint answered 401 or 403 to a request that carried a login. Only this
    /// case lets the default index retry once without the login.
    #[error("{}", messages::oci_denied(.0))]
    LoginDenied(String),
    /// The registry has no such object.
    #[error("{}", messages::oci_not_found(.0))]
    NotFound(String),
    /// Another status than expected.
    #[error("{}", messages::oci_status(*.status, .url))]
    Status {
        /// HTTP status.
        status: u16,
        /// Redacted URL.
        url: String,
    },
    /// A body is larger than the limit.
    #[error("{}", messages::oci_too_large(.what, *.limit))]
    TooLarge {
        /// What was read.
        what: String,
        /// The limit.
        limit: u64,
    },
    /// A blob or manifest does not hash to its digest.
    #[error("{}", messages::oci_digest_mismatch(.expected, .actual))]
    DigestMismatch {
        /// From the descriptor or reference.
        expected: String,
        /// Computed.
        actual: String,
    },
    /// A blob has another length than its descriptor says.
    #[error("{}", messages::oci_size_mismatch(*.expected, *.actual))]
    SizeMismatch {
        /// From the descriptor.
        expected: u64,
        /// Received.
        actual: u64,
    },
    /// A manifest media type the client does not accept.
    #[error("{}", messages::oci_media_type(.0))]
    UnsupportedMediaType(String),
}

/// Strip userinfo, query and fragment from a URL for messages.
pub(crate) fn redact_url(url: &str) -> String {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let rest = match rest.split_once('/') {
        Some((auth, path)) => format!("{}/{path}", auth.rsplit('@').next().unwrap_or(auth)),
        None => rest.rsplit('@').next().unwrap_or(rest).to_owned(),
    };
    if scheme.is_empty() {
        rest
    } else {
        format!("{scheme}://{rest}")
    }
}

/// Show a request URL in a message. A URL that the client built from the reference shows as
/// [`redact_url`] gives it. A URL whose path a registry chose (a token realm, a redirect target,
/// an upload location or the next page of a list) shows only its scheme and authority, with the
/// path as `/...`, because a message carries no text that a registry controls (policies section
/// 1.7). A URL that does not parse shows as a fixed phrase.
pub(crate) fn shown_url(url: &str, from_registry: bool) -> String {
    if !from_registry {
        return redact_url(url);
    }
    match http::host_of(url) {
        Some((scheme, authority)) => format!("{scheme}://{authority}/..."),
        None => messages::TransportPhrase::OciUrlWithheld
            .as_static()
            .to_owned(),
    }
}

/// The media types a message may name. Each is a fixed string, so naming it quotes nothing a
/// registry chose; any other `Content-Type` or `mediaType` shows as `unknown`.
const SHOWN_MEDIA_TYPES: &[&str] = &[
    MEDIA_MANIFEST,
    MEDIA_INDEX,
    MEDIA_EMPTY,
    "application/vnd.docker.distribution.manifest.v2+json",
    "application/vnd.docker.distribution.manifest.list.v2+json",
    "application/vnd.docker.distribution.manifest.v1+json",
    "application/vnd.docker.distribution.manifest.v1+prettyjws",
    "application/json",
    "application/octet-stream",
    "text/html",
    "text/plain",
];

impl OciError {
    /// [`OciError::UnsupportedMediaType`] for `media_type`, `None` when the response named no
    /// type. A type outside [`SHOWN_MEDIA_TYPES`] is not quoted.
    pub(crate) fn media_type(media_type: Option<&str>) -> Self {
        let shown = match media_type {
            None => messages::TransportPhrase::OciMediaNone.as_static(),
            Some(t) => SHOWN_MEDIA_TYPES
                .iter()
                .copied()
                .find(|known| *known == t)
                .unwrap_or(messages::TransportPhrase::OciMediaUnknown.as_static()),
        };
        Self::UnsupportedMediaType(shown.to_owned())
    }
}

impl OciError {
    /// The stable error code of the contract (policies.md, section 3.5), where
    /// one exists.
    #[must_use]
    pub fn code(&self) -> Option<&'static str> {
        match self {
            Self::HelperUntrusted { .. } => Some(
                TransportMessage::HelperUntrusted {
                    program: String::new(),
                    dir: String::new(),
                }
                .code(),
            ),
            Self::HelperProjectUnknown(_) => Some(
                TransportMessage::HelperProjectUnknown {
                    program: String::new(),
                }
                .code(),
            ),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{OciError, redact_url, shown_url};

    #[test]
    fn a_url_the_registry_chose_shows_only_its_origin() {
        assert_eq!(
            shown_url(
                "https://u:p@Cdn.Example:8443/LEAKME/blob?sig=LEAKME#LEAKME",
                true
            ),
            "https://cdn.example:8443/..."
        );
        assert_eq!(
            shown_url("https://ghcr.io/v2/a/b/blobs/x", false),
            "https://ghcr.io/v2/a/b/blobs/x"
        );
        assert_eq!(
            shown_url("not a url LEAKME", true),
            "a URL that does not parse"
        );
    }

    #[test]
    fn only_a_listed_media_type_is_named() {
        for (given, shown) in [
            (Some("text/html"), "text/html"),
            (Some(super::MEDIA_MANIFEST), super::MEDIA_MANIFEST),
            (Some("application/LEAKME"), "unknown"),
            (None, "none"),
        ] {
            assert_eq!(
                OciError::media_type(given),
                OciError::UnsupportedMediaType(shown.to_owned())
            );
        }
    }

    #[test]
    fn redaction_strips_userinfo_query_and_fragment() {
        assert_eq!(
            redact_url("https://user:pw@ghcr.io/v2/a/b?token=abc#x"),
            "https://ghcr.io/v2/a/b"
        );
        assert_eq!(redact_url("https://u:p@host"), "https://host");
        assert_eq!(redact_url("https://ghcr.io/token"), "https://ghcr.io/token");
    }
}
