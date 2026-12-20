use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use ostrel_gateway_proto::ostrel::gateway::v1 as wire;
use ostrel_gateway_proto::ostrel::gateway::v1::result::Result as Answer;
use ostrel_gateway_proto::ostrel::gateway::v1::session_client_frame as client;
use ostrel_gateway_proto::ostrel::gateway::v1::session_server_frame as server;
use tokio::sync::Semaphore;
use tokio::time::{Instant, advance};
use tonic::Status;

use super::Link;
use crate::client::{SDK_NAME, SDK_VERSION};
use crate::codes::RejectReason;
use crate::responder::ctx::Cancelled;
use crate::responder::frames;
use crate::responder::frames::SessionViolation;
use crate::responder::handlers::{DeclaredReply, Handled, Handler};
use crate::responder::serve::{Serve, ServeError};
use crate::responder::test_support::{
    BILLING_CONTENT_HASH, BILLING_DESCRIPTOR_SET, CALL, CHAT, CONTENT_HASH, CREATE, DEADLINE,
    DESCRIPTOR_SET, FakeNode, HEARTBEAT_INTERVAL, ISSUE, OTHER_CALL, REG, REG_BILLING, SESSION,
    SYNC, TRACK, WATCH, attempt, billing_handlers, caller_credits, caller_half_close, caller_item,
    cancel, cancel_requested_state, captured, channelling, client_of, drained, echoing, go_away,
    gone_state, handler, handlers, heartbeat_ack, invocation, invocation_frame, invocation_through,
    invocation_with_time_left, issued, issuing_tokens, registered, registered_as,
    request_streaming, result_ack, running, running_state, serving, settled, shouting, stream_end,
    stream_invocation, stream_requesting, tokens_that_answer, tokens_that_stop_answering_after,
    welcome, welcome_listing_drain_ack, wire_attempt,
};
use crate::test_support::{NOW, at, within_real_time};
use crate::token::TokenError;

fn gated(gate: &Arc<Semaphore>) -> Handler {
    let gate = Arc::clone(gate);
    handler(CREATE, move |_ctx, payload| {
        let gate = Arc::clone(&gate);
        async move {
            gate.acquire().await.expect("the gate stays open").forget();
            Handled::Response(payload)
        }
    })
}

fn answering_why_it_was_stopped() -> Handler {
    handler(CREATE, |ctx, _payload| async move {
        Handled::Response(ctx.cancelled().await.to_string().into_bytes())
    })
}

fn payload_of(result: &wire::Result) -> &[u8] {
    match &result.result {
        Some(Answer::Payload(payload)) => payload,
        other => panic!("the test wanted a response, got {other:?}"),
    }
}

fn failure_of(result: &wire::Result) -> &wire::Failure {
    match &result.result {
        Some(Answer::Failure(failure)) => failure,
        other => panic!("the test wanted a failure, got {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn a_responder_opens_its_session_with_a_hello_that_names_the_sdk_and_carries_no_labels() {
    let node = FakeNode::new();
    let _running =
        running(serving(&node, handlers(vec![echoing(CREATE)])).label("zone", "eu-west-1a"));

    let hello = node.session().await.hello().await;

    assert_eq!(
        hello,
        wire::Hello {
            sdk: SDK_NAME.to_owned(),
            sdk_version: SDK_VERSION.to_owned(),
            protocol: "ostrel.gateway.v1".to_owned(),
            capabilities: vec![
                "drain_ack".to_owned(),
                "progress".to_owned(),
                "resume".to_owned(),
                "streams".to_owned()
            ],
            resume: None,
        }
    );
    assert_eq!(node.tokens(), ["at-1"]);
}

#[tokio::test(start_paused = true)]
async fn nothing_but_the_hello_is_written_before_the_node_welcomes_the_session() {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.hello().await;

    settled().await;

    assert_eq!(session.written(), Vec::new());
}

#[tokio::test(start_paused = true)]
async fn a_welcomed_session_registers_the_ops_the_responder_serves() {
    let node = FakeNode::new();
    let _running =
        running(serving(&node, handlers(vec![echoing(CREATE), echoing(TRACK)])).only(&[TRACK]));
    let mut session = node.session().await;
    session.hello().await;

    session.send(server::Frame::Welcome(welcome())).await;
    let register = session.register().await;

    assert_eq!(
        register,
        wire::Register {
            reg_ref: "registration".to_owned(),
            reg_id: String::new(),
            group: "billing".to_owned(),
            ops: vec![TRACK.to_owned()],
            capacity: 2,
            descriptor_set: DESCRIPTOR_SET.to_vec(),
            descriptor_hash: CONTENT_HASH.to_owned(),
            labels: HashMap::new(),
        }
    );
}

#[tokio::test(start_paused = true)]
async fn a_registered_session_grants_credits_up_to_its_capacity() {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])).capacity(5));
    let mut session = node.session().await;
    session.hello().await;
    session.send(server::Frame::Welcome(welcome())).await;
    let register = session.register().await;

    session.send(registered(&register.reg_ref)).await;

    assert_eq!(
        session.grant().await,
        wire::GrantInvocations {
            reg_id: REG.to_owned(),
            n: 5
        }
    );
}

#[tokio::test(start_paused = true)]
async fn credits_are_replenished_one_for_one_as_attempts_are_acknowledged_and_never_past_capacity()
{
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let _running = running(serving(&node, handlers(vec![gated(&gate)])));
    let mut session = node.session().await;
    session.established().await;

    session.send(invocation(CALL, 1, CREATE, b"one")).await;
    session
        .send(invocation(OTHER_CALL, 1, CREATE, b"two"))
        .await;
    settled().await;
    assert_eq!(
        session.written(),
        Vec::new(),
        "both credits are in use, so nothing more is granted"
    );

    gate.add_permits(1);
    let first = session.result().await;
    settled().await;
    assert_eq!(
        session.written(),
        Vec::new(),
        "an attempt whose result nobody accepted still holds its credit"
    );
    session.send(result_ack(CALL, 1, true, false)).await;
    assert_eq!(session.grant().await.n, 1);
    assert_eq!(payload_of(&first), b"one");

    gate.add_permits(1);
    let second = session.result().await;
    session.send(result_ack(OTHER_CALL, 1, true, false)).await;
    assert_eq!(session.grant().await.n, 1);
    assert_eq!(payload_of(&second), b"two");
}

#[tokio::test(start_paused = true)]
async fn an_invocation_the_responder_granted_no_credit_for_ends_the_responder() {
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let running = running(serving(&node, handlers(vec![gated(&gate)])));
    let mut session = node.session().await;
    session.established().await;
    session.send(invocation(CALL, 1, CREATE, b"one")).await;
    session
        .send(invocation(OTHER_CALL, 1, CREATE, b"two"))
        .await;

    session
        .send(invocation(
            "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e71",
            1,
            CREATE,
            b"three",
        ))
        .await;

    assert_eq!(
        running.ended().await,
        Err(ServeError::Violated(SessionViolation::Credits(
            crate::responder::credits::CreditsError::Unrequested
        )))
    );
}

#[tokio::test(start_paused = true)]
async fn the_responder_heartbeats_every_interval_the_node_named_and_lists_the_attempts_in_flight() {
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let _running = running(serving(&node, handlers(vec![gated(&gate)])));
    let mut session = node.session().await;
    session.established().await;
    session.send(invocation(CALL, 1, CREATE, b"one")).await;
    let started = Instant::now();

    let heartbeat = session.heartbeat().await;

    assert_eq!(started.elapsed(), HEARTBEAT_INTERVAL);
    assert_eq!(
        heartbeat,
        wire::Heartbeat {
            in_flight: vec![wire::AttemptHeartbeat {
                r#ref: Some(wire_attempt(&attempt(CALL, 1))),
                progress: None
            }],
        }
    );
    session.send(heartbeat_ack(vec![])).await;
    let second = session.heartbeat().await;
    assert_eq!(started.elapsed(), HEARTBEAT_INTERVAL * 2);
    assert_eq!(second.in_flight.len(), 1);
}

/// A responder whose first Session broke while its handler ran, and the second Session, whose `Hello` was read
/// and whose `Welcome` was not yet sent.
async fn reconnecting_with_an_attempt_in_flight() -> (
    crate::responder::test_support::Running,
    crate::responder::test_support::NodeSession,
) {
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let running = running(serving(&node, handlers(vec![gated(&gate)])));
    let mut first = node.session().await;
    first.established().await;
    first.send(invocation(CALL, 1, CREATE, b"one")).await;
    settled().await;
    first.fail(Status::unavailable("the node died")).await;
    let mut second = node.session().await;
    second.hello().await;
    (running, second)
}

fn heartbeat_of_the_held_attempt() -> wire::Heartbeat {
    wire::Heartbeat {
        in_flight: vec![wire::AttemptHeartbeat {
            r#ref: Some(wire_attempt(&attempt(CALL, 1))),
            progress: None,
        }],
    }
}

/// What a resumed responder asks of the node with the credits of the one registration, whose attempt holds
/// one of the two.
fn grant_of_the_one_free_credit() -> wire::GrantInvocations {
    wire::GrantInvocations {
        reg_id: REG.to_owned(),
        n: 1,
    }
}

#[tokio::test(start_paused = true)]
async fn a_resumed_session_heartbeats_once_the_node_confirmed_its_registrations_and_the_credits_were_granted_before_any_interval_passes()
 {
    let (_running, mut second) = reconnecting_with_an_attempt_in_flight().await;
    let welcomed_at = Instant::now();
    second.send(server::Frame::Welcome(welcome())).await;
    second.send(registered("registration")).await;

    let grant = second.grant().await;
    let heartbeat = second.heartbeat().await;

    assert_eq!(welcomed_at.elapsed(), Duration::ZERO);
    assert_eq!(grant, grant_of_the_one_free_credit());
    assert_eq!(heartbeat, heartbeat_of_the_held_attempt());
}

#[tokio::test(start_paused = true)]
async fn a_resumed_session_writes_no_heartbeat_before_the_node_confirmed_its_registrations() {
    let (_running, mut second) = reconnecting_with_an_attempt_in_flight().await;
    second.send(server::Frame::Welcome(welcome())).await;
    settled().await;
    assert_eq!(
        second.written(),
        Vec::new(),
        "the registrations the node has not confirmed hold no credit to advertise"
    );

    second.send(registered("registration")).await;

    assert_eq!(second.grant().await, grant_of_the_one_free_credit());
    assert_eq!(second.heartbeat().await, heartbeat_of_the_held_attempt());
}

#[tokio::test(start_paused = true)]
async fn after_the_heartbeat_of_a_resume_the_next_comes_one_interval_later() {
    let (_running, mut second) = reconnecting_with_an_attempt_in_flight().await;
    let welcomed_at = Instant::now();
    second.send(server::Frame::Welcome(welcome())).await;
    second.send(registered("registration")).await;
    second.grant().await;
    second.heartbeat().await;
    let first_beat = Instant::now();
    second.send(heartbeat_ack(vec![])).await;

    let next = second.heartbeat().await;

    assert_eq!(first_beat - welcomed_at, Duration::ZERO);
    assert_eq!(first_beat.elapsed(), HEARTBEAT_INTERVAL);
    assert_eq!(next, heartbeat_of_the_held_attempt());
}

#[tokio::test(start_paused = true)]
async fn a_responder_that_asked_to_resume_and_is_welcomed_by_a_node_without_the_capability_registers_before_it_heartbeats()
 {
    let (_running, mut second) = reconnecting_with_an_attempt_in_flight().await;
    let welcomed_at = Instant::now();
    second
        .send(server::Frame::Welcome(wire::Welcome {
            capabilities: vec!["progress".to_owned()],
            ..welcome()
        }))
        .await;

    let register = second.register().await;
    second.send(registered(&register.reg_ref)).await;
    let grant = second.grant().await;
    let heartbeat = second.heartbeat().await;

    assert_eq!(welcomed_at.elapsed(), Duration::ZERO);
    assert_eq!(register.reg_id, "", "the registration is asked for afresh");
    assert_eq!(grant, grant_of_the_one_free_credit());
    assert_eq!(heartbeat, heartbeat_of_the_held_attempt());
}

#[tokio::test(start_paused = true)]
async fn a_first_session_sends_no_heartbeat_as_it_opens_but_one_interval_after() {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established().await;
    let established_at = Instant::now();
    settled().await;
    assert_eq!(
        session.written(),
        Vec::new(),
        "nothing follows the first grant until the interval"
    );

    let heartbeat = session.heartbeat().await;

    assert_eq!(established_at.elapsed(), HEARTBEAT_INTERVAL);
    assert_eq!(heartbeat, wire::Heartbeat::default());
}

#[tokio::test(start_paused = true)]
async fn an_idle_responder_heartbeats_with_nothing_in_flight() {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established().await;

    let heartbeat = session.heartbeat().await;

    assert_eq!(heartbeat, wire::Heartbeat::default());
}

#[tokio::test(start_paused = true)]
async fn a_response_is_sent_as_the_payload_of_the_attempt_and_acknowledged_by_the_node() {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established().await;

    session
        .send(invocation(CALL, 1, CREATE, b"the request"))
        .await;
    let result = session.result().await;

    assert_eq!(
        result,
        wire::Result {
            r#ref: Some(wire_attempt(&attempt(CALL, 1))),
            result: Some(Answer::Payload(b"the request".to_vec())),
        }
    );
}

#[tokio::test(start_paused = true)]
async fn the_handler_of_an_invocation_is_told_everything_the_node_sent() {
    let node = FakeNode::new();
    let told = handler(CREATE, |ctx, payload| async move {
        let told = format!(
            "{} {} {} {:?} {} {}",
            ctx.call_id(),
            ctx.attempt(),
            ctx.client().id(),
            ctx.idempotency_key(),
            ctx.tenant(),
            payload.len()
        );
        Handled::Response(told.into_bytes())
    });
    let _running = running(serving(&node, handlers(vec![told])));
    let mut session = node.session().await;
    session.established().await;

    session
        .send(server::Frame::Invocation(wire::Invocation {
            idempotency_key: "order-7".to_owned(),
            tenant: "acme".to_owned(),
            ..invocation_frame(CALL, 3, CREATE, b"abc")
        }))
        .await;
    let result = session.result().await;

    assert_eq!(
        String::from_utf8_lossy(payload_of(&result)),
        format!("{CALL} 3 billing-worker Some(\"order-7\") acme 3")
    );
}

#[tokio::test(start_paused = true)]
async fn a_declared_error_is_sent_as_an_application_error_that_is_not_retryable() {
    let node = FakeNode::new();
    let declaring = handler(CREATE, |_ctx, _payload| async move {
        Handled::Declared(DeclaredReply::new(
            "acme.orders.v1.InsufficientStock",
            b"stock".to_vec(),
        ))
    });
    let _running = running(serving(&node, handlers(vec![declaring])));
    let mut session = node.session().await;
    session.established().await;

    session.send(invocation(CALL, 1, CREATE, b"")).await;
    let result = session.result().await;

    assert_eq!(
        result.result,
        Some(Answer::AppError(wire::AppError {
            r#type: "acme.orders.v1.InsufficientStock".to_owned(),
            payload: b"stock".to_vec(),
            retryable: false,
            message: String::new(),
        }))
    );
}

#[tokio::test(start_paused = true)]
async fn an_error_the_op_does_not_declare_is_sent_as_a_failure_with_a_detail_that_says_nothing_of_it()
 {
    let node = FakeNode::new();
    let failing = handler(CREATE, |_ctx, _payload| async move {
        Handled::Undeclared {
            description: "the request does not decode".to_owned(),
        }
    });
    let _running = running(serving(&node, handlers(vec![failing])));
    let mut session = node.session().await;
    session.established().await;

    session.send(invocation(CALL, 1, CREATE, b"")).await;
    let result = session.result().await;

    assert_eq!(
        failure_of(&result),
        &wire::Failure {
            detail: "the handler failed with an error the op does not declare".to_owned(),
            detail_code: "UNDECLARED_ERROR".to_owned(),
        }
    );
}

#[tokio::test(start_paused = true)]
async fn a_panic_is_sent_as_a_failure_and_nothing_of_what_it_said_crosses_the_wire() {
    let (logs, _logging) = captured();
    let secret = "password=hunter2 at db-7.internal:5432";
    let node = FakeNode::new();
    let panicking = handler(CREATE, move |_ctx, _payload| async move {
        panic!("{secret}");
    });
    let _running = running(serving(&node, handlers(vec![panicking])));
    let mut session = node.session().await;
    session.established().await;

    session.send(invocation(CALL, 1, CREATE, b"")).await;
    let result = session.result().await;
    session.send(result_ack(CALL, 1, true, false)).await;
    session.grant().await;

    assert_eq!(
        failure_of(&result),
        &wire::Failure {
            detail: "the handler panicked".to_owned(),
            detail_code: String::new(),
        }
    );
    let wire_bytes = session.everything_written();
    assert!(
        !wire_bytes
            .windows(secret.len())
            .any(|window| window == secret.as_bytes()),
        "a frame the responder wrote carries what the panic said"
    );
    assert!(
        logs.text().contains(secret),
        "the panic is logged locally: {}",
        logs.text()
    );
}

