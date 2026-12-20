use ostrel_contract_fixtures::billing_contract::DESCRIPTOR_SET;

use super::*;
use crate::descriptors::Contract;

#[test]
fn the_billing_contract_of_the_acceptance_declares_a_wait_of_thirty_seconds_for_a_responder_within_a_timeout_of_sixty()
 {
    let revised = Contract::of(&waiting_for_a_responder().expect("the billing contract revises"))
        .expect("the revised contract canonicalises");

    let options = revised
        .op_options("Invoices", "Issue")
        .expect("the op is still there");

    assert_eq!(
        (
            options.wait_for_responder.as_deref(),
            options.timeout.as_deref()
        ),
        (Some("30s"), Some("60s"))
    );
}

#[test]
fn the_revision_changes_nothing_else_of_the_op() {
    let original = Contract::of(DESCRIPTOR_SET)
        .and_then(|contract| contract.op_options("Invoices", "Issue"))
        .expect("the billing contract declares the op");
    let revised = Contract::of(&waiting_for_a_responder().expect("the billing contract revises"))
        .and_then(|contract| contract.op_options("Invoices", "Issue"))
        .expect("the revised contract declares the op");

    assert_eq!(
        ostrel_gateway_proto::ostrel::OpOptions {
            wait_for_responder: None,
            timeout: None,
            ..revised
        },
        original
    );
}
