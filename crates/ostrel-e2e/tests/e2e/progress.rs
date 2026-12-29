//! An attempt of an op that asks for progress that reports none within the interval is told to stop and ends
//! `RESPONDER_FAILED` with the detail code `PROGRESS_TIMEOUT`, retried or final as its policy says. A heartbeat is
//! not progress.
//!
//! The handler is a Session written by hand, so a scenario decides every frame it sends; the manual clock moves
//! the cluster across the interval and the backoff. A heartbeat that carries a progress report re-arms the
//! interval; one that carries none renews the lease only.

use std::error::Error;
use std::time::Duration;

use ostrel_backend::types::ExpiryKind;
use ostrel_contract_fixtures::billing_contract::{self, Invoices};
use ostrel_contract_fixtures::broadcast_contract::Notices;
use ostrel_contract_fixtures::example_contract::{Orders, OrdersClient, pb as orders_pb};
use ostrel_core::armed_waits::{ATTACHMENT_POLL_LABEL, CALL_WATCH_LABEL, instance_label};
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::raw_client::{RawStream, call_header};
use ostrel_e2e::wait::{GRACE, bounded, read_within, until};
use ostrel_e2e::warehouse::{
    Behaviour, FIRST_PERCENT, FIRST_REPORT, SECOND_PERCENT, SECOND_REPORT,
};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AttemptRef, CallHeader, CallState as WireState, CancelAck, Executed as WireExecuted,
    Invocation, InvokeClientFrame, InvokeServerFrame, OutcomeCode as WireCode,
    Progress as WireProgress, Result as WireResult, attempt_state, invoke_client_frame,
    invoke_server_frame, result as wire_result, session_client_frame, session_server_frame,
};
use ostrel_sdk::{CallHandle, Completion};
use prost::Message as _;

use crate::broadcast::{cluster_of_groups_with, notice_header, until_started};
use crate::session::{
    Answer, Session, billing_registration, frame, grant_credits, heartbeat_reporting,
    heartbeat_reporting_progress, next_frame, open_with_welcome, register, result_frame,
};
use crate::support::{
    FIRST_BACKOFF, HEARTBEAT_THAT_RENEWS, LEASE_TTL, LONGEST_CALL,
    TOKENS_OUT_OF_REACH_OF_THE_CLOCK, Test, accepted, accepted_call_id, attach_header_frame,
    cluster_with, create_call, dispatches_of, issue_call, options, outcome_of, recorded,
    retry_policy, retrying, triple, until_the_wake_left_the_calls_alone,
};

const PROGRESS_INTERVAL: Duration = Duration::from_mins(10);
const HALF_THE_INTERVAL: Duration = Duration::from_mins(5);
const REST_OF_THE_INTERVAL: Duration = Duration::from_mins(6);
const UNDER_THE_INTERVAL: Duration = Duration::from_mins(8);
const PAST_THE_INTERVAL: Duration = Duration::from_mins(11);
const NINE_MINUTES: Duration = Duration::from_mins(9);
const TWO_MINUTES: Duration = Duration::from_mins(2);
/// How far the clock goes to open the window in which a stream holds back its next progress frame after one it
/// sent, which only a move of the clock passes.
const PAST_THE_PROGRESS_WINDOW: Duration = Duration::from_secs(2);
const BROADCAST_CALL: Duration = ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES;

fn asking_for_progress() -> ClusterOptions {
    asking_for_progress_on(1)
}

fn asking_for_progress_on(nodes: usize) -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                manual_clock: true,
                op_timeout: Some(LONGEST_CALL),
                progress_interval: Some(PROGRESS_INTERVAL),
                token_ttl: Some(TOKENS_OUT_OF_REACH_OF_THE_CLOCK),
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        timing: Timing {
            heartbeat_interval: HEARTBEAT_THAT_RENEWS,
            lease_ttl: LEASE_TTL,
            ..Timing::default()
        },
        ..options(nodes)
    }
}

