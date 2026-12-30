//! A result against the deadline of its call, the deadline of a party that joined the call, and a call
//! that lives for half an hour of cluster time.
//!
//! Every order of events is the one the scenario makes: a gate holds the handler, and the manual clock moves
//! the cluster across the deadline. No margin of real time decides which comes first.

use std::time::Duration;

use ostrel_contract_fixtures::billing_contract::pb as billing;
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::frame_relay::{Direction, FrameRelay, Rpc};
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallState as WireState, Executed as WireExecuted, OutcomeCode as WireCode,
};
use ostrel_sdk::{Attachment, CallTimeout, Executed, OutcomeCode};
use prost::Message as _;

use crate::support::{
    HEARTBEAT_THAT_RENEWS, TOKENS_OUT_OF_REACH_OF_THE_CLOCK, Test, accepted, cluster_with, failed,
    invoice_of, issue_call, options, outcome_of, recorded, triple, until_call_watched,
};

/// What a caller gives a call, which the cluster's timeout allows.
const CALL_TIMEOUT: Duration = Duration::from_mins(20);
/// How far the clock moves to leave a call five seconds before its deadline.
const FIVE_SECONDS_BEFORE_THE_DEADLINE: Duration = Duration::from_secs(20 * 60 - 5);
/// The longest a call may last on these clusters, and so the longest a caller may give one.
const LONGEST_CALL: Duration = Duration::from_mins(31);
/// What a wait that follows a move of the manual clock is given beyond `GRACE`. It only bounds how long a
/// failure takes to be reported: a move is carried into the nodes before `advance_clock` returns.
const CLOCK_REFRESH: Duration = Duration::from_secs(10);

fn on_a_manual_clock(nodes: usize, lease_ttl: Duration) -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                manual_clock: true,
                op_timeout: Some(LONGEST_CALL),
                token_ttl: Some(TOKENS_OUT_OF_REACH_OF_THE_CLOCK),
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        timing: Timing {
            lease_ttl,
            ..Timing::default()
        },
        ..options(nodes)
    }
}

