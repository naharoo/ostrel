use std::sync::Arc;
use std::time::Duration;

use ostrel_gateway_proto::ostrel::gateway::v1 as wire;
use ostrel_gateway_proto::ostrel::gateway::v1::result::Result as Answer;
use ostrel_gateway_proto::ostrel::gateway::v1::session_server_frame as server;
use tokio::sync::Semaphore;
use tokio::time::Instant;
use tonic::Status;

use super::*;
use crate::bounds::Bounds;
use crate::gateway::RpcFailed;
use crate::responder::credits::CapacityError;
use crate::responder::ctx::Cancelled;
use crate::responder::handlers::{Handled, Handler};
use crate::responder::labels::InstanceLabelsError;
use crate::responder::registration::RegistrationError;
use crate::responder::test_support::{
    CALL, CONTENT_HASH, CREATE, DESCRIPTOR_SET, FakeNode, ISSUE, REG, REG_BILLING, SESSION, TRACK,
    attempt, billing_handlers, captured, client_of, echoing, go_away, gone_state, handler,
    handlers, heartbeat_ack, invocation, issued, issuing_tokens, registered, registered_as,
    result_ack, running, serving, settled, tokens_that_answer, tokens_that_answer_after, welcome,
    wire_attempt,
};
use crate::rpc_code::RpcCode;
use crate::test_support::within_real_time;
use crate::token::{EndpointAnswer, TokenError};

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

fn register_of(reg_id: &str) -> wire::Register {
    wire::Register {
        reg_ref: "registration".to_owned(),
        reg_id: reg_id.to_owned(),
        group: "billing".to_owned(),
        ops: vec![CREATE.to_owned()],
        capacity: 2,
        descriptor_set: DESCRIPTOR_SET.to_vec(),
        descriptor_hash: CONTENT_HASH.to_owned(),
        labels: std::collections::HashMap::new(),
    }
}

