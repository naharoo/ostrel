//! A call whose attempt ended with an outcome its policy retries waits in backoff on the clock of the cluster,
//! and its next attempt runs where the policy says. The backoff is read on the manual clock, and what ran is
//! counted by what the handlers recorded.
//!
//! `Orders/Create` retries on `NO_RESPONDERS`, `RESPONDER_LOST` and `RESPONDER_FAILED`: a retryable declared
//! error needs a handler that sets `retryable`, which the SDK cannot yet, so these scenarios use an absent
//! responder (`NO_RESPONDERS`), a handler that panics (`RESPONDER_FAILED`) and a killed responder
//! (`RESPONDER_LOST`).

use std::error::Error;
use std::time::Duration;

use ostrel_backend::types::ExpiryKind;
use ostrel_contract_fixtures::example_contract::{Orders, pb};
use ostrel_core::dispatch::retry_timers::RETRY_TIMER_GRACE;
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::RetrySpec;
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::raw_client::{RawClient, RawStream, call_header};
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::Jitter;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallHeader, CallState as WireState, Executed as WireExecuted, InvokeClientFrame,
    InvokeServerFrame, OutcomeCode as WireCode, invoke_client_frame,
};
use ostrel_sdk::Completion;
use prost::Message as _;

use crate::support::{
    FIRST_BACKOFF, LONGEST_CALL, PAST_THE_FIRST_BACKOFF, Test, accepted, accepted_call_id,
    cluster_with, create_call, dispatches_of, final_of, outcome_of, past_the_avoiding_of_the_retry,
    recorded, retry_policy, retrying, triple, until_call_watched, until_logged,
    until_the_responder_served, until_the_retry_timers_sleep,
};

/// How far the first advance goes: half a minute under the least the first retry waits (half of the backoff,
/// for the equal jitter), which the real time of a scenario cannot cross.
const UNDER_THE_LOWER_BOUND: Duration = Duration::from_secs(270);
/// How far the second advance goes, which leaves the clock at the backoff and so at the upper bound.
const TO_THE_UPPER_BOUND: Duration = Duration::from_secs(330);

async fn state_of(cluster: &Cluster, call_id: CallId) -> Result<WireState, Box<dyn Error>> {
    Ok(recorded(cluster, 0, call_id).await?.state())
}

async fn until_in(
    cluster: &Cluster,
    call_id: CallId,
    wanted: WireState,
) -> Result<(), Box<dyn Error>> {
    until("the call reaching its state", GRACE, || async {
        (state_of(cluster, call_id).await.ok()? == wanted).then_some(())
    })
    .await?;
    Ok(())
}

struct RawCall {
    _client: RawClient,
    stream: RawStream<InvokeClientFrame, InvokeServerFrame>,
    call_id: CallId,
}