#[tokio::test(start_paused = true)]
async fn an_invocation_of_an_op_the_responder_does_not_serve_is_answered_with_a_failure() {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established().await;

    session
        .send(invocation(CALL, 1, "acme.orders.v1.Orders/Cancel", b""))
        .await;
    let result = session.result().await;

    assert_eq!(
        failure_of(&result),
        &wire::Failure {
            detail: "the responder serves no handler for the op".to_owned(),
            detail_code: String::new(),
        }
    );
}

#[tokio::test(start_paused = true)]
async fn an_op_the_responder_has_a_handler_for_but_did_not_register_is_not_served() {
    let node = FakeNode::new();
    let _running =
        running(serving(&node, handlers(vec![echoing(CREATE), echoing(TRACK)])).only(&[CREATE]));
    let mut session = node.session().await;
    session.established().await;

    session.send(invocation(CALL, 1, TRACK, b"")).await;

    assert_eq!(
        failure_of(&session.result().await).detail,
        "the responder serves no handler for the op"
    );
}

#[tokio::test(start_paused = true)]
async fn an_invocation_the_responder_cannot_read_is_answered_with_a_failure_when_it_names_its_attempt()
 {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established().await;

    session.send(invocation(CALL, 1, "not an op", b"")).await;
    let result = session.result().await;

    assert_eq!(
        failure_of(&result),
        &wire::Failure {
            detail: "the responder cannot read the invocation".to_owned(),
            detail_code: String::new(),
        }
    );
}

#[tokio::test(start_paused = true)]
async fn an_invocation_that_names_no_attempt_is_dropped_and_its_credit_granted_again() {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established().await;

    session
        .send(server::Frame::Invocation(wire::Invocation {
            r#ref: None,
            ..invocation_frame(CALL, 1, CREATE, b"")
        }))
        .await;

    assert_eq!(session.grant().await.n, 1);
    assert_eq!(session.written(), Vec::new());
}

#[tokio::test(start_paused = true)]
async fn an_attempt_delivered_twice_runs_once_and_its_credit_is_granted_again() {
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let _running = running(serving(&node, handlers(vec![gated(&gate)])));
    let mut session = node.session().await;
    session.established().await;

    session.send(invocation(CALL, 1, CREATE, b"one")).await;
    session.send(invocation(CALL, 1, CREATE, b"one")).await;

    assert_eq!(session.grant().await.n, 1);
    gate.add_permits(2);
    session.result().await;
    settled().await;
    assert_eq!(session.written(), Vec::new(), "the attempt ran once");
}

#[tokio::test(start_paused = true)]
async fn a_cancel_requested_in_a_heartbeat_ack_reaches_the_handler_with_its_reason() {
    let node = FakeNode::new();
    let _running = running(serving(
        &node,
        handlers(vec![answering_why_it_was_stopped()]),
    ));
    let mut session = node.session().await;
    session.established().await;
    session.send(invocation(CALL, 1, CREATE, b"")).await;
    session.heartbeat().await;

    session
        .send(heartbeat_ack(vec![cancel_requested_state(
            CALL,
            1,
            "the customer gave up",
        )]))
        .await;
    let result = session.result().await;

    assert_eq!(
        payload_of(&result),
        b"the call was cancelled: the customer gave up"
    );
}

#[tokio::test(start_paused = true)]
async fn a_cancel_invocation_frame_reaches_the_handler_with_its_reason() {
    let node = FakeNode::new();
    let _running = running(serving(
        &node,
        handlers(vec![answering_why_it_was_stopped()]),
    ));
    let mut session = node.session().await;
    session.established().await;
    session.send(invocation(CALL, 1, CREATE, b"")).await;

    session.send(cancel(CALL, 1, "the customer gave up")).await;
    let result = session.result().await;

    assert_eq!(
        payload_of(&result),
        b"the call was cancelled: the customer gave up"
    );
}

#[tokio::test(start_paused = true)]
async fn the_deadline_of_the_attempt_reaches_the_handler_when_it_passes() {
    let node = FakeNode::new();
    let _running = running(serving(
        &node,
        handlers(vec![answering_why_it_was_stopped()]),
    ));
    let mut session = node.session().await;
    session.established().await;
    let invoked = Instant::now();
    session.send(invocation(CALL, 1, CREATE, b"")).await;

    let result = session.result_acking_heartbeats().await;

    assert_eq!(invoked.elapsed(), Duration::from_secs(30));
    assert_eq!(payload_of(&result), b"the attempt's deadline passed");
}

#[tokio::test(start_paused = true)]
async fn an_attempt_the_node_says_is_gone_reaches_the_handler_and_its_result_is_never_sent() {
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let observed = Arc::new(std::sync::Mutex::new(None));
    let seen = Arc::clone(&observed);
    let handler = {
        let gate = Arc::clone(&gate);
        handler(CREATE, move |ctx, payload| {
            let (gate, seen) = (Arc::clone(&gate), Arc::clone(&seen));
            async move {
                *seen.lock().expect("the test's own cell") = Some(ctx.cancelled().await);
                gate.acquire().await.expect("open").forget();
                Handled::Response(payload)
            }
        })
    };
    let _running = running(serving(&node, handlers(vec![handler])));
    let mut session = node.session().await;
    session.established().await;
    session.send(invocation(CALL, 1, CREATE, b"one")).await;
    session.heartbeat().await;

    session.send(heartbeat_ack(vec![gone_state(CALL, 1)])).await;
    assert_eq!(
        session.grant().await.n,
        1,
        "the credit of a gone attempt is free"
    );
    gate.add_permits(1);
    settled().await;

    assert_eq!(
        observed.lock().expect("the test's own cell").clone(),
        Some(Cancelled::Gone)
    );
    assert_eq!(
        session.written(),
        Vec::new(),
        "no result of a gone attempt is sent"
    );
}

#[tokio::test(start_paused = true)]
async fn a_result_is_not_sent_again_once_the_node_says_its_attempt_is_gone() {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established().await;
    session.send(invocation(CALL, 1, CREATE, b"one")).await;
    session.result().await;
    session.send(result_ack(CALL, 1, false, true)).await;
    session.result().await;
    session.heartbeat().await;

    session.send(heartbeat_ack(vec![gone_state(CALL, 1)])).await;
    assert_eq!(
        session.grant().await.n,
        1,
        "the credit of a gone attempt is free"
    );
    let beat = session.heartbeat().await;

    assert_eq!(beat, wire::Heartbeat::default());
    settled().await;
    assert_eq!(session.written(), Vec::new());
}

#[tokio::test(start_paused = true)]
async fn a_result_the_node_refuses_for_good_ends_the_attempt_and_frees_its_credit() {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established().await;
    session.send(invocation(CALL, 1, CREATE, b"one")).await;
    session.result().await;

    session.send(result_ack(CALL, 1, false, false)).await;

    assert_eq!(session.grant().await.n, 1);
}

#[tokio::test(start_paused = true)]
async fn the_first_progress_of_an_attempt_is_sent_at_once_as_a_heartbeat_of_that_attempt_alone() {
    let node = FakeNode::new();
    let progressing = handler(CREATE, |ctx, _payload| async move {
        ctx.progress(Some(40), "exporting");
        std::future::pending().await
    });
    let _running = running(serving(&node, handlers(vec![progressing])));
    let mut session = node.session().await;
    session.established().await;
    let invoked = Instant::now();

    session.send(invocation(CALL, 1, CREATE, b"")).await;
    let heartbeat = session.heartbeat().await;

    assert_eq!(invoked.elapsed(), Duration::ZERO);
    assert_eq!(
        heartbeat,
        wire::Heartbeat {
            in_flight: vec![wire::AttemptHeartbeat {
                r#ref: Some(wire_attempt(&attempt(CALL, 1))),
                progress: Some(wire::Progress {
                    percent: Some(40),
                    message: "exporting".to_owned(),
                    at: None,
                }),
            }],
        }
    );
}

#[tokio::test(start_paused = true)]
async fn progress_is_sent_at_most_once_a_second_per_attempt_and_the_latest_is_the_one_sent() {
    let node = FakeNode::new();
    let progressing = handler(CREATE, |ctx, _payload| async move {
        ctx.progress(Some(10), "one");
        tokio::time::sleep(Duration::from_millis(100)).await;
        ctx.progress(Some(20), "two");
        tokio::time::sleep(Duration::from_millis(100)).await;
        ctx.progress(Some(30), "three");
        std::future::pending().await
    });
    let _running = running(serving(&node, handlers(vec![progressing])));
    let mut session = node.session().await;
    session.established().await;
    session.send(invocation(CALL, 1, CREATE, b"")).await;
    let started = Instant::now();

    let first = session.heartbeat().await;
    let second = session.heartbeat().await;

    let percent = |heartbeat: &wire::Heartbeat| {
        heartbeat.in_flight[0]
            .progress
            .as_ref()
            .and_then(|progress| progress.percent)
    };
    assert_eq!(percent(&first), Some(10));
    assert_eq!(percent(&second), Some(30));
    assert_eq!(started.elapsed(), Duration::from_secs(1));
    settled().await;
    assert_eq!(
        session.written(),
        Vec::new(),
        "two reports were coalesced into one"
    );
}

#[tokio::test(start_paused = true)]
async fn progress_is_not_sent_to_a_node_that_does_not_list_the_progress_capability() {
    let node = FakeNode::new();
    let progressing = handler(CREATE, |ctx, _payload| async move {
        ctx.progress(Some(40), "exporting");
        std::future::pending().await
    });
    let _running = running(serving(&node, handlers(vec![progressing])));
    let mut session = node.session().await;
    session
        .established_with(wire::Welcome {
            capabilities: vec!["resume".to_owned()],
            ..welcome()
        })
        .await;

    session.send(invocation(CALL, 1, CREATE, b"")).await;
    advance(Duration::from_secs(5)).await;
    settled().await;

    assert_eq!(session.written(), Vec::new());
}