#[tokio::test(start_paused = true)]
async fn a_responder_without_a_group_is_refused_before_it_reaches_the_node() {
    let node = FakeNode::new();
    let serve = client_of(&node, issuing_tokens())
        .serve(handlers(vec![echoing(CREATE)]))
        .capacity(2);

    let ended = serve.run().await;

    assert_eq!(
        ended,
        Err(ServeError::Registration(
            RegistrationError::InRegistration {
                position: 1,
                group: None,
                source: Box::new(RegistrationError::GroupMissing),
            }
        ))
    );
    assert_eq!(node.tokens(), Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn the_labels_of_a_responder_are_checked_against_the_bounds_before_it_reaches_the_node() {
    let node = FakeNode::new();
    let mut serve = serving(&node, handlers(vec![echoing(CREATE)]));
    for number in 0..17 {
        serve = serve.label(&format!("label-{number}"), "value");
    }

    let ended = serve.run().await;

    assert_eq!(
        ended,
        Err(ServeError::Registration(
            RegistrationError::InRegistration {
                position: 1,
                group: Some("billing".to_owned()),
                source: Box::new(RegistrationError::Labels(InstanceLabelsError::TooMany {
                    count: 17
                })),
            }
        ))
    );
    assert_eq!(node.tokens(), Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn the_ops_a_responder_serves_are_checked_against_its_handlers_before_it_reaches_the_node() {
    let node = FakeNode::new();
    let serve =
        serving(&node, handlers(vec![echoing(CREATE)])).only(&["acme.orders.v1.Orders/Cancel"]);

    let ended = serve.run().await;

    assert_eq!(
        ended,
        Err(ServeError::Registration(
            RegistrationError::InRegistration {
                position: 1,
                group: Some("billing".to_owned()),
                source: Box::new(RegistrationError::OpNotHandled {
                    op: "acme.orders.v1.Orders/Cancel".parse().expect("an op id")
                }),
            }
        ))
    );
}

#[tokio::test(start_paused = true)]
async fn a_responder_whose_session_broke_reconnects_after_the_first_backoff_window_and_resumes() {
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let _running = running(serving(&node, handlers(vec![gated(&gate)])));
    let mut first = node.session().await;
    first.established().await;
    first.send(invocation(CALL, 1, CREATE, b"one")).await;
    settled().await;
    let broke = Instant::now();
    first.fail(Status::unavailable("the node died")).await;

    let mut second = node.session().await;
    let hello = second.hello().await;

    assert_eq!(broke.elapsed(), Duration::from_millis(100));
    assert_eq!(
        hello.resume,
        Some(wire::Resume {
            previous_session_id: SESSION.to_owned(),
            registrations: vec![register_of(REG)],
            in_flight: vec![wire_attempt(&attempt(CALL, 1))],
        })
    );
    second.send(server::Frame::Welcome(welcome())).await;
    second.heartbeat().await;
    second.send(registered("registration")).await;
    assert_eq!(
        second.grant().await,
        wire::GrantInvocations {
            reg_id: REG.to_owned(),
            n: 1
        },
        "what the capacity leaves after the attempt that kept running"
    );
}

#[tokio::test(start_paused = true)]
async fn a_resumed_session_registers_nothing_a_second_time() {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut first = node.session().await;
    first.established().await;
    first.fail(Status::unavailable("the node died")).await;
    let mut second = node.session().await;
    second.hello().await;
    second.send(server::Frame::Welcome(welcome())).await;
    assert_eq!(second.heartbeat().await, wire::Heartbeat::default());
    settled().await;

    assert_eq!(
        second.written(),
        Vec::new(),
        "the node re-binds what the hello named"
    );
}

#[tokio::test(start_paused = true)]
async fn a_responder_does_not_resume_with_a_node_that_does_not_list_resume_and_registers_again() {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut first = node.session().await;
    first
        .established_with(wire::Welcome {
            capabilities: vec!["progress".to_owned()],
            ..welcome()
        })
        .await;
    first.fail(Status::unavailable("the node died")).await;

    let mut second = node.session().await;
    let hello = second.hello().await;
    second.send(server::Frame::Welcome(welcome())).await;
    let register = second.register().await;

    assert_eq!(hello.resume, None);
    assert_eq!(register, register_of(""));
}

#[tokio::test(start_paused = true)]
async fn an_attempt_a_welcome_says_ended_while_the_session_was_down_is_stopped_and_never_answered()
{
    let node = FakeNode::new();
    let observed = Arc::new(std::sync::Mutex::new(None));
    let seen = Arc::clone(&observed);
    let waiting = handler(CREATE, move |ctx, payload| {
        let seen = Arc::clone(&seen);
        async move {
            *seen.lock().expect("the test's own cell") = Some(ctx.cancelled().await);
            Handled::Response(payload)
        }
    });
    let _running = running(serving(&node, handlers(vec![waiting])));
    let mut first = node.session().await;
    first.established().await;
    first.send(invocation(CALL, 1, CREATE, b"one")).await;
    settled().await;
    first.fail(Status::unavailable("the node died")).await;
    let mut second = node.session().await;
    second.hello().await;

    second
        .send(server::Frame::Welcome(wire::Welcome {
            gone: vec![wire_attempt(&attempt(CALL, 1))],
            ..welcome()
        }))
        .await;
    second.send(registered("registration")).await;

    assert_eq!(
        second.grant().await.n,
        2,
        "the attempt that ended holds no credit"
    );
    assert_eq!(
        second.heartbeat().await,
        wire::Heartbeat::default(),
        "the attempt that ended is not listed as in flight"
    );
    assert_eq!(
        observed.lock().expect("the test's own cell").clone(),
        Some(Cancelled::Gone)
    );
    settled().await;
    assert_eq!(second.written(), Vec::new());
}

#[tokio::test(start_paused = true)]
async fn a_result_nobody_accepted_before_the_session_broke_is_sent_again_on_the_new_one() {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut first = node.session().await;
    first.established().await;
    first.send(invocation(CALL, 1, CREATE, b"one")).await;
    let sent = first.result().await;
    first.fail(Status::unavailable("the node died")).await;
    let mut second = node.session().await;
    second.hello().await;
    second.send(server::Frame::Welcome(welcome())).await;
    second.heartbeat().await;

    second.send(registered("registration")).await;
    let again = second.result().await;
    second.send(result_ack(CALL, 1, true, false)).await;

    assert_eq!(again, sent);
    assert_eq!(second.grant().await.n, 1);
}

#[tokio::test(start_paused = true)]
async fn a_go_away_sends_the_responder_to_another_node_after_the_wait_it_names() {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut first = node.session().await;
    first.established().await;
    let told = Instant::now();

    first.send(go_away(Some(Duration::from_secs(5)))).await;
    let mut second = node.session().await;

    assert_eq!(told.elapsed(), Duration::from_secs(5));
    assert_eq!(
        second
            .hello()
            .await
            .resume
            .map(|resume| resume.previous_session_id),
        Some(SESSION.to_owned())
    );
}

#[tokio::test(start_paused = true)]
async fn a_go_away_that_names_no_wait_sends_the_responder_to_another_node_at_once() {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut first = node.session().await;
    first.established().await;
    let told = Instant::now();

    first.send(go_away(None)).await;
    node.session().await;

    assert_eq!(told.elapsed(), Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn a_session_no_node_answers_is_given_up_after_two_seconds_and_opened_again_on_a_new_connection()
 {
    let node = FakeNode::new();
    node.ignores_the_next_open();
    let started = Instant::now();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));

    node.session().await;

    assert_eq!(
        started.elapsed(),
        Duration::from_secs(2) + Duration::from_millis(100),
        "the first attempt's two seconds, then the first backoff window"
    );
    assert_eq!(node.abandonments(), 1);
}

#[tokio::test(start_paused = true)]
async fn each_session_no_node_answers_in_a_row_is_given_up_after_twice_the_bound_of_the_one_before_up_to_ten_seconds()
 {
    let node = FakeNode::new();
    node.ignores_the_next_opens(4);
    let started = Instant::now();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));

    node.session().await;

    assert_eq!(
        started.elapsed(),
        Duration::from_secs(2 + 4 + 8 + 10) + Duration::from_millis(100 + 200 + 400 + 800),
        "bounds of 2, 4, 8 and 10 seconds (the fourth held at the cap), and the four backoff windows between"
    );
    assert_eq!(node.abandonments(), 4);
}

#[tokio::test(start_paused = true)]
async fn the_bounds_of_a_session_no_node_answers_are_the_client_settings_not_the_defaults() {
    let node = FakeNode::new();
    node.ignores_the_next_opens(3);
    let started = Instant::now();
    let bounds = Bounds::default().session_open(Duration::from_secs(1), Duration::from_secs(3));
    let _running = running(
        crate::responder::test_support::client_bounded(&node, bounds)
            .serve(handlers(vec![echoing(CREATE)]))
            .group("billing")
            .capacity(2),
    );

    node.session().await;

    assert_eq!(
        started.elapsed(),
        Duration::from_secs(1 + 2 + 3) + Duration::from_millis(100 + 200 + 400),
        "bounds of 1, 2 and 3 seconds (the third held at the cap of 3), and the three backoff windows between"
    );
}

#[tokio::test(start_paused = true)]
async fn the_bound_of_a_session_no_node_answers_starts_over_once_a_node_answered() {
    let node = FakeNode::new();
    node.ignores_the_next_open();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut first = node.session().await;
    first.established().await;
    node.ignores_the_next_open();
    let told = Instant::now();

    first.send(go_away(None)).await;
    node.session().await;

    assert_eq!(
        told.elapsed(),
        Duration::from_secs(2) + Duration::from_millis(100),
        "two seconds again, not the four that the attempt after one that went unanswered would have"
    );
    assert_eq!(node.abandonments(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_token_endpoint_slower_than_the_session_bound_does_not_make_the_session_unanswered() {
    let node = FakeNode::new();
    let serve = client_of(
        &node,
        tokens_that_answer_after(Duration::from_secs(3), "at-1"),
    )
    .serve(handlers(vec![echoing(CREATE)]))
    .group("billing")
    .capacity(2);
    let started = Instant::now();
    let _running = running(serve);

    node.session().await;

    assert_eq!(
        started.elapsed(),
        Duration::from_secs(3),
        "the token's three seconds, then a session opened at once"
    );
    assert_eq!(node.abandonments(), 0);
    assert_eq!(node.tokens(), ["at-1"]);
}

#[tokio::test(start_paused = true)]
async fn a_session_a_node_refused_does_not_give_the_connection_up() {
    let node = FakeNode::new();
    node.refuses(Status::unavailable("the node is down"));
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));

    node.session().await;

    assert_eq!(node.abandonments(), 0);
}

#[tokio::test(start_paused = true)]
async fn consecutive_failures_to_open_a_session_wait_longer_each_time() {
    let node = FakeNode::new();
    for _ in 0..3 {
        node.refuses(Status::unavailable("the node is down"));
    }
    let started = Instant::now();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));

    node.session().await;

    assert_eq!(
        started.elapsed(),
        Duration::from_millis(100 + 200 + 400),
        "100 ms, then 200 ms, then 400 ms"
    );
}

#[tokio::test(start_paused = true)]
async fn a_session_whose_connection_was_cancelled_while_it_opened_is_opened_again_after_the_first_backoff_window()
 {
    let node = FakeNode::new();
    node.refuses(Status::cancelled("operation was canceled"));
    let started = Instant::now();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));

    within_real_time(
        "a responder whose connection was cancelled opens a session again",
        node.session(),
    )
    .await;

    assert_eq!(started.elapsed(), Duration::from_millis(100));
}

