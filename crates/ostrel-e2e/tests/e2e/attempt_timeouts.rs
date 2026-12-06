//! An attempt that outlives its attempt timeout is told to stop and stays live; its call ends with the timeout
//! when the policy retries nothing, goes on to the next attempt beside it when it does, and still takes a late
//! result of the stopping attempt if that comes before the next one is dispatched.
//!
//! Every order of events is the one the scenario makes: a handler waits at a gate or for the cancel, and the
//! manual clock moves the cluster across the timeout and the backoff. The nodes read the manual clock as an
//! offset on their own time, which keeps flowing, so the timeout is minutes and the first backoff is longer.

use std::error::Error;
use std::time::Duration;

use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::config_options::RetrySpec;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{
    CallState as WireState, Executed as WireExecuted, OutcomeCode as WireCode,
};
use ostrel_sdk::Completion;
use ostrel_e2e::cluster::Cluster;

use crate::support::{
    FIRST_BACKOFF, LEASE_TTL, LONGEST_CALL, Test, accepted, cluster_with, create_call, outcome_of,
    recorded, retry_policy, retrying, triple,
};

/// How long an attempt of these clusters may run.
const ATTEMPT_TIMEOUT: Duration = Duration::from_mins(2);
/// How far the clock moves to leave an attempt a second past its timeout.
const PAST_THE_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(121);
/// How much more than the node's refresh of its clock offset a wait on the clock is given: a node learns of a
/// move of the manual clock when it next reads Backend time.
const CLOCK_REFRESH: Duration = Duration::from_secs(10);

