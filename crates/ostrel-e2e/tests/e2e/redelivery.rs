//! An at-least-once call survives the responder that held its attempt: the attempt whose lease ends is
//! redelivered at once to the group. Executions are counted by what the handlers recorded.

use std::time::Duration;

use ostrel_backend::types::ExpiryKind;
use ostrel_e2e::node_config::Timing;
use ostrel_e2e::wait::until;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_proto::ostrel::gateway::v1::CallState as WireState;
use ostrel_proto::ostrel::gateway::v1::{Executed as WireExecuted, OutcomeCode as WireCode};
use ostrel_sdk::Completion;
use ostrel_testkit::example_contract::pb;
use prost::Message as _;

use crate::support::{
    FIRST_BACKOFF, LEASE_TTL, LONG_CALL, LONGEST_CALL, Test, accepted, cluster_with, create_call,
    options, outcome_of, recorded, retry_policy, retrying, summed, triple, watching_reapers,
};

const REAPER_CLAIMS: &str = "ostrel_reaper_claims_total";
const RETRY_DUE: &[(&str, &str)] = &[("kind", "retry_due")];
const ATTEMPT_LEASE: &[(&str, &str)] = &[("kind", "attempt_lease")];

#[tokio::test(flavor = "multi_thread")]
async fn a_killed_responders_at_least_once_call_is_redelivered_at_once_and_ends_ok_with_two_attempts()
-> Test {
    let cluster = cluster_with(options(1)).await?;
    let mut lost = cluster.responder(0, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("redelivered");
    let handle = accepted(&caller, create_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id();
    let started = format!("started {order}");
    lost.event("the first attempt starting", &started, GRACE)
        .await?;
    let mut standby = cluster.responder(0, "warehouse", 1)?;
    let Timing {
        lease_ttl,
        reaper_interval,
        ..
    } = cluster.timing();

    lost.kill().await?;
    standby
        .event(
            "the redelivered attempt starting",
            &started,
            lease_ttl + reaper_interval + GRACE,
        )
        .await?;
    standby.release("held").await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    let Completion::Response(payload) = completion else {
        return Err(format!("the call was expected to answer: {completion:?}").into());
    };
    assert_eq!(
        pb::CreateOrderResponse::decode(payload.as_slice())?.order_id,
        order
    );
    let status = recorded(&cluster, 0, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 2);
    lost.exactly(&started, 1).await?;
    standby.exactly(&started, 1).await?;
    assert!(
        summed(&cluster, REAPER_CLAIMS, ATTEMPT_LEASE).await? >= 1.0,
        "the lost lease was claimed by a reaper"
    );
    assert_eq!(
        summed(&cluster, REAPER_CLAIMS, RETRY_DUE).await?,
        0.0,
        "a redelivery waits for no backoff, so no retry came due"
    );
    Ok(())
}

async fn until_backing_off(
    cluster: &ostrel_e2e::cluster::Cluster,
    call_id: ostrel_proto::identifiers::CallId,
) -> Result<(), Box<dyn std::error::Error>> {
    until("the call backing off", GRACE, || async {
        let status = recorded(cluster, 0, call_id).await.ok()?;
        (status.state() == WireState::Backoff).then_some(())
    })
    .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_whose_redeliveries_are_used_up_waits_in_backoff_before_its_next_attempt() -> Test {
    let cluster = cluster_with(watching_reapers(retrying(3, retry_policy()))).await?;
    let mut first = cluster.responder(0, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("exhausted");
    let started = format!("started {order}");
    let handle = accepted(&caller, create_call(&order, LONGEST_CALL / 12 * 11)?).await?;
    let call_id = handle.call_id();
    first
        .event("the first attempt starting", &started, GRACE)
        .await?;

    first.kill().await?;
    cluster
        .advance_clock(LEASE_TTL + Duration::from_secs(1))
        .await?;
    let mut second = cluster.responder(1, "warehouse", 1)?;
    second
        .event("the redelivered attempt starting", &started, GRACE)
        .await?;
    second.kill().await?;
    cluster
        .advance_clock(LEASE_TTL + Duration::from_secs(1))
        .await?;
    until_backing_off(&cluster, call_id).await?;
    let mut third = cluster.responder(2, "warehouse", 1)?;
    cluster.until_serving(&caller).await?;
    cluster.until_reapers_passed(ExpiryKind::RetryDue).await?;
    let waiting = recorded(&cluster, 0, call_id).await?;
    let started_while_waiting = third.settled_count(&started).await?;
    cluster.advance_clock(FIRST_BACKOFF).await?;
    third.event("the retry starting", &started, GRACE).await?;
    third.release("held").await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert_eq!(waiting.state(), WireState::Backoff);
    assert_eq!(started_while_waiting, 0);
    third.exactly(&started, 1).await?;
    let Completion::Response(payload) = completion else {
        return Err(format!("the call was expected to answer: {completion:?}").into());
    };
    assert_eq!(
        pb::CreateOrderResponse::decode(payload.as_slice())?.order_id,
        order
    );
    let status = recorded(&cluster, 0, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 3);
    first.exactly(&started, 1).await?;
    second.exactly(&started, 1).await?;
    assert!(
        summed(&cluster, REAPER_CLAIMS, RETRY_DUE).await? >= 1.0,
        "the third attempt was a retry that came due"
    );
    Ok(())
}