#[tokio::test(start_paused = true)]
async fn a_session_whose_connection_was_cancelled_while_it_was_open_is_reconnected_after_the_first_backoff_window()
 {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut first = node.session().await;
    first.established().await;
    let broke = Instant::now();

    first
        .fail(Status::cancelled("operation was canceled"))
        .await;

    within_real_time(
        "a responder whose session was cancelled reconnects",
        node.session(),
    )
    .await;
    assert_eq!(broke.elapsed(), Duration::from_millis(100));
}

#[tokio::test(start_paused = true)]
async fn the_wait_starts_over_once_a_session_was_registered() {
    let node = FakeNode::new();
    node.refuses(Status::unavailable("the node is down"));
    node.refuses(Status::unavailable("the node is down"));
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut first = node.session().await;
    first.established().await;
    let broke = Instant::now();

    first.fail(Status::unavailable("the node died")).await;
    node.session().await;

    assert_eq!(broke.elapsed(), Duration::from_millis(100));
}

#[tokio::test(start_paused = true)]
async fn a_node_that_refuses_the_session_for_good_ends_the_responder() {
    let node = FakeNode::new();
    node.refuses(Status::permission_denied("no client of this name"));

    let ended = serving(&node, handlers(vec![echoing(CREATE)])).run().await;

    assert_eq!(
        ended,
        Err(ServeError::Refused {
            code: RpcCode::PermissionDenied,
            message: "no client of this name".to_owned()
        })
    );
    assert_eq!(
        ended.expect_err("refused").to_string(),
        "the node refused the session PermissionDenied: no client of this name"
    );
}

