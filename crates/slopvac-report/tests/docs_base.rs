//! A build from the checkout embeds the published docs address from `docs/site.toml`, in every
//! profile. `build.rs` reads the file whatever the profile, so a `release` or `dist` build, the
//! one cargo-dist publishes, links rules to the same site as a test build.
//! `cargo nextest run -p slopvac-report --cargo-profile dist --test docs_base` runs this
//! check against the release settings.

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

/// The build script must not tie the address to a profile: a check that reads `PROFILE`,
/// `OPT_LEVEL` or `DEBUG` could drop it from the release build alone, which no test build sees.
#[test]
fn the_build_script_reads_the_site_file_in_every_profile() {
    let script = include_str!("../build.rs");
    for var in ["PROFILE", "OPT_LEVEL", "\"DEBUG\"", "debug_assertions"] {
        assert!(!script.contains(var), "build.rs reads {var}");
    }
    let site = include_str!("../../../docs/site.toml");
    assert!(
        site.lines()
            .any(|l| l.trim() == format!("site_url = \"{SITE_URL}\"")),
        "docs/site.toml sets site_url to {SITE_URL}"
    );
}
