//! A call to a group one of the admitting node's own Sessions serves is handed to that Session in the step of
//! its dispatch, and a Session that stopped taking calls is no longer handed any.

use ostrel_contract_fixtures::billing_contract::Invoices;
use ostrel_e2e::cluster::ClaimsSettled;
use ostrel_e2e::frame_relay::{Direction, FrameRelay, Rpc};
use ostrel_e2e::metrics;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};

use crate::support::{
    LONG_CALL, Test, accepted, cluster_claiming_only_when_asked, cluster_serving_contracts,
    invoice_of, issue_call,
};

/// What a node counted of the calls it dispatched for `Invoices/Issue`: those it handed to a Session of its own
/// and those it queued.
async fn dispatched(
    cluster: &ostrel_e2e::cluster::Cluster,
    node: usize,
) -> Result<(f64, f64), Box<dyn std::error::Error>> {
    let samples = metrics::parse(&cluster.node(node).metrics().await?);
    let op = [("op", Invoices::ISSUE)];
    Ok((
        metrics::sum(&samples, "ostrel_dispatch_local_total", &op),
        metrics::sum(&samples, "ostrel_dispatch_remote_total", &op),
    ))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_to_a_group_registered_on_its_own_node_is_dispatched_locally_and_completes() -> Test
{
    let cluster = cluster_claiming_only_when_asked(1).await?;
    let responder = cluster.responder(0, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    cluster.until_credits_advertised(Invoices::ISSUE, 1).await?;
    cluster
        .until_claims_settled(0, Invoices::ISSUE, 2, &ClaimsSettled::default())
        .await?;

    let handle = accepted(&caller, issue_call("o-local", LONG_CALL)?).await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert_eq!(invoice_of(completion)?, invoice_number("o-local"));
    responder.exactly("started o-local", 1).await?;
    assert_eq!(
        dispatched(&cluster, 0).await?,
        (1.0, 0.0),
        "one call, counted once, as handed over and not as queued"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_to_a_group_registered_on_another_node_is_queued_and_counted_so() -> Test {
    let cluster = cluster_serving_contracts(2).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    cluster.until_credits_advertised(Invoices::ISSUE, 1).await?;

    let handle = accepted(&caller, issue_call("o-remote", LONG_CALL)?).await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert_eq!(invoice_of(completion)?, invoice_number("o-remote"));
    assert_eq!(dispatched(&cluster, 0).await?, (0.0, 1.0));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_that_drains_is_handed_no_further_call_by_its_node_whatever_credit_the_backend_lists()
-> Test {
    let cluster = cluster_serving_contracts(2).await?;
    let relay = FrameRelay::start(vec![cluster.data_address(0)]).await?;
    let draining = cluster.responder_through(&relay.endpoint(), 0, "warehouse", 2)?;
    let other = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    draining.until_ready(GRACE).await?;
    other.until_ready(GRACE).await?;
    cluster.until_credits_advertised(Invoices::ISSUE, 2).await?;
    let held = Behaviour::Gate("held".to_owned()).order_id("o-held");
    let _first = accepted(&caller, issue_call(&held, LONG_CALL)?).await?;
    draining
        .event("the handler starting", &format!("started {held}"), GRACE)
        .await?;
    assert_eq!(
        dispatched(&cluster, 0).await?,
        (1.0, 0.0),
        "the first call went to the Session of its own node"
    );

    draining.terminate()?;
    relay
        .until_count(
            "the node answering the drain",
            Rpc::Session,
            Direction::ToClient,
            "Drained",
            1,
            GRACE,
        )
        .await?;
    let answered = Behaviour::Answer.order_id("o-after-drain");
    let second = accepted(&caller, issue_call(&answered, LONG_CALL)?).await?;
    let completion = bounded("the call ending", GRACE, second.result()).await?;

    assert_eq!(invoice_of(completion)?, invoice_number(&answered));
    other.exactly(&format!("started {answered}"), 1).await?;
    assert!(!draining.has_reported(&format!("started {answered}")));
    assert_eq!(
        dispatched(&cluster, 0).await?,
        (1.0, 1.0),
        "the second call was queued, for the draining Session holds no seat"
    );
    Ok(())
}