#[tokio::test(start_paused = true)]
async fn a_responder_that_shuts_down_with_nothing_in_flight_drains_deregisters_and_closes() {
    let node = FakeNode::new();
    let running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established().await;
    let asked = Instant::now();

    running.shut_down();

    session.drain().await;
    assert_eq!(
        session.deregister().await,
        wire::Deregister {
            reg_id: REG.to_owned()
        }
    );
    assert!(session.closed_by_the_sdk().await);
    assert_eq!(asked.elapsed(), Duration::ZERO);
    assert_eq!(running.ended().await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn a_responder_that_shuts_down_waits_for_the_handlers_in_flight_and_their_acknowledgements() {
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let running = running(serving(&node, handlers(vec![gated(&gate)])));
    let mut session = node.session().await;
    session.established().await;
    session.send(invocation(CALL, 1, CREATE, b"one")).await;
    settled().await;

    running.shut_down();
    session.drain().await;
    settled().await;
    assert_eq!(
        session.written(),
        Vec::new(),
        "the responder waits for its handler"
    );
    gate.add_permits(1);
    let result = session.result().await;
    settled().await;
    assert_eq!(
        session.written(),
        Vec::new(),
        "and for the node to accept its result"
    );
    session.send(result_ack(CALL, 1, true, false)).await;

    session.deregister().await;
    assert!(session.closed_by_the_sdk().await);
    assert_eq!(payload_of(&result), b"one");
    assert_eq!(running.ended().await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn a_responder_that_is_draining_grants_no_credit_for_the_attempts_it_finishes() {
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let running = running(serving(&node, handlers(vec![gated(&gate)])));
    let mut session = node.session().await;
    session.established().await;
    session.send(invocation(CALL, 1, CREATE, b"one")).await;
    settled().await;
    running.shut_down();
    session.drain().await;

    gate.add_permits(1);
    session.result().await;
    session.send(result_ack(CALL, 1, true, false)).await;

    assert!(matches!(
        session.frame().await,
        Some(client::Frame::Deregister(_))
    ));
}

#[tokio::test(start_paused = true)]
async fn the_handlers_still_running_when_the_drain_timeout_passes_are_reported_failed_and_the_session_closes()
 {
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let running = running(
        serving(&node, handlers(vec![gated(&gate)])).drain_timeout(Duration::from_secs(60)),
    );
    let mut session = node.session().await;
    session.established().await;
    session.send(invocation(CALL, 1, CREATE, b"one")).await;
    settled().await;
    let asked = Instant::now();

    running.shut_down();
    session.drain().await;
    let result = session.result_acking_heartbeats().await;

    assert_eq!(asked.elapsed(), Duration::from_secs(60));
    assert_eq!(result.r#ref, Some(wire_attempt(&attempt(CALL, 1))));
    assert_eq!(
        failure_of(&result),
        &wire::Failure {
            detail: "the responder stopped before the handler finished".to_owned(),
            detail_code: "DRAIN_TIMEOUT".to_owned(),
        }
    );
    assert_eq!(session.deregister_amid_heartbeats().await.reg_id, REG);
    assert!(session.closed_by_the_sdk().await);
    assert_eq!(running.ended().await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn a_drained_responder_returns_only_once_the_node_has_ended_the_stream_it_wrote_its_last_frames_to()
 {
    let node = FakeNode::new();
    let running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established().await;
    running.shut_down();
    session.drain().await;
    session.deregister().await;
    assert!(session.closed_by_the_sdk().await);
    settled().await;

    assert!(
        running.is_serving(),
        "the responder returned before the node ended its stream, so what it wrote may never have left"
    );
    drop(session);
    assert_eq!(running.ended().await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn a_drained_responder_returns_when_the_node_never_ends_the_stream_after_a_grace() {
    let node = FakeNode::new();
    let running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established().await;
    running.shut_down();
    session.drain().await;
    session.deregister().await;
    let closed_at = Instant::now();

    assert_eq!(running.ended().await, Ok(()));
    assert_eq!(closed_at.elapsed(), Duration::from_secs(2));
    drop(session);
}

#[tokio::test(start_paused = true)]
async fn a_responder_whose_node_lists_drain_ack_gives_up_its_registration_only_once_drained_comes()
{
    let node = FakeNode::new();
    let running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established_with(welcome_listing_drain_ack()).await;

    running.shut_down();
    session.drain().await;
    settled().await;
    assert_eq!(
        session.written(),
        Vec::new(),
        "an invocation the node claimed before it read the Drain can still arrive"
    );
    session.send(drained()).await;

    assert_eq!(
        session.deregister().await,
        wire::Deregister {
            reg_id: REG.to_owned()
        }
    );
    assert!(session.closed_by_the_sdk().await);
    assert_eq!(running.ended().await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn a_responder_whose_node_never_answers_the_drain_closes_at_its_drain_timeout() {
    let node = FakeNode::new();
    let running = running(
        serving(&node, handlers(vec![echoing(CREATE)])).drain_timeout(Duration::from_secs(10)),
    );
    let mut session = node.session().await;
    session.established_with(welcome_listing_drain_ack()).await;
    let asked = Instant::now();

    running.shut_down();
    session.drain().await;
    let deregister = session.deregister_acking_heartbeats().await;

    assert_eq!(asked.elapsed(), Duration::from_secs(10));
    assert_eq!(deregister.reg_id, REG);
    assert!(session.closed_by_the_sdk().await);
    assert_eq!(running.ended().await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn an_invocation_that_arrives_between_the_drain_and_drained_is_served_to_its_end() {
    let node = FakeNode::new();
    let running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established_with(welcome_listing_drain_ack()).await;
    running.shut_down();
    session.drain().await;

    session.send(invocation(CALL, 1, CREATE, b"late")).await;
    let result = session.result().await;
    session.send(result_ack(CALL, 1, true, false)).await;
    settled().await;

    assert_eq!(payload_of(&result), b"late");
    assert_eq!(
        session.written(),
        Vec::new(),
        "the attempt is over, and the node has not said it claims nothing more"
    );
    session.send(drained()).await;
    assert_eq!(session.deregister().await.reg_id, REG);
    assert!(session.closed_by_the_sdk().await);
    assert_eq!(running.ended().await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn drained_does_not_end_the_wait_for_the_handlers_in_flight_and_a_second_one_changes_nothing()
{
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let running = running(serving(&node, handlers(vec![gated(&gate)])));
    let mut session = node.session().await;
    session.established_with(welcome_listing_drain_ack()).await;
    session.send(invocation(CALL, 1, CREATE, b"one")).await;
    settled().await;
    running.shut_down();
    session.drain().await;

    session.send(drained()).await;
    session.send(drained()).await;
    settled().await;
    assert_eq!(session.written(), Vec::new());
    gate.add_permits(1);
    let result = session.result().await;
    session.send(result_ack(CALL, 1, true, false)).await;

    assert_eq!(payload_of(&result), b"one");
    assert_eq!(session.deregister().await.reg_id, REG);
    assert!(session.closed_by_the_sdk().await);
    assert_eq!(running.ended().await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn a_session_that_breaks_while_the_responder_waits_for_drained_with_nothing_in_flight_ends_it_at_once()
 {
    let node = FakeNode::new();
    let running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established_with(welcome_listing_drain_ack()).await;
    running.shut_down();
    session.drain().await;
    let broke = Instant::now();

    session.fail(Status::unavailable("the node died")).await;

    assert_eq!(
        within_real_time("the responder ends", running.ended()).await,
        Ok(())
    );
    assert_eq!(broke.elapsed(), Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn a_session_that_breaks_while_an_attempt_is_in_flight_is_drained_again_on_the_next_one() {
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let running = running(serving(&node, handlers(vec![gated(&gate)])));
    let mut first = node.session().await;
    first.established_with(welcome_listing_drain_ack()).await;
    first.send(invocation(CALL, 1, CREATE, b"one")).await;
    settled().await;
    running.shut_down();
    first.drain().await;

    first.fail(Status::unavailable("the node died")).await;
    let mut second = node.session().await;
    second.hello().await;
    second
        .send(server::Frame::Welcome(welcome_listing_drain_ack()))
        .await;

    assert_eq!(second.drain().await, wire::Drain {});
    second.send(registered("registration")).await;
    assert_eq!(second.heartbeat().await, heartbeat_of_the_held_attempt());
    second.send(drained()).await;
    gate.add_permits(1);
    second.result_acking_heartbeats().await;
    second.send(result_ack(CALL, 1, true, false)).await;
    assert_eq!(second.deregister().await.reg_id, REG);
}

#[tokio::test(start_paused = true)]
async fn a_go_away_while_the_responder_waits_for_drained_with_nothing_in_flight_ends_it_at_once() {
    let node = FakeNode::new();
    let running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established_with(welcome_listing_drain_ack()).await;
    running.shut_down();
    session.drain().await;
    let told = Instant::now();

    session.send(go_away(Some(Duration::from_secs(30)))).await;

    assert_eq!(
        within_real_time("the responder ends", running.ended()).await,
        Ok(())
    );
    assert_eq!(told.elapsed(), Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn a_drained_nobody_asked_for_is_a_violation_of_the_protocol() {
    let node = FakeNode::new();
    let running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established_with(welcome_listing_drain_ack()).await;

    session.send(drained()).await;

    assert_eq!(
        running.ended().await,
        Err(ServeError::Violated(SessionViolation::UnexpectedFrame {
            frame: "a Drained"
        }))
    );
}

#[tokio::test(start_paused = true)]
async fn the_session_is_re_authenticated_once_the_client_s_token_was_renewed() {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established().await;
    let opened = Instant::now();

    let reauth = session.reauth_acking_heartbeats().await;

    assert_eq!(reauth.access_token, "at-2");
    let waited = opened.elapsed();
    assert!(
        waited >= Duration::from_secs(600) && waited < Duration::from_secs(620),
        "a token of 900 seconds is renewed at two thirds of them, got {waited:?}"
    );
    session
        .send(server::Frame::ReauthOk(wire::ReAuthOk { expires_at: None }))
        .await;
    session.heartbeat().await;
}

#[tokio::test(start_paused = true)]
async fn the_session_is_not_re_authenticated_while_the_token_it_holds_is_fresh() {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established().await;

    for _ in 0..5 {
        session.heartbeat().await;
        session.send(heartbeat_ack(vec![])).await;
    }

    assert_eq!(session.written(), Vec::new());
}

#[tokio::test(start_paused = true)]
async fn a_registered_session_that_the_node_never_answers_is_a_session_the_responder_leaves() {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut first = node.session().await;
    first.established().await;
    let silent_since = Instant::now();

    let second = node.session().await;

    assert_eq!(
        silent_since.elapsed(),
        Duration::from_secs(30) + Duration::from_millis(100)
    );
    drop(second);
    drop(first);
}

#[tokio::test(start_paused = true)]
async fn the_frames_of_a_stream_for_an_attempt_the_responder_does_not_run_are_ignored_and_the_session_goes_on()
 {
    let node = FakeNode::new();
    let running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established().await;

    for frame in [
        caller_item(CALL, 1, 1, b"x"),
        caller_credits(CALL, 1, 1, 1),
        caller_half_close(CALL, 1, 1),
        stream_end(CALL, 1, wire::OutcomeCode::StreamInterrupted, ""),
    ] {
        session.send(frame).await;
    }
    session.send(invocation(CALL, 2, CREATE, b"after")).await;
    let (before, result) = until_a_result(&mut session).await;

    assert_eq!(payload_of(&result), b"after");
    assert_eq!(before, Vec::<client::Frame>::new());
    assert!(running.is_serving());
}

#[tokio::test(start_paused = true)]
async fn the_node_s_first_frame_must_be_a_welcome() {
    let node = FakeNode::new();
    let running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.hello().await;

    session.send(registered("registration")).await;

    assert_eq!(
        running.ended().await,
        Err(ServeError::Violated(
            SessionViolation::FirstFrameNotWelcome {
                frame: "a Registered"
            }
        ))
    );
}

#[tokio::test(start_paused = true)]
async fn the_node_welcomes_a_session_once() {
    let node = FakeNode::new();
    let running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established().await;

    session.send(server::Frame::Welcome(welcome())).await;

    assert_eq!(
        running.ended().await,
        Err(ServeError::Violated(SessionViolation::WelcomeTwice))
    );
}

#[tokio::test(start_paused = true)]
async fn a_registration_the_node_refuses_ends_the_responder_with_the_reason_and_the_violations() {
    let node = FakeNode::new();
    let running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.hello().await;
    session.send(server::Frame::Welcome(welcome())).await;
    let register = session.register().await;

    session
        .send(server::Frame::RegisterFailed(wire::RegisterFailed {
            reg_ref: register.reg_ref,
            reason: wire::RejectReason::IncompatibleContract.into(),
            violations: vec!["acme.orders.v1.Orders/Create#FIELD_DELETED".to_owned()],
        }))
        .await;

    assert_eq!(
        running.ended().await,
        Err(ServeError::RegistrationRefused {
            reason: RejectReason::IncompatibleContract,
            violations: vec!["acme.orders.v1.Orders/Create#FIELD_DELETED".to_owned()],
        })
    );
}

#[tokio::test(start_paused = true)]
async fn the_node_s_session_id_is_kept_so_a_later_session_can_resume_it() {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut first = node.session().await;
    first.established().await;
    first.fail(Status::unavailable("the node died")).await;

    let mut second = node.session().await;
    let hello = second.hello().await;

    assert_eq!(
        hello.resume.map(|resume| resume.previous_session_id),
        Some(SESSION.to_owned())
    );
}

#[tokio::test(start_paused = true)]
async fn an_invocation_the_responder_ran_through_the_session_of_an_other_sdk_crate_is_the_same_handler()
 {
    // Guards the one place a handler is looked up: by the op the invocation names.
    let node = FakeNode::new();
    let _running = running(serving(
        &node,
        handlers(vec![echoing(CREATE), echoing(TRACK)]),
    ));
    let mut session = node.session().await;
    session.established().await;

    session.send(invocation(CALL, 1, TRACK, b"tracked")).await;

    assert_eq!(payload_of(&session.result().await), b"tracked");
}

#[tokio::test(start_paused = true)]
async fn a_node_that_closes_its_session_is_left_after_the_first_backoff_window() {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut first = node.session().await;
    first.established().await;
    let closed = Instant::now();

    drop(first);
    node.session().await;

    assert_eq!(closed.elapsed(), Duration::from_millis(100));
}

#[tokio::test(start_paused = true)]
async fn a_node_that_hung_up_on_what_the_responder_writes_is_left_when_the_responder_next_writes() {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut first = node.session().await;
    first.established().await;
    let hung = Instant::now();

    first.stop_reading();
    node.session().await;

    assert_eq!(
        hung.elapsed(),
        HEARTBEAT_INTERVAL + Duration::from_millis(100),
        "the first heartbeat after it fails, then the first backoff window"
    );
}

#[tokio::test(start_paused = true)]
async fn a_node_that_serves_this_sdk_as_deprecated_is_logged_and_served_all_the_same() {
    let (logs, _logging) = captured();
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;

    session
        .established_with(wire::Welcome {
            sdk_status: wire::SdkStatus::Deprecated.into(),
            ..welcome()
        })
        .await;

    assert!(
        logs.text()
            .contains("the node serves this sdk release only as deprecated"),
        "{}",
        logs.text()
    );
}

#[tokio::test(start_paused = true)]
async fn a_responder_that_shuts_down_before_it_is_registered_has_nothing_to_deregister() {
    let node = FakeNode::new();
    let running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.hello().await;
    session.send(server::Frame::Welcome(welcome())).await;
    session.register().await;

    running.shut_down();

    session.drain().await;
    assert!(session.closed_by_the_sdk().await);
    assert_eq!(running.ended().await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn a_token_that_cannot_be_renewed_is_logged_and_the_session_goes_on() {
    let (logs, _logging) = captured();
    let node = FakeNode::new();
    let down = || {
        Err(TokenError::endpoint_unreachable(
            "the token endpoint is down",
        ))
    };
    let tokens = tokens_that_answer(vec![Ok(issued("at-1")), down(), down(), down(), down()]);
    let _running = running(
        client_of(&node, tokens)
            .serve(handlers(vec![echoing(CREATE)]))
            .group("billing")
            .capacity(2),
    );
    let mut session = node.session().await;
    session.established().await;
    let opened = Instant::now();

    while opened.elapsed() < Duration::from_secs(620) {
        session.heartbeat().await;
        session.send(heartbeat_ack(vec![])).await;
    }

    assert!(
        logs.text().contains(
            "the session could not be re-authenticated: the token endpoint cannot be reached"
        ),
        "{}",
        logs.text()
    );
    assert_eq!(session.written().len(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_token_endpoint_that_never_answers_stops_neither_the_heartbeats_nor_the_results() {
    let node = FakeNode::new();
    let _running = running(
        client_of(&node, tokens_that_stop_answering_after("at-1"))
            .serve(handlers(vec![echoing(CREATE)]))
            .group("billing")
            .capacity(2),
    );
    let mut session = node.session().await;
    session.established().await;
    let opened = Instant::now();

    let served = tokio::time::timeout(Duration::from_secs(700), async {
        while opened.elapsed() < Duration::from_secs(620) {
            session.heartbeat().await;
            session.send(heartbeat_ack(vec![])).await;
        }
        session.send(invocation(CALL, 1, CREATE, b"late")).await;
        payload_of(&session.result_acking_heartbeats().await).to_vec()
    })
    .await;

    assert_eq!(served, Ok(b"late".to_vec()));
}

#[tokio::test(start_paused = true)]
async fn progress_waiting_for_a_registration_the_node_never_confirms_does_not_keep_the_session_busy()
 {
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let reporting = Arc::clone(&gate);
    let handler = handler(CREATE, move |ctx, _payload| {
        let reporting = Arc::clone(&reporting);
        async move {
            reporting
                .acquire()
                .await
                .expect("the gate stays open")
                .forget();
            ctx.progress(Some(50), "half");
            std::future::pending().await
        }
    });
    let _running = running(serving(&node, handlers(vec![handler])));
    let mut first = node.session().await;
    first.established().await;
    first.send(invocation(CALL, 1, CREATE, b"one")).await;
    settled().await;
    first.fail(Status::unavailable("the node died")).await;
    let mut second = node.session().await;
    second.hello().await;
    second.send(server::Frame::Welcome(welcome())).await;
    gate.add_permits(1);
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }

    let heartbeat = within_real_time(
        "the heartbeat of a session that must wait for it, and spun on the progress it could not send",
        second.heartbeat(),
    )
    .await;

    assert_eq!(heartbeat.in_flight.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_registration_the_node_confirms_twice_sends_no_result_again() {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established().await;
    session.send(invocation(CALL, 1, CREATE, b"one")).await;
    session.result().await;

    session.send(registered("registration")).await;
    settled().await;

    assert_eq!(session.written(), Vec::new());
}

#[tokio::test(start_paused = true)]
async fn a_registration_the_responder_never_asked_for_is_ignored() {
    let (logs, _logging) = captured();
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.hello().await;
    session.send(server::Frame::Welcome(welcome())).await;
    let register = session.register().await;

    session.send(registered("another registration")).await;
    settled().await;
    assert_eq!(session.written(), Vec::new(), "no credit is granted for it");
    session.send(registered(&register.reg_ref)).await;

    assert_eq!(session.grant().await.n, 2);
    assert!(
        logs.text().contains(
            "the node registered `another registration`, which this responder never asked for"
        ),
        "{}",
        logs.text()
    );
}

#[tokio::test(start_paused = true)]
async fn a_result_the_node_refused_for_good_is_logged() {
    let (logs, _logging) = captured();
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established().await;
    session.send(invocation(CALL, 1, CREATE, b"one")).await;
    session.result().await;

    session.send(result_ack(CALL, 1, false, false)).await;
    session.grant().await;

    assert!(
        logs.text()
            .contains("the node refused the result of an attempt for good"),
        "{}",
        logs.text()
    );
}

#[tokio::test(start_paused = true)]
async fn the_answer_to_a_result_the_responder_holds_none_of_is_logged_and_ignored() {
    let (logs, _logging) = captured();
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established().await;

    session.send(result_ack(OTHER_CALL, 1, true, false)).await;
    settled().await;

    assert_eq!(session.written(), Vec::new());
    assert!(
        logs.text()
            .contains("the node answered a result this responder holds none of"),
        "{}",
        logs.text()
    );
}

#[tokio::test(start_paused = true)]
async fn the_node_renewing_the_session_s_authentication_is_logged() {
    let (logs, _logging) = captured();
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established().await;

    session
        .send(server::Frame::ReauthOk(wire::ReAuthOk { expires_at: None }))
        .await;
    settled().await;

    assert!(
        logs.text()
            .contains("the node renewed the session's authentication"),
        "{}",
        logs.text()
    );
}

#[tokio::test(start_paused = true)]
async fn an_unreadable_invocation_of_an_attempt_already_in_flight_is_ignored_and_its_credit_granted_again()
 {
    let (logs, _logging) = captured();
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let _running = running(serving(&node, handlers(vec![gated(&gate)])));
    let mut session = node.session().await;
    session.established().await;
    session.send(invocation(CALL, 1, CREATE, b"one")).await;

    session.send(invocation(CALL, 1, "not an op", b"")).await;

    assert_eq!(session.grant().await.n, 1);
    gate.add_permits(2);
    assert_eq!(payload_of(&session.result().await), b"one");
    settled().await;
    assert_eq!(
        session.written(),
        Vec::new(),
        "the attempt was answered once"
    );
    assert!(
        logs.text()
            .contains("an invocation was ignored: the attempt"),
        "{}",
        logs.text()
    );
}

#[tokio::test(start_paused = true)]
async fn an_invocation_that_names_no_attempt_is_logged_as_dropped() {
    let (logs, _logging) = captured();
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established().await;

    session
        .send(server::Frame::Invocation(wire::Invocation {
            r#ref: None,
            ..invocation_frame(CALL, 1, CREATE, b"")
        }))
        .await;
    session.grant().await;

    assert!(
        logs.text()
            .contains("an invocation was dropped: the invocation names no attempt"),
        "{}",
        logs.text()
    );
}

#[tokio::test(start_paused = true)]
async fn an_attempt_the_node_says_is_running_is_left_to_run() {
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let observing = {
        let gate = Arc::clone(&gate);
        handler(CREATE, move |ctx, _payload| {
            let gate = Arc::clone(&gate);
            async move {
                gate.acquire().await.expect("open").forget();
                Handled::Response(ctx.is_cancelled().to_string().into_bytes())
            }
        })
    };
    let _running = running(serving(&node, handlers(vec![observing])));
    let mut session = node.session().await;
    session.established().await;
    session.send(invocation(CALL, 1, CREATE, b"")).await;
    session.heartbeat().await;

    session
        .send(heartbeat_ack(vec![running_state(CALL, 1)]))
        .await;
    settled().await;
    gate.add_permits(1);

    assert_eq!(payload_of(&session.result().await), b"false");
}

#[tokio::test(start_paused = true)]
async fn an_unreadable_invocation_the_responder_granted_no_credit_for_ends_the_responder() {
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let running = running(serving(&node, handlers(vec![gated(&gate)])));
    let mut session = node.session().await;
    session.established().await;
    session.send(invocation(CALL, 1, CREATE, b"one")).await;
    session
        .send(invocation(OTHER_CALL, 1, CREATE, b"two"))
        .await;

    session
        .send(invocation(
            "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e71",
            1,
            "not an op",
            b"",
        ))
        .await;

    assert_eq!(
        running.ended().await,
        Err(ServeError::Violated(SessionViolation::Credits(
            crate::responder::credits::CreditsError::Unrequested
        )))
    );
}

#[tokio::test(start_paused = true)]
async fn one_registration_writes_these_frames_in_this_order_from_its_hello_to_its_deregister() {
    let node = FakeNode::new();
    let running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    let mut written = Vec::new();

    written.extend(session.frame().await);
    session.send(server::Frame::Welcome(welcome())).await;
    written.extend(session.frame().await);
    session.send(registered("registration")).await;
    written.extend(session.frame().await);
    session
        .send(invocation(CALL, 1, CREATE, b"the request"))
        .await;
    written.extend(session.frame().await);
    session.send(result_ack(CALL, 1, true, false)).await;
    written.extend(session.frame().await);
    running.shut_down();
    written.extend(session.frame().await);
    written.extend(session.frame().await);

    assert_eq!(
        written,
        vec![
            client::Frame::Hello(wire::Hello {
                sdk: SDK_NAME.to_owned(),
                sdk_version: SDK_VERSION.to_owned(),
                protocol: "ostrel.gateway.v1".to_owned(),
                capabilities: vec![
                    "drain_ack".to_owned(),
                    "progress".to_owned(),
                    "resume".to_owned(),
                    "streams".to_owned()
                ],
                resume: None,
            }),
            client::Frame::Register(wire::Register {
                reg_ref: "registration".to_owned(),
                reg_id: String::new(),
                group: "billing".to_owned(),
                ops: vec![CREATE.to_owned()],
                capacity: 2,
                descriptor_set: DESCRIPTOR_SET.to_vec(),
                descriptor_hash: CONTENT_HASH.to_owned(),
                labels: HashMap::new(),
            }),
            client::Frame::Grant(wire::GrantInvocations {
                reg_id: REG.to_owned(),
                n: 2,
            }),
            client::Frame::Result(wire::Result {
                r#ref: Some(wire_attempt(&attempt(CALL, 1))),
                result: Some(Answer::Payload(b"the request".to_vec())),
            }),
            client::Frame::Grant(wire::GrantInvocations {
                reg_id: REG.to_owned(),
                n: 1,
            }),
            client::Frame::Drain(wire::Drain {}),
            client::Frame::Deregister(wire::Deregister {
                reg_id: REG.to_owned(),
            }),
        ]
    );
    assert!(session.closed_by_the_sdk().await);
    assert_eq!(running.ended().await, Ok(()));
}

fn gated_issue(gate: &Arc<Semaphore>) -> Handler {
    let gate = Arc::clone(gate);
    handler(ISSUE, move |_ctx, payload| {
        let gate = Arc::clone(&gate);
        async move {
            gate.acquire().await.expect("the gate stays open").forget();
            Handled::Response(payload)
        }
    })
}

/// A responder of two contracts, orders with a capacity of two and billing with a capacity of one.
fn serving_two_contracts(node: &Arc<FakeNode>, orders: Handler, billing: Handler) -> Serve {
    client_of(node, issuing_tokens())
        .serve(handlers(vec![orders]))
        .group("orders-group")
        .capacity(2)
        .and_serve(billing_handlers(vec![billing]))
        .group("billing-group")
        .capacity(1)
}

fn orders_register(reg_id: &str) -> wire::Register {
    wire::Register {
        reg_ref: "registration".to_owned(),
        reg_id: reg_id.to_owned(),
        group: "orders-group".to_owned(),
        ops: vec![CREATE.to_owned()],
        capacity: 2,
        descriptor_set: DESCRIPTOR_SET.to_vec(),
        descriptor_hash: CONTENT_HASH.to_owned(),
        labels: HashMap::new(),
    }
}

fn billing_register(reg_id: &str) -> wire::Register {
    wire::Register {
        reg_ref: "registration-1".to_owned(),
        reg_id: reg_id.to_owned(),
        group: "billing-group".to_owned(),
        ops: vec![ISSUE.to_owned()],
        capacity: 1,
        descriptor_set: BILLING_DESCRIPTOR_SET.to_vec(),
        descriptor_hash: BILLING_CONTENT_HASH.to_owned(),
        labels: HashMap::new(),
    }
}

fn grant_of(reg_id: &str, credits: u32) -> wire::GrantInvocations {
    wire::GrantInvocations {
        reg_id: reg_id.to_owned(),
        n: credits,
    }
}

/// A Session of both registrations, welcomed, registered and granted: orders holds two credits, billing one.
async fn established_with_two_contracts(session: &mut crate::responder::test_support::NodeSession) {
    established_with_two_contracts_welcomed(session, welcome()).await;
}

async fn established_with_two_contracts_welcomed(
    session: &mut crate::responder::test_support::NodeSession,
    welcome: wire::Welcome,
) {
    session.hello().await;
    session.send(server::Frame::Welcome(welcome)).await;
    session.register().await;
    session.register().await;
    session.send(registered_as("registration", REG)).await;
    session
        .send(registered_as("registration-1", REG_BILLING))
        .await;
    session.grant().await;
    session.grant().await;
}

const ORDERS_DRAIN_TIMEOUT: Duration = Duration::from_secs(3);
const BILLING_DRAIN_TIMEOUT: Duration = Duration::from_secs(8);

/// A responder of two registrations that wait for their handlers for different times, on a node that answers
/// a `Drain`, shut down with nothing in flight and having read the `Drain`.
async fn shut_down_with_two_drain_timeouts() -> (
    crate::responder::test_support::Running,
    crate::responder::test_support::NodeSession,
) {
    let node = FakeNode::new();
    let running = running(
        client_of(&node, issuing_tokens())
            .serve(handlers(vec![echoing(CREATE)]))
            .group("orders-group")
            .capacity(2)
            .drain_timeout(ORDERS_DRAIN_TIMEOUT)
            .and_serve(billing_handlers(vec![echoing(ISSUE)]))
            .group("billing-group")
            .capacity(1)
            .drain_timeout(BILLING_DRAIN_TIMEOUT),
    );
    let mut session = node.session().await;
    established_with_two_contracts_welcomed(&mut session, welcome_listing_drain_ack()).await;
    running.shut_down();
    session.drain().await;
    (running, session)
}

#[tokio::test(start_paused = true)]
async fn two_registrations_are_given_up_at_once_when_drained_comes_before_the_first_drain_timeout()
{
    let (running, mut session) = shut_down_with_two_drain_timeouts().await;
    let asked = Instant::now();

    session.send(drained()).await;

    assert_eq!(session.deregister().await.reg_id, REG);
    assert_eq!(session.deregister().await.reg_id, REG_BILLING);
    assert!(session.closed_by_the_sdk().await);
    assert_eq!(asked.elapsed(), Duration::ZERO);
    assert_eq!(running.ended().await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn the_first_drain_timeout_passing_does_not_close_a_responder_the_node_may_still_invoke_through_another_registration()
 {
    let (running, mut session) = shut_down_with_two_drain_timeouts().await;
    let asked = Instant::now();

    advance(ORDERS_DRAIN_TIMEOUT + Duration::from_secs(1)).await;
    settled().await;
    session.send(invocation(CALL, 1, ISSUE, b"claimed")).await;
    let result = session.result().await;
    session.send(result_ack(CALL, 1, true, false)).await;
    settled().await;
    assert_eq!(
        session.written(),
        Vec::new(),
        "the node has not said it claims nothing more, and the longest drain timeout has not come"
    );
    let drained_at = Instant::now();
    session.send(drained()).await;

    assert_eq!(payload_of(&result), b"claimed");
    assert_eq!(session.deregister().await.reg_id, REG);
    assert_eq!(session.deregister().await.reg_id, REG_BILLING);
    assert!(session.closed_by_the_sdk().await);
    assert_eq!(drained_at.elapsed(), Duration::ZERO);
    assert!(asked.elapsed() < BILLING_DRAIN_TIMEOUT);
    assert_eq!(running.ended().await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn two_registrations_are_given_up_at_the_longest_drain_timeout_when_drained_never_comes() {
    let (running, mut session) = shut_down_with_two_drain_timeouts().await;
    let asked = Instant::now();

    advance(ORDERS_DRAIN_TIMEOUT + Duration::from_secs(1)).await;
    settled().await;
    assert_eq!(
        session.written(),
        Vec::new(),
        "the registration that waits longest still waits"
    );
    assert!(running.is_serving());
    let deregistered = session.deregister().await;

    assert_eq!(deregistered.reg_id, REG);
    assert_eq!(session.deregister().await.reg_id, REG_BILLING);
    assert!(session.closed_by_the_sdk().await);
    assert_eq!(asked.elapsed(), BILLING_DRAIN_TIMEOUT);
    assert_eq!(running.ended().await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn two_contracts_are_registered_on_one_session_by_one_hello_and_granted_only_once_both_are_held()
 {
    let node = FakeNode::new();
    let _running = running(
        serving_two_contracts(&node, echoing(CREATE), echoing(ISSUE)).label("zone", "eu-west-1a"),
    );
    let mut session = node.session().await;

    let hello = session.hello().await;
    session.send(server::Frame::Welcome(welcome())).await;
    let first = session.register().await;
    let second = session.register().await;

    assert_eq!(hello.protocol, "ostrel.gateway.v1");
    assert_eq!(first, orders_register(""));
    assert_eq!(
        second,
        wire::Register {
            labels: [("zone".to_owned(), "eu-west-1a".to_owned())].into(),
            ..billing_register("")
        }
    );
    session.send(registered_as("registration", REG)).await;
    settled().await;
    assert_eq!(
        session.written(),
        Vec::new(),
        "no credit is granted while one registration is not held yet"
    );
    session
        .send(registered_as("registration-1", REG_BILLING))
        .await;
    assert_eq!(session.grant().await, grant_of(REG, 2));
    assert_eq!(session.grant().await, grant_of(REG_BILLING, 1));
    settled().await;
    assert_eq!(session.written(), Vec::new());
}

#[tokio::test(start_paused = true)]
async fn an_invocation_is_served_by_the_registration_of_its_op_and_only_its_credit_is_granted_again()
 {
    let node = FakeNode::new();
    let _running = running(serving_two_contracts(
        &node,
        echoing(CREATE),
        echoing(ISSUE),
    ));
    let mut session = node.session().await;
    established_with_two_contracts(&mut session).await;

    session.send(invocation(CALL, 1, ISSUE, b"invoice")).await;
    let result = session.result().await;
    session.send(result_ack(CALL, 1, true, false)).await;

    assert_eq!(
        result,
        wire::Result {
            r#ref: Some(wire_attempt(&attempt(CALL, 1))),
            result: Some(Answer::Payload(b"invoice".to_vec())),
        }
    );
    assert_eq!(session.grant().await, grant_of(REG_BILLING, 1));
    settled().await;
    assert_eq!(session.written(), Vec::new());
}

#[tokio::test(start_paused = true)]
async fn the_credits_of_each_registration_are_its_own() {
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let _running = running(serving_two_contracts(
        &node,
        echoing(CREATE),
        gated_issue(&gate),
    ));
    let mut session = node.session().await;
    established_with_two_contracts(&mut session).await;

    session.send(invocation(CALL, 1, ISSUE, b"one")).await;
    session
        .send(invocation(OTHER_CALL, 1, CREATE, b"two"))
        .await;
    let orders = session.result().await;
    session.send(result_ack(OTHER_CALL, 1, true, false)).await;

    assert_eq!(orders.r#ref, Some(wire_attempt(&attempt(OTHER_CALL, 1))));
    assert_eq!(
        session.grant().await,
        grant_of(REG, 1),
        "the attempt of billing that still runs holds nothing of orders"
    );
    settled().await;
    assert_eq!(
        session.written(),
        Vec::new(),
        "billing holds its one credit until its own attempt is acknowledged"
    );
}

#[tokio::test(start_paused = true)]
async fn an_invocation_for_a_registration_that_holds_no_credit_ends_the_responder_though_the_other_does()
 {
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let running = running(serving_two_contracts(
        &node,
        echoing(CREATE),
        gated_issue(&gate),
    ));
    let mut session = node.session().await;
    established_with_two_contracts(&mut session).await;
    session.send(invocation(CALL, 1, ISSUE, b"one")).await;

    session.send(invocation(OTHER_CALL, 1, ISSUE, b"two")).await;

    assert_eq!(
        running.ended().await,
        Err(ServeError::Violated(SessionViolation::Credits(
            crate::responder::credits::CreditsError::Unrequested
        )))
    );
}

#[tokio::test(start_paused = true)]
async fn one_heartbeat_lists_the_attempts_of_every_registration() {
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let _running = running(serving_two_contracts(
        &node,
        gated(&gate),
        gated_issue(&gate),
    ));
    let mut session = node.session().await;
    established_with_two_contracts(&mut session).await;
    session.send(invocation(CALL, 1, ISSUE, b"one")).await;
    session
        .send(invocation(OTHER_CALL, 1, CREATE, b"two"))
        .await;

    let heartbeat = session.heartbeat().await;

    assert_eq!(
        heartbeat
            .in_flight
            .iter()
            .map(|beat| beat.r#ref.clone())
            .collect::<Vec<_>>(),
        vec![
            Some(wire_attempt(&attempt(CALL, 1))),
            Some(wire_attempt(&attempt(OTHER_CALL, 1)))
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_registration_the_node_refuses_ends_the_responder_naming_it_and_gives_up_the_one_it_accepted()
 {
    let node = FakeNode::new();
    let running = running(serving_two_contracts(
        &node,
        echoing(CREATE),
        echoing(ISSUE),
    ));
    let mut session = node.session().await;
    session.hello().await;
    session.send(server::Frame::Welcome(welcome())).await;
    session.register().await;
    session.register().await;

    session.send(registered_as("registration", REG)).await;
    session
        .send(server::Frame::RegisterFailed(wire::RegisterFailed {
            reg_ref: "registration-1".to_owned(),
            reason: wire::RejectReason::IncompatibleContract.into(),
            violations: vec!["acme.billing.v1.Invoices/Issue#FIELD_DELETED".to_owned()],
        }))
        .await;

    assert_eq!(
        session.deregister().await,
        wire::Deregister {
            reg_id: REG.to_owned()
        },
        "the registration that was accepted is given up, and no credit was granted before"
    );
    assert!(session.closed_by_the_sdk().await);
    assert_eq!(
        running.ended().await,
        Err(ServeError::OneRegistrationRefused {
            contract: "acme.billing.v1".parse().expect("a package"),
            group: "billing-group".parse().expect("a group"),
            reason: RejectReason::IncompatibleContract,
            violations: vec!["acme.billing.v1.Invoices/Issue#FIELD_DELETED".to_owned()],
        })
    );
}

#[test]
fn the_refusal_of_one_registration_says_which_contract_and_group_it_was() {
    let refused = ServeError::OneRegistrationRefused {
        contract: "acme.billing.v1".parse().expect("a package"),
        group: "billing-group".parse().expect("a group"),
        reason: RejectReason::IncompatibleContract,
        violations: vec!["a".to_owned(), "b".to_owned()],
    };

    assert_eq!(
        refused.to_string(),
        "the node refused the registration of `acme.billing.v1` in the group `billing-group` INCOMPATIBLE_CONTRACT: a, b"
    );
}

#[tokio::test(start_paused = true)]
async fn a_resumed_session_restores_every_registration_and_grants_what_each_has_left() {
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let _running = running(serving_two_contracts(&node, gated(&gate), echoing(ISSUE)));
    let mut first = node.session().await;
    established_with_two_contracts(&mut first).await;
    first.send(invocation(CALL, 1, CREATE, b"one")).await;
    settled().await;
    first.fail(Status::unavailable("the node died")).await;

    let mut second = node.session().await;
    let hello = second.hello().await;
    second.send(server::Frame::Welcome(welcome())).await;
    second.send(registered_as("registration", REG)).await;
    second
        .send(registered_as("registration-1", REG_BILLING))
        .await;

    assert_eq!(
        hello.resume,
        Some(wire::Resume {
            previous_session_id: SESSION.to_owned(),
            registrations: vec![orders_register(REG), billing_register(REG_BILLING)],
            in_flight: vec![wire_attempt(&attempt(CALL, 1))],
        })
    );
    assert_eq!(second.grant().await, grant_of(REG, 1));
    assert_eq!(second.grant().await, grant_of(REG_BILLING, 1));
    assert_eq!(second.heartbeat().await, heartbeat_of_the_held_attempt());
    settled().await;
    assert_eq!(second.written(), Vec::new());
}

#[tokio::test(start_paused = true)]
async fn each_registration_drains_for_as_long_as_its_own_drain_timeout() {
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let running = running(
        client_of(&node, issuing_tokens())
            .serve(handlers(vec![gated(&gate)]))
            .group("orders-group")
            .capacity(2)
            .drain_timeout(Duration::from_secs(10))
            .and_serve(billing_handlers(vec![gated_issue(&gate)]))
            .group("billing-group")
            .capacity(1)
            .drain_timeout(Duration::from_secs(60)),
    );
    let mut session = node.session().await;
    established_with_two_contracts(&mut session).await;
    session.send(invocation(CALL, 1, CREATE, b"one")).await;
    session.send(invocation(OTHER_CALL, 1, ISSUE, b"two")).await;
    settled().await;
    let asked = Instant::now();

    running.shut_down();
    session.drain().await;
    let orders = session.result_acking_heartbeats().await;
    let after_orders = asked.elapsed();
    let billing = session.result_acking_heartbeats().await;
    let after_billing = asked.elapsed();

    assert_eq!(
        (orders.r#ref.clone(), after_orders),
        (
            Some(wire_attempt(&attempt(CALL, 1))),
            Duration::from_secs(10)
        )
    );
    assert_eq!(failure_of(&orders).detail_code, "DRAIN_TIMEOUT");
    assert_eq!(
        (billing.r#ref.clone(), after_billing),
        (
            Some(wire_attempt(&attempt(OTHER_CALL, 1))),
            Duration::from_secs(60)
        )
    );
    assert_eq!(failure_of(&billing).detail_code, "DRAIN_TIMEOUT");
    assert_eq!(session.deregister_amid_heartbeats().await.reg_id, REG);
    assert_eq!(
        session.deregister_amid_heartbeats().await.reg_id,
        REG_BILLING
    );
    assert!(session.closed_by_the_sdk().await);
    assert_eq!(running.ended().await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn the_session_closes_at_the_drain_timeout_of_the_only_registration_that_still_has_attempts()
{
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let running = running(
        client_of(&node, issuing_tokens())
            .serve(handlers(vec![gated(&gate)]))
            .group("orders-group")
            .capacity(2)
            .drain_timeout(Duration::from_secs(10))
            .and_serve(billing_handlers(vec![echoing(ISSUE)]))
            .group("billing-group")
            .capacity(1)
            .drain_timeout(Duration::from_secs(60)),
    );
    let mut session = node.session().await;
    established_with_two_contracts(&mut session).await;
    session.send(invocation(CALL, 1, CREATE, b"one")).await;
    settled().await;
    let asked = Instant::now();

    running.shut_down();
    session.drain().await;
    let orders = session.result_acking_heartbeats().await;

    assert_eq!(asked.elapsed(), Duration::from_secs(10));
    assert_eq!(failure_of(&orders).detail_code, "DRAIN_TIMEOUT");
    assert_eq!(session.deregister_amid_heartbeats().await.reg_id, REG);
    assert_eq!(
        session.deregister_amid_heartbeats().await.reg_id,
        REG_BILLING
    );
    assert!(session.closed_by_the_sdk().await);
    assert_eq!(running.ended().await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn a_responder_the_node_never_registered_resumes_nothing_and_registers_afresh() {
    let node = FakeNode::new();
    let _running = running(serving_two_contracts(
        &node,
        echoing(CREATE),
        echoing(ISSUE),
    ));
    let mut first = node.session().await;
    first.hello().await;
    first.send(server::Frame::Welcome(welcome())).await;
    first.register().await;
    first.register().await;
    first.fail(Status::unavailable("the node died")).await;

    let mut second = node.session().await;
    let hello = second.hello().await;
    second.send(server::Frame::Welcome(welcome())).await;

    assert_eq!(hello.resume, None);
    assert_eq!(second.register().await, orders_register(""));
    assert_eq!(second.register().await, billing_register(""));
}

#[tokio::test(start_paused = true)]
async fn a_responder_whose_second_registration_the_node_never_answered_registers_it_afresh_on_resume()
 {
    let node = FakeNode::new();
    let _running = running(serving_two_contracts(
        &node,
        echoing(CREATE),
        echoing(ISSUE),
    ));
    let mut first = node.session().await;
    first.hello().await;
    first.send(server::Frame::Welcome(welcome())).await;
    first.register().await;
    first.register().await;
    first.send(registered_as("registration", REG)).await;
    settled().await;
    first.fail(Status::unavailable("the node died")).await;

    let mut second = node.session().await;
    let hello = second.hello().await;
    second.send(server::Frame::Welcome(welcome())).await;

    assert_eq!(
        hello.resume.map(|resume| resume.registrations),
        Some(vec![orders_register(REG)])
    );
    assert_eq!(second.register().await, billing_register(""));
}

#[tokio::test(start_paused = true)]
async fn a_refusal_of_a_registration_nobody_asked_for_is_the_plain_refusal_even_when_there_are_several()
 {
    let node = FakeNode::new();
    let running = running(serving_two_contracts(
        &node,
        echoing(CREATE),
        echoing(ISSUE),
    ));
    let mut session = node.session().await;
    session.hello().await;
    session.send(server::Frame::Welcome(welcome())).await;
    session.register().await;
    session.register().await;

    session
        .send(server::Frame::RegisterFailed(wire::RegisterFailed {
            reg_ref: "registration-9".to_owned(),
            reason: wire::RejectReason::NotFound.into(),
            violations: vec!["acme.nothing.v1 is unknown".to_owned()],
        }))
        .await;

    assert_eq!(
        running.ended().await,
        Err(ServeError::RegistrationRefused {
            reason: RejectReason::NotFound,
            violations: vec!["acme.nothing.v1 is unknown".to_owned()],
        })
    );
}

#[tokio::test(start_paused = true)]
async fn a_node_that_no_longer_holds_the_second_registration_is_left_and_both_are_resumed_elsewhere()
 {
    let node = FakeNode::new();
    let _running = running(serving_two_contracts(
        &node,
        echoing(CREATE),
        echoing(ISSUE),
    ));
    let mut first = node.session().await;
    established_with_two_contracts(&mut first).await;

    first.heartbeat().await;
    first
        .send(server::Frame::HeartbeatAck(wire::HeartbeatAck {
            registrations: vec![
                wire::RegState {
                    reg_id: REG.to_owned(),
                    live: true,
                    lease_expires_at: None,
                },
                wire::RegState {
                    reg_id: REG_BILLING.to_owned(),
                    live: false,
                    lease_expires_at: None,
                },
            ],
            attempts: Vec::new(),
        }))
        .await;

    let mut second = node.session().await;
    let hello = second.hello().await;
    assert_eq!(
        hello.resume.map(|resume| resume.registrations),
        Some(vec![orders_register(REG), billing_register(REG_BILLING)])
    );
}

#[tokio::test(start_paused = true)]
async fn an_invocation_that_arrives_before_the_node_holds_every_registration_is_a_credit_nobody_granted()
 {
    let node = FakeNode::new();
    let running = running(serving_two_contracts(
        &node,
        echoing(CREATE),
        echoing(ISSUE),
    ));
    let mut session = node.session().await;
    session.hello().await;
    session.send(server::Frame::Welcome(welcome())).await;
    session.register().await;
    session.register().await;
    session.send(registered_as("registration", REG)).await;

    session.send(invocation(CALL, 1, CREATE, b"early")).await;

    assert_eq!(
        running.ended().await,
        Err(ServeError::Violated(SessionViolation::Credits(
            crate::responder::credits::CreditsError::Unrequested
        )))
    );
}

/// A handler that returns its cancellation as soon as it is stopped, whatever stopped it.
fn returning_its_cancellation_when_stopped() -> Handler {
    handler(CREATE, |ctx, _payload| async move {
        ctx.cancelled().await;
        Handled::Cancelled
    })
}

/// A session of a capacity-one responder whose only attempt returned its cancellation after the deadline the
/// SDK noticed, answering every heartbeat up to and including the one after that deadline.
async fn after_the_deadline_stop_of_the_only_attempt(
    session: &mut crate::responder::test_support::NodeSession,
) -> wire::Heartbeat {
    session.established().await;
    session.send(invocation(CALL, 1, CREATE, b"")).await;
    for _ in 0..3 {
        session.heartbeat().await;
        session
            .send(heartbeat_ack(vec![running_state(CALL, 1)]))
            .await;
    }
    session.heartbeat().await
}

#[tokio::test(start_paused = true)]
async fn an_attempt_that_returned_its_cancellation_after_the_deadline_keeps_its_slot_and_its_lease()
{
    let node = FakeNode::new();
    let _running = running(
        serving(
            &node,
            handlers(vec![returning_its_cancellation_when_stopped()]),
        )
        .capacity(1),
    );
    let mut session = node.session().await;

    let after_the_deadline = after_the_deadline_stop_of_the_only_attempt(&mut session).await;

    assert_eq!(
        after_the_deadline.in_flight,
        vec![wire::AttemptHeartbeat {
            r#ref: Some(wire_attempt(&attempt(CALL, 1))),
            progress: None
        }]
    );
    assert_eq!(
        session.written(),
        Vec::new(),
        "no credit is granted for the slot the attempt holds, and no result is sent"
    );
}

#[tokio::test(start_paused = true)]
async fn a_cancel_invocation_after_the_handler_returned_its_cancellation_after_the_deadline_is_acknowledged()
 {
    let node = FakeNode::new();
    let _running = running(
        serving(
            &node,
            handlers(vec![returning_its_cancellation_when_stopped()]),
        )
        .capacity(1),
    );
    let mut session = node.session().await;
    after_the_deadline_stop_of_the_only_attempt(&mut session).await;

    session.send(cancel(CALL, 1, "the customer gave up")).await;
    let result = session.result().await;
    session.send(result_ack(CALL, 1, true, false)).await;

    assert_eq!(result.result, Some(Answer::Cancelled(wire::CancelAck {})),);
    assert_eq!(
        session.grant().await.n,
        1,
        "the slot is free once acknowledged"
    );
}

#[tokio::test(start_paused = true)]
async fn a_heartbeat_answer_that_says_cancel_requested_acknowledges_a_held_cancellation() {
    let node = FakeNode::new();
    let _running = running(
        serving(
            &node,
            handlers(vec![returning_its_cancellation_when_stopped()]),
        )
        .capacity(1),
    );
    let mut session = node.session().await;
    after_the_deadline_stop_of_the_only_attempt(&mut session).await;

    session
        .send(heartbeat_ack(vec![cancel_requested_state(
            CALL,
            1,
            "the customer gave up",
        )]))
        .await;
    let result = session.result().await;

    assert_eq!(result.result, Some(Answer::Cancelled(wire::CancelAck {})),);
}

#[tokio::test(start_paused = true)]
async fn a_heartbeat_answer_that_says_gone_drops_a_held_cancellation_and_frees_its_slot() {
    let node = FakeNode::new();
    let _running = running(
        serving(
            &node,
            handlers(vec![returning_its_cancellation_when_stopped()]),
        )
        .capacity(1),
    );
    let mut session = node.session().await;
    after_the_deadline_stop_of_the_only_attempt(&mut session).await;

    session.send(heartbeat_ack(vec![gone_state(CALL, 1)])).await;

    assert_eq!(
        session.grant().await.n,
        1,
        "the credit of a gone attempt is free"
    );
    settled().await;
    assert_eq!(
        session.written(),
        Vec::new(),
        "nothing is sent for a gone attempt"
    );
}

/// A capacity-one responder whose only attempt is held, and the Session it was held on.
async fn holding_its_only_attempt() -> (
    Arc<FakeNode>,
    crate::responder::test_support::Running,
    crate::responder::test_support::NodeSession,
) {
    let node = FakeNode::new();
    let running = running(
        serving(
            &node,
            handlers(vec![returning_its_cancellation_when_stopped()]),
        )
        .capacity(1),
    );
    let mut session = node.session().await;
    after_the_deadline_stop_of_the_only_attempt(&mut session).await;
    (node, running, session)
}

/// The next Session of a responder whose Session broke while it held its attempt, welcomed with `welcome` and
/// told its registration is still there.
async fn resumed_with(
    node: &FakeNode,
    broken: crate::responder::test_support::NodeSession,
    welcome: wire::Welcome,
) -> (
    crate::responder::test_support::NodeSession,
    Option<wire::Resume>,
) {
    broken.fail(Status::unavailable("the node died")).await;
    let mut next = node.session().await;
    let hello = next.hello().await;
    next.send(server::Frame::Welcome(welcome)).await;
    next.send(registered("registration")).await;
    (next, hello.resume)
}

#[tokio::test(start_paused = true)]
async fn a_held_cancellation_is_listed_as_in_flight_by_the_session_that_replaces_the_one_it_was_held_on()
 {
    let (node, _running, first) = holding_its_only_attempt().await;

    let (mut second, resume) = resumed_with(&node, first, welcome()).await;
    let heartbeat = second.heartbeat().await;

    assert_eq!(
        resume.map(|resume| resume.in_flight),
        Some(vec![wire_attempt(&attempt(CALL, 1))]),
        "the hello of the new Session names the held attempt"
    );
    assert_eq!(
        heartbeat.in_flight,
        vec![wire::AttemptHeartbeat {
            r#ref: Some(wire_attempt(&attempt(CALL, 1))),
            progress: None
        }],
        "and so does its first heartbeat"
    );
}

#[tokio::test(start_paused = true)]
async fn a_held_cancellation_is_acknowledged_on_the_session_that_replaces_the_one_it_was_held_on_once_the_node_asks()
 {
    let (node, _running, first) = holding_its_only_attempt().await;
    let (mut second, _resume) = resumed_with(&node, first, welcome()).await;
    let opening = second.heartbeat().await;
    let periodic = second.heartbeat().await;
    assert_eq!(
        periodic, opening,
        "the next frame after the heartbeat that opens the Session is its periodic heartbeat, so nothing was sent before the node asked"
    );
    assert_eq!(second.written(), Vec::new());

    second.send(cancel(CALL, 1, "the customer gave up")).await;
    let result = second.result().await;
    second.send(result_ack(CALL, 1, true, false)).await;

    assert_eq!(result.result, Some(Answer::Cancelled(wire::CancelAck {})));
    assert_eq!(
        second.grant().await.n,
        1,
        "the slot is free once acknowledged"
    );
}

#[tokio::test(start_paused = true)]
async fn a_held_cancellation_the_welcome_of_the_replacing_session_says_is_gone_is_dropped_and_its_slot_freed()
 {
    let (node, _running, first) = holding_its_only_attempt().await;
    let gone = wire::Welcome {
        gone: vec![wire_attempt(&attempt(CALL, 1))],
        ..welcome()
    };

    let (mut second, _resume) = resumed_with(&node, first, gone).await;

    assert_eq!(
        second.grant().await.n,
        1,
        "the credit of a gone attempt is free"
    );
    assert_eq!(
        second.heartbeat().await,
        wire::Heartbeat::default(),
        "the gone attempt is not listed"
    );
    assert_eq!(
        second.heartbeat().await,
        wire::Heartbeat::default(),
        "the next frame after the first heartbeat is the periodic one, which lists no attempt, so nothing was sent for a gone attempt"
    );
    assert_eq!(second.written(), Vec::new());
}

#[tokio::test(start_paused = true)]
async fn a_second_request_to_stop_a_held_attempt_sends_no_second_acknowledgement() {
    let (_node, _running, mut session) = holding_its_only_attempt().await;

    session.send(cancel(CALL, 1, "the customer gave up")).await;
    session.result().await;
    session
        .send(cancel(CALL, 1, "the customer asked again"))
        .await;
    session.send(result_ack(CALL, 1, true, false)).await;

    assert_eq!(
        session.grant().await.n,
        1,
        "the frame after the acknowledgement is the credit it frees, so no second result was written"
    );
}

#[tokio::test(start_paused = true)]
async fn a_held_attempt_sends_no_progress_its_handler_reported_after_the_first() {
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let reporting = {
        let gate = Arc::clone(&gate);
        handler(CREATE, move |ctx, _payload| {
            let gate = Arc::clone(&gate);
            async move {
                gate.acquire().await.expect("the gate stays open").forget();
                ctx.progress(Some(40), "exporting");
                ctx.cancelled().await;
                ctx.progress(Some(60), "almost");
                Handled::Cancelled
            }
        })
    };
    let _running = running(serving(&node, handlers(vec![reporting])).capacity(1));
    let mut session = node.session().await;
    session.established().await;
    session.send(invocation(CALL, 1, CREATE, b"")).await;
    for _ in 0..2 {
        session.heartbeat().await;
        session
            .send(heartbeat_ack(vec![running_state(CALL, 1)]))
            .await;
    }
    advance(Duration::from_millis(9_500)).await;
    gate.add_permits(1);
    let first = session.heartbeat().await;

    let regular = session.heartbeat().await;
    advance(Duration::from_secs(2)).await;
    settled().await;

    assert_eq!(
        first.in_flight[0].progress,
        Some(wire::Progress {
            percent: Some(40),
            message: "exporting".to_owned(),
            at: None
        }),
        "the first report goes at once, half a second before the deadline stops the handler"
    );
    assert_eq!(
        regular.in_flight,
        vec![wire::AttemptHeartbeat {
            r#ref: Some(wire_attempt(&attempt(CALL, 1))),
            progress: None
        }]
    );
    assert_eq!(
        session.written(),
        Vec::new(),
        "the report the handler made as it returned its cancellation is not sent once the window opens"
    );
}

fn answering(op: &str, answer: &'static [u8]) -> Handler {
    handler(op, move |_ctx, _payload| async move {
        Handled::Response(answer.to_vec())
    })
}

/// A responder that serves `CREATE` in two groups, each registration with a handler that says whose it is.
fn serving_one_op_in_two_groups(node: &Arc<FakeNode>) -> Serve {
    client_of(node, issuing_tokens())
        .serve(handlers(vec![answering(CREATE, b"the first group")]))
        .group("orders-group")
        .capacity(1)
        .and_serve(handlers(vec![answering(CREATE, b"the second group")]))
        .group("other-group")
        .capacity(1)
}

async fn established_with_two_registrations(
    session: &mut crate::responder::test_support::NodeSession,
) {
    session.hello().await;
    session.send(server::Frame::Welcome(welcome())).await;
    session.register().await;
    session.register().await;
    session.send(registered_as("registration", REG)).await;
    session
        .send(registered_as("registration-1", REG_BILLING))
        .await;
    session.grant().await;
    session.grant().await;
}

#[tokio::test(start_paused = true)]
async fn one_op_served_in_two_registrations_runs_the_handler_of_the_registration_the_invocation_names()
 {
    let node = FakeNode::new();
    let running = running(serving_one_op_in_two_groups(&node));
    let mut session = node.session().await;
    established_with_two_registrations(&mut session).await;

    session
        .send(invocation_through(REG_BILLING, CALL, 1, CREATE, b""))
        .await;
    let second = session.result().await;
    session
        .send(invocation_through(REG, OTHER_CALL, 1, CREATE, b""))
        .await;
    let first = session.result().await;

    assert_eq!(payload_of(&second), b"the second group");
    assert_eq!(second.r#ref, Some(wire_attempt(&attempt(CALL, 1))));
    assert_eq!(payload_of(&first), b"the first group");
    assert_eq!(first.r#ref, Some(wire_attempt(&attempt(OTHER_CALL, 1))));
    assert!(running.is_serving());
}

#[tokio::test(start_paused = true)]
async fn an_invocation_charges_the_credit_of_the_registration_it_names_when_two_serve_its_op() {
    let node = FakeNode::new();
    let running = running(serving_one_op_in_two_groups(&node));
    let mut session = node.session().await;
    established_with_two_registrations(&mut session).await;

    session
        .send(invocation_through(REG_BILLING, CALL, 1, CREATE, b""))
        .await;
    let first = session.result().await;
    session
        .send(invocation_through(REG, OTHER_CALL, 1, CREATE, b""))
        .await;
    let second = session.result().await;

    assert_eq!(
        [first.r#ref, second.r#ref],
        [
            Some(wire_attempt(&attempt(CALL, 1))),
            Some(wire_attempt(&attempt(OTHER_CALL, 1)))
        ],
        "each registration of capacity one held its own credit, so neither invocation was unrequested"
    );
    assert!(running.is_serving());
}

#[tokio::test(start_paused = true)]
async fn an_invocation_that_names_a_registration_the_responder_does_not_hold_fails_that_attempt_and_the_session_goes_on()
 {
    let node = FakeNode::new();
    let running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established().await;

    session
        .send(invocation_through(
            "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e99",
            CALL,
            1,
            CREATE,
            b"one",
        ))
        .await;
    let unknown = session.result().await;
    session
        .send(invocation_through(REG, OTHER_CALL, 1, CREATE, b"two"))
        .await;
    let served = session.result().await;

    assert_eq!(unknown.r#ref, Some(wire_attempt(&attempt(CALL, 1))));
    assert_eq!(
        failure_of(&unknown),
        &wire::Failure {
            detail: "the responder holds no registration of the invocation".to_owned(),
            detail_code: String::new(),
        }
    );
    assert_eq!(payload_of(&served), b"two");
    assert!(running.is_serving());
}

#[tokio::test(start_paused = true)]
async fn an_invocation_through_a_registration_of_an_earlier_session_the_node_has_not_re_bound_fails_that_attempt_and_the_session_goes_on()
 {
    let node = FakeNode::new();
    let running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut first = node.session().await;
    first.established().await;
    first.fail(Status::unavailable("the node died")).await;
    let mut second = node.session().await;
    second.hello().await;
    second.send(server::Frame::Welcome(welcome())).await;

    second
        .send(invocation_through(REG, CALL, 1, CREATE, b"stale"))
        .await;
    settled().await;
    second.send(registered("registration")).await;
    let stale = second.result().await;

    assert_eq!(stale.r#ref, Some(wire_attempt(&attempt(CALL, 1))));
    assert_eq!(
        failure_of(&stale),
        &wire::Failure {
            detail: "the responder holds no registration of the invocation".to_owned(),
            detail_code: String::new(),
        }
    );
    assert_eq!(second.grant().await, grant_of(REG, 2));
    assert_eq!(
        second.heartbeat().await,
        heartbeat_of_the_held_attempt(),
        "the attempt that failed is in flight until its result is accepted"
    );
    second
        .send(invocation_through(REG, OTHER_CALL, 1, CREATE, b"served"))
        .await;
    assert_eq!(payload_of(&second.result().await), b"served");
    assert!(running.is_serving());
}

#[tokio::test(start_paused = true)]
async fn invocations_that_name_no_registration_the_responder_holds_charge_none_of_its_credits() {
    let node = FakeNode::new();
    let running = running(serving_two_contracts(
        &node,
        echoing(CREATE),
        echoing(ISSUE),
    ));
    let mut session = node.session().await;
    established_with_two_contracts(&mut session).await;

    for call in [CALL, OTHER_CALL, "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e55"] {
        session
            .send(invocation_through(
                "not a registration",
                call,
                1,
                CREATE,
                b"",
            ))
            .await;
        session
            .send(invocation_through(
                "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e99",
                call,
                2,
                CREATE,
                b"",
            ))
            .await;
        session.result().await;
        session.result().await;
    }
    session
        .send(invocation_through(
            REG,
            "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e66",
            1,
            CREATE,
            b"one",
        ))
        .await;
    session
        .send(invocation_through(
            REG,
            "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e67",
            1,
            CREATE,
            b"two",
        ))
        .await;
    session.result().await;
    session.result().await;
    session
        .send(result_ack(
            "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e66",
            1,
            true,
            false,
        ))
        .await;
    let first = session.grant().await;
    session
        .send(result_ack(
            "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e67",
            1,
            true,
            false,
        ))
        .await;
    let second = session.grant().await;

    assert_eq!(
        (first, second),
        (grant_of(REG, 1), grant_of(REG, 1)),
        "the two attempts of orders are the only credits of it that were used"
    );
    settled().await;
    assert_eq!(
        session.written(),
        Vec::new(),
        "and billing, whose credit nothing used, is granted nothing more"
    );
    assert!(running.is_serving());
}

#[tokio::test(start_paused = true)]
async fn an_invocation_that_names_no_readable_registration_fails_that_attempt_as_unreadable() {
    let node = FakeNode::new();
    let running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established().await;

    session
        .send(invocation_through(
            "not a registration",
            CALL,
            1,
            CREATE,
            b"one",
        ))
        .await;
    let unreadable = session.result().await;

    assert_eq!(unreadable.r#ref, Some(wire_attempt(&attempt(CALL, 1))));
    assert_eq!(
        failure_of(&unreadable),
        &wire::Failure {
            detail: "the responder cannot read the invocation".to_owned(),
            detail_code: String::new(),
        }
    );
    assert!(running.is_serving());
}

#[tokio::test(start_paused = true)]
async fn an_invocation_through_a_registration_that_does_not_serve_its_op_fails_that_attempt_without_a_handler()
 {
    let node = FakeNode::new();
    let running = running(serving_two_contracts(
        &node,
        echoing(CREATE),
        echoing(ISSUE),
    ));
    let mut session = node.session().await;
    established_with_two_contracts(&mut session).await;

    session
        .send(invocation_through(REG_BILLING, CALL, 1, CREATE, b""))
        .await;
    let result = session.result().await;

    assert_eq!(result.r#ref, Some(wire_attempt(&attempt(CALL, 1))));
    assert_eq!(
        failure_of(&result),
        &wire::Failure {
            detail: "the responder serves no handler for the op".to_owned(),
            detail_code: String::new(),
        }
    );
    assert!(running.is_serving());
}

#[tokio::test(start_paused = true)]
async fn an_invocation_that_cannot_be_read_but_names_its_registration_is_charged_to_it_and_failed()
{
    let node = FakeNode::new();
    let running = running(serving_two_contracts(
        &node,
        echoing(CREATE),
        echoing(ISSUE),
    ));
    let mut session = node.session().await;
    established_with_two_contracts(&mut session).await;

    session
        .send(server::Frame::Invocation(wire::Invocation {
            reg_id: REG_BILLING.to_owned(),
            deadline: None,
            ..invocation_frame(CALL, 1, ISSUE, b"")
        }))
        .await;
    let result = session.result().await;

    assert_eq!(result.r#ref, Some(wire_attempt(&attempt(CALL, 1))));
    assert_eq!(
        failure_of(&result).detail,
        "the responder cannot read the invocation"
    );
    assert!(running.is_serving());
}

#[tokio::test(start_paused = true)]
async fn a_cancel_invocation_reaches_the_handler_of_the_second_registration_at_once() {
    let node = FakeNode::new();
    let _running = running(serving_two_contracts(
        &node,
        echoing(CREATE),
        handler(ISSUE, |ctx, _payload| async move {
            Handled::Response(ctx.cancelled().await.to_string().into_bytes())
        }),
    ));
    let mut session = node.session().await;
    established_with_two_contracts(&mut session).await;
    session
        .send(invocation_through(REG_BILLING, CALL, 1, ISSUE, b""))
        .await;
    settled().await;
    let before = Instant::now();

    session.send(cancel(CALL, 1, "the customer gave up")).await;
    let result = session.result().await;

    assert_eq!(
        payload_of(&result),
        b"the call was cancelled: the customer gave up"
    );
    assert_eq!(before.elapsed(), Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn an_invocation_unreadable_for_another_reason_that_names_an_unheld_registration_fails_as_unheld()
 {
    let node = FakeNode::new();
    let running = running(serving_two_contracts(
        &node,
        echoing(CREATE),
        echoing(ISSUE),
    ));
    let mut session = node.session().await;
    established_with_two_contracts(&mut session).await;

    session
        .send(server::Frame::Invocation(wire::Invocation {
            reg_id: "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e99".to_owned(),
            deadline: None,
            ..invocation_frame(CALL, 1, ISSUE, b"")
        }))
        .await;
    let result = session.result().await;

    assert_eq!(result.r#ref, Some(wire_attempt(&attempt(CALL, 1))));
    assert_eq!(
        failure_of(&result).detail,
        "the responder holds no registration of the invocation"
    );
    assert!(running.is_serving());
}

#[tokio::test(start_paused = true)]
async fn an_invocation_that_names_no_readable_registration_of_a_responder_of_several_fails_without_ending_it()
 {
    let node = FakeNode::new();
    let running = running(serving_two_contracts(
        &node,
        echoing(CREATE),
        echoing(ISSUE),
    ));
    let mut session = node.session().await;
    established_with_two_contracts(&mut session).await;

    session
        .send(invocation_through(
            "not a registration",
            CALL,
            1,
            CREATE,
            b"",
        ))
        .await;
    let result = session.result().await;
    session
        .send(invocation_through(REG, OTHER_CALL, 1, CREATE, b"served"))
        .await;
    let served = session.result().await;

    assert_eq!(result.r#ref, Some(wire_attempt(&attempt(CALL, 1))));
    assert_eq!(
        failure_of(&result).detail,
        "the responder cannot read the invocation"
    );
    assert_eq!(payload_of(&served), b"served");
    assert!(running.is_serving());
}

/// How long after it is sent an invocation that tells it has `left` reaches its handler as stopped, on a
/// node that lists `time_left` or not, where the wall clock reads the deadline instant at `deadline`.
async fn stopped_after(
    welcome: wire::Welcome,
    deadline: SystemTime,
    left: Option<Duration>,
) -> Duration {
    let node = FakeNode::new();
    let _running = running(serving(
        &node,
        handlers(vec![answering_why_it_was_stopped()]),
    ));
    let mut session = node.session().await;
    session.established_with(welcome).await;
    let invoked = Instant::now();
    session
        .send(invocation_with_time_left(deadline, left))
        .await;

    let result = session.result_acking_heartbeats().await;

    assert_eq!(payload_of(&result), b"the attempt's deadline passed");
    invoked.elapsed()
}

#[tokio::test(start_paused = true)]
async fn a_handler_is_stopped_when_the_time_its_node_gave_has_passed() {
    assert_eq!(
        stopped_after(welcome(), at(DEADLINE), Some(Duration::from_secs(5))).await,
        Duration::from_secs(5)
    );
}

#[tokio::test(start_paused = true)]
async fn a_responder_whose_wall_clock_is_an_hour_ahead_serves_the_attempt_to_the_end_of_its_time() {
    assert_eq!(
        stopped_after(welcome(), at(NOW - 3_600), Some(Duration::from_secs(20))).await,
        Duration::from_secs(20)
    );
}

#[tokio::test(start_paused = true)]
async fn a_responder_whose_wall_clock_is_an_hour_behind_stops_the_handler_at_the_end_of_its_time() {
    assert_eq!(
        stopped_after(welcome(), at(NOW + 3_600), Some(Duration::from_secs(5))).await,
        Duration::from_secs(5)
    );
}

#[tokio::test(start_paused = true)]
async fn an_attempt_with_no_time_left_is_stopped_before_its_handler_first_runs() {
    let node = FakeNode::new();
    let _running = running(serving(
        &node,
        handlers(vec![handler(CREATE, |ctx, _payload| async move {
            Handled::Response(vec![u8::from(ctx.is_cancelled())])
        })]),
    ));
    let mut session = node.session().await;
    session.established().await;

    session
        .send(invocation_with_time_left(
            at(DEADLINE),
            Some(Duration::ZERO),
        ))
        .await;
    let result = session.result_acking_heartbeats().await;

    assert_eq!(payload_of(&result), [1]);
}

#[tokio::test(start_paused = true)]
async fn an_invocation_with_no_time_left_runs_until_the_node_asks_it_to_stop() {
    let node = FakeNode::new();
    let _running = running(serving(
        &node,
        handlers(vec![answering_why_it_was_stopped()]),
    ));
    let mut session = node.session().await;
    session.established().await;
    session
        .send(invocation_with_time_left(at(NOW - 3_600), None))
        .await;

    advance(Duration::from_secs(60)).await;
    session.send(cancel(CALL, 1, "the customer gave up")).await;
    let result = session.result_acking_heartbeats().await;

    assert_eq!(
        payload_of(&result),
        b"the call was cancelled: the customer gave up"
    );
}

fn serving_clashing_labels(node: &Arc<FakeNode>) -> Serve {
    client_of(node, issuing_tokens())
        .serve(handlers(vec![echoing(CREATE)]))
        .group("orders-group")
        .capacity(2)
        .label("color", "red")
        .and_serve(billing_handlers(vec![echoing(ISSUE)]))
        .group("billing-group")
        .capacity(1)
        .label("color", "blue")
}

#[tokio::test(start_paused = true)]
async fn a_node_is_given_each_registration_with_its_own_labels_and_a_hello_that_says_none() {
    let node = FakeNode::new();
    let _running = running(serving_clashing_labels(&node));
    let mut session = node.session().await;

    session.hello().await;
    session.send(server::Frame::Welcome(welcome())).await;
    let first = session.register().await;
    let second = session.register().await;

    assert_eq!(
        first,
        wire::Register {
            labels: [("color".to_owned(), "red".to_owned())].into(),
            ..orders_register("")
        }
    );
    assert_eq!(
        second,
        wire::Register {
            labels: [("color".to_owned(), "blue".to_owned())].into(),
            ..billing_register("")
        }
    );
}

#[tokio::test(start_paused = true)]
async fn a_registration_of_a_single_registration_responder_carries_its_labels_and_the_hello_none() {
    let node = FakeNode::new();
    let _running = running(
        client_of(&node, issuing_tokens())
            .serve(handlers(vec![echoing(CREATE)]))
            .group("orders-group")
            .capacity(2)
            .label("zone", "eu-west-1a"),
    );
    let mut session = node.session().await;

    session.hello().await;
    session.send(server::Frame::Welcome(welcome())).await;
    let register = session.register().await;

    assert_eq!(
        register,
        wire::Register {
            labels: [("zone".to_owned(), "eu-west-1a".to_owned())].into(),
            ..orders_register("")
        }
    );
}

async fn registers_of_two_registrations(
    node: &Arc<FakeNode>,
    serve: Serve,
) -> (wire::Register, wire::Register) {
    let _running = running(serve);
    let mut session = node.session().await;
    session.hello().await;
    session.send(server::Frame::Welcome(welcome())).await;
    (session.register().await, session.register().await)
}

fn two_registrations(node: &Arc<FakeNode>) -> Serve {
    client_of(node, issuing_tokens())
        .serve(handlers(vec![echoing(CREATE)]))
        .group("orders-group")
        .capacity(2)
        .and_serve(billing_handlers(vec![echoing(ISSUE)]))
        .group("billing-group")
        .capacity(1)
}

fn zone(value: &str) -> HashMap<String, String> {
    [("zone".to_owned(), value.to_owned())].into()
}

#[tokio::test(start_paused = true)]
async fn a_label_of_the_whole_responder_is_in_every_register() {
    let node = FakeNode::new();

    let (first, second) = registers_of_two_registrations(
        &node,
        two_registrations(&node).responder_label("zone", "eu-west-1a"),
    )
    .await;

    assert_eq!(
        (first.labels, second.labels),
        (zone("eu-west-1a"), zone("eu-west-1a"))
    );
}

#[tokio::test(start_paused = true)]
async fn a_label_a_registration_declares_is_in_its_register_alone() {
    let node = FakeNode::new();
    let serve = client_of(&node, issuing_tokens())
        .serve(handlers(vec![echoing(CREATE)]))
        .group("orders-group")
        .capacity(2)
        .label("zone", "eu-west-1a")
        .and_serve(billing_handlers(vec![echoing(ISSUE)]))
        .group("billing-group")
        .capacity(1);

    let (first, second) = registers_of_two_registrations(&node, serve).await;

    assert_eq!(
        (first.labels, second.labels),
        (zone("eu-west-1a"), HashMap::new())
    );
}

#[tokio::test(start_paused = true)]
async fn a_registrations_own_value_of_a_label_wins_over_the_one_of_the_whole_responder() {
    let node = FakeNode::new();
    let serve = client_of(&node, issuing_tokens())
        .serve(handlers(vec![echoing(CREATE)]))
        .group("orders-group")
        .capacity(2)
        .label("zone", "eu-west-1b")
        .and_serve(billing_handlers(vec![echoing(ISSUE)]))
        .group("billing-group")
        .capacity(1)
        .responder_label("zone", "eu-west-1a")
        .responder_label("pod", "p-7");

    let (first, second) = registers_of_two_registrations(&node, serve).await;

    assert_eq!(
        (first.labels, second.labels),
        (
            [
                ("zone".to_owned(), "eu-west-1b".to_owned()),
                ("pod".to_owned(), "p-7".to_owned())
            ]
            .into(),
            [
                ("zone".to_owned(), "eu-west-1a".to_owned()),
                ("pod".to_owned(), "p-7".to_owned())
            ]
            .into()
        )
    );
}

mod on_a_time_source {
    use super::*;
    use crate::bounds::Bounds;
    use crate::manual_time::{ManualTime, poll_now};
    use crate::responder::session::Shutdown;
    use crate::responder::test_support::serving_on;
    use crate::time::{Moment, waits};

    fn secs(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    /// A `Welcome` whose lease is `lease`, with the heartbeat the other tests have.
    fn welcome_with_lease(lease: Duration) -> wire::Welcome {
        wire::Welcome {
            lease_ttl: Some(lease.try_into().expect("a duration")),
            ..welcome()
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_heartbeat_is_written_when_the_source_reaches_the_interval_the_node_named_and_the_next_one_interval_later()
     {
        let manual = ManualTime::new();
        let node = FakeNode::new();
        let _running = running(serving_on(
            &node,
            handlers(vec![echoing(CREATE)]),
            manual.time(),
        ));
        let mut session = node.session().await;
        session.established().await;
        within_real_time(
            "the heartbeat asleep",
            manual.until_asleep(waits::SESSION_HEARTBEAT, 1),
        )
        .await;
        assert_eq!(
            manual.due(waits::SESSION_HEARTBEAT),
            vec![Moment::START + HEARTBEAT_INTERVAL]
        );

        manual.advance(HEARTBEAT_INTERVAL.saturating_sub(Duration::from_nanos(1)));
        settled().await;
        assert_eq!(session.written(), Vec::new(), "not before the interval");
        manual.advance(Duration::from_nanos(1));
        let heartbeat = within_real_time("the heartbeat", session.heartbeat()).await;

        assert_eq!(heartbeat, wire::Heartbeat::default());
        within_real_time(
            "the next heartbeat asleep",
            manual.until_asleep(waits::SESSION_HEARTBEAT, 1),
        )
        .await;
        assert_eq!(
            manual.due(waits::SESSION_HEARTBEAT),
            vec![Moment::START + HEARTBEAT_INTERVAL * 2]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_node_silent_for_the_whole_lease_ends_the_session_at_the_heartbeat_that_reads_it_and_the_responder_reconnects()
     {
        let (logs, _logging) = captured();
        let manual = ManualTime::new();
        let node = FakeNode::new();
        let _running = running(serving_on(
            &node,
            handlers(vec![echoing(CREATE)]),
            manual.time(),
        ));
        let mut first = node.session().await;
        first
            .established_with(welcome_with_lease(HEARTBEAT_INTERVAL))
            .await;
        within_real_time(
            "the heartbeat asleep",
            manual.until_asleep(waits::SESSION_HEARTBEAT, 1),
        )
        .await;

        manual.advance(HEARTBEAT_INTERVAL);
        within_real_time(
            "the reconnect wait asleep",
            manual.until_asleep(waits::RECONNECT_BACKOFF, 1),
        )
        .await;

        assert!(
            logs.text()
                .contains("the node sent no frame for 10s, so it is gone")
        );
        assert!(first.closed_by_the_sdk().await);
        manual.advance(Duration::from_millis(100));
        let mut second = within_real_time("a new session", node.session()).await;
        assert_eq!(second.hello().await.protocol, "ostrel.gateway.v1");
    }

    #[tokio::test(start_paused = true)]
    async fn a_node_silent_for_a_nanosecond_less_than_the_lease_keeps_its_session() {
        let manual = ManualTime::new();
        let node = FakeNode::new();
        let running = running(serving_on(
            &node,
            handlers(vec![echoing(CREATE)]),
            manual.time(),
        ));
        let mut session = node.session().await;
        session
            .established_with(welcome_with_lease(
                HEARTBEAT_INTERVAL + Duration::from_nanos(1),
            ))
            .await;
        within_real_time(
            "the heartbeat asleep",
            manual.until_asleep(waits::SESSION_HEARTBEAT, 1),
        )
        .await;

        manual.advance(HEARTBEAT_INTERVAL);
        let heartbeat = within_real_time("the heartbeat", session.heartbeat()).await;

        assert_eq!(heartbeat, wire::Heartbeat::default());
        assert!(running.is_serving());
        assert_eq!(manual.asleep(waits::RECONNECT_BACKOFF), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn the_deadline_reaches_the_handler_when_the_source_reaches_the_time_the_attempt_had_left()
     {
        let manual = ManualTime::new();
        let node = FakeNode::new();
        let _running = running(serving_on(
            &node,
            handlers(vec![answering_why_it_was_stopped()]),
            manual.time(),
        ));
        let mut session = node.session().await;
        session
            .established_with(welcome_with_lease(secs(3_600)))
            .await;
        session.send(invocation(CALL, 1, CREATE, b"")).await;
        within_real_time(
            "the deadline of the handler asleep",
            manual.until_asleep(waits::HANDLER_DEADLINE, 1),
        )
        .await;
        assert_eq!(
            manual.due(waits::HANDLER_DEADLINE),
            vec![Moment::START + secs(30)]
        );

        manual.advance(secs(30).saturating_sub(Duration::from_nanos(1)));
        settled().await;
        assert!(
            session
                .written()
                .iter()
                .all(|frame| !matches!(frame, client::Frame::Result(_))),
            "no result before the deadline"
        );
        manual.advance(Duration::from_nanos(1));
        let result = within_real_time("the result", session.result_acking_heartbeats()).await;

        assert_eq!(payload_of(&result), b"the attempt's deadline passed");
    }

    #[tokio::test(start_paused = true)]
    async fn a_second_progress_report_is_sent_when_the_source_reaches_the_gap_after_the_first() {
        let manual = ManualTime::new();
        let node = FakeNode::new();
        let progressing = handler(CREATE, |ctx, _payload| async move {
            ctx.progress(Some(10), "one");
            tokio::task::yield_now().await;
            ctx.progress(Some(20), "two");
            std::future::pending().await
        });
        let _running = running(serving_on(
            &node,
            handlers(vec![progressing]),
            manual.time(),
        ));
        let mut session = node.session().await;
        session
            .established_with(welcome_with_lease(secs(3_600)))
            .await;

        session.send(invocation(CALL, 1, CREATE, b"")).await;
        let first = within_real_time("the first progress", session.heartbeat()).await;
        assert_eq!(
            first.in_flight[0]
                .progress
                .as_ref()
                .map(|progress| progress.message.as_str()),
            Some("one")
        );
        within_real_time(
            "the progress gap asleep",
            manual.until_asleep(waits::SESSION_PROGRESS, 1),
        )
        .await;
        assert_eq!(
            manual.due(waits::SESSION_PROGRESS),
            vec![Moment::START + secs(1)]
        );

        manual.advance(secs(1).saturating_sub(Duration::from_nanos(1)));
        settled().await;
        assert_eq!(session.written(), Vec::new(), "not before the gap");
        manual.advance(Duration::from_nanos(1));
        let second = within_real_time("the second progress", session.heartbeat()).await;

        assert_eq!(
            second.in_flight[0]
                .progress
                .as_ref()
                .map(|progress| progress.message.as_str()),
            Some("two")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_handlers_still_running_are_reported_failed_when_the_source_reaches_the_drain_timeout()
     {
        let manual = ManualTime::new();
        let node = FakeNode::new();
        let gate = Arc::new(Semaphore::new(0));
        let running = running(
            serving_on(&node, handlers(vec![gated(&gate)]), manual.time()).drain_timeout(secs(60)),
        );
        let mut session = node.session().await;
        session
            .established_with(welcome_with_lease(secs(3_600)))
            .await;
        session.send(invocation(CALL, 1, CREATE, b"one")).await;
        settled().await;

        running.shut_down();
        session.drain().await;
        within_real_time(
            "the drain timeout asleep",
            manual.until_asleep(waits::SESSION_DRAIN, 1),
        )
        .await;
        assert_eq!(
            manual.due(waits::SESSION_DRAIN),
            vec![Moment::START + secs(60)]
        );
        manual.advance(secs(60).saturating_sub(Duration::from_nanos(1)));
        settled().await;
        assert!(
            session
                .written()
                .iter()
                .all(|frame| !matches!(frame, client::Frame::Result(_))),
            "no result before the drain timeout"
        );
        manual.advance(Duration::from_nanos(1));
        let result = within_real_time("the result", session.result_acking_heartbeats()).await;

        assert_eq!(failure_of(&result).detail_code, "DRAIN_TIMEOUT");
        drop(running);
    }

    #[tokio::test(start_paused = true)]
    async fn a_drained_responder_returns_when_the_source_reaches_the_settle_grace_after_its_last_frames()
     {
        let manual = ManualTime::new();
        let node = FakeNode::new();
        let running = running(serving_on(
            &node,
            handlers(vec![echoing(CREATE)]),
            manual.time(),
        ));
        let mut session = node.session().await;
        session
            .established_with(welcome_with_lease(secs(3_600)))
            .await;
        running.shut_down();
        session.drain().await;
        session.deregister().await;
        within_real_time(
            "the settle grace asleep",
            manual.until_asleep(waits::SESSION_SETTLE, 1),
        )
        .await;
        assert_eq!(
            manual.due(waits::SESSION_SETTLE),
            vec![Moment::START + secs(2)]
        );

        manual.advance(secs(2).saturating_sub(Duration::from_nanos(1)));
        settled().await;
        assert!(running.is_serving());
        manual.advance(Duration::from_nanos(1));

        assert_eq!(
            within_real_time("the responder ended", running.ended()).await,
            Ok(())
        );
        drop(session);
    }

    #[tokio::test(start_paused = true)]
    async fn a_responder_that_shut_down_between_sessions_stops_waiting_at_the_drain_deadline() {
        let manual = ManualTime::new();
        let node = FakeNode::new();
        let gate = Arc::new(Semaphore::new(0));
        let running = running(
            serving_on(&node, handlers(vec![gated(&gate)]), manual.time()).drain_timeout(secs(60)),
        );
        let mut session = node.session().await;
        session
            .established_with(welcome_with_lease(secs(3_600)))
            .await;
        session.send(invocation(CALL, 1, CREATE, b"one")).await;
        settled().await;
        node.hangs();
        session.fail(Status::unavailable("the node died")).await;
        within_real_time(
            "the reconnect wait asleep",
            manual.until_asleep(waits::RECONNECT_BACKOFF, 1),
        )
        .await;
        manual.advance(Duration::from_millis(100));
        within_real_time(
            "the reconnect deadline not yet asleep, the session being opened",
            manual.until_asleep(waits::RECONNECT_BACKOFF, 0),
        )
        .await;
        settled().await;

        running.shut_down();
        within_real_time(
            "the reconnect deadline asleep",
            manual.until_asleep(waits::RECONNECT_DEADLINE, 1),
        )
        .await;
        let due = Moment::START + Duration::from_millis(100) + secs(60);
        assert_eq!(manual.due(waits::RECONNECT_DEADLINE), vec![due]);

        manual.advance(secs(60).saturating_sub(Duration::from_nanos(1)));
        settled().await;
        assert!(running.is_serving(), "one nanosecond short of the deadline");
        manual.advance(Duration::from_nanos(1));

        assert_eq!(
            within_real_time("the responder ended", running.ended()).await,
            Ok(())
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_reconnect_backoff_is_cut_to_the_deadline_of_a_responder_that_shut_down_and_it_returns_there()
     {
        let manual = ManualTime::new();
        let node = FakeNode::new();
        let gate = Arc::new(Semaphore::new(0));
        let running = running(
            serving_on(&node, handlers(vec![gated(&gate)]), manual.time())
                .drain_timeout(Duration::from_millis(50)),
        );
        let mut session = node.session().await;
        session
            .established_with(welcome_with_lease(secs(3_600)))
            .await;
        session.send(invocation(CALL, 1, CREATE, b"one")).await;
        settled().await;
        node.refuses(Status::unavailable("restarting"));
        session.fail(Status::unavailable("the node died")).await;
        within_real_time(
            "the reconnect wait asleep",
            manual.until_asleep(waits::RECONNECT_BACKOFF, 1),
        )
        .await;
        assert_eq!(
            manual.due(waits::RECONNECT_BACKOFF),
            vec![Moment::START + Duration::from_millis(100)]
        );

        running.shut_down();
        let cut = Moment::START + Duration::from_millis(50);
        within_real_time(
            "the second backoff cut to the deadline",
            manual.until_due(waits::RECONNECT_BACKOFF, &[cut]),
        )
        .await;
        manual.advance(Duration::from_millis(50).saturating_sub(Duration::from_nanos(1)));
        settled().await;
        assert!(running.is_serving(), "one nanosecond short of the deadline");
        manual.advance(Duration::from_nanos(1));

        assert_eq!(
            within_real_time("the responder ended", running.ended()).await,
            Ok(())
        );
        assert_eq!(node.tokens().len(), 2, "no third attempt to open a session");
    }

    #[tokio::test(start_paused = true)]
    async fn a_session_is_opened_again_exactly_when_the_source_reaches_the_first_backoff_window_and_not_a_nanosecond_before()
     {
        let manual = ManualTime::new();
        let node = FakeNode::new();
        node.refuses(Status::unavailable("restarting"));
        let _running = running(serving_on(
            &node,
            handlers(vec![echoing(CREATE)]),
            manual.time(),
        ));
        within_real_time(
            "the reconnect wait asleep",
            manual.until_asleep(waits::RECONNECT_BACKOFF, 1),
        )
        .await;
        assert_eq!(node.tokens().len(), 1);

        manual.advance(Duration::from_millis(100).saturating_sub(Duration::from_nanos(1)));
        settled().await;
        assert_eq!(
            node.tokens().len(),
            1,
            "no second open one nanosecond early"
        );
        manual.advance(Duration::from_nanos(1));
        let mut session = within_real_time("a session", node.session()).await;

        assert_eq!(session.hello().await.protocol, "ostrel.gateway.v1");
        assert_eq!(node.tokens().len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_result_the_node_asks_for_again_is_sent_again_after_a_backoff_that_doubles_and_not_at_the_next_heartbeat()
     {
        let manual = ManualTime::new();
        let node = FakeNode::new();
        let _running = running(serving_on(
            &node,
            handlers(vec![echoing(CREATE)]),
            manual.time(),
        ));
        let mut session = node.session().await;
        session
            .established_with(welcome_with_lease(secs(3_600)))
            .await;
        session.send(invocation(CALL, 1, CREATE, b"one")).await;
        let first = within_real_time("the result", session.result()).await;

        session.send(result_ack(CALL, 1, false, true)).await;
        within_real_time(
            "the first backoff asleep",
            manual.until_asleep(waits::SESSION_RESULT_RETRY, 1),
        )
        .await;
        assert_eq!(
            manual.due(waits::SESSION_RESULT_RETRY),
            vec![Moment::START + Duration::from_millis(100)]
        );
        manual.advance(Duration::from_millis(100).saturating_sub(Duration::from_nanos(1)));
        settled().await;
        assert_eq!(session.written(), Vec::new(), "not before the backoff");
        manual.advance(Duration::from_nanos(1));
        let again = within_real_time("the result again", session.result()).await;

        session.send(result_ack(CALL, 1, false, true)).await;
        within_real_time(
            "the second backoff asleep",
            manual.until_asleep(waits::SESSION_RESULT_RETRY, 1),
        )
        .await;
        assert_eq!(
            manual.due(waits::SESSION_RESULT_RETRY),
            vec![Moment::START + Duration::from_millis(300)],
            "the second backoff is twice the first, counted from the second ask"
        );
        manual.advance(Duration::from_millis(200));
        let third = within_real_time("the result a third time", session.result()).await;
        session.send(result_ack(CALL, 1, true, false)).await;

        assert_eq!(again, first);
        assert_eq!(third, first);
        assert_eq!(session.grant().await.n, 1);
    }

    /// The Welcome a node owes the session it opened. A node that accepts the stream and then says nothing
    /// held the responder for ever: it neither served nor failed, and no heartbeat bounded it, because the
    /// heartbeat interval is what the Welcome carries.
    #[tokio::test(start_paused = true)]
    async fn a_node_that_opens_a_session_and_sends_no_welcome_ends_it_at_the_bound_and_the_responder_reconnects()
     {
        let (logs, _logging) = captured();
        let manual = ManualTime::new();
        let node = FakeNode::new();
        let _running = running(serving_on(
            &node,
            handlers(vec![echoing(CREATE)]),
            manual.time(),
        ));
        let mut first = node.session().await;
        first.hello().await;
        within_real_time(
            "the wait for the welcome asleep",
            manual.until_asleep(waits::SESSION_WELCOME, 1),
        )
        .await;

        manual.advance(Bounds::DEFAULT_SESSION_OPEN_CAP);

        within_real_time(
            "the reconnect wait asleep",
            manual.until_asleep(waits::RECONNECT_BACKOFF, 1),
        )
        .await;
        assert!(
            logs.text()
                .contains("the node opened the session and sent no Welcome within 10s"),
            "{}",
            logs.text()
        );
        assert!(first.closed_by_the_sdk().await);
        manual.advance(Duration::from_millis(100));
        let mut second = within_real_time("a new session", node.session()).await;
        assert_eq!(second.hello().await.protocol, "ostrel.gateway.v1");
    }

    /// A nanosecond under the bound is still the node's to answer.
    #[tokio::test(start_paused = true)]
    async fn a_node_that_welcomes_a_nanosecond_before_the_bound_keeps_its_session() {
        let manual = ManualTime::new();
        let node = FakeNode::new();
        let running = running(serving_on(
            &node,
            handlers(vec![echoing(CREATE)]),
            manual.time(),
        ));
        let mut session = node.session().await;
        session.hello().await;
        within_real_time(
            "the wait for the welcome asleep",
            manual.until_asleep(waits::SESSION_WELCOME, 1),
        )
        .await;

        manual.advance(Bounds::DEFAULT_SESSION_OPEN_CAP.saturating_sub(Duration::from_nanos(1)));
        session.send(server::Frame::Welcome(welcome())).await;

        let register = within_real_time("the register", session.register()).await;
        assert_eq!(register.ops.len(), 1);
        assert!(running.is_serving());
    }

    /// A responder parked on that wait is also a responder nothing can stop: the wait was the only thing
    /// `carry` awaited, and the stop signal is read around the opening of a session, not inside one.
    #[tokio::test(start_paused = true)]
    async fn a_responder_waiting_for_a_welcome_that_is_asked_to_stop_stops_without_waiting_out_the_bound()
     {
        let manual = ManualTime::new();
        let node = FakeNode::new();
        let running = running(serving_on(
            &node,
            handlers(vec![echoing(CREATE)]),
            manual.time(),
        ));
        let mut session = node.session().await;
        session.hello().await;
        within_real_time(
            "the wait for the welcome asleep",
            manual.until_asleep(waits::SESSION_WELCOME, 1),
        )
        .await;

        running.shut_down();

        assert_eq!(
            within_real_time("the responder stops", running.ended()).await,
            Ok(())
        );
        assert_eq!(
            manual.asleep(waits::SESSION_WELCOME),
            0,
            "the wait was dropped by the stop; the clock never moved, so the bound never came"
        );
    }

    /// Every arm that reads the stop — the serve loop's open, the exchange's select, and the wait for the
    /// Welcome — is correct only because this completes once. A stop that stayed ready, as a cancellation
    /// token, a watch channel or a flag would be, is ready every time round a loop whose other arms wait on
    /// a node, so the loop would take that arm again and again instead of waiting.
    #[tokio::test]
    async fn a_stop_is_delivered_once_and_every_later_read_of_it_waits_for_ever() {
        let manual = ManualTime::new();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        stop.send(()).expect("the shutdown is asked for");
        let mut shutdown = Shutdown::new(
            async move {
                let _asked = stopped.await;
            },
            Duration::from_secs(30),
            manual.time(),
        );

        within_real_time("the stop", shutdown.requested()).await;
        assert_eq!(shutdown.requested_at(), Some(Moment::START));

        let mut again = std::pin::pin!(shutdown.requested());
        assert!(poll_now(&mut again).is_pending());
        manual.advance(Duration::MAX);
        assert!(
            poll_now(&mut again).is_pending(),
            "a stop read a second time waits for ever, however far the clock moves"
        );
    }
}

// ---- streams

/// The most frames a test of a stream reads for a result before it gives up and fails.
const FRAMES_BEFORE_A_RESULT: usize = 200;

/// Everything the sdk writes, answering heartbeats on the way, until the result of an attempt.
async fn until_a_result(
    session: &mut crate::responder::test_support::NodeSession,
) -> (Vec<client::Frame>, wire::Result) {
    let mut before = Vec::new();
    for _ in 0..FRAMES_BEFORE_A_RESULT {
        match session.frame_acking_heartbeats().await {
            client::Frame::Result(result) => return (before, result),
            other @ (client::Frame::Hello(_)
            | client::Frame::Register(_)
            | client::Frame::Deregister(_)
            | client::Frame::Grant(_)
            | client::Frame::Heartbeat(_)
            | client::Frame::Item(_)
            | client::Frame::StreamCredits(_)
            | client::Frame::HalfClose(_)
            | client::Frame::Reauth(_)
            | client::Frame::Drain(_)) => before.push(other),
        }
    }
    panic!("no result came in {FRAMES_BEFORE_A_RESULT} frames: {before:?}");
}

fn written_item(call: &str, seq: u64, payload: &[u8]) -> client::Frame {
    client::Frame::Item(wire::SessionItem {
        r#ref: Some(wire_attempt(&attempt(call, 1))),
        seq,
        payload: payload.to_vec(),
    })
}

/// What the caller was granted in all by the frames, in items and bytes.
fn grants_of(frames: &[client::Frame]) -> (u32, u64) {
    frames
        .iter()
        .filter_map(|frame| match frame {
            client::Frame::StreamCredits(credits) => Some((credits.items, credits.bytes)),
            client::Frame::Hello(_)
            | client::Frame::Register(_)
            | client::Frame::Deregister(_)
            | client::Frame::Grant(_)
            | client::Frame::Heartbeat(_)
            | client::Frame::Result(_)
            | client::Frame::Item(_)
            | client::Frame::HalfClose(_)
            | client::Frame::Reauth(_)
            | client::Frame::Drain(_) => None,
        })
        .fold((0, 0), |(items, bytes), (more, more_bytes)| {
            (items + more, bytes + more_bytes)
        })
}

fn items_of(frames: &[client::Frame]) -> Vec<client::Frame> {
    frames
        .iter()
        .filter(|frame| matches!(frame, client::Frame::Item(_)))
        .cloned()
        .collect()
}

fn channel_call(call: &str, first: Option<&[u8]>) -> server::Frame {
    stream_invocation(call, 1, CHAT, wire::ExchangePattern::Channel, first, 4, 100)
}

#[tokio::test(start_paused = true)]
async fn a_channel_is_served_item_by_item_and_its_result_follows_the_last_item() {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![shouting(CHAT)])));
    let mut session = node.session().await;
    session.established().await;

    session.send(channel_call(CALL, Some(b"first"))).await;
    session.send(caller_item(CALL, 1, 2, b"second")).await;
    session.send(caller_half_close(CALL, 1, 3)).await;
    let (before, result) = until_a_result(&mut session).await;

    assert_eq!(
        items_of(&before),
        vec![
            written_item(CALL, 1, b"FIRST"),
            written_item(CALL, 2, b"SECOND")
        ]
    );
    assert_eq!(
        grants_of(&before),
        (2, 11),
        "one item and its bytes per item taken"
    );
    assert_eq!(result.result, Some(Answer::Payload(Vec::new())));
}

#[tokio::test(start_paused = true)]
async fn a_request_stream_writes_an_item_only_while_the_caller_has_granted_credit() {
    let node = FakeNode::new();
    let streaming = request_streaming(WATCH, |_ctx, request, out| async move {
        out.send(request).await.expect("one credit");
        out.send(b"second".to_vec()).await.expect("credit comes");
        Handled::Response(Vec::new())
    });
    let _running = running(serving(&node, handlers(vec![streaming])));
    let mut session = node.session().await;
    session.established().await;

    session
        .send(stream_invocation(
            CALL,
            1,
            WATCH,
            wire::ExchangePattern::RequestStream,
            Some(b"first"),
            1,
            10,
        ))
        .await;
    let first = session.frame().await.expect("a frame");
    let after = session.frame().await.expect("a frame");
    session.send(heartbeat_ack(vec![])).await;
    session.send(caller_credits(CALL, 1, 1, 6)).await;
    let (before, result) = until_a_result(&mut session).await;

    assert_eq!(first, written_item(CALL, 1, b"first"));
    assert!(
        matches!(after, client::Frame::Heartbeat(_)),
        "the second item was not written before the credit came, the next frame is a heartbeat: {after:?}"
    );
    assert_eq!(before, vec![written_item(CALL, 2, b"second")]);
    assert_eq!(result.result, Some(Answer::Payload(Vec::new())));
}

#[tokio::test(start_paused = true)]
async fn a_stream_request_reads_the_items_until_the_half_close_and_answers_once() {
    let node = FakeNode::new();
    let uploading = stream_requesting(SYNC, |_ctx, mut items| async move {
        let mut total = 0;
        while let Some(read) = items.next().await {
            match read {
                Ok(item) => total += item.len(),
                Err(error) => return Handled::Response(error.to_string().into_bytes()),
            }
        }
        Handled::Response(total.to_string().into_bytes())
    });
    let _running = running(serving(&node, handlers(vec![uploading])));
    let mut session = node.session().await;
    session.established().await;

    session
        .send(stream_invocation(
            CALL,
            1,
            SYNC,
            wire::ExchangePattern::StreamRequest,
            None,
            0,
            0,
        ))
        .await;
    session.send(caller_item(CALL, 1, 1, b"abc")).await;
    session.send(caller_item(CALL, 1, 2, b"de")).await;
    session.send(caller_half_close(CALL, 1, 3)).await;
    let (before, result) = until_a_result(&mut session).await;

    assert_eq!(items_of(&before), Vec::<client::Frame>::new());
    assert_eq!(grants_of(&before), (2, 5));
    assert_eq!(result.result, Some(Answer::Payload(b"5".to_vec())));
}

#[tokio::test(start_paused = true)]
async fn the_end_of_a_stream_stops_the_handler_with_the_outcome_the_node_gave() {
    let node = FakeNode::new();
    let waiting = channelling(CHAT, |ctx, _items, _out| async move {
        Handled::Response(ctx.cancelled().await.to_string().into_bytes())
    });
    let _running = running(serving(&node, handlers(vec![waiting])));
    let mut session = node.session().await;
    session.established().await;
    session.send(channel_call(CALL, None)).await;
    settled().await;

    session
        .send(stream_end(
            CALL,
            1,
            wire::OutcomeCode::DeadlineExceeded,
            "IDLE_TIMEOUT",
        ))
        .await;
    let (_before, result) = until_a_result(&mut session).await;

    assert_eq!(
        payload_of(&result),
        b"the node ended the stream: DEADLINE_EXCEEDED (IDLE_TIMEOUT)"
    );
}

#[tokio::test(start_paused = true)]
async fn a_session_that_was_lost_stops_the_streams_it_carried_and_never_speaks_of_them_again() {
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let told = Arc::new(std::sync::Mutex::new(None));
    let record = Arc::clone(&told);
    let channel = channelling(CHAT, move |ctx, mut items, out| {
        let record = Arc::clone(&record);
        async move {
            let why = ctx.cancelled().await;
            let read = items.next().await;
            let sent = out.send(b"too late".to_vec()).await;
            *record.lock().expect("the test's own record") = Some((why, read, sent));
            Handled::Response(Vec::new())
        }
    });
    let _running = running(serving(&node, handlers(vec![gated(&gate), channel])));
    let mut first = node.session().await;
    first.established().await;
    first.send(invocation(CALL, 1, CREATE, b"one")).await;
    first.send(channel_call(OTHER_CALL, Some(b"queued"))).await;
    settled().await;

    first.fail(Status::unavailable("the node died")).await;
    let mut second = node.session().await;
    let hello = second.hello().await;
    second.send(server::Frame::Welcome(welcome())).await;
    second.send(registered("registration")).await;
    gate.add_permits(1);
    let (before, result) = until_a_result(&mut second).await;

    let in_flight: Vec<_> = hello
        .resume
        .expect("the responder asks to resume")
        .in_flight;
    assert_eq!(
        in_flight,
        vec![wire_attempt(&attempt(CALL, 1))],
        "no stream is resumed"
    );
    let (why, read, sent) = told
        .lock()
        .expect("the test's own record")
        .take()
        .expect("the handler of the stream ended");
    assert_eq!(why, Cancelled::SessionLost);
    assert!(matches!(
        read,
        Some(Err(crate::responder::stream::IncomingError::Stopped(
            Cancelled::SessionLost
        )))
    ));
    assert_eq!(
        sent,
        Err(crate::responder::stream::SendError::Stopped(
            Cancelled::SessionLost
        ))
    );
    assert_eq!(payload_of(&result), b"one");
    assert_eq!(result.r#ref, Some(wire_attempt(&attempt(CALL, 1))));
    assert!(
        before.iter().all(|frame| matches!(
            frame,
            client::Frame::Register(_) | client::Frame::Grant(_) | client::Frame::Heartbeat(_)
        )),
        "nothing of the stream reached the new session: {before:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn an_invocation_of_another_pattern_than_its_handler_serves_fails_that_attempt_and_leaves_the_session_open()
 {
    let node = FakeNode::new();
    let running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established().await;

    session
        .send(stream_invocation(
            CALL,
            1,
            CREATE,
            wire::ExchangePattern::Channel,
            None,
            1,
            1,
        ))
        .await;
    let (_before, result) = until_a_result(&mut session).await;

    assert_eq!(
        failure_of(&result),
        &wire::Failure {
            detail: "the handler of the op serves another exchange pattern than the invocation"
                .to_owned(),
            detail_code: String::new()
        }
    );
    assert!(running.is_serving());
}

#[tokio::test(start_paused = true)]
async fn an_invocation_of_a_request_stream_with_no_request_fails_that_attempt() {
    let node = FakeNode::new();
    let streaming = request_streaming(WATCH, |_ctx, _request, _out| async move {
        Handled::Response(Vec::new())
    });
    let running = running(serving(&node, handlers(vec![streaming])));
    let mut session = node.session().await;
    session.established().await;

    session
        .send(stream_invocation(
            CALL,
            1,
            WATCH,
            wire::ExchangePattern::RequestStream,
            None,
            1,
            1,
        ))
        .await;
    let (_before, result) = until_a_result(&mut session).await;

    assert_eq!(
        failure_of(&result).detail,
        "the responder cannot read the invocation"
    );
    assert!(running.is_serving());
}

#[tokio::test(start_paused = true)]
async fn a_sender_faster_than_the_connection_never_stalls_the_session_and_nothing_waits_for_a_heartbeat()
 {
    let node = FakeNode::with_room(16);
    let streaming = request_streaming(WATCH, |_ctx, _request, out| async move {
        for number in 0..40_u8 {
            out.send(vec![number])
                .await
                .expect("credit for all of them");
        }
        Handled::Response(Vec::new())
    });
    let running = running(serving(&node, handlers(vec![streaming])));
    let mut session = node.session().await;
    session.established().await;

    session
        .send(stream_invocation(
            CALL,
            1,
            WATCH,
            wire::ExchangePattern::RequestStream,
            Some(b"r"),
            40,
            1000,
        ))
        .await;
    let mut written = Vec::new();
    for _ in 0..41 {
        written.push(session.frame().await.expect("a frame"));
    }

    let mut expected: Vec<client::Frame> = (0..40_u8)
        .map(|number| written_item(CALL, u64::from(number) + 1, &[number]))
        .collect();
    expected.push(client::Frame::Result(wire::Result {
        r#ref: Some(wire_attempt(&attempt(CALL, 1))),
        result: Some(Answer::Payload(Vec::new())),
    }));
    assert_eq!(
        written, expected,
        "every item and then the result, with no heartbeat between: a stream waits for the connection, not for the next beat"
    );
    assert!(
        running.is_serving(),
        "the session was never ended as stalled"
    );
}

fn link_of(room: usize) -> (Link, tokio::sync::mpsc::Receiver<wire::SessionClientFrame>) {
    let (outgoing, received) = tokio::sync::mpsc::channel(room);
    (Link { outgoing }, received)
}

fn a_frame() -> wire::SessionClientFrame {
    frames::heartbeat(&[])
}

#[tokio::test(start_paused = true)]
async fn a_stream_may_use_all_but_an_eighth_of_the_connection_so_results_and_beats_keep_their_room()
{
    let (link, mut received) = link_of(16);
    assert_eq!(link.room_for_streams(), 14);
    for _ in 0..10 {
        link.send(a_frame()).expect("room");
    }
    assert_eq!(link.room_for_streams(), 4);
    for _ in 0..4 {
        link.send(a_frame()).expect("room");
    }
    assert_eq!(link.room_for_streams(), 0);
    received.recv().await.expect("a frame");
    assert_eq!(
        link.room_for_streams(),
        1,
        "three are free and two are reserved"
    );
    received.recv().await.expect("a frame");
    received.recv().await.expect("a frame");
    assert_eq!(link.room_for_streams(), 3);
    let (small, _received) = link_of(4);
    assert_eq!(
        small.room_for_streams(),
        4,
        "a connection of four reserves nothing"
    );
}

#[tokio::test(start_paused = true)]
async fn more_room_for_streams_is_there_once_the_connection_took_enough_and_not_before() {
    let (link, mut received) = link_of(16);
    for _ in 0..14 {
        link.send(a_frame()).expect("room");
    }
    let mut more = std::pin::pin!(link.more_room());
    let waiting =
        std::future::poll_fn(|context| std::task::Poll::Ready(more.as_mut().poll(context))).await;
    assert_eq!(
        waiting,
        std::task::Poll::Pending,
        "two are free, three are wanted"
    );

    received.recv().await.expect("a frame");

    within_real_time("room", more).await;
}
