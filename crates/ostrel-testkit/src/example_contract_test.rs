use ostrel_proto::canonical_descriptor_set::{ContentHash, canonicalize};
use ostrel_proto::identifiers::OpId;

use super::*;

#[test]
fn every_op_constant_of_the_contract_is_an_op_id() {
    for constant in [
        Orders::CREATE,
        Orders::CANCEL,
        Orders::RESERVE,
        Orders::TRACK,
        Orders::MOVE,
        Quotes::CREATE,
        Quotes::PRICE,
    ] {
        assert!(
            constant.parse::<OpId>().is_ok(),
            "`{constant}` is no op id: {:?}",
            constant.parse::<OpId>()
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
fn the_runtime_the_stub_requires_is_the_sdk_it_is_compiled_against() {
    assert_eq!(REQUIRED_RUNTIME, format!("^{}", ostrel_sdk::SDK_VERSION));
}
