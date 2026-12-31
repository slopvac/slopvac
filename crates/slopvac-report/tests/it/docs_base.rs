//! A build from the checkout embeds the published docs address from `docs/site.toml`. This is a
//! smoke test of the checkout build, not evidence for a release: the merge queue's release build
//! (`.github/workflows/release-build.yml`) runs the binary of each cargo-dist archive through
//! `scripts/ci/check_release_docs_base.py` before it is uploaded, attested or signed.

use slopvac_report::RenderOptions;

/// The published docs address: `site_url` in `docs/site.toml`.
const SITE_URL: &str = "https://slopvac.dev/";

#[test]
fn a_build_from_the_checkout_embeds_the_published_docs_address() {
    assert_eq!(
        RenderOptions::default().docs_base.as_deref(),
        Some(SITE_URL)
    );
}
