//! An attempt that outlives its attempt timeout is told to stop and stays live; its call ends with the timeout
//! when the policy retries nothing, goes on to the next attempt beside it when it does, and still takes a late
//! result of the stopping attempt if that comes before the next one is dispatched.
//!
//! Every order of events is the one the scenario makes: a handler waits at a gate or for the cancel, and the
//! manual clock moves the cluster across the timeout and the backoff. The nodes' manual clock stands still
//! between the moves of the scenario; the timeout is minutes and the first backoff is longer.

use std::error::Error;
use std::time::Duration;

use ostrel_backend::types::ExpiryKind;
use ostrel_contract_fixtures::example_contract::Orders;
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::config_options::RetrySpec;
use ostrel_e2e::metrics;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallState as WireState, Executed as WireExecuted, OutcomeCode as WireCode,
};
use ostrel_sdk::Completion;

use ostrel_gateway_proto::ostrel::gateway::v1::{CancelRequest, GetCallRequest, cancel_request};

use crate::support::{
    FIRST_BACKOFF, LEASE_TTL, LONGEST_CALL, Test, accepted, accepted_call_id, cluster_with,
    create_call, create_header_frame, dispatches_of, final_of, outcome_of, recorded, retry_policy,
    retrying, triple, until_call_watched, until_the_retry_reapers_sleep,
    until_the_wake_left_the_calls_alone, with_tokens_out_of_reach_of_the_clock,
};

/// How long an attempt of these clusters may run.
/// It is longer than the lease of an attempt less the first backoff, so that the retry of an attempt that was
/// stopped and killed is still inside its own timeout when the lease of the first attempt runs out.
const ATTEMPT_TIMEOUT: Duration = Duration::from_mins(6);
/// How far the clock moves to leave an attempt a second past its timeout.
const PAST_THE_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(361);
/// How far the clock moves after the first backoff to pass the lease of an attempt whose responder was killed
/// before it: the lease less the first backoff, and a second.
const REST_OF_THE_LEASE: Duration = Duration::from_secs(301);

fn timing_out_after_six_minutes(nodes: usize, retry: RetrySpec) -> ClusterOptions {
    let mut options = with_tokens_out_of_reach_of_the_clock(retrying(nodes, retry));
    options.extra.options.attempt_timeout = Some(ATTEMPT_TIMEOUT);
    options
}

fn one_attempt() -> RetrySpec {
    RetrySpec {
        max_attempts: 1,
        ..retry_policy()
    }
}

