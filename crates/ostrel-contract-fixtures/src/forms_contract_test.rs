use ostrel_gateway_proto::canonical_descriptor_set::canonicalize;
use ostrel_gateway_proto::identifiers::OpId;

use super::*;

#[test]
fn the_op_constants_of_the_contract_are_op_ids_of_its_package() {
    for op in [Bookings::BOOK, Bookings::HOLD, Bookings::AUDIT] {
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
    assert_eq!(canonical.content_hash().as_str(), CONTENT_HASH);
}

#[test]
fn the_next_revision_differs_from_the_first_and_is_canonical() {
    let canonical = canonicalize(NEXT_DESCRIPTOR_SET).expect("the next set is canonical");

    assert_eq!(canonical.as_bytes(), NEXT_DESCRIPTOR_SET);
    assert_ne!(NEXT_DESCRIPTOR_SET, DESCRIPTOR_SET);
}
