//! What a responder's capacity does to a call: the credits it advertises, the registration whose lease ended,
//! the limit of attempts that run at once in one group, and the registration of another client.
//!
//! The responders here are Sessions written by hand, so that a scenario decides exactly which credits the node
//! knows of and when a claim is made. The cluster runs on the manual clock, with a claim grace of minutes, so
//! the real time that passes never reaches it.

use std::error::Error;
use std::time::Duration;

use ostrel_backend::types::ExpiryKind;
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::{ClientSpec, ConfigOptions};
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::session_frames::invocation_in;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AttemptRef, CallState as WireState, CancelRequest, Executed as WireExecuted,
    OutcomeCode as WireCode, Register, RejectReason as WireReason, Welcome, attempt_state,
    cancel_request, session_server_frame,
};
use ostrel_sdk::{CallHandle, Client};

use crate::session::{
    Answer, Session, billing_registration, grant_credits, heartbeat_acked, heartbeat_reporting,
    next_frame, open, open_resuming, open_resuming_attempts, order_result_frame,
    orders_registration, refusal, register, result_frame,
};
use crate::support::{
    LEASE_TTL, LONG_CALL, LONGEST_CALL, PAST_THE_FIRST_BACKOFF, TOKENS_OUT_OF_REACH_OF_THE_CLOCK,
    Test, accepted, busy_responder_cluster, create_call, invoice_of, issue_call, options,
    outcome_of, recorded, retry_policy, triple, until_call_watched, until_the_retry_timers_sleep,
};
use crate::waiting::until_in;

const CLAIM_GRACE: Duration = Duration::from_mins(5);
/// How long a call waits for a responder in a cluster of `waiting_for_a_credit`: longer than the claim grace.
const WAIT: Duration = Duration::from_mins(10);
pub(crate) const UNDER_THE_GRACE: Duration = Duration::from_mins(4);
pub(crate) const PAST_THE_GRACE: Duration = Duration::from_mins(2);
pub(crate) const UNDER_THE_WAIT: Duration = Duration::from_mins(9);
const PAST_THE_WAIT: Duration = Duration::from_mins(2);
const LONG_GRACE: Duration = Duration::from_mins(30);
const TEN_MINUTES: Duration = Duration::from_mins(10);
const PAST_THE_LONG_GRACE: Duration = Duration::from_mins(11);
const PAST_THE_LEASE: Duration = Duration::from_mins(16);
const OTHER_CLIENT: &str = "e2e-other";

pub(crate) fn capacity(group_limit: Option<u32>) -> Result<ClusterOptions, Box<dyn Error>> {
    Ok(ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                manual_clock: true,
                op_timeout: Some(LONGEST_CALL),
                group_max_in_flight: group_limit,
                token_ttl: Some(TOKENS_OUT_OF_REACH_OF_THE_CLOCK),
                clients: vec![
                    ConfigOptions::default().clients.remove(0),
                    ClientSpec::with_secret(OTHER_CLIENT, "other-secret")?,
                ],
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        timing: Timing {
            lease_ttl: LEASE_TTL,
            claim_grace: CLAIM_GRACE,
            sweep_interval: Duration::from_hours(1),
            ..Timing::default()
        },
        ..options(1)
    })
}

pub(crate) async fn cluster_of(options: ClusterOptions) -> Result<Cluster, Box<dyn Error>> {
    crate::support::cluster_with(options).await
}

/// A Session with one registration of `Invoices/Issue` that has been given no credit, whose heartbeat has been
/// acknowledged: the node advertises zero credits for it from then on.
pub(crate) async fn registered_without_credit(
    cluster: &Cluster,
    group: &str,
    capacity: u32,
) -> Result<(Session, String, Welcome), Box<dyn Error>> {
    let (mut session, welcome) =
        crate::session::open_with_welcome(&cluster.raw_client(0).await?).await?;
    let registration = Register {
        capacity,
        ..billing_registration("raw", group)
    };
    let Answer::Registered(registered) = register(&mut session, registration).await? else {
        return Err("the registration was refused".into());
    };
    let written = heartbeat_acked(&mut session).await?;
    assert_eq!(written, Vec::new(), "nothing but the acknowledgement");
    Ok((session, registered.reg_id, welcome))
}

