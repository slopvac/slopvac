//! The test-only key that signs the signed seeds of the `plugin_index` target.
//!
//! `index::verify_index` checks the signature before anything else, so a fuzzed artifact never
//! reaches the checks after it with the compiled plugins key. The target also trusts the first
//! test key of `crates/slopvac-plugins/tests/it/signed_fixture/mod.rs`. Its secret key is in that
//! file and signs nothing outside this repository's tests, and the seeds named
//! `crates-plugins-signed-fixture-primary-*` carry statements that it signed. Mutating one
//! byte of a signed part breaks the signature, so the stages after it are reached by the
//! seeds as they are and by the floors that the target passes, not by fuzzed bodies.
//! `verify_index` also needs a revocation list before it reads anything, so the target passes
//! the signed empty list of [`test_revocations`].

use slopvac_plugins::index::IndexKey;
use slopvac_plugins::revoke::VerifiedRevocations;
use slopvac_plugins::sign::PublicKey;

/// `PRIMARY_PUBLIC` of `crates/slopvac-plugins/tests/it/signed_fixture/mod.rs`.
pub const TEST_PUBLIC_KEY: &str = "RWRxKYFmhTOTlF4dZfQiksjUwa9hMA1yuN35jOIAQKIimPtv5bjRXTEY";

/// The key of the test seeds, as a trusted index key.
///
/// # Panics
/// When [`TEST_PUBLIC_KEY`] is not a minisign public key.
#[must_use]
pub fn test_key() -> IndexKey {
    IndexKey::for_tests(PublicKey::from_base64(TEST_PUBLIC_KEY).expect("a minisign public key"))
}

/// A signed revocation list that revokes nothing, valid from 2026-11-01 to 2026-11-30 and signed by the test
/// key in place of the compiled release root (`fixtures/plugin-index-revocations-empty.json`
/// and `.minisig`). `verify_index` refuses without a list before it reads the signature, so
/// without one no input reaches any later stage.
///
/// # Panics
/// When the committed list does not verify against [`TEST_PUBLIC_KEY`].
#[must_use]
pub fn test_revocations() -> VerifiedRevocations {
    let root = PublicKey::from_base64(TEST_PUBLIC_KEY).expect("a minisign public key");
    let minisig = include_str!("../fixtures/plugin-index-revocations-empty.minisig");
    VerifiedRevocations::for_tests(
        include_bytes!("../fixtures/plugin-index-revocations-empty.json"),
        minisig,
        &root,
    )
    .expect("the committed list verifies")
}

#[cfg(test)]
mod tests {
    use slopvac_plugins::index::{IndexArtifact, IndexFloor, SignedIndexError, verify_index};
    use slopvac_plugins::oci::Manifest;

    use super::*;
    use crate::bundle::Bundle;

    const EMPTY: &[u8] =
        include_bytes!("../seeds/plugin_index/crates-plugins-signed-fixture-primary-empty");
    const ONE: &[u8] = include_bytes!(
        "../seeds/plugin_index/crates-plugins-signed-fixture-primary-one-data-plugin"
    );
    const OTHER_SIGNER: &[u8] =
        include_bytes!("../seeds/plugin_index/crates-plugins-signed-fixture-secondary-empty");

    fn verify(
        seed: &[u8],
        key: &IndexKey,
        floor: Option<&IndexFloor>,
    ) -> Result<(), SignedIndexError> {
        let bundle = Bundle::decode(seed);
        let manifest: Manifest =
            serde_json::from_slice(bundle.get("manifest").expect("manifest")).expect("manifest");
        let minisig = String::from_utf8_lossy(bundle.get("minisig").expect("minisig"));
        let artifact = IndexArtifact {
            manifest: &manifest,
            statement: bundle.get("statement").expect("statement"),
            minisig: &minisig,
            document: bundle.get("document").expect("document"),
        };
        verify_index(&artifact, key, "ghcr.io", floor, Some(&test_revocations())).map(drop)
    }

    #[test]
    fn the_signed_seeds_pass_every_stage_with_the_test_key() {
        assert!(verify(EMPTY, &test_key(), None).is_ok());
        assert!(verify(ONE, &test_key(), None).is_ok());
        let low = IndexFloor::new("1.0.0", "2026-01-01T00:00:00Z");
        assert!(verify(EMPTY, &test_key(), Some(&low)).is_ok());
    }

    #[test]
    fn a_seed_reaches_the_rollback_and_document_stages() {
        // The statement is for 1.0.0, so a higher floor is the first failing stage after the
        // signature, and a changed document is the one after the floor.
        let high = IndexFloor::new("9.0.0", "2099-01-01T00:00:00Z");
        assert!(matches!(
            verify(EMPTY, &test_key(), Some(&high)),
            Err(SignedIndexError::Rollback(_))
        ));
        let mut changed = EMPTY.to_vec();
        let at = changed.len() - 3;
        changed[at] ^= 1;
        assert!(matches!(
            verify(&changed, &test_key(), None),
            Err(SignedIndexError::Layout(_) | SignedIndexError::Document(_))
        ));
    }

    #[test]
    fn another_signer_and_the_compiled_key_are_refused() {
        assert!(verify(OTHER_SIGNER, &test_key(), None).is_err());
        let compiled = IndexKey::compiled().expect("the compiled key");
        assert!(verify(EMPTY, &compiled, None).is_err());
    }
}
