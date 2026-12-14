//! Drift pins: each target checks once per process, on its first input, that the shipped
//! constants it relies on equal the literals that the contract states. A changed shipped
//! value then fails every campaign run at its first input. Each literal cites its source.

use std::sync::Once;

/// The output and request budgets of `docs/contract/plugin-protocol.md:316-320`, against the
/// constants of `slopvac-extract`.
///
/// # Panics
/// When a shipped budget differs from its contract value.
pub fn extract_budgets() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        use slopvac_extract as x;
        assert_eq!(x::MAX_SEGMENTS, 1_000_000, "segments");
        assert_eq!(x::MAX_PART_CHARS, 1024, "part");
        assert_eq!(x::MAX_LOCATOR_CHARS, 1024, "locator");
        assert_eq!(x::MAX_ESCAPED_LOCATOR_CHARS, 3072, "escaped locator");
        assert_eq!(x::MAX_TEXT_BYTES, 33_554_432, "text");
        assert_eq!(x::MAX_IN_FLIGHT_BYTES, 67_108_864, "in-flight");
        assert_eq!(x::MAX_ROLE_CHARS, 64, "role");
        assert_eq!(x::MAX_MEDIA_TYPE_CHARS, 1024, "media type");
        assert_eq!(x::MAX_BUDGET_LIMIT, 9_007_199_254_740_991, "2^53 - 1");
    });
}

/// The terms file cap, 1 MiB: `docs/contract/policies.md` section 1.9.
///
/// # Panics
/// When the shipped cap differs.
pub fn terms_file_cap() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| assert_eq!(slopvac_terms::MAX_TERMS_FILE_BYTES, 1_048_576));
}

/// The sink limits of `slopvac-diagrams`: `docs/contract/threat-model.md:244`. The PNG and
/// inflate caps have no public constant; the unit tests pin them.
///
/// # Panics
/// When a shipped limit differs.
pub fn diagram_sink() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        assert_eq!(slopvac_diagrams::MAX_FRAGMENTS, 100_000, "fragments");
        assert_eq!(slopvac_diagrams::MAX_RETAINED_BYTES, 16_777_216, "retained");
        assert_eq!(slopvac_diagrams::MAX_IDENT_CHARS, 128, "identifier");
    });
}

/// The office extraction deadline, 30 s (`docs/contract/plugin-protocol.md` section 6.3), and
/// the output budgets, and the shipped reader limits through `office::default_limits_match`.
///
/// # Panics
/// When a shipped value differs.
pub fn office() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        assert_eq!(
            slopvac_extract::EXTRACT_DEADLINE,
            std::time::Duration::from_secs(30)
        );
        assert_eq!(slopvac_extract::DEADLINE_BUDGET, "deadline");
        assert!(
            crate::office::default_limits_match(),
            "the default reader limits are not the contract values"
        );
    });
    extract_budgets();
}

/// The migrate nesting limit (32 levels, `crates/slopvac-migrate/src/nesting.rs:27`) has no
/// public constant, so a config of 32 levels must be read and one of 33 refused.
///
/// # Panics
/// When the limit differs.
pub fn migrate_nesting() {
    static ONCE: Once = Once::new();
    ONCE.call_once(crate::migrate::assert_nesting_limit);
}

/// The claims work allowance has no public constant: a refusal must name 16,000,000 steps and
/// 32 for each segment. It takes about a second, so it runs once on the first input.
///
/// # Panics
/// When the allowance differs.
pub fn claims_work() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        if let Err(message) = crate::claims::work_allowance_probe(4_000) {
            panic!("the claims work allowance drifted: {message}");
        }
    });
}