async fn until_completed(
    cluster: &Cluster,
    call_id: CallId,
) -> Result<ostrel_gateway_proto::ostrel::gateway::v1::CallStatus, Box<dyn Error>> {
    Ok(until("the call ending", GRACE, || async {
        let status = recorded(cluster, 0, call_id).await.ok()?;
        (status.state() == WireState::Completed).then_some(status)
    })
    .await?)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_attempt_that_outlives_its_timeout_is_told_to_stop_and_ends_its_call_with_the_timeout_when_no_retry_is_left()
-> Test {
    let cluster = cluster_with(timing_out_after_six_minutes(1, one_attempt())).await?;
    let mut responder = cluster.responder(0, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::AfterCancelled("never".to_owned()).order_id("no-retry");
    let handle = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    cluster.advance_clock(PAST_THE_ATTEMPT_TIMEOUT).await?;
    responder
        .event(
            "the handler told to stop",
            &format!("cancelled {order}"),
            GRACE,
        )
        .await?;
    let waiting = recorded(&cluster, 0, call_id).await?;
    let session = cluster.session_serving(Orders::CREATE, "warehouse").await?;
    cluster
        .kill_responder(&mut responder, None, &session)
        .await?;
    cluster
        .advance_clock(LEASE_TTL + Duration::from_secs(1))
        .await?;
    let status = until_completed(&cluster, call_id).await?;

    assert_eq!(
        waiting.state(),
        WireState::Running,
        "the call waits for the handler that may still be running"
    );
    let ended = outcome_of(&status)?;
    assert_eq!(
        triple(ended),
        (
            WireCode::DeadlineExceeded,
            WireExecuted::Unknown,
            "ATTEMPT_TIMEOUT"
        )
    );
    assert_eq!(ended.attempts, 1);
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_attempt_that_outlives_its_timeout_is_retried_after_the_backoff_and_the_retry_serves_the_call()
-> Test {
    let cluster = cluster_with(timing_out_after_six_minutes(1, retry_policy())).await?;
    let stalled = cluster.responder(0, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    stalled.until_ready(GRACE).await?;
    let order = Behaviour::AfterCancelledOnFirstAttempt("never".to_owned()).order_id("retried");
    let started = format!("started {order}");
    let handle = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    stalled
        .event("the first attempt starting", &started, GRACE)
        .await?;
    until_call_watched(&cluster, 0, call_id).await?;

    cluster
        .advance_clock_renewing(PAST_THE_ATTEMPT_TIMEOUT, Orders::CREATE, 1)
        .await?;
    stalled
        .event(
            "the first attempt told to stop",
            &format!("cancelled {order}"),
            GRACE,
        )
        .await?;
    let waiting = until("the call backing off", GRACE, || async {
        let status = recorded(&cluster, 0, call_id).await.ok()?;
        (status.state() == WireState::Backoff).then_some(status)
    })
    .await?;
    let dispatches_before = dispatches_of(&cluster, 0).await?;
    let serving = cluster.responder_on_the_manual_clock(0, "warehouse", 1)?;
    serving.until_ready(GRACE).await?;
    until_the_wake_left_the_calls_alone(&cluster, 0, dispatches_before).await?;
    cluster.until_credits_advertised(Orders::CREATE, 2).await?;
    let started_while_waiting = serving.settled_count(&started).await?;
    cluster
        .advance_clock_once_reapers_sleep(ExpiryKind::RetryDue, FIRST_BACKOFF)
        .await?;
    serving.event("the retry starting", &started, GRACE).await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert_eq!(waiting.state(), WireState::Backoff);
    assert_eq!(started_while_waiting, 0);
    assert!(
        matches!(completion, Completion::Response(_)),
        "{completion:?}"
    );
    let status = recorded(&cluster, 0, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 2);
    stalled.exactly(&started, 1).await?;
    serving.exactly(&started, 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopping_attempt_that_answers_ok_before_its_retry_is_dispatched_wins_and_the_retry_never_starts()
-> Test {
    let cluster = cluster_with(timing_out_after_six_minutes(1, retry_policy())).await?;
    let mut responder = cluster.responder(0, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::AfterCancelled("held".to_owned()).order_id("first-wins");
    let started = format!("started {order}");
    let handle = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the first attempt starting", &started, GRACE)
        .await?;
    until_call_watched(&cluster, 0, call_id).await?;

    cluster
        .advance_clock_renewing(PAST_THE_ATTEMPT_TIMEOUT, Orders::CREATE, 1)
        .await?;
    responder
        .event(
            "the first attempt told to stop",
            &format!("cancelled {order}"),
            GRACE,
        )
        .await?;
    until("the call backing off", GRACE, || async {
        let status = recorded(&cluster, 0, call_id).await.ok()?;
        (status.state() == WireState::Backoff).then_some(())
    })
    .await?;
    responder.release("held").await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;
    cluster
        .advance_clock_once_reapers_sleep(ExpiryKind::RetryDue, FIRST_BACKOFF)
        .await?;
    cluster.until_reapers_passed(ExpiryKind::RetryDue).await?;

    assert!(
        matches!(completion, Completion::Response(_)),
        "{completion:?}"
    );
    let status = until_completed(&cluster, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 1, "the retry was never dispatched");
    responder.exactly(&started, 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_is_not_answered_the_timeout_of_a_stopping_attempt_and_a_cancel_then_answers_it_cancelled()
-> Test {
    let cluster = cluster_with(timing_out_after_six_minutes(1, one_attempt())).await?;
    let responder = cluster.responder(0, "warehouse", 1)?;
    responder.until_ready(GRACE).await?;
    let raw = cluster.raw_client(0).await?;
    let order = Behaviour::AfterCancelled("never".to_owned()).order_id("outlived");
    let mut call = raw.invoke();
    call.send(create_header_frame(&order)).await?;
    let call_id = accepted_call_id(&mut call).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    until_call_watched(&cluster, 0, call_id).await?;

    cluster.advance_clock(PAST_THE_ATTEMPT_TIMEOUT).await?;
    responder
        .event(
            "the handler told to stop",
            &format!("cancelled {order}"),
            GRACE,
        )
        .await?;
    let read = raw
        .get_call(GetCallRequest {
            call_id: call_id.to_string(),
            ..GetCallRequest::default()
        })
        .await?;
    raw.cancel(CancelRequest {
        selector: Some(cancel_request::Selector::CallId(call_id.to_string())),
        reason: "giving up on it".to_owned(),
        on_behalf_of: String::new(),
    })
    .await?;
    let done = final_of(&mut call).await?;

    assert_eq!(
        read.state(),
        WireState::Running,
        "a read of the call while its attempt stops after the timeout is not answered the timeout"
    );
    let outcome = done
        .outcome
        .as_ref()
        .ok_or("the final frame has no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::Cancelled, WireExecuted::Unknown, "")
    );
    Ok(())
}

/// The attempts of the cluster that ended `RESPONDER_LOST`, which a node counts when the transition that ended
/// one applied.
async fn attempts_lost(cluster: &Cluster) -> Result<f64, Box<dyn Error>> {
    let mut lost = 0.0;
    for node in &cluster.nodes {
        lost += metrics::sum(
            &metrics::parse(&node.metrics().await?),
            "ostrel_attempts_total",
            &[("outcome", "RESPONDER_LOST")],
        );
    }
    Ok(lost)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopping_attempt_whose_responder_is_killed_ends_only_itself_and_the_call_goes_on_with_its_retry()
-> Test {
    let cluster = cluster_with(timing_out_after_six_minutes(1, retry_policy())).await?;
    let mut first = cluster.responder(0, "warehouse", 1)?;
    first.until_ready(GRACE).await?;
    let first_session = cluster.session_serving(Orders::CREATE, "warehouse").await?;
    let mut second = cluster.responder(0, "warehouse", 1)?;
    second.until_ready(GRACE).await?;
    let second_session = cluster
        .session_serving_besides(Orders::CREATE, "warehouse", &[&first_session])
        .await?;
    let caller = cluster.client(0).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("killed");
    let started = format!("started {order}");
    let handle = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    until("an attempt starting", GRACE, || async {
        (first.has_reported(&started) || second.has_reported(&started)).then_some(())
    })
    .await?;
    let (victim, victim_session, survivor) = if first.has_reported(&started) {
        (&mut first, &first_session, &mut second)
    } else {
        (&mut second, &second_session, &mut first)
    };
    until_call_watched(&cluster, 0, call_id).await?;
    cluster
        .advance_clock_renewing(PAST_THE_ATTEMPT_TIMEOUT, Orders::CREATE, 2)
        .await?;
    until("the call backing off", GRACE, || async {
        let status = recorded(&cluster, 0, call_id).await.ok()?;
        (status.state() == WireState::Backoff).then_some(())
    })
    .await?;
    let lost_before = attempts_lost(&cluster).await?;

    cluster.kill_responder(victim, None, victim_session).await?;
    until_the_retry_reapers_sleep(&cluster).await?;
    cluster
        .advance_clock_renewing(FIRST_BACKOFF, Orders::CREATE, 1)
        .await?;
    survivor
        .event("the retry starting", &started, GRACE)
        .await?;
    cluster
        .advance_clock_renewing(REST_OF_THE_LEASE, Orders::CREATE, 1)
        .await?;
    until("the stopping attempt's end", GRACE, || async {
        (attempts_lost(&cluster).await.ok()? > lost_before).then_some(())
    })
    .await?;
    let after_the_loss = recorded(&cluster, 0, call_id).await?;
    survivor.release("held").await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert_eq!(
        after_the_loss.state(),
        WireState::Running,
        "the lost lease of the stopping attempt did not end the call"
    );
    assert!(
        matches!(completion, Completion::Response(_)),
        "{completion:?}"
    );
    let status = recorded(&cluster, 0, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 2);
    victim.exactly(&started, 1).await?;
    survivor.exactly(&started, 1).await?;
    Ok(())
}
