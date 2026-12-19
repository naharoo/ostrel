//! A retry the node's own timer dispatches is dispatched as a first attempt is: claimed for a seat of the node in
//! the combined step when the Backend lets the Session that holds it take it, and queued, counted remote, when
//! the Backend keeps it from the Session that failed the attempt.

use std::error::Error;

use ostrel_contract_fixtures::example_contract::Orders;
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::RetrySpec;
use ostrel_e2e::metrics;
use ostrel_e2e::node_config::Timing;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{
    CallState as WireState, Executed as WireExecuted, OutcomeCode as WireCode,
};
use ostrel_sdk::Completion;

use crate::support::{
    LONGEST_CALL, PAST_THE_FIRST_BACKOFF, Test, accepted, cluster_with, create_call, outcome_of,
    recorded, retry_policy, retrying, triple, until_the_retry_timers_sleep,
};

/// A reaper interval no move of the clock of a scenario reaches, so that only a timer of the node dispatches a
/// retry.
const REAPER_OUT_OF_REACH: std::time::Duration = std::time::Duration::from_hours(100);

async fn counted(cluster: &Cluster) -> Result<(f64, f64), Box<dyn Error>> {
    let samples = metrics::parse(&cluster.node(0).metrics().await?);
    let op = [("op", Orders::CREATE)];
    Ok((
        metrics::sum(&samples, "ostrel_dispatch_local_total", &op),
        metrics::sum(&samples, "ostrel_dispatch_remote_total", &op),
    ))
}

async fn backend_requests(cluster: &Cluster, method: &str) -> Result<f64, Box<dyn Error>> {
    let samples = metrics::parse(&cluster.node(0).metrics().await?);
    Ok(metrics::sum(
        &samples,
        "ostrel_backend_requests_seconds_count",
        &[("method", method)],
    ))
}

async fn until_in(cluster: &Cluster, call_id: CallId, state: WireState) -> Test {
    until("the call reaching its state", GRACE, || async {
        let status = recorded(cluster, 0, call_id).await.ok()?;
        (status.state() == state).then_some(())
    })
    .await?;
    Ok(())
}

fn options(prefer_different_responder: bool) -> ClusterOptions {
    let mut options = retrying(
        1,
        RetrySpec {
            prefer_different_responder: Some(prefer_different_responder),
            ..retry_policy()
        },
    );
    options.timing = Timing {
        reaper_interval: REAPER_OUT_OF_REACH,
        ..options.timing
    };
    options
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retry_the_nodes_timer_dispatches_is_claimed_for_the_seat_in_the_combined_step() -> Test {
    let cluster = cluster_with(options(false)).await?;
    let responder = cluster.responder_on_the_manual_clock(0, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    cluster.until_credits_advertised(Orders::CREATE, 1).await?;
    let order = Behaviour::PanicOnFirstAttempt("first".to_owned()).order_id("retried-locally");
    let started = format!("started {order}");

    let handle = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    until_in(&cluster, call_id, WireState::Backoff).await?;
    let after_the_first = counted(&cluster).await?;
    cluster.until_credits_advertised(Orders::CREATE, 1).await?;
    until_the_retry_timers_sleep(&cluster).await?;
    cluster.advance_clock(PAST_THE_FIRST_BACKOFF).await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert_eq!(after_the_first, (1.0, 0.0));
    assert!(
        matches!(completion, Completion::Response(_)),
        "{completion:?}"
    );
    assert_eq!(
        counted(&cluster).await?,
        (2.0, 0.0),
        "the first attempt and the retry were each claimed in the combined step"
    );
    assert_eq!(backend_requests(&cluster, "dispatch_and_claim").await?, 2.0);
    assert_eq!(backend_requests(&cluster, "dispatch").await?, 0.0);
    let status = recorded(&cluster, 0, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 2);
    responder.exactly(&started, 2).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retry_queued_alone_where_the_backend_keeps_it_from_the_session_that_failed_is_counted_remote_and_taken_by_another()
-> Test {
    let cluster = cluster_with(options(true)).await?;
    let failing = cluster.responder_on_the_manual_clock(0, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    failing.until_ready(GRACE).await?;
    cluster.until_credits_advertised(Orders::CREATE, 1).await?;
    let order = Behaviour::PanicOnFirstAttempt("first".to_owned()).order_id("retried-elsewhere");
    let started = format!("started {order}");

    let handle = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    until_in(&cluster, call_id, WireState::Backoff).await?;
    let after_the_first = counted(&cluster).await?;
    cluster.until_credits_advertised(Orders::CREATE, 1).await?;
    until_the_retry_timers_sleep(&cluster).await?;
    cluster.advance_clock(PAST_THE_FIRST_BACKOFF).await?;
    until_in(&cluster, call_id, WireState::Queued).await?;
    let after_the_retry = counted(&cluster).await?;
    let other = cluster.responder_on_the_manual_clock(0, "warehouse", 1)?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert_eq!(after_the_first, (1.0, 0.0));
    assert_eq!(
        after_the_retry,
        (1.0, 1.0),
        "the retry was queued: its combined step was kept from the Session that failed the attempt"
    );
    assert!(
        matches!(completion, Completion::Response(_)),
        "{completion:?}"
    );
    assert_eq!(
        backend_requests(&cluster, "dispatch_and_claim").await?,
        2.0,
        "the retry asked for the combined step, and the Backend degraded it"
    );
    assert_eq!(backend_requests(&cluster, "dispatch").await?, 0.0);
    let status = recorded(&cluster, 0, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 2);
    failing.exactly(&started, 1).await?;
    other.exactly(&started, 1).await?;
    Ok(())
}
