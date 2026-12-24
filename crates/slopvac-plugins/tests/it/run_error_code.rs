//! `RunError::push_failed` reports the code that its caller passes.

use slopvac_plugins::RunError;
use slopvac_plugins::publish::PushError;

#[test]
fn push_failed_keeps_a_registered_code_from_another_catalog() {
    for code in ["registry-write-denied", "config-invalid-value"] {
        let e = RunError::push_failed(&PushError::WriteDenied, code);
        assert_eq!(e.code(), code);
    }
}