/// A Session that holds the attempt of a call it was given and has reported nothing since.
pub(crate) async fn holding_an_attempt(
    cluster: &Cluster,
    invoice: &str,
) -> Result<(Session, AttemptRef, CallHandle, CallId), Box<dyn Error>> {
    let (session, invocation, handle, call_id) = given_an_invocation(cluster, invoice).await?;
    let attempt = invocation
        .r#ref
        .ok_or("the invocation has no attempt reference")?;
    Ok((session, attempt, handle, call_id))
}

/// A Session that was given the invocation of a call.
async fn given_an_invocation(
    cluster: &Cluster,
    invoice: &str,
) -> Result<(Session, Invocation, CallHandle, CallId), Box<dyn Error>> {
    let (mut session, _welcome) = open_with_welcome(&cluster.raw_client(0).await?).await?;
    let Answer::Registered(registered) =
        register(&mut session, billing_registration("raw", "raw")).await?
    else {
        return Err("the registration was refused".into());
    };
    grant_credits(&mut session, &registered.reg_id, 1).await?;
    let caller = cluster.client(0).await?;
    let handle = accepted(&caller, issue_call(invoice, LONGEST_CALL)?).await?;
    let session_server_frame::Frame::Invocation(invocation) = next_frame(&mut session).await?
    else {
        return Err("the session was given no invocation".into());
    };
    let call_id = handle.call_id();
    Ok((session, invocation, handle, call_id))
}

pub(crate) async fn state_of(
    session: &mut Session,
    attempt: &AttemptRef,
) -> Result<attempt_state::State, Box<dyn Error>> {
    let states = heartbeat_reporting(session, std::slice::from_ref(attempt)).await?;
    Ok(states
        .into_iter()
        .find(|(reported, _state)| reported == attempt)
        .ok_or("the heartbeat was not answered for the attempt")?
        .1)
}

/// Moves the clock across the interval in two steps with a heartbeat between them, and waits for a reaper to
/// have handled what fell due.
async fn silent_for_the_interval(
    cluster: &Cluster,
    session: &mut Session,
    attempt: &AttemptRef,
) -> Result<attempt_state::State, Box<dyn Error>> {
    cluster.advance_clock(HALF_THE_INTERVAL).await?;
    let early = state_of(session, attempt).await?;
    cluster.advance_clock(REST_OF_THE_INTERVAL).await?;
    cluster.until_reapers_passed(ExpiryKind::Progress).await?;
    Ok(early)
}

fn cancel_ack(
    attempt: &AttemptRef,
) -> ostrel_gateway_proto::ostrel::gateway::v1::SessionClientFrame {
    frame(session_client_frame::Frame::Result(WireResult {
        r#ref: Some(attempt.clone()),
        result: Some(wire_result::Result::Cancelled(CancelAck {})),
    }))
}