/// Sends an `Orders/Create` of `order_id` the way a raw caller does, with `max_attempts` of its header, and
/// answers once the node accepted it.
async fn raw_create(
    cluster: &Cluster,
    order_id: &str,
    max_attempts: u32,
    timeout: Duration,
) -> Result<RawCall, Box<dyn Error>> {
    let client = cluster.raw_client(0).await?;
    let mut stream = client.invoke();
    let request = pb::CreateOrderRequest {
        order_id: order_id.to_owned(),
        sku: "A-1".to_owned(),
        quantity: 1,
    };
    let header = CallHeader {
        max_attempts,
        timeout: Some(prost_types::Duration::try_from(timeout)?),
        type_name: "acme.orders.v1.CreateOrderRequest".to_owned(),
        ..call_header(Orders::CREATE, request.encode_to_vec())
    };
    stream
        .send(InvokeClientFrame {
            frame: Some(invoke_client_frame::Frame::Header(header)),
        })
        .await?;
    let call_id = accepted_call_id(&mut stream).await?;
    Ok(RawCall {
        _client: client,
        stream,
        call_id,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retry_after_no_responders_waits_for_the_lower_bound_of_its_backoff_and_is_dispatched_by_the_upper()
-> Test {
    let cluster = cluster_with(retrying(3, retry_policy())).await?;
    let caller = cluster.client(0).await?;
    let order = Behaviour::Answer.order_id("backoff");
    let started = format!("started {order}");
    let handle = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    until_in(&cluster, call_id, WireState::Backoff).await?;
    until_call_watched(&cluster, 0, call_id).await?;
    let dispatches_before = dispatches_of(&cluster, 1).await?;
    let responder = cluster.responder_on_the_manual_clock(1, "warehouse", 1)?;
    responder.until_ready(GRACE).await?;
    until_the_responder_served(
        &cluster,
        1,
        dispatches_before,
        &caller,
        create_call(&Behaviour::Answer.order_id("served-first"), LONGEST_CALL)?,
    )
    .await?;
    assert_eq!(
        state_of(&cluster, call_id).await?,
        WireState::Backoff,
        "after serving"
    );

    cluster.advance_clock(UNDER_THE_LOWER_BOUND).await?;
    cluster.until_reapers_passed(ExpiryKind::RetryDue).await?;
    let before_the_lower_bound = state_of(&cluster, call_id).await?;
    let started_before = responder.settled_count(&started).await?;
    until_the_retry_timers_sleep(&cluster).await?;
    cluster
        .advance_clock(TO_THE_UPPER_BOUND + RETRY_TIMER_GRACE)
        .await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert_eq!(before_the_lower_bound, WireState::Backoff);
    assert_eq!(started_before, 0);
    assert!(
        matches!(completion, Completion::Response(_)),
        "{completion:?}"
    );
    let status = recorded(&cluster, 2, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 2);
    responder.exactly(&started, 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_calls_failure_after_the_attempts_its_caller_allows_is_the_last_outcome_of_the_last_attempt()
-> Test {
    let cluster = cluster_with(retrying(
        1,
        RetrySpec {
            prefer_different_responder: Some(false),
            ..retry_policy()
        },
    ))
    .await?;
    let responder = cluster.responder_on_the_manual_clock(0, "warehouse", 1)?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Panic("always".to_owned()).order_id("budget");
    let started = format!("started {order}");
    let mut call = raw_create(&cluster, &order, 2, LONGEST_CALL).await?;
    until_in(&cluster, call.call_id, WireState::Backoff).await?;
    until_call_watched(&cluster, 0, call.call_id).await?;
    cluster.until_credits_advertised(Orders::CREATE, 1).await?;

    until_the_retry_timers_sleep(&cluster).await?;
    cluster.advance_clock(PAST_THE_FIRST_BACKOFF).await?;
    final_of(&mut call.stream).await?;

    let status = recorded(&cluster, 0, call.call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(
        triple(ended),
        (WireCode::ResponderFailed, WireExecuted::Unknown, "")
    );
    assert_eq!(ended.attempts, 2);
    responder.exactly(&started, 2).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_calls_failure_whose_retry_could_not_finish_before_the_deadline_is_final_at_once() -> Test
{
    let cluster = cluster_with(retrying(1, retry_policy())).await?;
    let mut call = raw_create(
        &cluster,
        &Behaviour::Answer.order_id("headroom"),
        0,
        Duration::from_secs(5),
    )
    .await?;

    final_of(&mut call.stream).await?;

    let status = recorded(&cluster, 0, call.call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(
        triple(ended),
        (WireCode::NoResponders, WireExecuted::No, "")
    );
    assert_eq!(ended.attempts, 0, "no attempt was dispatched");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_calls_failure_whose_retry_can_finish_before_the_deadline_waits_in_backoff_with_no_outcome()
-> Test {
    let cluster = cluster_with(retrying(1, retry_policy())).await?;
    let call = raw_create(
        &cluster,
        &Behaviour::Answer.order_id("headroom"),
        0,
        LONGEST_CALL,
    )
    .await?;

    until_in(&cluster, call.call_id, WireState::Backoff).await?;

    let status = recorded(&cluster, 0, call.call_id).await?;
    assert_eq!(status.state(), WireState::Backoff);
    assert_eq!(
        status.outcome, None,
        "the call has no outcome while it waits"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_that_allows_one_attempt_ends_its_call_at_the_first_failure_whatever_the_policy_allows()
-> Test {
    let cluster = cluster_with(retrying(1, retry_policy())).await?;
    let mut call = raw_create(
        &cluster,
        &Behaviour::Answer.order_id("one-attempt"),
        1,
        LONGEST_CALL,
    )
    .await?;

    final_of(&mut call.stream).await?;

    let status = recorded(&cluster, 0, call.call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(
        triple(ended),
        (WireCode::NoResponders, WireExecuted::No, "")
    );
    assert_eq!(ended.attempts, 0, "no attempt was dispatched");
    Ok(())
}

/// The responder that failed the first attempt is the only one up while the retry is queued, so the second the
/// Backend keeps the retry from it, which a clock that stands still never ends, is the only thing that stops it
/// taking the retry: a call queued after the retry, which the claim reaches only by passing over the retry, is
/// run by it first. The responder that did not fail is started after that and is the one that takes the retry.
#[tokio::test(flavor = "multi_thread")]
async fn a_retry_in_a_group_of_two_responders_runs_on_the_responder_that_did_not_fail() -> Test {
    let cluster = cluster_with(retrying(1, retry_policy())).await?;
    let failing = cluster.responder_on_the_manual_clock(0, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    failing.until_ready(GRACE).await?;
    let order = Behaviour::PanicOnFirstAttempt("first".to_owned()).order_id("elsewhere");
    let started = format!("started {order}");
    let handle = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    until_in(&cluster, call_id, WireState::Backoff).await?;
    until_call_watched(&cluster, 0, call_id).await?;
    cluster.until_credits_advertised(Orders::CREATE, 1).await?;
    until_the_retry_timers_sleep(&cluster).await?;
    cluster.advance_clock(PAST_THE_FIRST_BACKOFF).await?;
    until_in(&cluster, call_id, WireState::Queued).await?;

    let marker = Behaviour::Answer.order_id("after-the-retry");
    let marker_done = accepted(&caller, create_call(&marker, LONGEST_CALL)?).await?;
    let marker_completion = bounded("the marker call ending", GRACE, marker_done.result()).await?;
    let other = cluster.responder_on_the_manual_clock(0, "warehouse", 1)?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert!(
        matches!(marker_completion, Completion::Response(_)),
        "{marker_completion:?}"
    );
    assert!(
        matches!(completion, Completion::Response(_)),
        "{completion:?}"
    );
    let status = recorded(&cluster, 0, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 2);
    failing.exactly(&started, 1).await?;
    failing.exactly(&format!("started {marker}"), 1).await?;
    other.exactly(&started, 1).await?;
    other.exactly(&format!("started {marker}"), 0).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retry_that_prefers_another_responder_runs_on_the_only_one_and_is_not_starved() -> Test {
    let cluster = cluster_with(retrying(1, retry_policy())).await?;
    let responder = cluster.responder_on_the_manual_clock(0, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::PanicOnFirstAttempt("only".to_owned()).order_id("alone");
    let started = format!("started {order}");
    let handle = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    until_in(&cluster, call_id, WireState::Backoff).await?;
    until_call_watched(&cluster, 0, call_id).await?;
    cluster.until_credits_advertised(Orders::CREATE, 1).await?;

    until_the_retry_timers_sleep(&cluster).await?;
    cluster.advance_clock(PAST_THE_FIRST_BACKOFF).await?;
    past_the_avoiding_of_the_retry(&cluster, call_id).await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert!(
        matches!(completion, Completion::Response(_)),
        "{completion:?}"
    );
    let status = recorded(&cluster, 0, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 2);
    responder.exactly(&started, 2).await?;
    Ok(())
}

/// A reaper interval no scenario's real time reaches, so that only a timer of the node can dispatch a retry.
const A_REAPER_INTERVAL_OUT_OF_REACH: Duration = Duration::from_hours(1);

#[tokio::test(flavor = "multi_thread")]
async fn a_retry_is_dispatched_at_its_instant_plus_the_grace_though_the_reaper_would_come_an_hour_later()
-> Test {
    let cluster = cluster_with(ClusterOptions {
        timing: Timing {
            reaper_interval: A_REAPER_INTERVAL_OUT_OF_REACH,
            ..Timing::default()
        },
        ..retrying(
            1,
            RetrySpec {
                jitter: Jitter::None,
                ..retry_policy()
            },
        )
    })
    .await?;
    let caller = cluster.client(0).await?;
    let order = Behaviour::Answer.order_id("at-its-instant");
    let started = format!("started {order}");
    let handle = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    until_in(&cluster, call_id, WireState::Backoff).await?;
    until_call_watched(&cluster, 0, call_id).await?;
    let responder = cluster.responder_on_the_manual_clock(0, "warehouse", 1)?;
    responder.until_ready(GRACE).await?;
    cluster.until_credits_advertised(Orders::CREATE, 1).await?;
    cluster
        .until_every_instance_asleep(0, ostrel_core::armed_waits::RETRY_TIMER_KIND)
        .await?;

    cluster
        .advance_clock(FIRST_BACKOFF + RETRY_TIMER_GRACE)
        .await?;
    let completion = bounded(
        "the call ending at the retry's instant plus the grace",
        GRACE,
        handle.result(),
    )
    .await?;

    assert!(
        matches!(completion, Completion::Response(_)),
        "{completion:?}"
    );
    let status = recorded(&cluster, 0, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 2);
    responder.exactly(&started, 1).await?;
    Ok(())
}

/// The first retry is dispatched by the node's timer and ends before any responder claims it, which schedules
/// the second retry: the reaper is an hour away, so only a timer armed by the first retry's own dispatch can
/// dispatch the second.
#[tokio::test(flavor = "multi_thread")]
async fn a_retry_the_timer_dispatched_that_ended_before_a_claim_is_itself_dispatched_by_the_timer()
-> Test {
    let cluster = cluster_with(ClusterOptions {
        timing: Timing {
            reaper_interval: A_REAPER_INTERVAL_OUT_OF_REACH,
            ..Timing::default()
        },
        ..retrying(
            1,
            RetrySpec {
                jitter: Jitter::None,
                multiplier: 1,
                ..retry_policy()
            },
        )
    })
    .await?;
    let caller = cluster.client(0).await?;
    let order = Behaviour::Answer.order_id("timer-twice");
    let started = format!("started {order}");
    let handle = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    until_in(&cluster, call_id, WireState::Backoff).await?;
    until_call_watched(&cluster, 0, call_id).await?;
    let first_timer = cluster
        .until_every_instance_asleep(0, ostrel_core::armed_waits::RETRY_TIMER_KIND)
        .await?;

    cluster
        .advance_clock(FIRST_BACKOFF + RETRY_TIMER_GRACE)
        .await?;
    cluster
        .until_every_instance_asleep_after(
            0,
            ostrel_core::armed_waits::RETRY_TIMER_KIND,
            &first_timer,
        )
        .await?;
    let responder = cluster.responder_on_the_manual_clock(0, "warehouse", 1)?;
    responder.until_ready(GRACE).await?;
    cluster.until_credits_advertised(Orders::CREATE, 1).await?;
    cluster
        .advance_clock(FIRST_BACKOFF + RETRY_TIMER_GRACE)
        .await?;
    let completion = bounded(
        "the call ending at the second retry's instant plus the grace",
        GRACE,
        handle.result(),
    )
    .await?;

    assert!(
        matches!(completion, Completion::Response(_)),
        "{completion:?}"
    );
    let status = recorded(&cluster, 0, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 3);
    responder.exactly(&started, 1).await?;
    Ok(())
}

/// Far beyond what any scenario waits, so that only a notification can bring a registration to a queued call.
const POLL_FAR_AWAY: Duration = Duration::from_mins(10);

/// Both responders are idle with credits when the retry is queued, the Backend keeps it from the Session that
/// failed it, and the node's wake lands on that Session's registration first: it takes nothing and must pass the
/// wake on, because neither the poll nor a reaper comes within the scenario.
#[tokio::test(flavor = "multi_thread")]
async fn a_retry_that_avoids_the_session_the_wake_reached_is_taken_by_the_idle_responder_of_another()
-> Test {
    let mut options = retrying(1, retry_policy());
    options.timing.poll_interval = POLL_FAR_AWAY;
    options.timing.reaper_interval = A_REAPER_INTERVAL_OUT_OF_REACH;
    options.extra = Extra {
        log_level: Some("debug".to_owned()),
        ..options.extra
    };
    let cluster = cluster_with(options).await?;
    let first = cluster.responder_on_the_manual_clock(0, "warehouse", 1)?;
    let second = cluster.responder_on_the_manual_clock(0, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    cluster.until_credits_advertised(Orders::CREATE, 2).await?;
    let registered = cluster.redis.registered_ids(Orders::CREATE).await?;
    for reg_id in &registered {
        until_logged(
            &cluster,
            0,
            "the queue watch of a registration being open on its node (else it polls, ten minutes away)",
            "a registration's queue watch is open",
            "reg_id",
            reg_id,
        )
        .await?;
    }
    let order = Behaviour::PanicOnFirstAttempt("first".to_owned()).order_id("wake-passed-on");
    let started = format!("started {order}");

    let handle = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    until_in(&cluster, call_id, WireState::Backoff).await?;
    until_call_watched(&cluster, 0, call_id).await?;
    cluster.until_credits_advertised(Orders::CREATE, 2).await?;
    until_the_retry_timers_sleep(&cluster).await?;
    cluster.advance_clock(PAST_THE_FIRST_BACKOFF).await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert!(
        matches!(completion, Completion::Response(_)),
        "{completion:?}"
    );
    let status = recorded(&cluster, 0, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 2);
    first.exactly(&started, 1).await?;
    second.exactly(&started, 1).await?;
    Ok(())
}
