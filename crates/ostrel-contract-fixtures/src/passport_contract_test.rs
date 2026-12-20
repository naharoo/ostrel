use ostrel_gateway_proto::canonical_descriptor_set::{ContentHash, canonicalize};
use ostrel_gateway_proto::identifiers::OpId;

use super::*;

#[test]
fn every_op_of_the_contract_is_in_its_package() {
    for op in [
        Passports::GREET,
        Passports::RESERVE,
        Passports::STAMP,
        Passports::VOUCH,
    ] {
        assert_eq!(
            op.parse::<OpId>().expect("an op id").package().to_string(),
            PACKAGE,
            "{op}"
        );
    }
    assert_eq!(Passports::GREET, "acme.passport.v1.Passports/Greet");
    assert_eq!(Passports::RESERVE, "acme.passport.v1.Passports/Reserve");
    assert_eq!(Passports::STAMP, "acme.passport.v1.Passports/Stamp");
    assert_eq!(Passports::VOUCH, "acme.passport.v1.Passports/Vouch");
}

#[test]
fn the_embedded_descriptor_set_hashes_to_the_embedded_content_hash() {
    let canonical = canonicalize(DESCRIPTOR_SET).expect("the embedded set is canonical");

    assert_eq!(canonical.as_bytes(), DESCRIPTOR_SET);
    assert_eq!(
        canonical.content_hash(),
        &CONTENT_HASH
            .parse::<ContentHash>()
            .expect("the embedded content hash is a content hash")
    );
}

#[test]
fn the_contract_is_not_any_of_the_others() {
    assert_ne!(CONTENT_HASH, crate::example_contract::CONTENT_HASH);
    assert_ne!(CONTENT_HASH, crate::billing_contract::CONTENT_HASH);
    assert_ne!(CONTENT_HASH, crate::shipping_contract::CONTENT_HASH);
}
