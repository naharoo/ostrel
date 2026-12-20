use ostrel_gateway_proto::canonical_descriptor_set::{ContentHash, canonicalize};
use ostrel_gateway_proto::identifiers::OpId;

use super::*;

const OPS: [&str; 6] = [
    Notices::ANNOUNCE,
    Notices::PROBE,
    Notices::CONFIRM,
    Notices::REPLICATE,
    Notices::REMIND,
    Notices::ALERT,
];

#[test]
fn the_op_constants_of_the_contract_are_op_ids_of_its_package() {
    for op in OPS {
        assert_eq!(
            op.parse::<OpId>().expect("an op id").package().to_string(),
            PACKAGE,
            "{op}"
        );
    }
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
fn the_contract_is_none_of_the_others() {
    for other in [
        crate::example_contract::CONTENT_HASH,
        crate::billing_contract::CONTENT_HASH,
        crate::shipping_contract::CONTENT_HASH,
    ] {
        assert_ne!(CONTENT_HASH, other);
    }
}