fn timing_out_after_two_minutes(nodes: usize, retry: RetrySpec) -> ClusterOptions {
    let mut options = retrying(nodes, retry);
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
) -> Result<ostrel_proto::ostrel::gateway::v1::CallStatus, Box<dyn Error>> {
    Ok(until("the call ending", GRACE + CLOCK_REFRESH, || async {
        let status = recorded(cluster, 0, call_id).await.ok()?;
        (status.state() == WireState::Completed).then_some(status)
    })
    .await?)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_attempt_that_outlives_its_timeout_is_told_to_stop_and_ends_its_call_with_the_timeout_when_no_retry_is_left()
-> Test {
    let cluster = cluster_with(timing_out_after_two_minutes(1, one_attempt())).await?;
    let mut responder = cluster.responder(0, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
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
            GRACE + CLOCK_REFRESH,
        )
        .await?;
    let waiting = recorded(&cluster, 0, call_id).await?;
    responder.kill().await?;
    cluster.advance_clock(LEASE_TTL + Duration::from_secs(1)).await?;
    let status = until_completed(&cluster, call_id).await?;

    assert_eq!(
        waiting.state(),
        WireState::Running,
        "the call waits for the handler that may still be running"
    );
    let ended = outcome_of(&status)?;
    assert_eq!(
        triple(ended),
        (WireCode::DeadlineExceeded, WireExecuted::Unknown, "ATTEMPT_TIMEOUT")
    );
    assert_eq!(ended.attempts, 1);
    assert_eq!(responder.count(&format!("started {order}")), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_attempt_that_outlives_its_timeout_is_retried_after_the_backoff_and_the_retry_serves_the_call()
-> Test {
    let cluster = cluster_with(timing_out_after_two_minutes(1, retry_policy())).await?;
    let mut stalled = cluster.responder(0, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::AfterCancelledOnFirstAttempt("never".to_owned()).order_id("retried");
    let started = format!("started {order}");
    let handle = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    stalled
        .event("the first attempt starting", &started, GRACE)
        .await?;
    let mut serving = cluster.responder(0, "warehouse", 1)?;

    cluster.advance_clock(PAST_THE_ATTEMPT_TIMEOUT).await?;
    stalled
        .event(
            "the first attempt told to stop",
            &format!("cancelled {order}"),
            GRACE + CLOCK_REFRESH,
        )
        .await?;
    let waiting = until("the call backing off", GRACE, || async {
        let status = recorded(&cluster, 0, call_id).await.ok()?;
        (status.state() == WireState::Backoff).then_some(status)
    })
    .await?;
    let started_while_waiting = serving.count(&started);
    cluster.advance_clock(FIRST_BACKOFF).await?;
    serving
        .event("the retry starting", &started, GRACE + CLOCK_REFRESH)
        .await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert_eq!(waiting.state(), WireState::Backoff);
    assert_eq!(started_while_waiting, 0);
    assert!(matches!(completion, Completion::Response(_)), "{completion:?}");
    let status = recorded(&cluster, 0, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 2);
    assert_eq!((stalled.count(&started), serving.count(&started)), (1, 1));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopping_attempt_that_answers_ok_before_its_retry_is_dispatched_wins_and_the_retry_never_starts()
-> Test {
    let cluster = cluster_with(timing_out_after_two_minutes(1, retry_policy())).await?;
    let mut responder = cluster.responder(0, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::AfterCancelled("held".to_owned()).order_id("first-wins");
    let started = format!("started {order}");
    let handle = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the first attempt starting", &started, GRACE)
        .await?;

    cluster.advance_clock(PAST_THE_ATTEMPT_TIMEOUT).await?;
    responder
        .event(
            "the first attempt told to stop",
            &format!("cancelled {order}"),
            GRACE + CLOCK_REFRESH,
        )
        .await?;
    until("the call backing off", GRACE, || async {
        let status = recorded(&cluster, 0, call_id).await.ok()?;
        (status.state() == WireState::Backoff).then_some(())
    })
    .await?;
    responder.release("held").await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;
    cluster.advance_clock(FIRST_BACKOFF).await?;

    assert!(matches!(completion, Completion::Response(_)), "{completion:?}");
    let status = until_completed(&cluster, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 1, "the retry was never dispatched");
    assert_eq!(responder.count(&started), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopping_attempt_whose_responder_is_killed_ends_only_itself_and_the_call_goes_on_to_its_retry()
-> Test {
    let cluster = cluster_with(timing_out_after_two_minutes(1, retry_policy())).await?;
    let mut first = cluster.responder(0, "warehouse", 1)?;
    let mut second = cluster.responder(0, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::AfterCancelledOnFirstAttempt("never".to_owned()).order_id("killed");
    let started = format!("started {order}");
    let handle = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    until("an attempt starting", GRACE, || async {
        (first.count(&started) + second.count(&started) == 1).then_some(())
    })
    .await?;
    let (victim, survivor) = if first.count(&started) == 1 {
        (&mut first, &second)
    } else {
        (&mut second, &first)
    };

    cluster.advance_clock(PAST_THE_ATTEMPT_TIMEOUT).await?;
    victim
        .event(
            "the first attempt told to stop",
            &format!("cancelled {order}"),
            GRACE + CLOCK_REFRESH,
        )
        .await?;
    until("the call backing off", GRACE, || async {
        let status = recorded(&cluster, 0, call_id).await.ok()?;
        (status.state() == WireState::Backoff).then_some(())
    })
    .await?;
    victim.kill().await?;
    cluster.advance_clock(LEASE_TTL + Duration::from_secs(1)).await?;
    let completion = bounded("the call ending", GRACE + CLOCK_REFRESH, handle.result()).await?;

    assert!(matches!(completion, Completion::Response(_)), "{completion:?}");
    let status = recorded(&cluster, 0, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(
        triple(ended),
        (WireCode::Ok, WireExecuted::Yes, ""),
        "the lost lease of the stopping attempt ended neither the call nor started a redelivery"
    );
    assert_eq!(ended.attempts, 2);
    assert_eq!(victim.count(&started) + survivor.count(&started), 2);
    assert_eq!(survivor.count(&started), 1);
    Ok(())
}
