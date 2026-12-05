use ostrel_proto::canonical_descriptor_set::canonicalize;
use ostrel_testkit::billing_contract::{CONTENT_HASH, DESCRIPTOR_SET};

use super::*;

#[test]
fn a_contract_that_was_not_changed_keeps_the_hash_it_was_generated_with() {
    let same = Contract::of(DESCRIPTOR_SET).expect("the billing contract canonicalises");

    assert_eq!(same.content_hash, CONTENT_HASH);
}

#[test]
fn a_contract_with_one_more_rpc_has_another_hash_and_the_hash_of_the_bytes_it_carries() {
    let changed = Contract::of(DESCRIPTOR_SET)
        .and_then(|contract| contract.with_rpc("Invoices", "Archive"))
        .expect("the billing contract has an Invoices service");

    assert_ne!(changed.content_hash, CONTENT_HASH);
    let rehashed = canonicalize(&changed.descriptor_set).expect("the bytes canonicalise");
    assert_eq!(rehashed.content_hash().as_str(), changed.content_hash);
    assert_eq!(rehashed.as_bytes(), changed.descriptor_set.as_slice());
}

#[test]
fn a_contract_whose_rpc_takes_another_request_has_another_hash() {
    let changed = Contract::of(DESCRIPTOR_SET)
        .and_then(|contract| {
            contract.with_request_type("Invoices", "Issue", ".acme.billing.v1.Invoice")
        })
        .expect("the billing contract has an Invoices/Issue rpc");

    assert_ne!(changed.content_hash, CONTENT_HASH);
}

#[test]
fn a_service_the_contract_does_not_have_is_named_in_the_error() {
    let refused =
        Contract::of(DESCRIPTOR_SET).and_then(|contract| contract.with_rpc("Nobody", "Do"));

    assert_eq!(
        refused.expect_err("no such service").to_string(),
        "the contract has no service `Nobody`"
    );
}

#[test]
fn an_rpc_the_contract_does_not_have_is_named_in_the_error() {
    let refused = Contract::of(DESCRIPTOR_SET).and_then(|contract| {
        contract.with_request_type("Invoices", "Nothing", ".acme.billing.v1.Invoice")
    });

    assert_eq!(
        refused.expect_err("no such rpc").to_string(),
        "the contract has no rpc `Invoices/Nothing`"
    );
}

#[test]
fn bytes_that_are_no_descriptor_set_are_refused() {
    let refused = Contract::of(&[0xff, 0xff]);

    assert_eq!(
        refused.expect_err("garbage").to_string(),
        "descriptor set does not decode as a google.protobuf.FileDescriptorSet"
    );
}
