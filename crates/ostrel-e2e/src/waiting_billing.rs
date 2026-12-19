//! The billing contract as the acceptance of the example manifests pushes it.

use ostrel_contract_fixtures::billing_contract::DESCRIPTOR_SET;

use crate::descriptors::{Contract, ContractError};

/// How long a call to `Invoices/Issue` waits for a Responder when none has a session: longer than the longest a
/// Responder takes to open a session again after its node moved it.
const WAIT: &str = "30s";
/// The timeout of the op, which the control port requires to exceed its wait; the acceptance caller's own.
const TIMEOUT: &str = "60s";

/// The descriptor set of the billing contract whose `Invoices/Issue` declares a wait for a Responder (and the
/// timeout that makes room for it), which is how
/// a call rides through the moment a rolling restart leaves its Responder without a session.
///
/// # Errors
///
/// The contract the testkit carries cannot be revised.
pub fn waiting_for_a_responder() -> Result<Vec<u8>, ContractError> {
    Contract::of(DESCRIPTOR_SET)?
        .with_op_options("Invoices", "Issue", |options| {
            options.wait_for_responder = Some(WAIT.to_owned());
            options.timeout = Some(TIMEOUT.to_owned());
        })
        .map(|revised| revised.descriptor_set)
}

#[cfg(test)]
#[path = "waiting_billing_test.rs"]
mod waiting_billing_test;
