//! Public errors that pass fields into a catalog message: the right value goes into the right
//! slot. The wording itself belongs to the catalog and its registry audit.

use slopvac_update::fetch::FetchError;
use slopvac_update::pipeline::UpdateError;
use slopvac_update::verify::VerifyError;

#[test]
fn a_failed_download_names_its_asset_and_the_cause() {
    let text = UpdateError::Download {
        asset: "asset-sentinel.tar.gz".into(),
        source: FetchError::Network("cause-sentinel".into()),
    }
    .to_string();
    let asset = text.find("asset-sentinel.tar.gz").expect("names the asset");
    let cause = text.find("cause-sentinel").expect("names the cause");
    assert!(asset < cause, "{text}");
}

#[test]
fn a_wrong_release_names_the_expected_identity_before_the_signed_one() {
    let text = VerifyError::WrongRelease {
        expected: "expected-sentinel".into(),
        signed: "signed-sentinel".into(),
    }
    .to_string();
    let expected = text
        .find("expected-sentinel")
        .expect("names the expected identity");
    let signed = text
        .find("signed-sentinel")
        .expect("names the signed identity");
    assert!(expected < signed, "{text}");
}
