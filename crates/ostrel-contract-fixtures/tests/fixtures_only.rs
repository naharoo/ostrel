//! What a crate that takes the contract fixtures alone reaches, without starting a node.

use ostrel_contract_fixtures::{
    billing_contract, broadcast_contract, example_contract, shipping_contract,
};

#[test]
fn every_contract_fixture_holds_a_descriptor_set_and_the_content_hash_of_it() {
    let fixtures = [
        (
            example_contract::CONTENT_HASH,
            example_contract::DESCRIPTOR_SET,
        ),
        (
            billing_contract::CONTENT_HASH,
            billing_contract::DESCRIPTOR_SET,
        ),
        (
            shipping_contract::CONTENT_HASH,
            shipping_contract::DESCRIPTOR_SET,
        ),
        (
            broadcast_contract::CONTENT_HASH,
            broadcast_contract::DESCRIPTOR_SET,
        ),
    ];

    let described: Vec<(bool, bool)> = fixtures
        .iter()
        .map(|(hash, set)| (hash.starts_with("sha256:"), !set.is_empty()))
        .collect();

    assert_eq!(described, vec![(true, true); 4]);
}

#[test]
fn the_packages_the_fixtures_name_are_the_ones_their_contracts_declare() {
    assert_eq!(
        (
            example_contract::PACKAGE,
            shipping_contract::PACKAGE,
            broadcast_contract::PACKAGE
        ),
        ("acme.orders.v1", "acme.shipping.v1", "acme.broadcast.v1")
    );
}
