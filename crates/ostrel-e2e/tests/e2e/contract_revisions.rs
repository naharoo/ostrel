//! A responder that serves another revision of a contract than the one the cluster holds.

use ostrel_contract_fixtures::billing_contract::{DESCRIPTOR_SET, Invoices};
use ostrel_e2e::descriptors::Contract;
use ostrel_gateway_proto::ostrel::gateway::v1::{Register, RejectReason as WireReason};

use crate::session::{Answer, billing_registration, open, refusal, register};
use crate::support::{BILLING_PACKAGE, Test, cluster_serving_contracts};

fn registering(reg_ref: &str, contract: &Contract) -> Register {
    Register {
        ops: vec![Invoices::ISSUE.to_owned()],
        descriptor_set: contract.descriptor_set.clone(),
        descriptor_hash: contract.content_hash.clone(),
        ..billing_registration(reg_ref, "raw")
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_of_a_newer_additive_revision_and_one_of_an_older_compatible_revision_are_registered_and_one_that_breaks_the_contract_is_refused()
-> Test {
    let cluster = cluster_serving_contracts(2).await?;
    let original = Contract::of(DESCRIPTOR_SET)?;
    let additive = original.clone().with_rpc("Invoices", "Archive")?;
    let breaking =
        original
            .clone()
            .with_request_type("Invoices", "Issue", ".acme.billing.v1.Invoice")?;
    let mut session = open(&cluster.raw_client(0).await?).await?;

    let newer = register(&mut session, registering("newer", &additive)).await?;
    let pushed = cluster
        .push_everywhere(1, BILLING_PACKAGE, &additive.descriptor_set)
        .await?;
    let mut second = open(&cluster.raw_client(1).await?).await?;
    let older = register(&mut second, registering("older", &original)).await?;
    let incompatible = register(&mut second, registering("breaking", &breaking)).await?;

    assert!(
        matches!(newer, Answer::Registered(_)),
        "a responder that only adds to the cluster's revision is accepted"
    );
    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    assert!(
        matches!(older, Answer::Registered(_)),
        "a responder of the revision the cluster has since added to is accepted"
    );
    let (reg_ref, reason, violations) = refusal(incompatible)?;
    assert_eq!(
        (reg_ref.as_str(), reason),
        ("breaking", WireReason::IncompatibleContract)
    );
    assert_eq!(
        violations,
        vec![
            "as an older revision: RPC_TYPES_CHANGED at acme.billing.v1.Invoices/Issue: the request and response types changed from (acme.billing.v1.Invoice, acme.billing.v1.Invoice) to (acme.billing.v1.IssueRequest, acme.billing.v1.Invoice)".to_owned(),
            "as a newer revision: RPC_TYPES_CHANGED at acme.billing.v1.Invoices/Issue: the request and response types changed from (acme.billing.v1.IssueRequest, acme.billing.v1.Invoice) to (acme.billing.v1.Invoice, acme.billing.v1.Invoice)".to_owned(),
        ]
    );
    Ok(())
}
