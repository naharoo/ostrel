//! Nodes that die between the steps of a call, and reapers that race for the same expiry.

use std::time::Duration;

use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::node_config::Timing;
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_proto::ostrel::gateway::v1::{
    CallState as WireState, Executed as WireExecuted, OutcomeCode as WireCode,
};
use ostrel_sdk::{Executed, OutcomeCode};

use crate::support::{
    LONG_CALL, Test, accepted, cluster_serving_contracts, cluster_with, failed, invoice_of,
    issue_call, options, outcome_of, per_node, recorded, summed, triple,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_call_whose_admitting_node_dies_before_it_is_dispatched_is_dispatched_by_another_node_and_ends_ok()
-> Test {
    let mut cluster = cluster_serving_contracts(3).await?;
    let in_front_of_caller = Proxy::start(vec![cluster.data_address(0)]).await?;
    let responder = cluster.responder(1, "warehouse", 4)?;
    let caller = cluster.client_of(&in_front_of_caller.endpoint()).await?;
    cluster.until_serving(&caller).await?;
    let handle = accepted(&caller, issue_call("o-undispatched", LONG_CALL)?).await?;
    let started_before_the_death = responder.count("started o-undispatched");

    cluster.nodes[0].kill().await?;
    in_front_of_caller.point_at(vec![cluster.data_address(2)]);
    let dispatch_grace = cluster.timing().dispatch_grace;
    let reaper_interval = cluster.timing().reaper_interval;
    let completion = bounded(
        "the call ending",
        dispatch_grace + reaper_interval + GRACE,
        handle.result(),
    )
    .await?;

    assert_eq!(
        started_before_the_death, 0,
        "the call was dispatched before its node died"
    );
    assert_eq!(invoice_of(completion)?, invoice_number("o-undispatched"));
    assert_eq!(responder.count("started o-undispatched"), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_queued_on_a_node_that_dies_is_claimed_once_the_responder_has_a_credit_and_ends_ok()
-> Test {
    let mut cluster = cluster_with(ClusterOptions {
        timing: Timing {
            claim_grace: Duration::from_secs(30),
            heartbeat_interval: Duration::from_mins(2),
            lease_ttl: Duration::from_mins(6),
            ..Timing::default()
        },
        ..options(3)
    })
    .await?;
    let in_front_of_caller = Proxy::start(vec![cluster.data_address(0)]).await?;
    let mut responder = cluster.responder(1, "warehouse", 1)?;
    let caller = cluster.client_of(&in_front_of_caller.endpoint()).await?;
    cluster.until_serving(&caller).await?;
    let occupying = Behaviour::Gate("credit".to_owned()).order_id("occupying");
    let occupied = accepted(&caller, issue_call(&occupying, LONG_CALL)?).await?;
    responder
        .event("the credit taken", &format!("started {occupying}"), GRACE)
        .await?;
    let queued = accepted(&caller, issue_call("o-queued", LONG_CALL)?).await?;
    until("the call queued", GRACE, || async {
        let status = recorded(&cluster, 2, queued.call_id()).await.ok()?;
        (status.state() == WireState::Queued).then_some(())
    })
    .await?;

    cluster.nodes[0].kill().await?;
    in_front_of_caller.point_at(vec![cluster.data_address(2)]);
    responder.release("credit").await?;
    let served = bounded("the queued call ending", GRACE * 2, queued.result()).await?;
    let occupying_served = bounded("the first call ending", GRACE, occupied.result()).await?;

    assert_eq!(invoice_of(served)?, invoice_number("o-queued"));
    assert_eq!(invoice_of(occupying_served)?, invoice_number(&occupying));
    assert_eq!(responder.count("started o-queued"), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn three_nodes_reaping_one_lost_responder_make_one_transition_between_them() -> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::Hang.order_id("o-reaped");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    let Timing {
        lease_ttl,
        reaper_interval,
        ..
    } = cluster.timing();

    responder.kill().await?;
    let completion = bounded(
        "the call ending",
        lease_ttl + reaper_interval + GRACE,
        handle.result(),
    )
    .await?;
    let passes_when_ended = per_node(
        &cluster,
        "ostrel_backend_requests_seconds_count",
        &[("method", "claim_expired")],
    )
    .await?;
    until("every node reaping twice more", GRACE, || async {
        let passes = per_node(
            &cluster,
            "ostrel_backend_requests_seconds_count",
            &[("method", "claim_expired")],
        )
        .await
        .ok()?;
        passes
            .iter()
            .zip(&passes_when_ended)
            .all(|(now, then)| now - then >= 2.0)
            .then_some(())
    })
    .await?;

    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::ResponderLost, Executed::Unknown, "")
    );
    let status = recorded(&cluster, 2, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(
        triple(ended),
        (WireCode::ResponderLost, WireExecuted::Unknown, "")
    );
    assert_eq!(ended.attempts, 1);
    assert_eq!(
        summed(
            &cluster,
            "ostrel_reaper_claims_total",
            &[("kind", "attempt_lease")]
        )
        .await?,
        1.0,
        "one node claimed the lease that ran out"
    );
    assert_eq!(
        summed(
            &cluster,
            "ostrel_attempts_total",
            &[("outcome", "RESPONDER_LOST")]
        )
        .await?,
        1.0
    );
    assert_eq!(
        summed(
            &cluster,
            "ostrel_calls_total",
            &[("outcome", "RESPONDER_LOST")]
        )
        .await?,
        1.0
    );
    Ok(())
}