async fn state_of(
    cluster: &Cluster,
    call_id: CallId,
) -> Result<WireState, Box<dyn std::error::Error>> {
    Ok(recorded(cluster, 2, call_id).await?.state())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_result_that_arrives_just_before_the_deadline_ends_the_call_ok_and_the_deadline_changes_nothing()
-> Test {
    let cluster = cluster_with(on_a_manual_clock(3, Duration::from_hours(3))).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("before");
    let handle = accepted(&caller, issue_call(&order, CALL_TIMEOUT)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    until_call_watched(&cluster, 0, handle.call_id()).await?;

    cluster
        .advance_clock(FIVE_SECONDS_BEFORE_THE_DEADLINE)
        .await?;
    responder.release("held").await?;
    let completion = bounded("the result", GRACE, handle.result()).await?;
    cluster.advance_clock(Duration::from_secs(10)).await?;

    assert_eq!(invoice_of(completion)?, invoice_number(&order));
    let status = until("the call read back", GRACE + CLOCK_REFRESH, || async {
        let status = recorded(&cluster, 2, call_id).await.ok()?;
        (status.state() == WireState::Completed).then_some(status)
    })
    .await?;
    assert_eq!(
        triple(outcome_of(&status)?),
        (WireCode::Ok, WireExecuted::Yes, "")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_result_that_arrives_after_the_deadline_is_recorded_as_the_outcome_and_the_caller_keeps_the_deadline_it_was_told()
-> Test {
    let cluster = cluster_with(on_a_manual_clock(3, Duration::from_hours(3))).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("after");
    let handle = accepted(&caller, issue_call(&order, CALL_TIMEOUT)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    until_call_watched(&cluster, 0, handle.call_id()).await?;

    cluster
        .advance_clock(CALL_TIMEOUT + Duration::from_secs(1))
        .await?;
    let completion = bounded("the deadline", GRACE + CLOCK_REFRESH, handle.result()).await?;
    responder.release("held").await?;
    responder
        .event("the handler ending", &format!("finished {order}"), GRACE)
        .await?;

    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::DeadlineExceeded, Executed::Unknown, "")
    );
    let status = until("the call completed", GRACE, || async {
        let status = recorded(&cluster, 2, call_id).await.ok()?;
        (status.state() == WireState::Completed).then_some(status)
    })
    .await?;
    assert_eq!(
        triple(outcome_of(&status)?),
        (WireCode::Ok, WireExecuted::Yes, "")
    );
    assert_eq!(
        billing::Invoice::decode(status.payload.as_slice())?.number,
        invoice_number(&order)
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_party_that_attached_with_a_shorter_deadline_gets_deadline_exceeded_while_the_call_runs_on()
-> Test {
    let cluster = cluster_with(on_a_manual_clock(3, Duration::from_hours(3))).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("joined");
    let handle = accepted(&caller, issue_call(&order, CALL_TIMEOUT)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    until_call_watched(&cluster, 0, handle.call_id()).await?;
    let attacher = cluster.client(2).await?;
    let Attachment::Running(joined) = attacher
        .attach(
            call_id,
            Some(CallTimeout::try_from(Duration::from_mins(1))?),
        )
        .await
        .map_err(|failure| format!("{failure:?}"))?
    else {
        return Err("the call that was still running had ended".into());
    };

    cluster.advance_clock(Duration::from_secs(61)).await?;
    let joined_ending = bounded(
        "the attachment's deadline",
        GRACE + CLOCK_REFRESH,
        joined.result(),
    )
    .await?;

    let failure = failed(joined_ending)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::DeadlineExceeded, Executed::Unknown, "")
    );
    assert_eq!(state_of(&cluster, call_id).await?, WireState::Running);
    responder.release("held").await?;
    let completion = bounded("the result", GRACE, handle.result()).await?;
    assert_eq!(invoice_of(completion)?, invoice_number(&order));
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_party_that_attached_with_a_deadline_after_the_calls_keeps_waiting_and_gets_the_late_ok()
-> Test {
    let cluster = cluster_with(on_a_manual_clock(3, Duration::from_hours(3))).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("outliving");
    let handle = accepted(&caller, issue_call(&order, CALL_TIMEOUT)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    until_call_watched(&cluster, 0, handle.call_id()).await?;
    cluster
        .advance_clock(FIVE_SECONDS_BEFORE_THE_DEADLINE)
        .await?;
    let attacher = cluster.client(2).await?;
    let Attachment::Running(joined) = attacher
        .attach(
            call_id,
            Some(CallTimeout::try_from(Duration::from_mins(5))?),
        )
        .await
        .map_err(|failure| format!("{failure:?}"))?
    else {
        return Err("the call that was still running had ended".into());
    };

    cluster.advance_clock(Duration::from_secs(6)).await?;
    let callers_ending =
        bounded("the call deadline", GRACE + CLOCK_REFRESH, handle.result()).await?;
    cluster.advance_clock(Duration::from_mins(1)).await?;
    let call_while_stopping = state_of(&cluster, call_id).await?;
    responder.release("held").await?;
    let joined_ending = bounded("the late result", GRACE, joined.result()).await?;

    let failure = failed(callers_ending)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::DeadlineExceeded, Executed::Unknown, "")
    );
    assert_eq!(call_while_stopping, WireState::Running);
    assert_eq!(invoice_of(joined_ending)?, invoice_number(&order));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_whose_handler_holds_for_thirty_minutes_of_cluster_time_ends_ok_without_a_second_attempt()
-> Test {
    const LEASE: Duration = Duration::from_mins(10);
    const STEP: Duration = Duration::from_mins(2);
    const STEPS: u32 = 15;
    let mut options = on_a_manual_clock(3, LEASE);
    options.timing.heartbeat_interval = HEARTBEAT_THAT_RENEWS;
    let cluster = cluster_with(options).await?;
    let through_relay = FrameRelay::start(vec![cluster.data_address(1)]).await?;
    let mut responder = cluster.responder_through(&through_relay.endpoint(), 1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("half-an-hour");
    let handle = accepted(&caller, issue_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    until_call_watched(&cluster, 0, handle.call_id()).await?;
    let mut heartbeats = through_relay.count(Rpc::Session, Direction::ToNode, "Heartbeat")?;

    for _step in 0..STEPS {
        cluster.advance_clock(STEP).await?;
        heartbeats = through_relay
            .until_count(
                "a heartbeat of the responder after the clock moved",
                Rpc::Session,
                Direction::ToNode,
                "Heartbeat",
                heartbeats + 1,
                GRACE,
            )
            .await?;
    }
    let still_running = state_of(&cluster, call_id).await?;
    responder.release("held").await?;
    let completion = bounded("the result", GRACE, handle.result()).await?;

    assert_eq!(still_running, WireState::Running);
    assert_eq!(invoice_of(completion)?, invoice_number(&order));
    responder.exactly(&format!("started {order}"), 1).await?;
    let status = recorded(&cluster, 2, call_id).await?;
    let outcome = outcome_of(&status)?;
    assert_eq!(triple(outcome), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(outcome.attempts, 1);
    Ok(())
}

/// The heartbeats of a Session are the only other way a handler learns of a deadline, and this cluster's come
/// far less often than a scenario waits.
fn on_a_manual_clock_with_rare_heartbeats(nodes: usize) -> ClusterOptions {
    ClusterOptions {
        timing: Timing {
            heartbeat_interval: Duration::from_mins(5),
            lease_ttl: Duration::from_hours(3),
            ..Timing::default()
        },
        ..on_a_manual_clock(nodes, Duration::from_hours(3))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_deadline_reaches_the_handler_on_another_node_long_before_its_next_heartbeat() -> Test {
    let cluster = cluster_with(on_a_manual_clock_with_rare_heartbeats(3)).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::AfterCancelled("never".to_owned()).order_id("deadline-fast-path");
    let handle = accepted(&caller, issue_call(&order, CALL_TIMEOUT)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    until_call_watched(&cluster, 0, handle.call_id()).await?;

    cluster
        .advance_clock(CALL_TIMEOUT + Duration::from_secs(1))
        .await?;

    responder
        .event(
            "the handler told to stop",
            &format!("cancelled {order}"),
            GRACE + CLOCK_REFRESH,
        )
        .await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;
    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::DeadlineExceeded, Executed::Unknown, "")
    );
    let status = recorded(&cluster, 2, call_id).await?;
    assert_eq!(outcome_of(&status)?.attempts, 1);
    responder.release("never").await?;
    Ok(())
}

/// One minute past the fifteen the access tokens of this scenario's cluster last: the node closes the Session of a
/// responder whose token has expired at its next check.
const PAST_THE_TOKEN: Duration = Duration::from_mins(16);
/// A heartbeat interval no wait of a scenario reaches, so that only the heartbeat a resumed Session sends as it
/// opens can tell a handler that its call ended.
const HEARTBEAT_OUT_OF_REACH: Duration = Duration::from_mins(30);
/// How far the clock still has to go from [`PAST_THE_TOKEN`] to pass the deadline of a call given `CALL_TIMEOUT`.
const REST_OF_THE_DEADLINE: Duration = Duration::from_secs(4 * 60 + 1);

#[tokio::test(flavor = "multi_thread")]
async fn a_deadline_that_passes_while_the_responder_has_no_session_reaches_its_handler_with_the_first_heartbeat_of_the_next_one()
-> Test {
    let mut options = on_a_manual_clock(3, Duration::from_hours(3));
    options.timing.heartbeat_interval = HEARTBEAT_OUT_OF_REACH;
    options.extra.options.token_ttl = Some(Duration::from_mins(15));
    let cluster = cluster_with(options).await?;
    let through_relay = FrameRelay::start(vec![cluster.data_address(1)]).await?;
    let mut responder = cluster.responder_through(&through_relay.endpoint(), 1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::AfterCancelled("never".to_owned()).order_id("between-sessions");
    let handle = accepted(&caller, issue_call(&order, CALL_TIMEOUT)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    until_call_watched(&cluster, 0, handle.call_id()).await?;
    let hellos = through_relay.count(Rpc::Session, Direction::ToNode, "Hello")?;
    through_relay.hold(Rpc::Session, Direction::ToNode);

    cluster.advance_clock(PAST_THE_TOKEN).await?;
    through_relay
        .until_count(
            "the responder opening a Session again",
            Rpc::Session,
            Direction::ToNode,
            "Hello",
            hellos + 1,
            GRACE + CLOCK_REFRESH,
        )
        .await?;
    cluster.advance_clock(REST_OF_THE_DEADLINE).await?;
    let completion = bounded("the deadline", GRACE + CLOCK_REFRESH, handle.result()).await?;
    through_relay.release(Rpc::Session, Direction::ToNode);

    responder
        .event(
            "the handler told to stop",
            &format!("cancelled {order}"),
            GRACE + CLOCK_REFRESH,
        )
        .await?;
    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::DeadlineExceeded, Executed::Unknown, "")
    );
    responder.release("never").await?;
    Ok(())
}

/// How far a skewed responder's wall clock is from the nodes'.
const AN_HOUR: Duration = Duration::from_hours(1);

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_whose_wall_clock_is_an_hour_ahead_serves_a_call_to_its_end() -> Test {
    let cluster = cluster_with(on_a_manual_clock(3, Duration::from_hours(3))).await?;
    let mut responder = cluster.responder_clock_ahead(1, "warehouse", 2, AN_HOUR)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::GateUnlessStopped("held".to_owned()).order_id("hour-ahead");
    let handle = accepted(&caller, issue_call(&order, CALL_TIMEOUT)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    responder.release("held").await?;
    let completion = bounded("the result", GRACE, handle.result()).await?;

    assert_eq!(invoice_of(completion)?, invoice_number(&order));
    responder
        .event("the handler ending", &format!("finished {order}"), GRACE)
        .await?;
    assert!(
        !responder.has_reported(&format!("cancelled {order}")),
        "the handler was told to stop before its time was out"
    );
    let status = until("the call completed", GRACE, || async {
        let status = recorded(&cluster, 2, call_id).await.ok()?;
        (status.state() == WireState::Completed).then_some(status)
    })
    .await?;
    assert_eq!(
        triple(outcome_of(&status)?),
        (WireCode::Ok, WireExecuted::Yes, "")
    );
    Ok(())
}

/// A call timeout the responder counts down in real time. It is the awaited condition itself, not an ordering:
/// the nodes' clock stands still until the scenario moves it, so only the responder counting the time its node
/// said was left can stop the handler before then, and the bound on that wait is the time itself and `GRACE` on top of it.
const A_FEW_SECONDS: Duration = Duration::from_secs(3);

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_whose_wall_clock_is_an_hour_behind_has_its_handler_stopped_when_its_time_left_has_passed()
-> Test {
    let cluster = cluster_with(on_a_manual_clock(3, Duration::from_hours(3))).await?;
    let mut responder = cluster.responder_clock_behind(1, "warehouse", 2, AN_HOUR)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::AfterCancelled("never".to_owned()).order_id("hour-behind");
    let handle = accepted(&caller, issue_call(&order, A_FEW_SECONDS)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    until_call_watched(&cluster, 0, handle.call_id()).await?;

    responder
        .event(
            "the handler told to stop by the time its node said was left",
            &format!("cancelled {order}"),
            A_FEW_SECONDS + GRACE,
        )
        .await?;
    cluster
        .advance_clock(A_FEW_SECONDS + Duration::from_secs(1))
        .await?;
    let completion = bounded("the deadline", GRACE + CLOCK_REFRESH, handle.result()).await?;

    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::DeadlineExceeded, Executed::Unknown, "")
    );
    responder.release("never").await?;
    Ok(())
}