#[tokio::test(start_paused = true)]
async fn a_node_that_ends_an_open_session_for_good_ends_the_responder() {
    let node = FakeNode::new();
    let running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut session = node.session().await;
    session.established().await;

    session
        .fail(Status::unimplemented("this release serves no such sdk"))
        .await;

    assert_eq!(
        running.ended().await,
        Err(ServeError::Refused {
            code: RpcCode::Unimplemented,
            message: "this release serves no such sdk".to_owned()
        })
    );
}

#[tokio::test(start_paused = true)]
async fn a_session_opened_with_a_token_the_node_refuses_is_opened_again_with_a_renewed_one() {
    let node = FakeNode::new();
    node.refuses(Status::unauthenticated("the token expired"));

    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    node.session().await;

    assert_eq!(node.tokens(), ["at-1", "at-2"]);
}

#[tokio::test(start_paused = true)]
async fn a_session_the_node_ended_unauthenticated_is_reopened_with_a_renewed_token() {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut first = node.session().await;
    first.established().await;

    first
        .fail(Status::unauthenticated(
            "the session is no longer authenticated",
        ))
        .await;
    node.session().await;

    assert_eq!(node.tokens(), ["at-1", "at-2"]);
}

#[tokio::test(start_paused = true)]
async fn a_session_the_node_ended_unauthenticated_while_the_responder_still_had_a_frame_to_write_is_reopened_with_a_renewed_token()
 {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut first = node.session().await;
    first.hello().await;
    first.send(server::Frame::Welcome(welcome())).await;
    let register = first.register().await;
    first.stop_reading();

    first.send(registered(&register.reg_ref)).await;
    first
        .fail(Status::unauthenticated(
            "the session is no longer authenticated",
        ))
        .await;
    node.session().await;

    assert_eq!(node.tokens(), ["at-1", "at-2"]);
}

#[tokio::test(start_paused = true)]
async fn a_session_the_node_ended_unauthenticated_a_second_time_while_the_responder_still_had_a_frame_to_write_ends_the_responder()
 {
    let node = FakeNode::new();
    let running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut first = node.session().await;
    first.established().await;
    first
        .fail(Status::unauthenticated("the token expired"))
        .await;
    let mut second = node.session().await;
    second.hello().await;
    second.send(server::Frame::Welcome(welcome())).await;
    second.heartbeat().await;
    second.stop_reading();

    second.send(registered("registration")).await;
    second
        .fail(Status::unauthenticated("the renewed token is refused too"))
        .await;

    assert_eq!(
        within_real_time("the responder ends", running.ended()).await,
        Err(ServeError::Refused {
            code: RpcCode::Unauthenticated,
            message: "the renewed token is refused too".to_owned()
        })
    );
    assert_eq!(node.tokens(), ["at-1", "at-2"]);
}

#[tokio::test(start_paused = true)]
async fn a_session_the_node_closed_without_a_status_while_the_responder_still_had_a_frame_to_write_is_reopened_with_the_same_token()
 {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut first = node.session().await;
    first.hello().await;
    first.send(server::Frame::Welcome(welcome())).await;
    let register = first.register().await;
    first.stop_reading();

    first.send(registered(&register.reg_ref)).await;
    drop(first);
    node.session().await;

    assert_eq!(node.tokens(), ["at-1", "at-1"]);
}

#[tokio::test(start_paused = true)]
async fn a_session_the_node_ended_unauthenticated_again_after_the_renewal_ends_the_responder() {
    let node = FakeNode::new();
    let running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut first = node.session().await;
    first.established().await;
    first
        .fail(Status::unauthenticated("the token expired"))
        .await;
    let mut second = node.session().await;
    second.hello().await;
    second.send(server::Frame::Welcome(welcome())).await;
    second.heartbeat().await;
    second.send(registered("registration")).await;
    second.grant().await;

    second
        .fail(Status::unauthenticated("the renewed token is refused too"))
        .await;

    assert_eq!(
        within_real_time("the responder ends", running.ended()).await,
        Err(ServeError::Refused {
            code: RpcCode::Unauthenticated,
            message: "the renewed token is refused too".to_owned()
        })
    );
    assert_eq!(node.tokens(), ["at-1", "at-2"]);
}

