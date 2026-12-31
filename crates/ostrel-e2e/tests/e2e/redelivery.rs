//! An at-least-once call survives the responder that held its attempt: the attempt whose lease ends is
//! redelivered at once to the group. Executions are counted by what the handlers recorded.

use std::time::Duration;

use ostrel_backend::types::ExpiryKind;
use ostrel_contract_fixtures::example_contract::{Orders, pb};
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::session_fence::Dead;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_gateway_proto::ostrel::gateway::v1::CallState as WireState;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    Executed as WireExecuted, OutcomeCode as WireCode,
};
use ostrel_sdk::Completion;
use prost::Message as _;

use crate::support::{
    LEASE_TTL, LONGEST_CALL, PAST_THE_FIRST_BACKOFF, Test, accepted, cluster_with, create_call,
    dispatches_of, on_a_manual_clock, outcome_of, recorded, retry_policy, retrying, summed, triple,
    until_backing_off, until_call_watched, until_the_responder_served,
    until_the_retry_timers_sleep, with_tokens_out_of_reach_of_the_clock,
};

const REAPER_CLAIMS: &str = "ostrel_reaper_claims_total";
const ATTEMPT_LEASE: &[(&str, &str)] = &[("kind", "attempt_lease")];

#[tokio::test(flavor = "multi_thread")]
async fn a_killed_responders_at_least_once_call_is_redelivered_at_once_and_ends_ok_with_two_attempts()
-> Test {
    let cluster = cluster_with(with_tokens_out_of_reach_of_the_clock(on_a_manual_clock(1))).await?;
    let mut lost = cluster.responder(0, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    lost.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("redelivered");
    let handle = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    let started = format!("started {order}");
    lost.event("the first attempt starting", &started, GRACE)
        .await?;
    let session = cluster.session_serving(Orders::CREATE, "warehouse").await?;
    let mut standby = cluster.responder(0, "warehouse", 1)?;
    standby.until_ready(GRACE).await?;
    until_call_watched(&cluster, 0, call_id).await?;
    let killed = cluster.kill_responder(&mut lost, None, &session).await?;
    let call = call_id.to_string();
    cluster
        .advance_clock_past_the_lease(Orders::CREATE, 1, &[Dead::new(&killed, &call)])
        .await?;
    standby
        .event("the redelivered attempt starting", &started, GRACE)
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
        summed(&cluster, "ostrel_retries_total", &[]).await?,
        0.0,
        "a redelivery waits for no backoff, so no retry was made (a retry timer takes the entry before a reaper claims it)"
    );
    Ok(())
}

/// Killing a responder behind a relay cuts the relay's connections, so a frame of the attempt the relay held
/// when the responder was killed is dropped and never reaches the node: the attempt lapses with the lease and
/// is redelivered to the standby.
#[tokio::test(flavor = "multi_thread")]
async fn a_frame_the_relay_held_when_its_responder_was_killed_never_reaches_the_node_and_the_attempt_is_redelivered()
-> Test {
    let opts = with_tokens_out_of_reach_of_the_clock(on_a_manual_clock(1));
    let cluster = cluster_with(opts).await?;
    let front = Proxy::start(vec![cluster.data_address(0)]).await?;
    let mut lost = cluster.responder_at(&front.endpoint(), "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    lost.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("late-frame");
    let handle = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let started = format!("started {order}");
    lost.event("the first attempt starting", &started, GRACE)
        .await?;
    let session = cluster.session_serving(Orders::CREATE, "warehouse").await?;
    let mut standby = cluster.responder(0, "warehouse", 1)?;
    standby.until_ready(GRACE).await?;
    until_call_watched(&cluster, 0, handle.call_id()).await?;
    let call = handle.call_id().to_string().into_bytes();
    front.hold_from(move |chunk| chunk.windows(call.len()).any(|window| window == call));
    bounded(
        "a heartbeat of the attempt held",
        GRACE,
        front.until_holding(),
    )
    .await?;
    let killed = cluster
        .kill_responder(&mut lost, Some(&front), &session)
        .await?;
    let step = LEASE_TTL / 3 * 2;
    let running_call = handle.call_id().to_string();
    let dead = [Dead::new(&killed, &running_call)];
    let (jumped, ()) = tokio::join!(
        cluster.advance_clock_past_the_lease(Orders::CREATE, 1, &dead),
        async {
            if cluster.until_every_node_read_clock(step).await.is_ok() {
                front.release();
            }
        }
    );
    jumped?;
    standby
        .event("the redelivered attempt starting", &started, GRACE)
        .await?;
    standby.release("held").await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;
    assert!(
        matches!(completion, Completion::Response(_)),
        "{completion:?}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_whose_redeliveries_are_used_up_waits_in_backoff_before_its_next_attempt() -> Test {
    let cluster = cluster_with(retrying(3, retry_policy())).await?;
    let mut first = cluster.responder(0, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    first.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("exhausted");
    let started = format!("started {order}");
    let handle = accepted(&caller, create_call(&order, LONGEST_CALL / 12 * 11)?).await?;
    let call_id = handle.call_id();
    first
        .event("the first attempt starting", &started, GRACE)
        .await?;

    until_call_watched(&cluster, 0, call_id).await?;
    let first_session = cluster.session_serving(Orders::CREATE, "warehouse").await?;
    cluster
        .kill_responder(&mut first, None, &first_session)
        .await?;
    cluster
        .advance_clock(LEASE_TTL + Duration::from_secs(1))
        .await?;
    let mut second = cluster.responder(1, "warehouse", 1)?;
    second
        .event("the redelivered attempt starting", &started, GRACE)
        .await?;
    let second_session = cluster
        .session_serving_besides(Orders::CREATE, "warehouse", &[&first_session])
        .await?;
    cluster
        .kill_responder(&mut second, None, &second_session)
        .await?;
    cluster
        .advance_clock(LEASE_TTL + Duration::from_secs(1))
        .await?;
    until_backing_off(&cluster, call_id).await?;
    let dispatches_before = dispatches_of(&cluster, 2).await?;
    let mut third = cluster.responder(2, "warehouse", 1)?;
    third.until_ready(GRACE).await?;
    until_the_responder_served(
        &cluster,
        2,
        dispatches_before,
        &caller,
        create_call(&Behaviour::Answer.order_id("served-first"), LONGEST_CALL)?,
    )
    .await?;
    cluster.until_reapers_passed(ExpiryKind::RetryDue).await?;
    let waiting = recorded(&cluster, 0, call_id).await?;
    let started_while_waiting = third.settled_count(&started).await?;
    until_the_retry_timers_sleep(&cluster).await?;
    cluster.advance_clock(PAST_THE_FIRST_BACKOFF).await?;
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
    assert_eq!(
        summed(
            &cluster,
            "ostrel_retries_total",
            &[("outcome", "RESPONDER_LOST")]
        )
        .await?,
        1.0,
        "the third attempt was a retry, once the redeliveries were used up"
    );
    Ok(())
}