#[tokio::test(flavor = "multi_thread")]
async fn an_attempt_that_only_heartbeats_is_told_to_stop_and_ends_its_call_responder_failed_progress_timeout()
-> Test {
    let cluster = cluster_with(asking_for_progress()).await?;
    let (mut session, attempt, handle, call_id) =
        holding_an_attempt(&cluster, "INV-silent").await?;

    let early = silent_for_the_interval(&cluster, &mut session, &attempt).await?;
    let late = state_of(&mut session, &attempt).await?;
    let waiting = recorded(&cluster, 0, call_id).await?;
    session.send(cancel_ack(&attempt)).await?;
    let session_server_frame::Frame::ResultAck(ack) = next_frame(&mut session).await? else {
        return Err("the cancel acknowledgement was not answered".into());
    };
    let status = until("the call ending", GRACE, || async {
        let status = recorded(&cluster, 0, call_id).await.ok()?;
        (status.state() == WireState::Completed).then_some(status)
    })
    .await?;
    drop(handle);

    assert_eq!(early, attempt_state::State::Running);
    assert_eq!(late, attempt_state::State::CancelRequested);
    assert_eq!(
        waiting.state(),
        WireState::Running,
        "the call waits for the handler that may still be running"
    );
    assert_eq!((ack.accepted, ack.retry), (true, false));
    let ended = outcome_of(&status)?;
    assert_eq!(
        triple(ended),
        (
            WireCode::ResponderFailed,
            WireExecuted::Unknown,
            "PROGRESS_TIMEOUT"
        )
    );
    assert_eq!(ended.attempts, 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_attempt_that_is_not_yet_silent_for_the_whole_interval_is_left_running() -> Test {
    let cluster = cluster_with(asking_for_progress()).await?;
    let (mut session, attempt, _handle, call_id) =
        holding_an_attempt(&cluster, "INV-in-time").await?;

    cluster.advance_clock(UNDER_THE_INTERVAL).await?;
    cluster.until_reapers_passed(ExpiryKind::Progress).await?;
    let state = state_of(&mut session, &attempt).await?;

    assert_eq!(state, attempt_state::State::Running);
    assert_eq!(
        recorded(&cluster, 0, call_id).await?.state(),
        WireState::Running
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopping_attempt_that_answers_before_it_ends_wins_the_call_with_its_result() -> Test {
    let cluster = cluster_with(asking_for_progress()).await?;
    let (mut session, attempt, handle, call_id) = holding_an_attempt(&cluster, "INV-late").await?;
    cluster.advance_clock(PAST_THE_INTERVAL).await?;
    cluster.until_reapers_passed(ExpiryKind::Progress).await?;
    assert_eq!(
        state_of(&mut session, &attempt).await?,
        attempt_state::State::CancelRequested
    );

    session.send(result_frame(&attempt, "INV-late")).await?;
    let session_server_frame::Frame::ResultAck(ack) = next_frame(&mut session).await? else {
        return Err("the result was not acknowledged".into());
    };
    let status = recorded(&cluster, 0, call_id).await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert_eq!((ack.accepted, ack.retry), (true, false));
    assert!(
        matches!(completion, Completion::Response(_)),
        "{completion:?}"
    );
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_silent_attempt_the_policy_retries_is_retried_after_the_backoff_and_the_retry_serves_the_call()
-> Test {
    let mut cluster_options = retrying(1, retry_policy());
    cluster_options.extra.options.progress_interval = Some(PROGRESS_INTERVAL);
    let cluster = cluster_with(cluster_options).await?;
    let stalled = cluster.responder(0, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    stalled.until_ready(GRACE).await?;
    let order = Behaviour::AfterCancelledOnFirstAttempt("never".to_owned()).order_id("silent");
    let started = format!("started {order}");
    let handle = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    stalled
        .event("the first attempt starting", &started, GRACE)
        .await?;

    cluster
        .advance_clock_renewing(PAST_THE_INTERVAL, Orders::CREATE, 1)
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
async fn a_handler_that_reports_within_every_interval_is_never_stopped_and_ends_ok() -> Test {
    let cluster = cluster_with(asking_for_progress()).await?;
    let (mut session, attempt, handle, call_id) =
        holding_an_attempt(&cluster, "INV-reporting").await?;

    let mut heartbeat_answers = Vec::new();
    for percent in [25, 50, 75] {
        cluster.advance_clock(UNDER_THE_INTERVAL).await?;
        cluster.until_reapers_passed(ExpiryKind::Progress).await?;
        let reported = heartbeat_reporting_progress(&mut session, &attempt, percent).await?;
        heartbeat_answers.push(reported);
    }
    let running = recorded(&cluster, 0, call_id).await?;
    session
        .send(result_frame(&attempt, "INV-reporting"))
        .await?;
    let session_server_frame::Frame::ResultAck(ack) = next_frame(&mut session).await? else {
        return Err("the result was not acknowledged".into());
    };
    let completion = bounded("the call ending", GRACE, handle.result()).await?;
    let status = recorded(&cluster, 0, call_id).await?;

    assert_eq!(
        heartbeat_answers,
        vec![vec![(attempt.clone(), attempt_state::State::Running)]; 3]
    );
    assert_eq!(running.state(), WireState::Running);
    assert_eq!((ack.accepted, ack.retry), (true, false));
    assert!(
        matches!(completion, Completion::Response(_)),
        "{completion:?}"
    );
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_handler_that_stops_reporting_is_stopped_one_interval_after_its_last_report() -> Test {
    let cluster = cluster_with(asking_for_progress()).await?;
    let (mut session, attempt, _handle, call_id) =
        holding_an_attempt(&cluster, "INV-quiet").await?;
    cluster.advance_clock(UNDER_THE_INTERVAL).await?;
    let reported = heartbeat_reporting_progress(&mut session, &attempt, 10).await?;

    cluster.advance_clock(NINE_MINUTES).await?;
    cluster.until_reapers_passed(ExpiryKind::Progress).await?;
    let within = state_of(&mut session, &attempt).await?;
    let still_running = recorded(&cluster, 0, call_id).await?;
    cluster.advance_clock(TWO_MINUTES).await?;
    cluster.until_reapers_passed(ExpiryKind::Progress).await?;
    let past = state_of(&mut session, &attempt).await?;

    assert_eq!(
        reported,
        vec![(attempt.clone(), attempt_state::State::Running)]
    );
    assert_eq!(
        within,
        attempt_state::State::Running,
        "seventeen minutes in, nine since the report, which the interval allows"
    );
    assert_eq!(still_running.state(), WireState::Running);
    assert_eq!(past, attempt_state::State::CancelRequested);
    Ok(())
}

const ATTEMPT_TIMEOUT: Duration = Duration::from_mins(30);

#[tokio::test(flavor = "multi_thread")]
async fn an_invocation_tells_its_handler_the_progress_interval_and_the_deadline_of_its_attempt()
-> Test {
    let mut cluster_options = asking_for_progress();
    cluster_options.extra.options.attempt_timeout = Some(ATTEMPT_TIMEOUT);
    let cluster = cluster_with(cluster_options).await?;

    let (_session, invocation, _handle, _call_id) =
        given_an_invocation(&cluster, "INV-told").await?;

    let attempt_deadline = invocation
        .attempt_deadline
        .ok_or("the invocation names no attempt deadline")?;
    let lease_expires_at = invocation
        .lease_expires_at
        .ok_or("the invocation names no lease end")?;
    assert_eq!(
        invocation.progress_interval,
        Some(prost_types::Duration {
            seconds: i64::try_from(PROGRESS_INTERVAL.as_secs())?,
            nanos: 0
        })
    );
    assert_eq!(
        attempt_deadline.seconds - lease_expires_at.seconds,
        i64::try_from(ATTEMPT_TIMEOUT.as_secs())? - i64::try_from(LEASE_TTL.as_secs())?,
        "the lease and the deadline both count from the claim"
    );
    assert_eq!(invocation.declared_errors, Vec::<String>::new());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invocation_of_an_op_without_progress_or_an_attempt_timeout_names_neither() -> Test {
    let cluster = cluster_with(options(1)).await?;
    let (mut session, _welcome) = open_with_welcome(&cluster.raw_client(0).await?).await?;
    let Answer::Registered(registered) =
        register(&mut session, billing_registration("raw", "raw")).await?
    else {
        return Err("the registration was refused".into());
    };
    grant_credits(&mut session, &registered.reg_id, 1).await?;
    let caller = cluster.client(0).await?;
    let _handle = accepted(&caller, issue_call("INV-plain", LONGEST_CALL)?).await?;

    let session_server_frame::Frame::Invocation(invocation) = next_frame(&mut session).await?
    else {
        return Err("the session was given no invocation".into());
    };

    assert_eq!(
        (invocation.progress_interval, invocation.attempt_deadline),
        (None, None)
    );
    Ok(())
}

fn reporting_when_released() -> Behaviour {
    Behaviour::ReportsProgress {
        report: "report".to_owned(),
        finish: "finish".to_owned(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_that_reports_progress_is_not_stopped_though_it_outlives_the_interval() -> Test
{
    let cluster = cluster_with(asking_for_progress()).await?;
    let mut responder = cluster.responder(0, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = reporting_when_released().order_id("reporting");
    let handle = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    cluster
        .advance_clock_renewing(UNDER_THE_INTERVAL, Orders::CREATE, 1)
        .await?;
    cluster.until_reapers_passed(ExpiryKind::Progress).await?;
    responder.release("report").await?;
    let reported = until("the report reaching the call", GRACE, || async {
        recorded(&cluster, 0, call_id).await.ok()?.progress
    })
    .await?;
    cluster.advance_clock(UNDER_THE_INTERVAL).await?;
    cluster.until_reapers_passed(ExpiryKind::Progress).await?;
    let running = recorded(&cluster, 0, call_id).await?;
    responder.release("finish").await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;
    let status = recorded(&cluster, 0, call_id).await?;

    assert_eq!(
        (reported.percent, reported.message.as_str()),
        (Some(50), "half way")
    );
    assert_eq!(running.state(), WireState::Running);
    responder.exactly(&format!("cancelled {order}"), 0).await?;
    assert!(
        matches!(completion, Completion::Response(_)),
        "{completion:?}"
    );
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_that_reports_no_progress_is_stopped_and_its_call_ends_progress_timeout() -> Test
{
    let cluster = cluster_with(asking_for_progress()).await?;
    let mut responder = cluster.responder(0, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::AfterCancelled("never".to_owned()).order_id("silent");
    let handle = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    cluster.advance_clock(PAST_THE_INTERVAL).await?;
    cluster.until_reapers_passed(ExpiryKind::Progress).await?;
    responder
        .event(
            "the handler told to stop",
            &format!("cancelled {order}"),
            GRACE,
        )
        .await?;
    let session = cluster.session_serving(Orders::CREATE, "warehouse").await?;
    cluster
        .kill_responder(&mut responder, None, &session)
        .await?;
    cluster
        .advance_clock(LEASE_TTL + Duration::from_secs(1))
        .await?;
    let status = until("the call ending", GRACE, || async {
        let status = recorded(&cluster, 0, call_id).await.ok()?;
        (status.state() == WireState::Completed).then_some(status)
    })
    .await?;

    let ended = outcome_of(&status)?;
    assert_eq!(
        triple(ended),
        (
            WireCode::ResponderFailed,
            WireExecuted::Unknown,
            "PROGRESS_TIMEOUT"
        )
    );
    assert_eq!(ended.attempts, 1);
    Ok(())
}

type CallerStream = RawStream<InvokeClientFrame, InvokeServerFrame>;

/// A call of `Invoices/Issue` made on a raw stream of a caller that lists `capabilities`, with the Session that
/// holds its attempt.
async fn reported_call(
    cluster: &Cluster,
    capabilities: &str,
) -> Result<(Session, AttemptRef, CallerStream, CallId), Box<dyn Error>> {
    let (mut session, _welcome) = open_with_welcome(&cluster.raw_client(0).await?).await?;
    let Answer::Registered(registered) =
        register(&mut session, billing_registration("raw", "raw")).await?
    else {
        return Err("the registration was refused".into());
    };
    grant_credits(&mut session, &registered.reg_id, 1).await?;
    let request = billing_contract::pb::IssueRequest {
        order_id: "ORD-reported".to_owned(),
    };
    let header = CallHeader {
        timeout: Some(prost_types::Duration::try_from(LONGEST_CALL)?),
        type_name: "acme.billing.v1.IssueRequest".to_owned(),
        ..call_header(Invoices::ISSUE, request.encode_to_vec())
    };
    let mut caller = cluster.raw_client(0).await?.invoke_listing(capabilities);
    caller
        .send(InvokeClientFrame {
            frame: Some(invoke_client_frame::Frame::Header(header)),
        })
        .await?;
    let call_id = accepted_call_id(&mut caller).await?;
    let session_server_frame::Frame::Invocation(invocation) = next_frame(&mut session).await?
    else {
        return Err("the session was given no invocation".into());
    };
    let attempt = invocation
        .r#ref
        .ok_or("the invocation has no attempt reference")?;
    until_watching(cluster, call_id, 1).await?;
    Ok((session, attempt, caller, call_id))
}

/// Answers once `parties` waiting on the call hold its watch open on node 0. A watch the Backend has not
/// subscribed by the time the node's manual clock passes its bound polls instead, and a poll on a clock the
/// scenario does not move again never comes: a scenario that moves the clock, or reports progress, and then
/// waits for a frame waits for the watch first.
async fn until_watching(
    cluster: &Cluster,
    call_id: CallId,
    parties: usize,
) -> Result<(), Box<dyn Error>> {
    cluster
        .until_exactly_instances_live(0, &instance_label(CALL_WATCH_LABEL, &call_id), parties)
        .await?;
    Ok(())
}

/// The next progress frame of a call stream, which only keepalives may precede. The wait for it as a whole is
/// bounded, so keepalives that keep coming cannot hold a missing progress frame back past the bound, and the
/// failure says how many of them came.
async fn next_progress<Out>(
    stream: &mut RawStream<Out, InvokeServerFrame>,
) -> Result<WireProgress, Box<dyn Error>> {
    let mut keepalives = 0_u32;
    let waiting = async {
        loop {
            match stream.next(GRACE).await?.and_then(|frame| frame.frame) {
                Some(invoke_server_frame::Frame::Progress(progress)) => return Ok(progress),
                Some(invoke_server_frame::Frame::Keepalive(_)) => keepalives += 1,
                other => {
                    return Err(format!("a progress frame was due, got {other:?}").into());
                }
            }
        }
    };
    match bounded("a progress frame", GRACE, waiting).await {
        Ok(next) => next,
        Err(stalled) => Err(format!("{stalled}, after {keepalives} keepalives").into()),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_report_a_responder_makes_reaches_a_caller_that_lists_progress_and_shows_in_get_call()
-> Test {
    let cluster = cluster_with(asking_for_progress()).await?;
    let (mut session, attempt, mut caller, call_id) = reported_call(&cluster, "progress").await?;

    heartbeat_reporting_progress(&mut session, &attempt, 40).await?;
    let frame = next_progress(&mut caller).await?;
    let status = recorded(&cluster, 0, call_id).await?;

    assert_eq!(
        (frame.percent, frame.message.as_str()),
        (Some(40), "40% done")
    );
    let held = status.progress.ok_or("GetCall shows no progress")?;
    assert_eq!(
        (held.percent, held.message.as_str()),
        (Some(40), "40% done")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_that_lists_progress_reads_the_time_the_clock_had_when_each_report_was_recorded_and_an_equal_report_made_later_is_sent_again()
-> Test {
    let cluster = cluster_with(asking_for_progress()).await?;
    let (mut session, attempt, mut caller, _call_id) = reported_call(&cluster, "progress").await?;

    cluster.advance_clock(TWO_MINUTES).await?;
    let first_at = cluster.clock_now()?;
    heartbeat_reporting_progress(&mut session, &attempt, 40).await?;
    let first = next_progress(&mut caller).await?;
    cluster.advance_clock(PAST_THE_PROGRESS_WINDOW).await?;
    let second_at = cluster.clock_now()?;
    heartbeat_reporting_progress(&mut session, &attempt, 40).await?;
    let second = next_progress(&mut caller).await?;

    assert_eq!(first.at, Some(prost_types::Timestamp::from(first_at)));
    assert_eq!(second.at, Some(prost_types::Timestamp::from(second_at)));
    assert_eq!(
        (second.percent, second.message.as_str()),
        (first.percent, first.message.as_str()),
        "the two reports are equal in everything but their time"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_frames_a_caller_is_sent_for_reports_made_in_quick_succession_are_some_of_them_in_order_and_the_last_is_the_last_report()
-> Test {
    let cluster = cluster_with(asking_for_progress()).await?;
    let (mut session, attempt, mut caller, call_id) = reported_call(&cluster, "progress").await?;
    let poll = instance_label(ATTACHMENT_POLL_LABEL, &call_id);

    heartbeat_reporting_progress(&mut session, &attempt, 40).await?;
    let mut percents = vec![next_progress(&mut caller).await?.percent];
    let idle = cluster.until_exactly_instances_asleep(0, &poll, 1).await?;
    heartbeat_reporting_progress(&mut session, &attempt, 41).await?;
    let holding_41 = cluster
        .until_exactly_instances_asleep_after(0, &poll, 1, &idle)
        .await?;
    heartbeat_reporting_progress(&mut session, &attempt, 42).await?;
    cluster
        .until_exactly_instances_asleep_after(0, &poll, 1, &holding_41)
        .await?;
    cluster.advance_clock(Duration::from_secs(10)).await?;
    while percents.last() != Some(&Some(42)) {
        percents.push(next_progress(&mut caller).await?.percent);
    }

    let reports = [Some(40), Some(41), Some(42)];
    let mut remaining = reports.iter();
    assert!(
        percents
            .iter()
            .all(|sent| remaining.by_ref().any(|made| made == sent)),
        "every frame is a report that was made, in the order they were made: {percents:?}"
    );
    assert_eq!(percents.first(), Some(&Some(40)));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_report_is_sent_once_and_no_old_one_precedes_the_next_whatever_heartbeats_come_between()
-> Test {
    let cluster = cluster_with(asking_for_progress()).await?;
    let (mut session, attempt, mut caller, _call_id) = reported_call(&cluster, "progress").await?;

    heartbeat_reporting_progress(&mut session, &attempt, 40).await?;
    let mut percents = vec![next_progress(&mut caller).await?.percent];
    cluster.advance_clock(Duration::from_secs(10)).await?;
    state_of(&mut session, &attempt).await?;
    heartbeat_reporting_progress(&mut session, &attempt, 50).await?;
    while percents.last() != Some(&Some(50)) && percents.len() < FRAMES_BEFORE_THE_NEXT_REPORT {
        percents.push(next_progress(&mut caller).await?.percent);
    }

    assert_eq!(
        percents,
        vec![Some(40), Some(50)],
        "the frames the stream carried up to the next report are the two reports, the first once"
    );
    Ok(())
}

/// The most frames the stream of a call may carry between two reports before the scenario gives up reading: a
/// stream that resends the first report fails on it, and one that sends more than a resend is stopped.
const FRAMES_BEFORE_THE_NEXT_REPORT: usize = 3;

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_that_does_not_list_progress_is_sent_none_while_one_that_lists_it_is_sent_every_report()
-> Test {
    let cluster = cluster_with(asking_for_progress()).await?;
    let (mut session, attempt, mut declining, call_id) =
        reported_call(&cluster, "attach,moved").await?;
    let mut listing = cluster.raw_client(0).await?.attach();
    listing.send(attach_header_frame(call_id)).await?;
    accepted_call_id(&mut listing).await?;
    until_watching(&cluster, call_id, 2).await?;

    heartbeat_reporting_progress(&mut session, &attempt, 40).await?;
    let first = next_progress(&mut listing).await?;
    cluster.advance_clock(Duration::from_secs(10)).await?;
    heartbeat_reporting_progress(&mut session, &attempt, 41).await?;
    let second = next_progress(&mut listing).await?;
    session.send(result_frame(&attempt, "INV-declined")).await?;
    let declined =
        read_within::<_, Box<dyn Error>>("the final frame of the declining stream", GRACE, async {
            let mut declined = Vec::new();
            loop {
                let frame = declining
                    .next(GRACE)
                    .await?
                    .and_then(|frame| frame.frame)
                    .ok_or("the declining stream ended without a final frame")?;
                if matches!(frame, invoke_server_frame::Frame::Final(_)) {
                    return Ok(declined);
                }
                if !matches!(frame, invoke_server_frame::Frame::Keepalive(_)) {
                    declined.push(frame);
                }
            }
        })
        .await?;

    assert_eq!((first.percent, second.percent), (Some(40), Some(41)));
    assert_eq!(
        declined,
        Vec::new(),
        "every report was read by the stream that lists progress, and the caller that does not got only \
         keepalives before its final frame"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_that_lists_progress_is_sent_the_reports_of_two_groups_of_a_broadcast_in_the_order_they_were_made()
-> Test {
    let (cluster, mut responders) =
        cluster_of_groups_with(asking_for_progress_on(3), &["east", "north"]).await?;
    let notice = Behaviour::by_group(
        "progress-of-two-groups",
        &[
            (
                "east",
                &Behaviour::ReportsProgress {
                    report: "east-report".to_owned(),
                    finish: "east-finish".to_owned(),
                },
            ),
            (
                "north",
                &Behaviour::ReportsProgress {
                    report: "north-report".to_owned(),
                    finish: "north-finish".to_owned(),
                },
            ),
        ],
    );
    let client = cluster.raw_client(0).await?;
    let mut caller = client.invoke_listing("progress");
    caller
        .send(notice_header(Notices::ANNOUNCE, &notice, BROADCAST_CALL)?)
        .await?;
    let call_id = accepted_call_id(&mut caller).await?;
    until_started(&responders, &notice).await?;
    until_watching(&cluster, call_id, 1).await?;

    responders[0].release("east-report").await?;
    let first = next_progress(&mut caller).await?;
    responders[1].release("north-report").await?;
    cluster.advance_clock(PAST_THE_PROGRESS_WINDOW).await?;
    let second = next_progress(&mut caller).await?;
    responders[0].release("east-finish").await?;
    responders[1].release("north-finish").await?;

    assert_eq!(
        [first.message.as_str(), second.message.as_str()],
        ["half way in east", "half way in north"],
        "the report of each group's branch reaches the caller, the second replacing the first on the call"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_generated_client_is_handed_the_reports_of_its_handler_in_the_order_they_were_made_and_the_last_report_last()
-> Test {
    let cluster = cluster_with(asking_for_progress()).await?;
    let mut responder = cluster.responder(0, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::ReportsTwice {
        first: "first".to_owned(),
        second: "second".to_owned(),
        finish: "finish".to_owned(),
    }
    .order_id("sdk-reports");
    let (reports, mut heard) = tokio::sync::mpsc::unbounded_channel();
    let call = OrdersClient::new(&caller)
        .create(orders_pb::CreateOrderRequest {
            order_id: order.clone(),
            sku: "A-1".to_owned(),
            quantity: 1,
        })
        .timeout(LONGEST_CALL)
        .on_progress(move |report| drop(reports.send(report)));
    let call = tokio::spawn(async move { call.await });
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    responder.release("first").await?;
    let first = bounded("the first report", GRACE, heard.recv()).await?;
    cluster.advance_clock(Duration::from_secs(10)).await?;
    responder.release("second").await?;
    let second = bounded("the second report", GRACE, heard.recv()).await?;
    responder.release("finish").await?;
    let answered = bounded("the call ending", GRACE, call).await??;
    let after_the_last = bounded("the observer being dropped", GRACE, heard.recv()).await?;

    let first = first.ok_or("the observer was dropped before the first report")?;
    let second = second.ok_or("the observer was dropped before the second report")?;
    assert_eq!(
        (first.percent(), first.message()),
        (Some(FIRST_PERCENT), FIRST_REPORT)
    );
    assert_eq!(
        (second.percent(), second.message()),
        (Some(SECOND_PERCENT), SECOND_REPORT)
    );
    assert_eq!(
        after_the_last, None,
        "no report follows the last one the handler made"
    );
    let response = answered.map_err(|failure| format!("{failure:?}"))?;
    assert_eq!(response.order_id, order);
    Ok(())
}