#[tokio::test(start_paused = true)]
async fn a_session_that_stayed_open_on_the_renewed_token_is_renewed_again_when_the_node_ends_it_unauthenticated()
 {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut first = node.session().await;
    first.established().await;
    first
        .fail(Status::unauthenticated("the token expired"))
        .await;
    let mut second = node.session().await;
    second.hello().await;
    second.send(server::Frame::Welcome(welcome())).await;
    second.heartbeat().await;
    second.send(registered("registration")).await;
    second.grant().await;
    let opened = Instant::now();
    while opened.elapsed() < Duration::from_secs(61) {
        second.heartbeat().await;
        second.send(heartbeat_ack(vec![])).await;
    }

    second
        .fail(Status::unauthenticated("the token expired again"))
        .await;
    node.session().await;

    assert_eq!(node.tokens(), ["at-1", "at-2", "at-3"]);
}

#[tokio::test(start_paused = true)]
async fn a_token_endpoint_that_cannot_be_reached_is_tried_again_after_a_backoff() {
    let node = FakeNode::new();
    let tokens = tokens_that_answer(vec![
        Err(TokenError::endpoint_unreachable("the endpoint is down")),
        Ok(issued("at-1")),
    ]);
    let started = Instant::now();
    let serve = client_of(&node, tokens)
        .serve(handlers(vec![echoing(CREATE)]))
        .group("billing")
        .capacity(2);
    let _running = running(serve);

    node.session().await;

    assert_eq!(started.elapsed(), Duration::from_millis(100));
    assert_eq!(node.tokens(), ["at-1"]);
}

#[tokio::test(start_paused = true)]
async fn credentials_the_token_endpoint_refuses_end_the_responder() {
    let node = FakeNode::new();
    let tokens = tokens_that_answer(vec![Ok(EndpointAnswer {
        status: 401,
        body: br#"{"error": "invalid_client"}"#.to_vec(),
    })]);

    let ended = client_of(&node, tokens)
        .serve(handlers(vec![echoing(CREATE)]))
        .group("billing")
        .capacity(2)
        .run()
        .await;

    assert_eq!(
        ended,
        Err(ServeError::NoToken(TokenError::Refused {
            detail: "invalid_client".to_owned()
        }))
    );
    assert_eq!(
        ended.expect_err("refused").to_string(),
        "the responder has no access token: the token endpoint refused the client's credentials: invalid_client"
    );
}

#[tokio::test(start_paused = true)]
async fn a_registration_the_node_no_longer_holds_is_resumed_on_a_new_session() {
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut first = node.session().await;
    first.established().await;
    first.heartbeat().await;

    first
        .send(server::Frame::HeartbeatAck(wire::HeartbeatAck {
            registrations: vec![wire::RegState {
                reg_id: REG.to_owned(),
                live: false,
                lease_expires_at: None,
            }],
            attempts: Vec::new(),
        }))
        .await;
    let mut second = node.session().await;

    assert_eq!(
        second
            .hello()
            .await
            .resume
            .map(|resume| resume.registrations),
        Some(vec![register_of(REG)])
    );
}

#[tokio::test(start_paused = true)]
async fn a_node_that_stops_reading_the_session_is_left() {
    let node = FakeNode::with_room(2);
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let first = node.session().await;
    first.send(server::Frame::Welcome(welcome())).await;
    first.send(registered("registration")).await;

    let second = node.session().await;

    drop(second);
}