pub(crate) async fn call_of(
    cluster: &Cluster,
    caller: &Client,
    order: &str,
) -> Result<(CallHandle, CallId), Box<dyn Error>> {
    let handle = accepted(caller, issue_call(order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    until_in(cluster, 0, call_id, WireState::Queued).await?;
    until_call_watched(cluster, 0, call_id).await?;
    Ok((handle, call_id))
}

pub(crate) async fn invocation(session: &mut Session) -> Result<AttemptRef, Box<dyn Error>> {
    let frame = next_frame(session).await?;
    let session_server_frame::Frame::Invocation(invocation) = frame else {
        return Err(format!("the session was given {frame:?}, not an invocation").into());
    };
    invocation
        .r#ref
        .ok_or_else(|| "the invocation has no attempt reference".into())
}

/// Awaits the invocation a Session is given by a claim of the node it is open on: nothing announces a slot that a
/// group's limit frees to the Sessions that wait for one, so the invocation comes at the claim tick. One move of
/// the claim interval, ordered on every claim loop of the node being asleep: the call that held the slot has
/// ended by then, so the claim the tick makes finds the slot free, and no tick can come before it.
async fn given_at_a_claim(
    cluster: &Cluster,
    given: impl Future<Output = Result<AttemptRef, Box<dyn Error>>>,
) -> Result<AttemptRef, Box<dyn Error>> {
    cluster
        .until_every_instance_asleep(0, ostrel_core::armed_waits::SESSION_CLAIM_LABEL)
        .await?;
    cluster.advance_clock(cluster.poll_interval()).await?;
    bounded("the invocation the claim tick gives", GRACE, given).await?
}

/// Orders the one move of the claim interval that follows on the call having ended and on every stream of the node
/// being asleep on its poll. A stream learns of the end of its call from a notification, or, where its watch could
/// not be opened in the bound it has, at its poll, which waits on the clock that stands still. The move that
/// reaches the claim loops reaches every poll too, and as the call has ended by then the poll it wakes reads the
/// result, so one move suffices whichever way the stream learns of it.
async fn ended_and_read_again_at_a_poll(
    cluster: &Cluster,
    call_id: CallId,
) -> Result<(), Box<dyn Error>> {
    until_in(cluster, 0, call_id, WireState::Completed).await?;
    cluster
        .until_every_instance_asleep(0, ostrel_core::armed_waits::ATTACHMENT_POLL_LABEL)
        .await?;
    Ok(())
}

/// A cluster whose calls wait for a responder, so that a call to a group without credit is queued.
pub(crate) fn waiting_for_a_credit() -> Result<ClusterOptions, Box<dyn Error>> {
    let mut options = capacity(None)?;
    options.extra.options.wait_for_responder = Some(WAIT);
    Ok(options)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_whose_group_advertises_no_credit_ends_overloaded_at_once_where_it_waits_for_nothing()
-> Test {
    let cluster = cluster_of(capacity(None)?).await?;
    let (_session, _reg_id, _welcome) = registered_without_credit(&cluster, "raw", 1).await?;
    let caller = cluster.client(0).await?;

    let handle = accepted(&caller, issue_call("no-credit", LONGEST_CALL)?).await?;
    until_in(&cluster, 0, handle.call_id(), WireState::Completed).await?;

    let ended = recorded(&cluster, 0, handle.call_id()).await?;
    let outcome = outcome_of(&ended)?;
    assert_eq!(
        triple(outcome),
        (WireCode::Overloaded, WireExecuted::No, "")
    );
    assert_eq!(
        outcome.attempts, 0,
        "no attempt was queued, as for NO_RESPONDERS at dispatch"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_credit_that_frees_up_while_the_call_waits_for_a_responder_is_claimed_by_the_call_that_waited_for_it()
-> Test {
    let cluster = cluster_of(waiting_for_a_credit()?).await?;
    let (mut session, reg_id, _welcome) = registered_without_credit(&cluster, "raw", 1).await?;
    let caller = cluster.client(0).await?;
    let (handle, call_id) = call_of(&cluster, &caller, "freed-up").await?;
    cluster.advance_clock(UNDER_THE_WAIT).await?;
    cluster.until_reapers_passed(ExpiryKind::Queue).await?;
    let before = recorded(&cluster, 0, call_id).await?;

    grant_credits(&mut session, &reg_id, 1).await?;
    let attempt = invocation(&mut session).await?;
    session.send(result_frame(&attempt, "INV-freed-up")).await?;

    assert_eq!((before.state(), before.outcome), (WireState::Queued, None));
    assert_eq!(
        invoice_of(bounded("the result", GRACE, handle.result()).await?)?,
        "INV-freed-up"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_waited_for_a_credit_ends_overloaded_once_its_wait_is_over_and_not_at_the_claim_grace()
-> Test {
    let cluster = cluster_of(waiting_for_a_credit()?).await?;
    let (_session, _reg_id, _welcome) = registered_without_credit(&cluster, "raw", 1).await?;
    let caller = cluster.client(0).await?;
    let (_handle, call_id) = call_of(&cluster, &caller, "no-credit-comes").await?;

    cluster.advance_clock(UNDER_THE_WAIT).await?;
    cluster.until_reapers_passed(ExpiryKind::Queue).await?;
    let before = recorded(&cluster, 0, call_id).await?;
    cluster.advance_clock(PAST_THE_WAIT).await?;
    until_in(&cluster, 0, call_id, WireState::Completed).await?;
    let ended = recorded(&cluster, 0, call_id).await?;

    assert_eq!((before.state(), before.outcome), (WireState::Queued, None));
    let outcome = outcome_of(&ended)?;
    assert_eq!(
        triple(outcome),
        (WireCode::Overloaded, WireExecuted::No, "")
    );
    assert_eq!(outcome.attempts, 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retry_after_overloaded_reaches_the_group_that_has_credit_by_then() -> Test {
    let mut retrying_options = capacity(None)?;
    retrying_options.extra.options.retry = Some(retry_policy());
    let cluster = cluster_of(retrying_options).await?;
    let (_idle, _idle_reg, _welcome) = registered_without_credit(&cluster, "raw", 1).await?;
    let (mut other, other_reg, _welcome) = registered_without_credit(&cluster, "other", 1).await?;
    let caller = cluster.client(0).await?;

    let handle = accepted(&caller, issue_call("second-group", LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    until_in(&cluster, 0, call_id, WireState::Backoff).await?;
    until_call_watched(&cluster, 0, call_id).await?;
    let backing_off = recorded(&cluster, 0, call_id).await?;
    grant_credits(&mut other, &other_reg, 1).await?;
    heartbeat_acked(&mut other).await?;
    until_the_retry_timers_sleep(&cluster).await?;
    cluster.advance_clock(PAST_THE_FIRST_BACKOFF).await?;
    let attempt = invocation(&mut other).await?;
    other
        .send(result_frame(&attempt, "INV-second-group"))
        .await?;

    assert_eq!(
        (backing_off.state(), backing_off.outcome),
        (WireState::Backoff, None)
    );
    assert_eq!(
        invoice_of(bounded("the result", GRACE, handle.result()).await?)?,
        "INV-second-group"
    );
    let ended = recorded(&cluster, 0, call_id).await?;
    let outcome = outcome_of(&ended)?;
    assert_eq!(triple(outcome), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(outcome.attempts, 2);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_queued_in_a_group_whose_responders_are_gone_ends_no_responders_though_another_group_has_some()
-> Test {
    let mut options = capacity(Some(1))?;
    options.timing.claim_grace = LONG_GRACE;
    let cluster = cluster_of(options).await?;
    let (mut eu, eu_reg, _welcome) = registered_without_credit(&cluster, "eu", 2).await?;
    grant_credits(&mut eu, &eu_reg, 2).await?;
    heartbeat_acked(&mut eu).await?;
    let caller = cluster.client(0).await?;
    let _holding = accepted(&caller, issue_call("holds-the-limit", LONGEST_CALL)?).await?;
    let _held = invocation(&mut eu).await?;
    let (_waiting, call_id) = call_of(&cluster, &caller, "queued-in-eu").await?;
    let (mut us, _us_reg, _welcome) = registered_without_credit(&cluster, "us", 1).await?;

    cluster.advance_clock(TEN_MINUTES).await?;
    heartbeat_acked(&mut us).await?;
    cluster.advance_clock(TEN_MINUTES).await?;
    heartbeat_acked(&mut us).await?;
    cluster.until_reapers_passed(ExpiryKind::Queue).await?;
    let before = recorded(&cluster, 0, call_id).await?;
    cluster.advance_clock(PAST_THE_LONG_GRACE).await?;
    until_in(&cluster, 0, call_id, WireState::Completed).await?;
    let ended = recorded(&cluster, 0, call_id).await?;

    assert_eq!((before.state(), before.outcome), (WireState::Queued, None));
    let outcome = outcome_of(&ended)?;
    assert_eq!(
        triple(outcome),
        (WireCode::NoResponders, WireExecuted::No, ""),
        "the group the invocation waits in has no registration, and the one that has some can never take it"
    );
    assert_eq!(outcome.attempts, 1);
    Ok(())
}

/// A Session with one registration of `Orders/Create` in `group`, given no credit.
async fn orders_session(
    cluster: &Cluster,
    group: &str,
) -> Result<(Session, String), Box<dyn Error>> {
    let (mut session, _welcome) =
        crate::session::open_with_welcome(&cluster.raw_client(0).await?).await?;
    let Answer::Registered(registered) =
        register(&mut session, orders_registration("raw", group)).await?
    else {
        return Err("the registration was refused".into());
    };
    heartbeat_acked(&mut session).await?;
    Ok((session, registered.reg_id))
}

/// The longest the clock moves between two heartbeats of a Session whose lease is [`SHORT_LEASE`]: half of it.
const STEP_UNDER_THE_SHORT_LEASE: Duration = Duration::from_mins(3);
/// The lease of the registrations of the scenarios that let one lapse while another is kept alive.
const SHORT_LEASE: Duration = Duration::from_mins(6);

/// Moves the clock by `total` in steps of at most [`STEP_UNDER_THE_SHORT_LEASE`], and has `session` heartbeat after
/// each, so that its lease, renewed by the test and not by real time, is never less than half a lease from its end.
/// Answers the frames the node wrote ahead of the acknowledgements: what the clock made due may be written before
/// one of them or after the last, and an invocation among them is the Session's.
async fn advance_keeping_alive(
    cluster: &Cluster,
    session: &mut Session,
    total: Duration,
) -> Result<Vec<session_server_frame::Frame>, Box<dyn Error>> {
    let mut left = total;
    let mut written = Vec::new();
    while !left.is_zero() {
        let step = left.min(STEP_UNDER_THE_SHORT_LEASE);
        cluster.advance_clock(step).await?;
        written.extend(heartbeat_acked(session).await?);
        left -= step;
    }
    Ok(written)
}

/// The invocation the node gave the Session: among `written`, the frames it wrote ahead of acknowledgements, or
/// else the next frame it writes.
async fn invocation_among(
    written: Vec<session_server_frame::Frame>,
    session: &mut Session,
) -> Result<AttemptRef, Box<dyn Error>> {
    match invocation_in(&written) {
        Some(attempt) => Ok(attempt),
        None => invocation(session).await,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_queued_in_a_group_whose_responders_are_gone_goes_to_the_other_group_at_its_queue_expiry_and_is_served_there_as_its_first_attempt()
-> Test {
    let mut options = waiting_for_a_credit()?;
    options.extra.options.retry = Some(retry_policy());
    options.timing.lease_ttl = SHORT_LEASE;
    options.timing.heartbeat_interval = SHORT_LEASE / 3;
    let cluster = cluster_of(options).await?;
    let (_eu, _eu_reg) = orders_session(&cluster, "eu").await?;
    let caller = cluster.client(0).await?;
    let handle = accepted(&caller, create_call("queued-in-eu", LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    until_in(&cluster, 0, call_id, WireState::Queued).await?;
    let (mut us, us_reg) = orders_session(&cluster, "us").await?;
    grant_credits(&mut us, &us_reg, 1).await?;
    heartbeat_acked(&mut us).await?;

    until_call_watched(&cluster, 0, call_id).await?;
    let written = advance_keeping_alive(&cluster, &mut us, Duration::from_mins(10)).await?;
    let attempt = invocation_among(written, &mut us).await?;
    us.send(order_result_frame(&attempt, "queued-in-eu"))
        .await?;

    bounded("the result", GRACE, handle.result()).await?;
    let ended = recorded(&cluster, 0, call_id).await?;
    let outcome = outcome_of(&ended)?;
    assert_eq!(triple(outcome), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(
        outcome.attempts, 1,
        "the call was selected a group again at its queue expiry, which made no retry"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_registration_whose_lease_ended_is_not_selected_for_a_call() -> Test {
    let cluster = cluster_of(capacity(None)?).await?;
    let (mut session, reg_id, _welcome) = registered_without_credit(&cluster, "raw", 1).await?;
    grant_credits(&mut session, &reg_id, 1).await?;
    let written = heartbeat_acked(&mut session).await?;
    assert_eq!(written, Vec::new(), "no call exists to be given yet");
    cluster.advance_clock(PAST_THE_LEASE).await?;
    let caller = cluster.client(0).await?;

    let handle = accepted(&caller, issue_call("expired", LONGEST_CALL)?).await?;
    until_in(&cluster, 0, handle.call_id(), WireState::Completed).await?;

    let ended = recorded(&cluster, 0, handle.call_id()).await?;
    assert_eq!(
        triple(outcome_of(&ended)?),
        (WireCode::NoResponders, WireExecuted::No, "")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_group_limit_of_one_runs_the_second_call_only_once_the_first_has_ended() -> Test {
    let cluster = cluster_of(capacity(Some(1))?).await?;
    let raw = cluster.raw_client(0).await?;
    let mut first = open(&raw).await?;
    let mut second = open(&raw).await?;
    let mut registered = Vec::new();
    for (session, reg_ref) in [(&mut first, "one"), (&mut second, "two")] {
        let Answer::Registered(answer) =
            register(session, billing_registration(reg_ref, "raw")).await?
        else {
            return Err("the registration was refused".into());
        };
        registered.push(answer.reg_id);
    }
    let caller = cluster.client(0).await?;
    grant_credits(&mut first, &registered[0], 1).await?;
    let running = accepted(&caller, issue_call("running", LONGEST_CALL)?).await?;
    let held = invocation(&mut first).await?;
    let (waiting, _call_id) = call_of(&cluster, &caller, "waiting").await?;

    grant_credits(&mut second, &registered[1], 1).await?;
    let given_while_the_first_runs = heartbeat_acked(&mut second).await?;
    first.send(result_frame(&held, "INV-running")).await?;
    ended_and_read_again_at_a_poll(&cluster, running.call_id()).await?;
    let given_after = given_at_a_claim(&cluster, invocation(&mut second)).await?;
    let first_result = bounded("the first result", GRACE, running.result()).await?;
    second
        .send(result_frame(&given_after, "INV-waiting"))
        .await?;

    assert_eq!(
        given_while_the_first_runs,
        Vec::new(),
        "a group at its limit gives its second responder nothing, though it has a credit and asked"
    );
    assert_eq!(invoice_of(first_result)?, "INV-running");
    assert_eq!(
        invoice_of(bounded("the second result", GRACE, waiting.result()).await?)?,
        "INV-waiting"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_group_limit_of_one_holds_for_two_registrations_of_one_session_in_that_group() -> Test {
    let cluster = cluster_of(capacity(Some(1))?).await?;
    let mut session = open(&cluster.raw_client(0).await?).await?;
    let mut registered = Vec::new();
    for reg_ref in ["one", "two"] {
        let Answer::Registered(answer) =
            register(&mut session, billing_registration(reg_ref, "raw")).await?
        else {
            return Err("the registration was refused".into());
        };
        registered.push(answer.reg_id);
    }
    let caller = cluster.client(0).await?;
    grant_credits(&mut session, &registered[0], 1).await?;
    let running = accepted(&caller, issue_call("running", LONGEST_CALL)?).await?;
    let held = invocation(&mut session).await?;
    let (waiting, _call_id) = call_of(&cluster, &caller, "waiting").await?;

    grant_credits(&mut session, &registered[1], 1).await?;
    let given_while_the_first_runs = heartbeat_acked(&mut session).await?;
    session.send(result_frame(&held, "INV-running")).await?;
    let acknowledged = next_frame(&mut session).await?;
    ended_and_read_again_at_a_poll(&cluster, running.call_id()).await?;
    let given_after = given_at_a_claim(&cluster, invocation(&mut session)).await?;
    let first_result = bounded("the first result", GRACE, running.result()).await?;
    session
        .send(result_frame(&given_after, "INV-waiting"))
        .await?;

    assert!(
        matches!(acknowledged, session_server_frame::Frame::ResultAck(_)),
        "{acknowledged:?}"
    );
    assert_eq!(
        given_while_the_first_runs,
        Vec::new(),
        "the limit is the group's: the second registration of the Session has a credit and gets nothing while the first runs"
    );
    assert_eq!(invoice_of(first_result)?, "INV-running");
    assert_eq!(
        invoice_of(bounded("the second result", GRACE, waiting.result()).await?)?,
        "INV-waiting"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_whose_group_is_at_its_limit_ends_overloaded_after_the_claim_grace_though_a_credit_is_free()
-> Test {
    let cluster = cluster_of(capacity(Some(1))?).await?;
    let (mut session, reg_id, _welcome) = registered_without_credit(&cluster, "raw", 2).await?;
    grant_credits(&mut session, &reg_id, 2).await?;
    heartbeat_acked(&mut session).await?;
    let caller = cluster.client(0).await?;
    let running = accepted(&caller, issue_call("running", LONGEST_CALL)?).await?;
    let held = invocation(&mut session).await?;
    let (_waiting, call_id) = call_of(&cluster, &caller, "over-the-limit").await?;

    until_call_watched(&cluster, 0, running.call_id()).await?;
    let given_at_the_limit = heartbeat_acked(&mut session).await?;
    cluster.advance_clock(UNDER_THE_GRACE).await?;
    cluster.until_reapers_passed(ExpiryKind::Queue).await?;
    let before = recorded(&cluster, 0, call_id).await?;
    cluster.advance_clock(PAST_THE_GRACE).await?;
    until_in(&cluster, 0, call_id, WireState::Completed).await?;
    let ended = recorded(&cluster, 0, call_id).await?;
    session.send(result_frame(&held, "INV-running")).await?;

    assert_eq!(given_at_the_limit, Vec::new());
    assert_eq!((before.state(), before.outcome), (WireState::Queued, None));
    let outcome = outcome_of(&ended)?;
    assert_eq!(
        triple(outcome),
        (WireCode::Overloaded, WireExecuted::No, "")
    );
    assert_eq!(outcome.attempts, 1);
    assert_eq!(
        invoice_of(bounded("the result", GRACE, running.result()).await?)?,
        "INV-running",
        "the call that held the place was not disturbed"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resume_that_names_another_clients_registration_is_refused_and_the_owner_keeps_serving()
-> Test {
    let cluster = cluster_of(capacity(None)?).await?;
    let (mut owner, reg_id, welcome) = registered_without_credit(&cluster, "raw", 1).await?;
    let stranger = cluster.raw_client_as(0, OTHER_CLIENT).await?;
    let mut stolen = billing_registration("stolen", "raw");
    stolen.reg_id.clone_from(&reg_id);

    let (mut stranger_session, _welcomed) =
        open_resuming(&stranger, &welcome.session_id, vec![stolen]).await?;
    let answered = next_frame(&mut stranger_session).await?;
    let session_server_frame::Frame::RegisterFailed(refused) = answered else {
        return Err(format!("the resume was answered {answered:?}").into());
    };
    let answer = Answer::Refused(refused);
    grant_credits(&mut owner, &reg_id, 1).await?;
    heartbeat_acked(&mut owner).await?;
    let caller = cluster.client(0).await?;
    let handle = accepted(&caller, issue_call("still-owned", LONGEST_CALL)?).await?;
    let attempt = invocation(&mut owner).await?;
    owner
        .send(result_frame(&attempt, "INV-still-owned"))
        .await?;

    assert_eq!(
        refusal(answer)?,
        (
            "stolen".to_owned(),
            WireReason::PermissionDenied,
            vec![format!(
                "registration {reg_id} is live and belongs to another client or defines another group or other ops, and only its owner re-binds it as it was defined"
            )]
        )
    );
    assert_eq!(
        invoice_of(bounded("the result", GRACE, handle.result()).await?)?,
        "INV-still-owned"
    );
    Ok(())
}

/// An owner's Session holding one running attempt of a call, and the call's handle.
async fn running_on_owner(
    cluster: &Cluster,
    order: &str,
) -> Result<(Session, Welcome, AttemptRef, CallHandle, CallId), Box<dyn Error>> {
    let (mut owner, reg_id, welcome) = registered_without_credit(cluster, "raw", 1).await?;
    grant_credits(&mut owner, &reg_id, 1).await?;
    heartbeat_acked(&mut owner).await?;
    let caller = cluster.client(0).await?;
    let handle = accepted(&caller, issue_call(order, LONGEST_CALL)?).await?;
    let attempt = invocation(&mut owner).await?;
    let call_id = handle.call_id();
    Ok((owner, welcome, attempt, handle, call_id))
}

async fn owner_result_is_accepted(
    owner: &mut Session,
    attempt: &AttemptRef,
    handle: CallHandle,
    invoice: &str,
) -> Result<(), Box<dyn Error>> {
    owner.send(result_frame(attempt, invoice)).await?;
    let session_server_frame::Frame::ResultAck(ack) = next_frame(owner).await? else {
        return Err("the result was not acknowledged".into());
    };
    assert_eq!((ack.accepted, ack.retry), (true, false));
    assert_eq!(
        invoice_of(bounded("the result", GRACE, handle.result()).await?)?,
        invoice
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resume_by_another_client_naming_a_running_attempt_changes_nothing_and_the_owner_result_is_accepted()
-> Test {
    let cluster = cluster_of(capacity(None)?).await?;
    let (mut owner, welcome, attempt, handle, _call_id) =
        running_on_owner(&cluster, "foreign-resume").await?;
    let stranger = cluster.raw_client_as(0, OTHER_CLIENT).await?;

    let (mut stranger_session, welcomed) = open_resuming_attempts(
        &stranger,
        &welcome.session_id,
        Vec::new(),
        vec![attempt.clone()],
    )
    .await?;
    let acked = heartbeat_acked(&mut stranger_session).await?;

    assert_eq!(welcomed.gone, vec![attempt.clone()]);
    assert_eq!(acked, Vec::new(), "the stranger's Session stays open");
    owner_result_is_accepted(&mut owner, &attempt, handle, "INV-foreign-resume").await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_heartbeat_by_another_clients_session_reporting_a_running_attempt_is_answered_gone_and_the_owner_result_is_accepted()
-> Test {
    let cluster = cluster_of(capacity(None)?).await?;
    let (mut owner, _welcome, attempt, handle, _call_id) =
        running_on_owner(&cluster, "foreign-heartbeat").await?;
    let stranger = cluster.raw_client_as(0, OTHER_CLIENT).await?;
    let mut stranger_session = open(&stranger).await?;

    let states = heartbeat_reporting(&mut stranger_session, std::slice::from_ref(&attempt)).await?;

    assert_eq!(states, vec![(attempt.clone(), attempt_state::State::Gone)]);
    owner_result_is_accepted(&mut owner, &attempt, handle, "INV-foreign-heartbeat").await
}

#[tokio::test(flavor = "multi_thread")]
async fn the_owner_of_an_attempt_another_client_claimed_to_resume_still_learns_of_a_cancel_by_its_heartbeat()
-> Test {
    let cluster = cluster_of(capacity(None)?).await?;
    let (mut owner, welcome, attempt, _handle, call_id) =
        running_on_owner(&cluster, "foreign-cancel").await?;
    let stranger = cluster.raw_client_as(0, OTHER_CLIENT).await?;
    let (mut stranger_session, _welcomed) = open_resuming_attempts(
        &stranger,
        &welcome.session_id,
        Vec::new(),
        vec![attempt.clone()],
    )
    .await?;
    heartbeat_acked(&mut stranger_session).await?;

    cluster
        .raw_client(0)
        .await?
        .cancel(CancelRequest {
            selector: Some(cancel_request::Selector::CallId(call_id.to_string())),
            reason: "caller gave up".to_owned(),
            on_behalf_of: String::new(),
        })
        .await?;

    let states = heartbeat_reporting(&mut owner, std::slice::from_ref(&attempt)).await?;

    assert_eq!(
        states,
        vec![(attempt, attempt_state::State::CancelRequested)],
        "the owner still holds the attempt and learns of the cancel"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_goes_to_a_group_with_room_while_the_others_hold_their_limit_though_they_advertise_credits()
-> Test {
    const GROUPS: usize = 5;
    let cluster = cluster_of(capacity(Some(1))?).await?;
    let raw = cluster.raw_client(0).await?;
    let mut sessions = Vec::new();
    for index in 0..GROUPS {
        let mut session = open(&raw).await?;
        let registration = Register {
            capacity: 2,
            ..billing_registration("raw", &format!("group-{index}"))
        };
        let Answer::Registered(registered) = register(&mut session, registration).await? else {
            return Err("the registration was refused".into());
        };
        grant_credits(&mut session, &registered.reg_id, 2).await?;
        sessions.push(session);
    }
    let caller = cluster.client(0).await?;

    let mut holders = Vec::new();
    for order in 0..GROUPS {
        let handle = accepted(
            &caller,
            issue_call(&format!("order-{order}"), LONGEST_CALL)?,
        )
        .await?;
        until_in(&cluster, 0, handle.call_id(), WireState::Running).await?;
        let mut given = Vec::new();
        for (index, session) in sessions.iter_mut().enumerate() {
            for frame in heartbeat_acked(session).await? {
                if matches!(frame, session_server_frame::Frame::Invocation(_)) {
                    given.push(index);
                }
            }
        }
        assert_eq!(
            given.len(),
            1,
            "call {order} was given to one Session: {given:?}"
        );
        holders.push(given[0]);
    }

    holders.sort_unstable();
    assert_eq!(
        holders,
        (0..GROUPS).collect::<Vec<_>>(),
        "each call ran in a group of its own, though every group advertised a credit"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_whose_every_registration_is_occupied_leaves_a_call_of_either_contract_queued()
-> Test {
    let busy = busy_responder_cluster().await?;
    let orders = accepted(
        &busy.caller,
        create_call(&Behaviour::Answer.order_id("queued-orders"), LONG_CALL)?,
    )
    .await?;
    let invoices = accepted(
        &busy.caller,
        issue_call(&Behaviour::Answer.order_id("queued-invoices"), LONG_CALL)?,
    )
    .await?;

    busy.cluster.until_reapers_passed(ExpiryKind::Queue).await?;
    let occupying = recorded(&busy.cluster, 0, busy.occupying.call_id()).await?;
    let occupying_orders = recorded(&busy.cluster, 0, busy.occupying_orders.call_id()).await?;
    let orders = recorded(&busy.cluster, 0, orders.call_id()).await?;
    let invoices = recorded(&busy.cluster, 0, invoices.call_id()).await?;

    assert_eq!(
        (occupying.state(), occupying_orders.state()),
        (WireState::Running, WireState::Running),
        "each registration's credit is held by a call that never ends"
    );
    assert_eq!(
        (
            orders.state(),
            orders.outcome.as_ref().map(|outcome| outcome.code)
        ),
        (WireState::Queued, None),
        "the Orders call was served: {orders:?}"
    );
    assert_eq!(
        (
            invoices.state(),
            invoices.outcome.as_ref().map(|outcome| outcome.code)
        ),
        (WireState::Queued, None),
        "the Invoices call was served: {invoices:?}"
    );
    busy.responder
        .exactly("started answer:queued-orders", 0)
        .await?;
    busy.responder
        .exactly("started answer:queued-invoices", 0)
        .await?;
    Ok(())
}