#[tokio::test(start_paused = true)]
async fn a_responder_that_shuts_down_while_it_has_no_session_and_nothing_in_flight_ends_at_once() {
    let node = FakeNode::new();
    node.refuses(Status::unavailable("the node is down"));
    let running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    settled().await;
    let asked = Instant::now();

    running.shut_down();

    assert_eq!(running.ended().await, Ok(()));
    assert_eq!(asked.elapsed(), Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn a_responder_that_shuts_down_while_it_has_no_session_drains_on_the_one_it_opens_next() {
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let running = running(serving(&node, handlers(vec![gated(&gate)])));
    let mut first = node.session().await;
    first.established().await;
    first.send(invocation(CALL, 1, CREATE, b"one")).await;
    settled().await;
    first.fail(Status::unavailable("the node died")).await;
    settled().await;
    running.shut_down();
    let mut second = node.session().await;
    second.hello().await;
    second.send(server::Frame::Welcome(welcome())).await;
    second.drain().await;

    second.send(registered("registration")).await;

    second.heartbeat().await;
    gate.add_permits(1);
    let result = second.result().await;
    second.send(result_ack(CALL, 1, true, false)).await;
    second.deregister().await;
    assert_eq!(result.result, Some(Answer::Payload(b"one".to_vec())));
    assert_eq!(running.ended().await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn the_attempts_a_heartbeat_ack_says_are_gone_are_forgotten_whichever_session_they_come_on() {
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let _running = running(serving(&node, handlers(vec![gated(&gate)])));
    let mut first = node.session().await;
    first.established().await;
    first.send(invocation(CALL, 1, CREATE, b"one")).await;
    first.heartbeat().await;
    first.send(heartbeat_ack(vec![gone_state(CALL, 1)])).await;
    first.grant().await;
    first.fail(Status::unavailable("the node died")).await;

    let mut second = node.session().await;
    let hello = second.hello().await;

    assert_eq!(
        hello.resume.map(|resume| resume.in_flight),
        Some(Vec::new())
    );
}

#[tokio::test(start_paused = true)]
async fn a_responder_that_shuts_down_with_attempts_it_cannot_deliver_gives_up_when_its_drain_timeout_passes()
 {
    let node = FakeNode::new();
    let gate = Arc::new(Semaphore::new(0));
    let running =
        running(serving(&node, handlers(vec![gated(&gate)])).drain_timeout(Duration::from_secs(5)));
    let mut first = node.session().await;
    first.established().await;
    first.send(invocation(CALL, 1, CREATE, b"one")).await;
    settled().await;
    first.fail(Status::unavailable("the node died")).await;
    for _ in 0..20 {
        node.refuses(Status::unavailable("the node is down"));
    }
    settled().await;
    let asked = Instant::now();

    running.shut_down();
    let ended = within_real_time(
        "a responder that cannot reach its node gives up at its drain timeout",
        running.ended(),
    )
    .await;

    assert_eq!(ended, Ok(()));
    assert_eq!(asked.elapsed(), Duration::from_secs(5));
}

#[test]
fn only_what_a_later_attempt_may_pass_is_worth_opening_a_session_for_again() {
    assert_eq!(
        transient(RpcFailed::Refused {
            code: RpcCode::Unavailable,
            message: "the node is down".to_owned()
        }),
        Ok(())
    );
    assert_eq!(
        transient(RpcFailed::Refused {
            code: RpcCode::PermissionDenied,
            message: "no client of this name".to_owned()
        }),
        Err(ServeError::Refused {
            code: RpcCode::PermissionDenied,
            message: "no client of this name".to_owned()
        })
    );
    assert_eq!(
        transient(RpcFailed::NoToken(TokenError::endpoint_unreachable("down"))),
        Ok(())
    );
    assert_eq!(
        transient(RpcFailed::NoToken(TokenError::Refused {
            detail: "invalid_client".to_owned()
        })),
        Err(ServeError::NoToken(TokenError::Refused {
            detail: "invalid_client".to_owned()
        }))
    );
}

#[test]
fn a_gateway_that_breaks_the_call_protocol_opening_a_session_is_an_internal_refusal() {
    let ended = transient(RpcFailed::Violated(
        crate::outcome::ProtocolViolation::EmptyFrame,
    ));

    assert_eq!(
        ended,
        Err(ServeError::Refused {
            code: RpcCode::Internal,
            message: "a server frame of the call's stream carries no frame".to_owned()
        })
    );
}

#[tokio::test(start_paused = true)]
async fn a_responder_that_reconnects_says_why_in_its_log() {
    let (logs, _logging) = captured();
    let node = FakeNode::new();
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut first = node.session().await;
    first.established().await;

    first.fail(Status::unavailable("the node died")).await;
    node.session().await;

    assert!(
        logs.text().contains(
            "the responder reconnects: the node ended the session Unavailable: the node died"
        ),
        "{}",
        logs.text()
    );
}

#[tokio::test(start_paused = true)]
async fn the_wait_keeps_growing_while_no_session_gets_as_far_as_being_registered() {
    let node = FakeNode::new();
    node.refuses(Status::unavailable("the node is down"));
    let _running = running(serving(&node, handlers(vec![echoing(CREATE)])));
    let mut first = node.session().await;
    first.hello().await;
    let broke = Instant::now();

    first.fail(Status::unavailable("the node died")).await;
    node.session().await;

    assert_eq!(
        broke.elapsed(),
        Duration::from_millis(200),
        "the refused open was the first failure and this session is the second"
    );
}

#[tokio::test(start_paused = true)]
async fn a_second_registration_of_one_contract_in_one_group_is_refused_before_it_reaches_the_node()
{
    let node = FakeNode::new();
    let serve = serving(&node, handlers(vec![echoing(CREATE)]))
        .and_serve(handlers(vec![echoing(TRACK)]))
        .group("billing")
        .capacity(2);

    let ended = serve.run().await;

    assert_eq!(
        ended,
        Err(ServeError::Registration(
            RegistrationError::RegistrationRepeated {
                contract: "acme.orders.v1".parse().expect("a package"),
                group: "billing".parse().expect("a group"),
                first: 1,
                second: 2,
            }
        ))
    );
    assert_eq!(node.tokens(), Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn a_registration_declared_after_the_first_needs_a_group_and_a_capacity_of_its_own() {
    let node = FakeNode::new();
    let serve = serving(&node, handlers(vec![echoing(CREATE)]))
        .and_serve(billing_handlers(vec![echoing(ISSUE)]))
        .capacity(2);

    let ended = serve.run().await;

    assert_eq!(
        ended,
        Err(ServeError::Registration(
            RegistrationError::InRegistration {
                position: 2,
                group: None,
                source: Box::new(RegistrationError::GroupMissing),
            }
        ))
    );
    assert_eq!(node.tokens(), Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn a_registration_declared_after_the_first_with_a_capacity_of_zero_is_refused_naming_it() {
    let node = FakeNode::new();
    let serve = serving(&node, handlers(vec![echoing(CREATE)]))
        .and_serve(billing_handlers(vec![echoing(ISSUE)]))
        .group("billing")
        .capacity(0);

    let ended = serve.run().await;

    assert_eq!(
        ended,
        Err(ServeError::Registration(
            RegistrationError::InRegistration {
                position: 2,
                group: Some("billing".to_owned()),
                source: Box::new(RegistrationError::Capacity(CapacityError::Zero)),
            }
        ))
    );
    assert_eq!(node.tokens(), Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn the_settings_after_a_registration_is_declared_narrow_that_registration_alone() {
    let node = FakeNode::new();
    let serve = serving(&node, handlers(vec![echoing(CREATE), echoing(TRACK)]))
        .only(&[TRACK])
        .and_serve(billing_handlers(vec![echoing(ISSUE)]))
        .group("invoicing")
        .capacity(7);
    let _running = running(serve);
    let mut session = node.session().await;
    session.hello().await;
    session.send(server::Frame::Welcome(welcome())).await;

    let first = session.register().await;
    let second = session.register().await;

    assert_eq!(
        (first.group, first.ops, first.capacity),
        ("billing".to_owned(), vec![TRACK.to_owned()], 2)
    );
    assert_eq!(
        (second.group, second.ops, second.capacity),
        ("invoicing".to_owned(), vec![ISSUE.to_owned()], 7)
    );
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

/// Whether the future has not completed, after one poll of it.
async fn is_waiting<T>(waiting: &mut std::pin::Pin<Box<impl Future<Output = T>>>) -> bool {
    std::future::poll_fn(|context| {
        std::task::Poll::Ready(waiting.as_mut().poll(context).is_pending())
    })
    .await
}

#[tokio::test(start_paused = true)]
async fn the_ready_signal_completes_once_the_node_accepted_every_registration_and_not_before() {
    let node = FakeNode::new();
    let mut serve = two_registrations(&node);
    let mut waiting = Box::pin(serve.ready().wait());
    let _running = running(serve);
    let mut session = node.session().await;
    session.hello().await;
    session.send(server::Frame::Welcome(welcome())).await;
    session.register().await;
    session.register().await;

    session.send(registered_as("registration", REG)).await;
    settled().await;
    let before_the_second = is_waiting(&mut waiting).await;
    session
        .send(registered_as("registration-1", REG_BILLING))
        .await;
    let first_grant = session.grant().await;

    assert!(
        before_the_second,
        "one registration answered is not every registration"
    );
    assert_eq!(first_grant.reg_id, REG);
    assert_eq!(waiting.as_mut().await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn the_ready_signal_waits_while_one_registration_is_still_unanswered() {
    let node = FakeNode::new();
    let mut serve = two_registrations(&node);
    let mut waiting = Box::pin(serve.ready().wait());
    let _running = running(serve);
    let mut session = node.session().await;
    session.hello().await;
    session.send(server::Frame::Welcome(welcome())).await;
    session.register().await;
    session.register().await;

    session.send(registered_as("registration", REG)).await;
    settled().await;
    let before_the_second = is_waiting(&mut waiting).await;
    session
        .send(registered_as("registration-1", REG_BILLING))
        .await;
    session.grant().await;
    session.grant().await;

    assert!(before_the_second);
    assert_eq!(waiting.await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn the_ready_signal_fails_with_the_refusal_that_ends_the_responder() {
    let node = FakeNode::new();
    let mut serve = serving(&node, handlers(vec![echoing(CREATE)]));
    let waiting = serve.ready().wait();
    let running = running(serve);
    let mut session = node.session().await;
    session.hello().await;
    session.send(server::Frame::Welcome(welcome())).await;
    let register = session.register().await;

    session
        .send(server::Frame::RegisterFailed(wire::RegisterFailed {
            reg_ref: register.reg_ref,
            reason: RejectReason::IncompatibleContract.into(),
            violations: vec!["acme.orders.v1.Orders/Create#FIELD_DELETED".to_owned()],
        }))
        .await;

    let refused = Err(ServeError::RegistrationRefused {
        reason: RejectReason::IncompatibleContract,
        violations: vec!["acme.orders.v1.Orders/Create#FIELD_DELETED".to_owned()],
    });
    assert_eq!(waiting.await, refused);
    assert_eq!(running.ended().await, refused);
}

#[tokio::test(start_paused = true)]
async fn the_ready_signal_fails_with_the_build_refusal_of_a_responder_that_never_reached_the_node()
{
    let node = FakeNode::new();
    let mut serve = client_of(&node, issuing_tokens())
        .serve(handlers(vec![echoing(CREATE)]))
        .capacity(2);
    let waiting = serve.ready().wait();

    let ended = serve.run().await;

    let refused = Err(ServeError::Registration(
        RegistrationError::InRegistration {
            position: 1,
            group: None,
            source: Box::new(RegistrationError::GroupMissing),
        },
    ));
    assert_eq!(ended, refused);
    assert_eq!(waiting.await, refused);
}

#[tokio::test(start_paused = true)]
async fn the_ready_signal_fails_when_the_responder_is_stopped_before_it_was_ready() {
    let node = FakeNode::new();
    let mut serve = serving(&node, handlers(vec![echoing(CREATE)]));
    let waiting = serve.ready().wait();
    let running = running(serve);
    let mut session = node.session().await;
    session.hello().await;
    session.send(server::Frame::Welcome(welcome())).await;
    session.register().await;

    running.shut_down();

    assert_eq!(waiting.await, Err(ServeError::StoppedBeforeReady));
    assert_eq!(running.ended().await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn the_ready_signal_of_a_responder_that_was_dropped_unrun_fails_instead_of_waiting_forever() {
    let node = FakeNode::new();
    let mut serve = serving(&node, handlers(vec![echoing(CREATE)]));
    let waiting = serve.ready().wait();

    drop(serve);

    assert_eq!(waiting.await, Err(ServeError::StoppedBeforeReady));
}

#[tokio::test(start_paused = true)]
async fn the_ready_signal_waits_through_a_session_that_broke_and_completes_on_the_one_that_registered()
 {
    let node = FakeNode::new();
    let mut serve = serving(&node, handlers(vec![echoing(CREATE)]));
    let mut waiting = Box::pin(serve.ready().wait());
    let _running = running(serve);
    let mut first = node.session().await;
    first.hello().await;
    first.send(server::Frame::Welcome(welcome())).await;
    first.register().await;
    first.fail(Status::unavailable("the node died")).await;
    let mut second = node.session().await;
    second.hello().await;
    second.send(server::Frame::Welcome(welcome())).await;
    let register = second.register().await;
    settled().await;
    let before_registered = is_waiting(&mut waiting).await;

    second.send(registered(&register.reg_ref)).await;
    second.grant().await;

    assert!(before_registered);
    assert_eq!(waiting.await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn a_responder_that_ends_for_another_reason_before_it_was_ready_fails_the_signal_with_that_reason()
 {
    let node = FakeNode::new();
    node.refuses(Status::permission_denied("no"));
    let mut serve = serving(&node, handlers(vec![echoing(CREATE)]));
    let waiting = serve.ready().wait();

    let ended = serve.run().await;

    let refused = Err(ServeError::Refused {
        code: RpcCode::PermissionDenied,
        message: "no".to_owned(),
    });
    assert_eq!(ended, refused);
    assert_eq!(waiting.await, refused);
}

fn handled_twice() -> HandlersError {
    HandlersError::OpHandledTwice {
        op: CREATE.parse().expect("the test's own op id"),
    }
}

#[tokio::test(start_paused = true)]
async fn handlers_that_could_not_be_made_end_the_responder_with_that_error_before_it_reaches_the_node()
 {
    let node = FakeNode::new();
    let serve = client_of(&node, issuing_tokens())
        .serve(Err::<Handlers, _>(handled_twice()))
        .group("billing")
        .capacity(2);

    let ended = serve.run().await;

    assert_eq!(ended, Err(ServeError::Handlers(handled_twice())));
    assert_eq!(node.tokens(), Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn the_handlers_of_a_second_registration_that_could_not_be_made_end_the_responder_before_it_reaches_the_node()
 {
    let node = FakeNode::new();
    let serve = client_of(&node, issuing_tokens())
        .serve(Ok::<_, HandlersError>(handlers(vec![echoing(CREATE)])))
        .group("billing")
        .capacity(2)
        .and_serve(Err::<Handlers, _>(handled_twice()))
        .group("billing")
        .capacity(2);

    let ended = serve.run().await;

    assert_eq!(ended, Err(ServeError::Handlers(handled_twice())));
    assert_eq!(node.tokens(), Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn handlers_that_could_not_be_made_are_the_error_the_waiter_for_readiness_hears() {
    let node = FakeNode::new();
    let mut serve = client_of(&node, issuing_tokens())
        .serve(Err::<Handlers, _>(handled_twice()))
        .group("billing")
        .capacity(2);
    let ready = serve.ready();

    let ended = serve.run().await;
    let waited = ready.wait().await;

    assert_eq!(ended, Err(ServeError::Handlers(handled_twice())));
    assert_eq!(waited, Err(ServeError::Handlers(handled_twice())));
}

#[tokio::test(start_paused = true)]
async fn handlers_that_were_made_are_served_as_the_handlers_themselves_are() {
    let node = FakeNode::new();
    let serve = client_of(&node, issuing_tokens())
        .serve(Ok::<_, HandlersError>(handlers(vec![echoing(CREATE)])))
        .capacity(2);

    let ended = serve.run().await;

    assert_eq!(
        ended,
        Err(ServeError::Registration(
            RegistrationError::InRegistration {
                position: 1,
                group: None,
                source: Box::new(RegistrationError::GroupMissing),
            }
        ))
    );
}
