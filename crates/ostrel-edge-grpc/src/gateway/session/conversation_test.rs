use std::collections::BTreeMap;
use std::time::Duration;

use ostrel_core::responders::{
    AttemptHeartbeat as ReportedAttempt, AttemptState, BackendError, ClaimContinuation,
    ForwardedToken, Invocation, InvocationStream, LeaseState, NotDelivered, ProgressReport,
    RegisterError, RegisterRefused, RegistrationError, ReportId, ReportedResult, ResultRefused,
    RevisionNumber, Unauthenticated, Undeliverable, UnknownRegistration, place_of,
};
use ostrel_core::stream_reader::{
    Batch, ChannelReader, CreditForwarder, Credits as ToldCredits, Forward, StreamItem,
};
use ostrel_core::stream_writer::{ChannelGrants, ChannelWriter, WriteRefused};
use ostrel_gateway_proto::identifiers::{AttemptRef, CallId, RegId};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AttemptHeartbeat, CancelAck, Deregister, ExchangePattern, GrantInvocations, Heartbeat,
    HeartbeatAck, Progress, ReAuth, ReAuthOk, RegState, RegisterFailed, Registered, RejectReason,
    ResultAck, SessionCredits, SessionHalfClose, SessionItem,
    session_client_frame::Frame as Client, session_server_frame::Frame as Server,
};
use ostrel_values::Ts;
use prost_types::Timestamp;
use tokio::time::Instant;
use tonic::Code;

use super::*;
use crate::gateway::frame_stream::FRAME_BUFFER;
use crate::gateway::handed_waits::HandedWait;
use crate::gateway::session::flight::{
    PARKED_BYTES_PER_SESSION, STEPS_IN_FLIGHT, STREAM_FRAMES_PARKED, STREAM_STEPS_IN_FLIGHT,
};
use crate::gateway::session::frames::wire_attempt;
use crate::gateway::test_support::{
    CallChanges, ChannelWrite, FakeNode, QueuedCalls, Quiet, ReadGate, ReopenGate,
    ResponderSession, attempt_of, capturing_logs, deadline, hello, hello_listing, hello_resuming,
    invocation as claimed, open_session, refused, reg_id, register, registered as registration,
    registered_with_room_for, responder_instance, session_frame, session_frame_of_result,
    session_token, spent_token, within_real_time_on_a_thread_of_its_own,
};
use ostrel_core::call_use_cases::ItemDirection;
use ostrel_core::waits::Waits;

/// Long enough for the claims of a Session to come due several times over.
const FOUR_CLAIM_INTERVALS: Duration = Duration::from_secs(4);

/// Three claim ticks and no fourth, so that no tick falls on the end of the wait.
const THREE_AND_A_HALF_CLAIM_INTERVALS: Duration = Duration::from_millis(3_500);

/// A Session that has read its `Welcome` and holds one registration with room for two invocations.
async fn registered_session(node: &FakeNode) -> ResponderSession {
    node.will_register(Ok(registration()));
    let mut session = open_session(node, hello(), &[]).await;
    session.welcome().await;
    session
        .send(session_frame(Client::Register(register())))
        .await;
    assert_eq!(
        session.next_frame().await.frame,
        Some(Server::Registered(Registered {
            reg_ref: "the-orders".to_owned(),
            reg_id: reg_id().to_string(),
            lease_expires_at: Some(Timestamp {
                seconds: 1_800_000_030,
                nanos: 0,
            }),
        }))
    );
    session
}

fn grant(credits: u32) -> wire::SessionClientFrame {
    session_frame(Client::Grant(GrantInvocations {
        reg_id: reg_id().to_string(),
        n: credits,
    }))
}

#[tokio::test(start_paused = true)]
async fn a_registration_the_node_accepted_is_answered_with_its_registration_id() {
    let node = FakeNode::new();

    let _session = registered_session(&node).await;

    assert_eq!(node.asked().registered.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_registration_the_node_refused_carries_the_reason_and_the_violations() {
    let node = FakeNode::new();
    node.will_register(Err(RegisterError::Refused(RegisterRefused::NoOps)));
    let mut session = open_session(&node, hello(), &[]).await;
    session.welcome().await;

    session
        .send(session_frame(Client::Register(register())))
        .await;

    assert_eq!(
        session.next_frame().await.frame,
        Some(Server::RegisterFailed(RegisterFailed {
            reg_ref: "the-orders".to_owned(),
            reason: RejectReason::InvalidArgument.into(),
            violations: vec!["a registration serves at least one op".to_owned()],
        }))
    );
}

#[tokio::test(start_paused = true)]
async fn one_session_may_register_more_than_once() {
    let node = FakeNode::new();
    node.will_register(Ok(registration()))
        .will_register(Err(RegisterError::Refused(RegisterRefused::NoOps)));
    let mut session = open_session(&node, hello(), &[]).await;
    session.welcome().await;

    session
        .send(session_frame(Client::Register(register())))
        .await;
    session
        .send(session_frame(Client::Register(register())))
        .await;

    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::Registered(_))
    ));
    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::RegisterFailed(_))
    ));
    assert_eq!(node.asked().registered.len(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_registration_the_node_could_not_write_closes_the_session() {
    let node = FakeNode::new();
    node.will_register(Err(RegisterError::Backend(BackendError::Conflict {
        detail: "the registration is held by another session".to_owned(),
    })));
    let mut session = open_session(&node, hello(), &[]).await;
    session.welcome().await;

    session
        .send(session_frame(Client::Register(register())))
        .await;

    assert_eq!(
        refused(&session.closed().await),
        (Code::Internal, "internal error")
    );
}

#[tokio::test(start_paused = true)]
async fn a_registration_a_session_gave_up_is_removed() {
    let node = FakeNode::new();
    let mut session = registered_session(&node).await;

    session
        .send(session_frame(Client::Deregister(Deregister {
            reg_id: reg_id().to_string(),
        })))
        .await;
    session.hang_up();

    assert!(session.ended().await, "a deregister is not answered");
    assert_eq!(node.asked().deregistered, vec![reg_id()]);
}

#[tokio::test(start_paused = true)]
async fn an_invocation_is_claimed_as_soon_as_a_registration_has_credits() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_claim(Ok(vec![claimed(attempt.clone())]));
    let mut session = registered_session(&node).await;

    session.send(grant(1)).await;

    let Some(Server::Invocation(invocation)) = session.next_frame().await.frame else {
        panic!("an invocation frame");
    };
    assert_eq!(invocation.r#ref, Some(wire_attempt(&attempt)));
    assert_eq!(node.asked().claimed, vec![reg_id()]);
}

#[tokio::test(start_paused = true)]
async fn a_registration_with_no_credits_is_sent_no_invocation() {
    let node = FakeNode::new();
    node.will_claim(Ok(vec![claimed(attempt_of(CallId::generate()))]));
    let mut session = registered_session(&node).await;

    session.send(grant(0)).await;
    session.hang_up();

    assert!(
        session.ended().await,
        "a registration with no credits is sent no invocation"
    );
    assert_eq!(node.asked().claimed, vec![reg_id()]);
}

#[tokio::test(start_paused = true)]
async fn a_claim_that_stopped_at_the_bound_is_gone_on_from_at_once_without_a_wake_or_a_tick() {
    let node = FakeNode::new().claiming_every(Duration::from_hours(24));
    let attempt = attempt_of(CallId::generate());
    node.will_claim_stopping_at(Vec::new(), "left-here")
        .will_claim(Ok(vec![claimed(attempt.clone())]));
    let mut session = registered_session(&node).await;
    let before = Instant::now();

    session.send(grant(1)).await;

    let Some(Server::Invocation(invocation)) = session.next_frame().await.frame else {
        panic!("an invocation frame");
    };
    assert_eq!(invocation.r#ref, Some(wire_attempt(&attempt)));
    assert_eq!(
        Instant::now(),
        before,
        "no time passed on the paused clock: neither the claim tick nor a wake made the second claim"
    );
    let asked = node.asked();
    assert_eq!(asked.claimed, vec![reg_id(), reg_id()]);
    assert_eq!(
        asked
            .claims
            .iter()
            .map(|(_, claim)| claim
                .as_ref()
                .and_then(|pending| pending.continuation.clone()))
            .collect::<Vec<_>>(),
        vec![
            None,
            Some(ClaimContinuation::try_from("left-here").expect("not empty"))
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn the_credits_a_responder_grants_are_added_to_the_ones_it_has() {
    let node = FakeNode::new();
    let first = attempt_of(CallId::generate());
    let second = attempt_of(CallId::generate());
    node.will_claim(Ok(Vec::new()))
        .will_claim(Ok(vec![claimed(first.clone()), claimed(second.clone())]));
    let mut session = registered_session(&node).await;

    session.send(grant(1)).await;
    session.send(grant(1)).await;

    let Some(Server::Invocation(one)) = session.next_frame().await.frame else {
        panic!("an invocation frame");
    };
    let Some(Server::Invocation(two)) = session.next_frame().await.frame else {
        panic!("a second invocation frame");
    };
    assert_eq!(
        (one.r#ref, two.r#ref),
        (Some(wire_attempt(&first)), Some(wire_attempt(&second)))
    );
}

#[tokio::test(start_paused = true)]
async fn a_responder_is_sent_no_more_invocations_than_its_credits_allow() {
    let node = FakeNode::new();
    let first = attempt_of(CallId::generate());
    let second = attempt_of(CallId::generate());
    node.will_claim(Ok(vec![claimed(first.clone()), claimed(second)]));
    let mut session = registered_session(&node).await;

    session.send(grant(1)).await;
    session.hang_up();

    let Some(Server::Invocation(only)) = session.next_frame().await.frame else {
        panic!("an invocation frame");
    };
    assert_eq!(only.r#ref, Some(wire_attempt(&first)));
    assert!(session.ended().await, "one credit carries one invocation");
}

#[tokio::test(start_paused = true)]
async fn a_session_claims_again_while_its_registrations_have_credits() {
    let node = FakeNode::new();
    let later = attempt_of(CallId::generate());
    node.will_claim(Ok(Vec::new()))
        .will_claim(Ok(vec![claimed(later.clone())]));
    let mut session = registered_session(&node).await;

    session.send(grant(1)).await;

    let Some(Server::Invocation(invocation)) = session.next_frame().await.frame else {
        panic!("the claim of a later poll carries the invocation");
    };
    assert_eq!(invocation.r#ref, Some(wire_attempt(&later)));
    assert_eq!(node.asked().claimed, vec![reg_id(), reg_id()]);
}

#[tokio::test(start_paused = true)]
async fn a_responder_that_drains_is_sent_no_further_invocations() {
    let node = FakeNode::new();
    node.will_claim(Ok(Vec::new()))
        .will_claim(Ok(vec![claimed(attempt_of(CallId::generate()))]));
    let mut session = registered_session(&node).await;

    session.send(grant(1)).await;
    session
        .send(session_frame(Client::Drain(wire::Drain {})))
        .await;
    session.hang_up();

    assert!(
        session.ended().await,
        "a draining responder takes no invocation the first claim did not answer"
    );
    assert_eq!(node.asked().claimed, vec![reg_id()]);
}

#[tokio::test(start_paused = true)]
async fn a_heartbeat_is_acknowledged_with_the_leases_and_the_attempt_states_it_renewed() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_renew(Ok(vec![(
        reg_id(),
        LeaseState::Ok {
            expires_at: deadline(),
        },
    )]))
    .will_rebind(Ok(vec![(
        attempt.clone(),
        AttemptState::CancelRequested {
            reason: "DEADLINE".to_owned(),
        },
    )]));
    let mut session = registered_session(&node).await;

    session
        .send(session_frame(Client::Heartbeat(Heartbeat {
            in_flight: vec![AttemptHeartbeat {
                r#ref: Some(wire_attempt(&attempt)),
                progress: None,
            }],
        })))
        .await;

    let Some(Server::HeartbeatAck(ack)) = session.next_frame().await.frame else {
        panic!("a heartbeat ack");
    };
    assert_eq!(
        ack,
        HeartbeatAck {
            registrations: vec![RegState {
                reg_id: reg_id().to_string(),
                live: true,
                lease_expires_at: Some(Timestamp {
                    seconds: 1_800_000_030,
                    nanos: 0,
                }),
            }],
            attempts: vec![wire::AttemptState {
                r#ref: Some(wire_attempt(&attempt)),
                state: wire::attempt_state::State::CancelRequested.into(),
                cancel_reason: "DEADLINE".to_owned(),
            }],
        }
    );
    assert_eq!(
        node.asked().rebound,
        vec![vec![ReportedAttempt {
            attempt,
            progress: None
        }]]
    );
}

#[tokio::test(start_paused = true)]
async fn a_heartbeat_hands_the_progress_it_carries_to_the_node_with_its_attempt() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    let mut session = registered_session(&node).await;

    session
        .send(session_frame(Client::Heartbeat(Heartbeat {
            in_flight: vec![AttemptHeartbeat {
                r#ref: Some(wire_attempt(&attempt)),
                progress: Some(Progress {
                    percent: Some(60),
                    message: "most of it".to_owned(),
                    at: None,
                }),
            }],
        })))
        .await;
    let Some(Server::HeartbeatAck(_)) = session.next_frame().await.frame else {
        panic!("a heartbeat ack");
    };

    assert_eq!(
        node.asked().rebound,
        vec![vec![ReportedAttempt {
            attempt,
            progress: Some(
                ProgressReport::new(
                    Some(60),
                    "most of it".to_owned(),
                    ReportId::from_nonzero(std::num::NonZeroU64::MIN)
                )
                .expect("a valid report")
            ),
        }]]
    );
}

#[tokio::test(start_paused = true)]
async fn a_heartbeat_the_node_could_not_carry_out_is_not_acknowledged() {
    let node = FakeNode::new();
    node.will_renew(Err(BackendError::Conflict {
        detail: "the backend is out of step".to_owned(),
    }));
    let mut session = registered_session(&node).await;

    session
        .send(session_frame(Client::Heartbeat(Heartbeat {
            in_flight: Vec::new(),
        })))
        .await;
    session.hang_up();

    assert!(
        session.ended().await,
        "a heartbeat the node could not carry out answers nothing, and the session goes on"
    );
}

#[tokio::test(start_paused = true)]
async fn a_result_the_node_recorded_is_acknowledged_as_accepted() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_complete(Ok(()));
    let mut session = registered_session(&node).await;

    session
        .send(session_frame_of_result(&attempt, b"the response".to_vec()))
        .await;

    assert_eq!(
        session.next_frame().await.frame,
        Some(Server::ResultAck(ResultAck {
            r#ref: Some(wire_attempt(&attempt)),
            accepted: true,
            retry: false,
        }))
    );
    assert_eq!(
        node.asked().completed,
        vec![(attempt, ReportedResult::Response(b"the response".to_vec()))]
    );
}

#[tokio::test(start_paused = true)]
async fn a_result_for_an_attempt_the_session_does_not_own_is_not_accepted() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_complete(Err(ResultRefused::UnknownAttempt));
    let mut session = registered_session(&node).await;

    session
        .send(session_frame_of_result(&attempt, b"the response".to_vec()))
        .await;

    assert_eq!(
        session.next_frame().await.frame,
        Some(Server::ResultAck(ResultAck {
            r#ref: Some(wire_attempt(&attempt)),
            accepted: false,
            retry: false,
        }))
    );
}

#[tokio::test(start_paused = true)]
async fn a_result_the_node_could_not_record_is_asked_for_again() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_complete(Err(ResultRefused::Backend(BackendError::Ambiguous {
        source: "the connection broke".into(),
    })));
    let mut session = registered_session(&node).await;

    session
        .send(session_frame_of_result(&attempt, b"the response".to_vec()))
        .await;

    assert_eq!(
        session.next_frame().await.frame,
        Some(Server::ResultAck(ResultAck {
            r#ref: Some(wire_attempt(&attempt)),
            accepted: false,
            retry: true,
        }))
    );
}

#[tokio::test(start_paused = true)]
async fn a_cancel_a_responder_acknowledged_ends_its_attempt() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_complete(Ok(()));
    let mut session = registered_session(&node).await;

    session
        .send(session_frame(Client::Result(wire::Result {
            r#ref: Some(wire_attempt(&attempt)),
            result: Some(wire::result::Result::Cancelled(CancelAck {})),
        })))
        .await;

    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::ResultAck(_))
    ));
    assert_eq!(
        node.asked().completed,
        vec![(attempt, ReportedResult::Cancelled)]
    );
}

#[tokio::test(start_paused = true)]
async fn a_token_a_responder_renewed_keeps_its_session() {
    let node = FakeNode::new();
    node.will_renew_token(Ok(session_token()));
    let mut session = registered_session(&node).await;

    session
        .send(session_frame(Client::Reauth(ReAuth {
            access_token: "the-new-token".to_owned(),
        })))
        .await;

    assert_eq!(
        session.next_frame().await.frame,
        Some(Server::ReauthOk(ReAuthOk {
            expires_at: Some(Timestamp::from(session_token().expires_at())),
        }))
    );
    assert_eq!(
        node.asked().token_renewals,
        vec!["the-new-token".to_owned()]
    );
}

#[tokio::test(start_paused = true)]
async fn a_token_that_does_not_validate_closes_the_session_and_leaves_its_attempts_alone() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_claim(Ok(vec![claimed(attempt)]))
        .will_renew_token(Err(Unauthenticated::TokenExpired {
            expires_at: session_token().expires_at(),
        }));
    let mut session = registered_session(&node).await;
    session.send(grant(1)).await;
    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::Invocation(_))
    ));

    session
        .send(session_frame(Client::Reauth(ReAuth {
            access_token: "the-stale-token".to_owned(),
        })))
        .await;

    assert_eq!(
        refused(&session.closed().await),
        (
            Code::Unauthenticated,
            "the session is no longer authenticated"
        )
    );
    assert!(
        node.asked().completed.is_empty(),
        "the attempts a closed session claimed keep their leases"
    );
}

#[tokio::test(start_paused = true)]
async fn a_draining_node_tells_a_session_to_go_elsewhere() {
    let node = FakeNode::new();
    let mut session = registered_session(&node).await;

    node.drain();

    assert_eq!(session.next_frame().await, go_away());
    assert!(
        session.ended().await,
        "a session that was told to go elsewhere carries no more frames"
    );
}

#[tokio::test(start_paused = true)]
async fn a_grant_for_a_registration_the_session_no_longer_holds_claims_nothing() {
    let node = FakeNode::new();
    let mut session = registered_session(&node).await;

    session
        .send(session_frame(Client::Grant(GrantInvocations {
            reg_id: "r_0192f8a4-7b3c-7d2e-9f10-999999999999".to_owned(),
            n: 1,
        })))
        .await;
    session.hang_up();

    assert!(
        session.ended().await,
        "a grant for a registration the backend lost is not fatal"
    );
    assert_eq!(node.asked().claimed, Vec::new());
}

#[tokio::test(start_paused = true)]
async fn a_claim_the_node_could_not_make_leaves_the_session_open() {
    let node = FakeNode::new();
    node.will_claim(Err(RegistrationError::UnknownRegistration(
        UnknownRegistration { reg_id: reg_id() },
    )));
    let mut session = registered_session(&node).await;

    session.send(grant(1)).await;
    session.hang_up();

    assert!(
        session.ended().await,
        "a claim the node could not make answers nothing"
    );
    assert_eq!(node.asked().claimed, vec![reg_id()]);
}

#[tokio::test(start_paused = true)]
async fn a_session_whose_access_token_has_run_out_is_closed() {
    let node = FakeNode::new();
    node.will_authenticate(Ok(spent_token()));

    let mut session = open_session(&node, hello(), &[]).await;

    session.welcome().await;
    assert_eq!(
        refused(&session.closed().await),
        (
            Code::Unauthenticated,
            "the session is no longer authenticated"
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_session_whose_stream_breaks_ends() {
    let node = FakeNode::new();
    let mut session = open_session(&node, hello(), &[]).await;
    session.welcome().await;

    session
        .break_stream(Status::unavailable("the connection broke"))
        .await;

    assert!(
        session.ended().await,
        "a session whose stream broke carries no more frames"
    );
}

#[tokio::test(start_paused = true)]
async fn a_registration_the_node_could_not_remove_leaves_the_session_open() {
    let node = FakeNode::new();
    node.will_deregister(Err(RegistrationError::Backend(BackendError::Conflict {
        detail: "the backend is out of step".to_owned(),
    })));
    let mut session = registered_session(&node).await;

    session
        .send(session_frame(Client::Deregister(Deregister {
            reg_id: reg_id().to_string(),
        })))
        .await;
    session.hang_up();

    assert!(
        session.ended().await,
        "a deregister the node could not write answers nothing"
    );
    assert_eq!(node.asked().deregistered, vec![reg_id()]);
}

#[tokio::test(start_paused = true)]
async fn credits_over_the_capacity_a_registration_has_are_not_granted() {
    let node = FakeNode::new();
    let first = attempt_of(CallId::generate());
    let second = attempt_of(CallId::generate());
    let third = attempt_of(CallId::generate());
    node.will_claim(Ok(vec![
        claimed(first.clone()),
        claimed(second.clone()),
        claimed(third),
    ]));
    let mut session = registered_session(&node).await;

    session.send(grant(5)).await;
    session.hang_up();

    let Some(Server::Invocation(one)) = session.next_frame().await.frame else {
        panic!("an invocation frame");
    };
    let Some(Server::Invocation(two)) = session.next_frame().await.frame else {
        panic!("a second invocation frame");
    };
    assert_eq!(
        (one.r#ref, two.r#ref),
        (Some(wire_attempt(&first)), Some(wire_attempt(&second)))
    );
    assert!(
        session.ended().await,
        "a capacity of two carries two invocations, whatever a responder grants"
    );
}

#[tokio::test(start_paused = true)]
async fn a_claim_the_backend_refused_leaves_the_session_open() {
    let node = FakeNode::new();
    node.will_claim(Err(RegistrationError::Backend(BackendError::Conflict {
        detail: "the backend is out of step".to_owned(),
    })));
    let mut session = registered_session(&node).await;

    session.send(grant(1)).await;
    session.hang_up();

    assert!(
        session.ended().await,
        "a claim the backend refused answers nothing"
    );
    assert_eq!(node.asked().claimed, vec![reg_id()]);
}

#[tokio::test(start_paused = true)]
async fn an_invocation_of_a_call_this_node_cannot_read_is_not_delivered() {
    let node = FakeNode::new();
    let unreadable = Invocation {
        metadata: b"not an encoded message".to_vec().into(),
        ..claimed(attempt_of(CallId::generate()))
    };
    node.will_claim(Ok(vec![unreadable]));
    let mut session = registered_session(&node).await;

    session.send(grant(1)).await;
    session.hang_up();

    assert!(
        session.ended().await,
        "an invocation this node cannot read reaches no responder"
    );
    assert_eq!(node.asked().claimed, vec![reg_id()]);
}

#[tokio::test(start_paused = true)]
async fn the_credit_of_an_invocation_this_node_cannot_read_is_given_back_for_the_responder_never_heard_of_it()
 {
    let node = FakeNode::new();
    let unreadable = Invocation {
        metadata: b"not an encoded message".to_vec().into(),
        ..claimed(attempt_of(CallId::generate()))
    };
    node.will_claim(Ok(vec![unreadable]));
    let mut session = registered_session(&node).await;

    session.send(grant(2)).await;
    until_the_session_waits().await;
    renewed(&mut session).await;

    assert_eq!(
        node.asked().advertised,
        vec![vec![(reg_id(), 2)]],
        "the claim spent a credit that no result will ever return"
    );
}

#[tokio::test(start_paused = true)]
async fn the_credit_of_a_streaming_call_whose_streams_the_node_cannot_read_is_given_back() {
    let node = FakeNode::new();
    let unreadable = CallId::generate();
    node.will_claim(Ok(vec![streaming_claim(
        unreadable,
        ExchangePattern::RequestStream,
    )]));
    node.will_not_read_the_streams_of(unreadable);
    let mut session = session_listing(&node, &["streams"]).await;

    session.send(grant(2)).await;
    until_the_session_waits().await;
    renewed(&mut session).await;

    assert_eq!(
        node.asked().advertised,
        vec![vec![(reg_id(), 2)]],
        "the claim spent a credit that no result will ever return"
    );
}

#[tokio::test(start_paused = true)]
async fn a_session_whose_responder_stopped_reading_is_over() {
    let node = FakeNode::new();
    node.will_claim(Ok(vec![claimed(attempt_of(CallId::generate()))]));
    let mut session = registered_session(&node).await;
    session.stop_reading();

    session.send(grant(1)).await;
    node.until_claims(1).await;
    until_the_session_waits().await;
    tokio::time::sleep(FOUR_CLAIM_INTERVALS).await;

    assert_eq!(
        node.asked().claimed,
        vec![reg_id()],
        "once the invocation the claim took could not be written the session is over: no claim tick claims again"
    );
}

#[tokio::test(start_paused = true)]
async fn a_session_claiming_for_a_responder_that_stopped_reading_is_over() {
    let node = FakeNode::new();
    node.will_claim(Ok(Vec::new()))
        .will_claim(Ok(vec![claimed(attempt_of(CallId::generate()))]));
    let mut session = registered_session(&node).await;
    session.send(grant(1)).await;
    session.stop_reading();

    tokio::time::sleep(FOUR_CLAIM_INTERVALS).await;

    assert_eq!(
        node.asked().claimed.len(),
        2,
        "the claim that found the responder gone is the last one"
    );
}

const BILLING_OP: &str = "acme.billing.v1.Invoices/Issue";

fn billing_reg_id() -> RegId {
    "r_0192f8a4-7b3c-7d2e-9f10-aabbccddeeff"
        .parse()
        .expect("a registration id")
}

fn billing_registered() -> ostrel_core::responders::Registered {
    ostrel_core::responders::Registered {
        reg_id: billing_reg_id(),
        group: "billing".parse().expect("a group name"),
        ops: vec![BILLING_OP.parse().expect("an op id")],
        ..registration()
    }
}

fn billing_register() -> wire::Register {
    wire::Register {
        reg_ref: "the-billing".to_owned(),
        group: "billing".to_owned(),
        ops: vec![BILLING_OP.to_owned()],
        ..register()
    }
}

fn billing_invocation(attempt: AttemptRef) -> Invocation {
    Invocation {
        op: BILLING_OP.parse().expect("an op id"),
        ..claimed(attempt)
    }
}

fn grant_of(reg_id: &RegId, credits: u32) -> wire::SessionClientFrame {
    session_frame(Client::Grant(GrantInvocations {
        reg_id: reg_id.to_string(),
        n: credits,
    }))
}

fn invocation_of(frame: wire::SessionServerFrame) -> wire::Invocation {
    let Some(Server::Invocation(invocation)) = frame.frame else {
        panic!("an invocation frame");
    };
    invocation
}

#[tokio::test(start_paused = true)]
async fn two_registrations_of_two_contracts_on_one_session_are_served_each_by_its_own_credits() {
    let node = FakeNode::new();
    let orders = attempt_of(CallId::generate());
    let billing = attempt_of(CallId::generate());
    let surplus = attempt_of(CallId::generate());
    node.will_register(Ok(registration()))
        .will_register(Ok(billing_registered()))
        .will_claim(Ok(vec![claimed(orders.clone())]))
        .will_claim(Ok(vec![
            billing_invocation(billing.clone()),
            billing_invocation(surplus),
        ]))
        .will_complete(Ok(()))
        .will_complete(Ok(()));
    let mut session = open_session(&node, hello(), &[]).await;
    session.welcome().await;

    session
        .send(session_frame(Client::Register(register())))
        .await;
    session
        .send(session_frame(Client::Register(billing_register())))
        .await;
    let registered_ids: Vec<(String, String)> = vec![
        match session.next_frame().await.frame {
            Some(Server::Registered(registered)) => (registered.reg_ref, registered.reg_id),
            other => panic!("a Registered frame, got {other:?}"),
        },
        match session.next_frame().await.frame {
            Some(Server::Registered(registered)) => (registered.reg_ref, registered.reg_id),
            other => panic!("a Registered frame, got {other:?}"),
        },
    ];
    assert_eq!(
        registered_ids,
        vec![
            ("the-orders".to_owned(), reg_id().to_string()),
            ("the-billing".to_owned(), billing_reg_id().to_string()),
        ]
    );

    session.send(grant_of(&reg_id(), 1)).await;
    let first = invocation_of(session.next_frame().await);
    assert_eq!(
        (first.r#ref, first.op),
        (Some(wire_attempt(&orders)), claimed_op())
    );
    assert_eq!(node.asked().claimed, vec![reg_id()]);

    session.send(grant_of(&billing_reg_id(), 1)).await;
    let second = invocation_of(session.next_frame().await);
    assert_eq!(
        (second.r#ref, second.op),
        (Some(wire_attempt(&billing)), BILLING_OP.to_owned())
    );
    assert_eq!(node.asked().claimed, vec![reg_id(), billing_reg_id()]);

    session
        .send(session_frame_of_result(&billing, b"issued".to_vec()))
        .await;
    session
        .send(session_frame_of_result(&orders, b"created".to_vec()))
        .await;
    session.hang_up();
    for acknowledged in [&billing, &orders] {
        assert_eq!(
            session.next_frame().await.frame,
            Some(Server::ResultAck(ResultAck {
                r#ref: Some(wire_attempt(acknowledged)),
                accepted: true,
                retry: false,
            }))
        );
    }
    assert!(
        session.ended().await,
        "one credit of billing carried one invocation of billing, and none of orders"
    );
    assert_eq!(
        node.asked().completed,
        vec![
            (billing, ReportedResult::Response(b"issued".to_vec())),
            (orders, ReportedResult::Response(b"created".to_vec())),
        ]
    );
}

fn claimed_op() -> String {
    "acme.orders.v1.Orders/Create".to_owned()
}

#[tokio::test(start_paused = true)]
async fn a_result_the_node_did_not_record_is_logged_in_the_context_of_its_attempt() {
    let (logs, _logger) = capturing_logs();
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let attempt = attempt_of(call_id);
    node.will_complete(Err(ResultRefused::UnknownAttempt));
    let mut session = registered_session(&node).await;

    session
        .send(session_frame_of_result(&attempt, b"the response".to_vec()))
        .await;
    session.next_frame().await;

    let line = logs
        .line_with("a result a responder reported was not recorded")
        .expect("the refusal is logged");
    for field in [format!("call{{call_id={call_id}"), "attempt=1".to_owned()] {
        assert!(line.contains(&field), "{field} is not in {line}");
    }
    assert!(
        !logs.text().contains("the response"),
        "the response of a call is never logged"
    );
}

#[tokio::test(start_paused = true)]
async fn a_result_the_node_did_not_record_is_logged_in_the_trace_and_span_of_the_invocation_sent_for_its_attempt()
 {
    let (logs, _logger) = capturing_logs();
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_claim(Ok(vec![claimed(attempt.clone())]));
    node.will_complete(Err(ResultRefused::UnknownAttempt));
    let mut session = registered_session(&node).await;
    session.send(grant(1)).await;
    session.next_frame().await;

    session
        .send(session_frame_of_result(&attempt, b"the response".to_vec()))
        .await;
    session.next_frame().await;

    let line = logs
        .line_with("a result a responder reported was not recorded")
        .expect("the refusal is logged");
    for field in [
        "trace_id=0af7651916cd43dd8448eb211c80319c",
        "span_id=0000000000000001",
    ] {
        assert!(line.contains(field), "{field} is not in {line}");
    }
}

const REFUSED_RESULT: &str = "a result a responder reported was not recorded";

/// A Session that was sent the invocation of `attempt`.
async fn a_session_sent(node: &FakeNode, attempt: &AttemptRef) -> ResponderSession {
    node.will_claim(Ok(vec![claimed(attempt.clone())]));
    let mut session = registered_session(node).await;
    session.send(grant(1)).await;
    session.next_frame().await;
    session
}

/// Reports a result of `attempt` that the node refuses, and returns the line the refusal was logged on.
async fn the_refusal_of_a_result(
    session: &mut ResponderSession,
    logs: &crate::gateway::test_support::Logs,
    attempt: &AttemptRef,
) -> String {
    session
        .send(session_frame_of_result(attempt, b"the response".to_vec()))
        .await;
    session.next_frame().await;
    logs.lines_with(REFUSED_RESULT)
        .pop()
        .expect("the refusal is logged")
}

const SENT_TRACE: &str = "trace_id=0af7651916cd43dd8448eb211c80319c";

#[tokio::test(start_paused = true)]
async fn a_session_forgets_the_trace_of_an_attempt_whose_result_was_recorded() {
    let (logs, _logger) = capturing_logs();
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_complete(Ok(()))
        .will_complete(Err(ResultRefused::UnknownAttempt));
    let mut session = a_session_sent(&node, &attempt).await;
    session
        .send(session_frame_of_result(&attempt, b"the response".to_vec()))
        .await;
    session.next_frame().await;

    let line = the_refusal_of_a_result(&mut session, &logs, &attempt).await;

    assert!(!line.contains("trace_id"), "{line}");
}

#[tokio::test(start_paused = true)]
async fn a_session_forgets_the_trace_of_an_attempt_whose_result_was_refused_for_good() {
    let (logs, _logger) = capturing_logs();
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_complete(Err(ResultRefused::AlreadyCompleted))
        .will_complete(Err(ResultRefused::UnknownAttempt));
    let mut session = a_session_sent(&node, &attempt).await;
    let first = the_refusal_of_a_result(&mut session, &logs, &attempt).await;
    assert!(first.contains(SENT_TRACE), "{first}");

    let line = the_refusal_of_a_result(&mut session, &logs, &attempt).await;

    assert!(!line.contains("trace_id"), "{line}");
}

#[tokio::test(start_paused = true)]
async fn a_session_keeps_the_trace_of_an_attempt_whose_result_the_responder_is_asked_to_deliver_again()
 {
    let (logs, _logger) = capturing_logs();
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_complete(Err(ResultRefused::SchemaUnavailable {
        call_id: attempt.call_id,
    }))
    .will_complete(Err(ResultRefused::UnknownAttempt));
    let mut session = a_session_sent(&node, &attempt).await;
    the_refusal_of_a_result(&mut session, &logs, &attempt).await;

    let line = the_refusal_of_a_result(&mut session, &logs, &attempt).await;

    assert!(line.contains(SENT_TRACE), "{line}");
}

#[tokio::test(start_paused = true)]
async fn a_session_forgets_the_trace_of_an_attempt_a_heartbeat_answered_gone() {
    let (logs, _logger) = capturing_logs();
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_renew(Ok(vec![(
        reg_id(),
        LeaseState::Ok {
            expires_at: deadline(),
        },
    )]))
    .will_rebind(Ok(vec![(attempt.clone(), AttemptState::Gone)]))
    .will_complete(Err(ResultRefused::UnknownAttempt));
    let mut session = a_session_sent(&node, &attempt).await;
    session
        .send(session_frame(Client::Heartbeat(Heartbeat {
            in_flight: vec![AttemptHeartbeat {
                r#ref: Some(wire_attempt(&attempt)),
                progress: None,
            }],
        })))
        .await;
    session.next_frame().await;

    let line = the_refusal_of_a_result(&mut session, &logs, &attempt).await;

    assert!(!line.contains("trace_id"), "{line}");
}

#[tokio::test(start_paused = true)]
async fn a_session_keeps_the_trace_of_an_attempt_a_heartbeat_answered_cancel_requested() {
    let (logs, _logger) = capturing_logs();
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_renew(Ok(vec![(
        reg_id(),
        LeaseState::Ok {
            expires_at: deadline(),
        },
    )]))
    .will_rebind(Ok(vec![(
        attempt.clone(),
        AttemptState::CancelRequested {
            reason: "CANCEL".to_owned(),
        },
    )]))
    .will_complete(Err(ResultRefused::UnknownAttempt));
    let mut session = a_session_sent(&node, &attempt).await;
    session
        .send(session_frame(Client::Heartbeat(Heartbeat {
            in_flight: vec![AttemptHeartbeat {
                r#ref: Some(wire_attempt(&attempt)),
                progress: None,
            }],
        })))
        .await;
    session.next_frame().await;

    let line = the_refusal_of_a_result(&mut session, &logs, &attempt).await;

    assert!(
        line.contains(SENT_TRACE),
        "a stopping attempt still reports its result: {line}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_session_forgets_the_trace_of_an_attempt_a_stop_found_gone() {
    let (logs, _logger) = capturing_logs();
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_stop(Ok(Some((attempt.clone(), AttemptState::Gone))))
        .will_complete(Err(ResultRefused::UnknownAttempt));
    let mut session = a_session_sent(&node, &attempt).await;
    node.stop_notices().publish(stop_notice(&attempt, "CANCEL"));
    session.next_frame().await;

    let line = the_refusal_of_a_result(&mut session, &logs, &attempt).await;

    assert!(!line.contains("trace_id"), "{line}");
}

fn stop_notice(attempt: &AttemptRef, reason: &str) -> ostrel_core::stop_notices::StopNotice {
    ostrel_core::stop_notices::StopNotice {
        attempt: attempt.clone(),
        reason: reason.to_owned(),
    }
}

#[tokio::test(start_paused = true)]
async fn the_cancel_of_an_attempt_a_session_holds_is_sent_as_a_cancel_invocation_without_waiting_for_a_heartbeat()
 {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_stop(Ok(Some((
        attempt.clone(),
        AttemptState::CancelRequested {
            reason: "CANCEL".to_owned(),
        },
    ))));
    let mut session = registered_session(&node).await;

    node.stop_notices().publish(stop_notice(&attempt, "CANCEL"));

    let Some(Server::Cancel(cancel)) = session.next_frame().await.frame else {
        panic!("a CancelInvocation");
    };
    assert_eq!(
        cancel,
        wire::CancelInvocation {
            r#ref: Some(wire_attempt(&attempt)),
            reason: "CANCEL".to_owned(),
        }
    );
    assert_eq!(node.asked().stopped, vec![attempt]);
    assert_eq!(node.asked().renewed, 0, "no heartbeat was involved");
}

#[tokio::test(start_paused = true)]
async fn the_cancel_of_an_attempt_another_session_holds_sends_this_session_nothing() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_stop(Ok(None));
    let mut session = registered_session(&node).await;

    node.stop_notices().publish(stop_notice(&attempt, "CANCEL"));
    session
        .send(session_frame(Client::Heartbeat(Heartbeat {
            in_flight: Vec::new(),
        })))
        .await;

    let Some(Server::HeartbeatAck(ack)) = session.next_frame().await.frame else {
        panic!("the ack of the heartbeat, the first frame the session wrote");
    };
    assert_eq!(ack.attempts, Vec::new());
    assert_eq!(node.asked().stopped, vec![attempt]);
}

#[tokio::test(start_paused = true)]
async fn the_cancel_of_an_attempt_that_already_ended_tells_the_responder_it_is_gone() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_stop(Ok(Some((attempt.clone(), AttemptState::Gone))));
    let mut session = registered_session(&node).await;

    node.stop_notices().publish(stop_notice(&attempt, "CANCEL"));

    let Some(Server::HeartbeatAck(ack)) = session.next_frame().await.frame else {
        panic!("a heartbeat ack carrying the end");
    };
    assert_eq!(
        ack.attempts,
        vec![wire::AttemptState {
            r#ref: Some(wire_attempt(&attempt)),
            state: wire::attempt_state::State::Gone.into(),
            cancel_reason: String::new(),
        }]
    );
}

#[tokio::test(start_paused = true)]
async fn a_cancel_the_node_could_not_read_the_attempt_for_sends_nothing_and_the_session_goes_on() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_stop(Err(BackendError::Conflict {
        detail: "the backend is out of step".to_owned(),
    }));
    let mut session = registered_session(&node).await;

    node.stop_notices().publish(stop_notice(&attempt, "CANCEL"));
    session
        .send(session_frame(Client::Heartbeat(Heartbeat {
            in_flight: Vec::new(),
        })))
        .await;

    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::HeartbeatAck(_))
    ));
}

#[tokio::test(start_paused = true)]
async fn the_stop_arm_waits_for_ever_once_the_node_publishes_no_more_and_gives_the_notices_it_had()
{
    let notices = ostrel_core::stop_notices::StopNotices::new();
    let mut inbox = notices.listen();
    let attempt = attempt_of(CallId::generate());
    notices.publish(stop_notice(&attempt, "CANCEL"));
    drop(notices);

    let before_the_end = next_stop(&mut inbox).await;
    let after_the_end = tokio::time::timeout(Duration::from_hours(24), next_stop(&mut inbox)).await;

    assert_eq!(before_the_end, attempt);
    assert!(
        after_the_end.is_err(),
        "an ended publisher leaves the arm pending, not ready with nothing: {after_the_end:?}"
    );
}

const AUDIT_GROUP: &str = "audit";

fn audit_reg_id() -> RegId {
    "r_0192f8a4-7b3c-7d2e-9f10-223344556677"
        .parse()
        .expect("a registration id")
}

/// The registration of the fixtures' op in a second group.
fn audit_registered() -> ostrel_core::responders::Registered {
    ostrel_core::responders::Registered {
        reg_id: audit_reg_id(),
        group: AUDIT_GROUP.parse().expect("a group name"),
        ..registration()
    }
}

fn audit_register() -> wire::Register {
    wire::Register {
        reg_ref: "the-audit".to_owned(),
        group: AUDIT_GROUP.to_owned(),
        ..register()
    }
}

/// A Session that holds the fixtures' op in two registrations, the orders group's and the audit group's, each
/// answered with its own `Registered`.
async fn session_of_one_op_in_two_registrations(node: &FakeNode) -> ResponderSession {
    node.will_register(Ok(registration()))
        .will_register(Ok(audit_registered()));
    let mut session = open_session(node, hello(), &[]).await;
    session.welcome().await;
    session
        .send(session_frame(Client::Register(register())))
        .await;
    session
        .send(session_frame(Client::Register(audit_register())))
        .await;
    for _answered in 0..2 {
        assert!(matches!(
            session.next_frame().await.frame,
            Some(Server::Registered(_))
        ));
    }
    session
}

#[tokio::test(start_paused = true)]
async fn an_invocation_names_the_registration_it_was_claimed_through() {
    let node = FakeNode::new();
    node.will_claim(Ok(vec![claimed(attempt_of(CallId::generate()))]));
    let mut session = registered_session(&node).await;

    session.send(grant(1)).await;

    let invocation = invocation_of(session.next_frame().await);
    assert_eq!(invocation.reg_id, reg_id().to_string());
}

#[tokio::test(start_paused = true)]
async fn one_op_in_two_registrations_is_sent_each_invocation_naming_the_registration_that_claimed_it()
 {
    let node = FakeNode::new();
    let for_orders = attempt_of(CallId::generate());
    let for_audit = attempt_of(CallId::generate());
    node.will_claim(Ok(vec![claimed(for_orders.clone())]))
        .will_claim(Ok(vec![claimed(for_audit.clone())]));
    let mut session = session_of_one_op_in_two_registrations(&node).await;

    session.send(grant_of(&reg_id(), 1)).await;
    let first = invocation_of(session.next_frame().await);
    assert_eq!(
        (first.r#ref, first.op, first.reg_id),
        (
            Some(wire_attempt(&for_orders)),
            claimed_op(),
            reg_id().to_string()
        )
    );
    assert_eq!(
        node.asked().claimed,
        vec![reg_id()],
        "the credits of the orders registration claim for the orders registration alone"
    );

    session.send(grant_of(&audit_reg_id(), 1)).await;
    let second = invocation_of(session.next_frame().await);
    assert_eq!(
        (second.r#ref, second.op, second.reg_id),
        (
            Some(wire_attempt(&for_audit)),
            claimed_op(),
            audit_reg_id().to_string()
        )
    );
    assert_eq!(node.asked().claimed, vec![reg_id(), audit_reg_id()]);
}

#[tokio::test(start_paused = true)]
async fn a_registration_without_credits_claims_nothing_while_the_other_of_the_same_op_has_them() {
    let node = FakeNode::new();
    node.will_claim(Ok(vec![claimed(attempt_of(CallId::generate()))]));
    let mut session = session_of_one_op_in_two_registrations(&node).await;

    session.send(grant_of(&audit_reg_id(), 1)).await;
    let invocation = invocation_of(session.next_frame().await);
    session.send(grant_of(&reg_id(), 0)).await;
    session.hang_up();

    assert_eq!(invocation.reg_id, audit_reg_id().to_string());
    assert!(
        session.ended().await,
        "the orders registration holds no credit, so no invocation is sent against it"
    );
    assert_eq!(node.asked().claimed, vec![audit_reg_id(), reg_id()]);
}

#[tokio::test(start_paused = true)]
async fn deregistering_one_registration_of_an_op_leaves_the_other_serving_it() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_claim(Ok(vec![claimed(attempt.clone())]));
    let mut session = session_of_one_op_in_two_registrations(&node).await;

    session
        .send(session_frame(Client::Deregister(Deregister {
            reg_id: reg_id().to_string(),
        })))
        .await;
    session.send(grant_of(&audit_reg_id(), 1)).await;

    let invocation = invocation_of(session.next_frame().await);
    assert_eq!(
        (invocation.r#ref, invocation.reg_id),
        (Some(wire_attempt(&attempt)), audit_reg_id().to_string())
    );
    assert_eq!(node.asked().deregistered, vec![reg_id()]);
    assert_eq!(node.asked().claimed, vec![audit_reg_id()]);
}

#[tokio::test(start_paused = true)]
async fn a_result_is_accepted_for_the_invocation_of_either_registration_by_its_ref() {
    let node = FakeNode::new();
    let for_orders = attempt_of(CallId::generate());
    let for_audit = attempt_of(CallId::generate());
    node.will_claim(Ok(vec![claimed(for_orders.clone())]))
        .will_claim(Ok(vec![claimed(for_audit.clone())]))
        .will_complete(Ok(()))
        .will_complete(Ok(()));
    let mut session = session_of_one_op_in_two_registrations(&node).await;
    session.send(grant_of(&reg_id(), 1)).await;
    session.next_frame().await;
    session.send(grant_of(&audit_reg_id(), 1)).await;
    session.next_frame().await;

    session
        .send(session_frame_of_result(&for_audit, b"audited".to_vec()))
        .await;
    session
        .send(session_frame_of_result(&for_orders, b"ordered".to_vec()))
        .await;

    for acknowledged in [&for_audit, &for_orders] {
        assert_eq!(
            session.next_frame().await.frame,
            Some(Server::ResultAck(ResultAck {
                r#ref: Some(wire_attempt(acknowledged)),
                accepted: true,
                retry: false,
            }))
        );
    }
    assert_eq!(
        node.asked().completed,
        vec![
            (for_audit, ReportedResult::Response(b"audited".to_vec())),
            (for_orders, ReportedResult::Response(b"ordered".to_vec())),
        ]
    );
}

fn drain() -> wire::SessionClientFrame {
    session_frame(Client::Drain(wire::Drain {}))
}

fn drained() -> wire::SessionServerFrame {
    wire::SessionServerFrame {
        frame: Some(Server::Drained(wire::Drained {})),
    }
}

/// A Session that lists `drain_ack`, has read its `Welcome` and holds one registration.
async fn acknowledged_session(node: &FakeNode) -> ResponderSession {
    node.will_register(Ok(registration()));
    let mut session = open_session(node, hello_listing(&["drain_ack", "resume"]), &[]).await;
    session.welcome().await;
    session
        .send(session_frame(Client::Register(register())))
        .await;
    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::Registered(_))
    ));
    session
}

#[tokio::test(start_paused = true)]
async fn a_drain_of_a_session_that_lists_drain_ack_is_answered_with_drained() {
    let node = FakeNode::new();
    let mut session = acknowledged_session(&node).await;

    session.send(drain()).await;

    assert_eq!(session.next_frame().await, drained());
}

#[tokio::test(start_paused = true)]
async fn a_drain_before_any_registration_is_answered_with_drained() {
    let node = FakeNode::new();
    let mut session = open_session(&node, hello_listing(&["drain_ack"]), &[]).await;
    session.welcome().await;

    session.send(drain()).await;

    assert_eq!(session.next_frame().await, drained());
}

#[tokio::test(start_paused = true)]
async fn a_drain_of_a_session_that_does_not_list_drain_ack_is_not_answered() {
    let node = FakeNode::new();
    let mut session = registered_session(&node).await;

    session.send(drain()).await;
    session.hang_up();

    assert!(
        session.ended().await,
        "a Session whose Hello lists no drain_ack is sent no Drained"
    );
}

#[tokio::test(start_paused = true)]
async fn a_capability_that_only_resembles_drain_ack_does_not_ask_for_drained() {
    let node = FakeNode::new();
    let mut session = open_session(&node, hello_listing(&["drain", "drain_ack_v2"]), &[]).await;
    session.welcome().await;

    session.send(drain()).await;
    session.hang_up();

    assert!(
        session.ended().await,
        "no capability of that name was listed"
    );
}

#[tokio::test(start_paused = true)]
async fn the_invocation_claimed_before_a_drain_is_sent_before_drained() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_claim(Ok(vec![claimed(attempt.clone())]));
    let mut session = acknowledged_session(&node).await;

    session.send(grant(1)).await;
    session.send(drain()).await;

    let invocation = invocation_of(session.next_frame().await);
    assert_eq!(invocation.r#ref, Some(wire_attempt(&attempt)));
    assert_eq!(session.next_frame().await, drained());
    assert_eq!(node.asked().claimed, vec![reg_id()]);
}

#[tokio::test(start_paused = true)]
async fn every_invocation_a_claim_returned_is_sent_before_drained() {
    let node = FakeNode::new();
    let first = attempt_of(CallId::generate());
    let second = attempt_of(CallId::generate());
    node.will_claim(Ok(vec![claimed(first.clone()), claimed(second.clone())]));
    let mut session = acknowledged_session(&node).await;

    session.send(grant(2)).await;
    session.send(drain()).await;

    assert_eq!(
        invocation_of(session.next_frame().await).r#ref,
        Some(wire_attempt(&first))
    );
    assert_eq!(
        invocation_of(session.next_frame().await).r#ref,
        Some(wire_attempt(&second))
    );
    assert_eq!(session.next_frame().await, drained());
}

#[tokio::test(start_paused = true)]
async fn a_claim_that_failed_before_a_drain_leaves_drained_as_the_only_frame() {
    let node = FakeNode::new();
    node.will_claim(Err(RegistrationError::Backend(BackendError::Conflict {
        detail: "the backend is out of step".to_owned(),
    })));
    let mut session = acknowledged_session(&node).await;

    session.send(grant(1)).await;
    session.send(drain()).await;

    assert_eq!(session.next_frame().await, drained());
}

/// That the Session asked for the same claim, with the same id and the same `max`, twice: the Backend replays a
/// claim it has already answered instead of claiming more.
fn assert_the_repeat_is_the_same_claim(node: &FakeNode) {
    let claims = node.asked().claims.clone();
    assert_eq!(claims.len(), 2, "{claims:?}");
    assert!(
        claims[0].1.is_some(),
        "the first claim took credits: {claims:?}"
    );
    assert_eq!(claims[0], claims[1]);
}

fn answer_lost() -> RegistrationError {
    RegistrationError::Backend(BackendError::Ambiguous {
        source: "the connection dropped after the claim was sent".into(),
    })
}

#[tokio::test(start_paused = true)]
async fn a_claim_whose_answer_was_lost_is_repeated_after_a_drain_and_its_invocation_sent_before_drained()
 {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_claim(Err(answer_lost()))
        .will_claim(Ok(vec![claimed(attempt.clone())]));
    let mut session = acknowledged_session(&node).await;

    session.send(grant(1)).await;
    session.send(drain()).await;

    let invocation = invocation_of(session.next_frame().await);
    assert_eq!(invocation.r#ref, Some(wire_attempt(&attempt)));
    assert_eq!(session.next_frame().await, drained());
    assert_eq!(node.asked().claimed, vec![reg_id(), reg_id()]);
    assert_the_repeat_is_the_same_claim(&node);
}

#[tokio::test(start_paused = true)]
async fn a_claim_whose_answer_was_lost_and_is_repeated_empty_after_a_drain_leaves_drained_the_only_frame()
 {
    let node = FakeNode::new();
    node.will_claim(Err(answer_lost()))
        .will_claim(Ok(Vec::new()));
    let mut session = acknowledged_session(&node).await;

    session.send(grant(1)).await;
    session.send(drain()).await;

    assert_eq!(session.next_frame().await, drained());
    assert_eq!(
        node.asked().claimed,
        vec![reg_id(), reg_id()],
        "Drained waited for the repeated claim"
    );
    assert_the_repeat_is_the_same_claim(&node);
}

#[tokio::test(start_paused = true)]
async fn the_claim_tick_of_a_session_is_the_wait_it_was_handed() {
    let ticks = HandedWait::new();
    let node = FakeNode::new()
        .claiming_every(Duration::from_secs(7))
        .waiting_on(Waits {
            claim: ticks.wait(),
            ..Waits::on_runtime()
        });
    node.will_claim(Err(answer_lost()))
        .will_claim(Err(answer_lost()));
    let mut session = acknowledged_session(&node).await;
    node.will_register(Ok(registration()));
    session.send(grant(1)).await;
    session
        .send(session_frame(Client::Register(register())))
        .await;
    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::Registered(_))
    ));
    assert_eq!(
        node.asked().claimed,
        vec![reg_id()],
        "the claim of the grant was made, and no tick has ended"
    );

    assert_eq!(
        ticks.asked_at_least(1).await,
        vec![Duration::from_secs(7)],
        "the Session waits one claim interval on the wait it was handed"
    );
    ticks.end(0);
    assert_eq!(
        ticks.asked_at_least(2).await,
        vec![Duration::from_secs(7), Duration::from_secs(7)],
        "once the tick came the Session waits the interval again"
    );
    session.hang_up();

    assert!(session.ended().await);
    assert_eq!(
        node.asked().claimed,
        vec![reg_id(), reg_id()],
        "the claim whose answer was lost is repeated at the tick, and at no other time"
    );
}

#[tokio::test(start_paused = true)]
async fn the_claim_tick_of_a_session_waits_as_an_instance_named_by_the_session() {
    let ticks = HandedWait::new();
    let node = FakeNode::new().waiting_on(Waits {
        claim: ticks.wait(),
        ..Waits::on_runtime()
    });
    let mut session = acknowledged_session(&node).await;

    ticks.asked_at_least(1).await;

    assert_eq!(
        ticks.instances(),
        vec![responder_instance().session_id.to_string()]
    );
    session.hang_up();
    assert!(session.ended().await);
}

#[tokio::test(start_paused = true)]
async fn a_claim_whose_answer_stays_lost_is_repeated_once_a_tick_and_drained_is_not_sent() {
    let node = FakeNode::new();
    node.will_claim(Err(answer_lost()))
        .will_claim(Err(answer_lost()))
        .will_claim(Err(answer_lost()))
        .will_claim(Err(answer_lost()));
    let mut session = acknowledged_session(&node).await;
    session.send(grant(1)).await;
    session.send(drain()).await;

    tokio::time::sleep(Duration::from_millis(2_500)).await;
    session.hang_up();

    assert!(
        session.ended().await,
        "Drained promises every claimed invocation was sent, which the node does not know"
    );
    assert_eq!(
        node.asked().claimed,
        vec![reg_id(), reg_id(), reg_id()],
        "the claim and one repeat for each of the two ticks"
    );
    let claims = node.asked().claims.clone();
    assert_eq!(claims.len(), 3);
    assert!(
        claims.windows(2).all(|pair| pair[0] == pair[1]),
        "every repeat is the claim as it was made: {claims:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_claim_whose_answer_stays_lost_is_given_up_once_its_replay_window_has_passed_and_drained_is_sent()
 {
    let node = FakeNode::new();
    for _ in 0..100 {
        node.will_claim(Err(answer_lost()));
    }
    let mut session = acknowledged_session(&node).await;
    session.send(grant(1)).await;
    session.send(drain()).await;

    assert_eq!(session.next_frame().await, drained());

    let claims = node.asked().claims.clone();
    let (after_the_give_up, repeats) = claims.split_last().expect("the claim was asked");
    assert!(
        repeats.windows(2).all(|pair| pair[0] == pair[1]),
        "every repeat is the claim as it was made, up to the window's end"
    );
    assert_eq!(
        after_the_give_up,
        &(reg_id(), None),
        "after the give-up the draining registration has nothing to claim"
    );
    assert_eq!(
        repeats.len(),
        60,
        "the claim and one repeat for each second of its replay window"
    );
    assert_eq!(
        node.asked()
            .given_up
            .iter()
            .map(|given_up| given_up.reg_id)
            .collect::<Vec<_>>(),
        vec![reg_id()]
    );
}

/// Lets the Session read what the responder sent and start the claim it is held in.
async fn until_claim_is_asked(node: &FakeNode, claims: usize) {
    for _ in 0..10_000 {
        if node.asked().claimed.len() >= claims {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the Session never asked for {claims} claims");
}

#[tokio::test(start_paused = true)]
async fn a_claim_held_open_when_the_drain_arrives_sends_its_invocations_before_drained() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_claim(Ok(vec![claimed(attempt.clone())]));
    let claims = node.will_hold_the_claims();
    let mut session = acknowledged_session(&node).await;
    session.send(grant(1)).await;
    until_claim_is_asked(&node, 1).await;

    session.send(drain()).await;
    claims.open_one();

    let invocation = invocation_of(session.next_frame().await);
    assert_eq!(invocation.r#ref, Some(wire_attempt(&attempt)));
    assert_eq!(session.next_frame().await, drained());
}

#[tokio::test(start_paused = true)]
async fn a_claim_held_open_when_the_drain_arrives_that_returns_nothing_leaves_drained_the_only_frame()
 {
    let node = FakeNode::new();
    node.will_claim(Ok(Vec::new()));
    let claims = node.will_hold_the_claims();
    let mut session = acknowledged_session(&node).await;
    session.send(grant(1)).await;
    until_claim_is_asked(&node, 1).await;

    session.send(drain()).await;
    claims.open_one();

    assert_eq!(session.next_frame().await, drained());
}

#[tokio::test(start_paused = true)]
async fn a_claim_held_open_when_the_drain_arrives_that_fails_leaves_drained_the_only_frame() {
    let node = FakeNode::new();
    node.will_claim(Err(RegistrationError::Backend(BackendError::Conflict {
        detail: "the backend is out of step".to_owned(),
    })));
    let claims = node.will_hold_the_claims();
    let mut session = acknowledged_session(&node).await;
    session.send(grant(1)).await;
    until_claim_is_asked(&node, 1).await;

    session.send(drain()).await;
    claims.open_one();

    assert_eq!(session.next_frame().await, drained());
    assert_eq!(node.asked().claimed, vec![reg_id()], "no claim followed");
}

#[tokio::test(start_paused = true)]
async fn the_claims_of_every_registration_at_one_tick_are_sent_before_a_drain_buffered_behind_them()
{
    let node = FakeNode::new();
    let orders = attempt_of(CallId::generate());
    let billing = attempt_of(CallId::generate());
    node.will_register(Ok(registration()))
        .will_register(Ok(billing_registered()));
    let mut session = open_session(&node, hello_listing(&["drain_ack"]), &[]).await;
    session.welcome().await;
    session
        .send(session_frame(Client::Register(register())))
        .await;
    session
        .send(session_frame(Client::Register(billing_register())))
        .await;
    session.next_frame().await;
    session.next_frame().await;
    session.send(grant_of(&reg_id(), 1)).await;
    session.send(grant_of(&billing_reg_id(), 1)).await;
    until_claim_is_asked(&node, 2).await;
    node.will_claim(Ok(vec![claimed(orders.clone())]))
        .will_claim(Ok(vec![billing_invocation(billing.clone())]));
    let claims = node.will_hold_the_claims();
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    until_claim_is_asked(&node, 3).await;

    session.send(drain()).await;
    claims.open_one();
    claims.open_one();

    assert_eq!(
        invocation_of(session.next_frame().await).r#ref,
        Some(wire_attempt(&orders))
    );
    assert_eq!(
        invocation_of(session.next_frame().await).r#ref,
        Some(wire_attempt(&billing))
    );
    assert_eq!(session.next_frame().await, drained());
    assert_eq!(
        node.asked().claimed,
        vec![reg_id(), billing_reg_id(), reg_id(), billing_reg_id()],
        "both registrations were claimed for at the tick, none after the drain"
    );
}

#[tokio::test(start_paused = true)]
async fn a_drain_of_a_resumed_session_is_answered_with_drained() {
    let node = FakeNode::new();
    node.will_resume(Ok(ostrel_core::responders::Resumed {
        registrations: vec![Ok(registration())],
        attempts: Vec::new(),
    }));
    let wire::session_client_frame::Frame::Hello(hello) = hello_resuming(wire::Resume {
        previous_session_id: "s_before".to_owned(),
        registrations: vec![register()],
        in_flight: Vec::new(),
    })
    .frame
    .expect("a frame") else {
        unreachable!("hello_resuming builds a Hello");
    };
    let hello = session_frame(Client::Hello(wire::Hello {
        capabilities: vec!["resume".to_owned(), "drain_ack".to_owned()],
        ..hello
    }));
    let mut session = open_session(&node, hello, &[]).await;
    session.welcome().await;
    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::Registered(_))
    ));
    node.will_claim(Ok(vec![claimed(attempt_of(CallId::generate()))]));

    session.send(grant(1)).await;
    session.send(drain()).await;
    session.send(grant(1)).await;

    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::Invocation(_))
    ));
    assert_eq!(session.next_frame().await, drained());
    assert_eq!(node.asked().claimed, vec![reg_id()]);
}

#[tokio::test(start_paused = true)]
async fn nothing_is_claimed_for_a_session_after_it_drained() {
    let node = FakeNode::new();
    node.will_claim(Ok(vec![claimed(attempt_of(CallId::generate()))]));
    let mut session = acknowledged_session(&node).await;
    session.send(drain()).await;
    assert_eq!(session.next_frame().await, drained());

    session.send(grant(1)).await;
    tokio::time::sleep(FOUR_CLAIM_INTERVALS).await;
    session.hang_up();

    assert!(
        session.ended().await,
        "no invocation follows Drained, neither for a later grant nor for a later claim"
    );
    assert_eq!(node.asked().claimed, Vec::new());
}

#[tokio::test(start_paused = true)]
async fn a_second_drain_is_answered_by_nothing_and_is_no_error() {
    let node = FakeNode::new();
    let mut session = acknowledged_session(&node).await;
    session.send(drain()).await;
    assert_eq!(session.next_frame().await, drained());

    session.send(drain()).await;
    session
        .send(session_frame(Client::Heartbeat(Heartbeat {
            in_flight: Vec::new(),
        })))
        .await;

    assert!(
        matches!(
            session.next_frame().await.frame,
            Some(Server::HeartbeatAck(_))
        ),
        "the frame after the second Drain is the heartbeat's ack, not a second Drained"
    );
}

#[tokio::test(start_paused = true)]
async fn results_and_heartbeats_are_read_after_drained_until_the_responder_closes() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_claim(Ok(vec![claimed(attempt.clone())]))
        .will_complete(Ok(()));
    let mut session = acknowledged_session(&node).await;
    session.send(grant(1)).await;
    session.next_frame().await;
    session.send(drain()).await;
    assert_eq!(session.next_frame().await, drained());

    session
        .send(session_frame(Client::Heartbeat(Heartbeat {
            in_flight: Vec::new(),
        })))
        .await;
    session
        .send(session_frame_of_result(&attempt, b"done".to_vec()))
        .await;

    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::HeartbeatAck(_))
    ));
    assert_eq!(
        session.next_frame().await.frame,
        Some(Server::ResultAck(ResultAck {
            r#ref: Some(wire_attempt(&attempt)),
            accepted: true,
            retry: false,
        }))
    );
    session.hang_up();
    assert!(session.ended().await);
}

#[tokio::test(start_paused = true)]
async fn a_drain_of_the_node_after_drained_still_tells_the_session_to_go_elsewhere() {
    let node = FakeNode::new();
    let mut session = acknowledged_session(&node).await;
    session.send(drain()).await;
    assert_eq!(session.next_frame().await, drained());

    node.drain();

    assert_eq!(session.next_frame().await, go_away());
    assert!(session.ended().await);
}

#[tokio::test(start_paused = true)]
async fn a_session_without_drain_ack_is_claimed_for_nothing_by_a_grant_that_follows_its_drain() {
    let node = FakeNode::new();
    node.will_claim(Ok(vec![claimed(attempt_of(CallId::generate()))]));
    let mut session = registered_session(&node).await;

    session.send(drain()).await;
    session.send(grant(1)).await;
    tokio::time::sleep(FOUR_CLAIM_INTERVALS).await;
    session.hang_up();

    assert!(
        session.ended().await,
        "the responder asked for no more invocations"
    );
    assert_eq!(node.asked().claimed, Vec::new());
}

fn heartbeat() -> wire::SessionClientFrame {
    session_frame(Client::Heartbeat(Heartbeat {
        in_flight: Vec::new(),
    }))
}

/// Sends a heartbeat and reads its ack, which renews the leases with the credits the registrations hold.
async fn renewed(session: &mut ResponderSession) {
    session.send(heartbeat()).await;
    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::HeartbeatAck(_))
    ));
}

#[tokio::test(start_paused = true)]
async fn a_registration_advertises_the_credits_it_was_granted_until_its_session_drains() {
    let node = FakeNode::new();
    let mut session = acknowledged_session(&node).await;
    session.send(grant(2)).await;

    renewed(&mut session).await;

    assert_eq!(node.asked().advertised, vec![vec![(reg_id(), 2)]]);
}

#[tokio::test(start_paused = true)]
async fn a_draining_session_advertises_no_credits_at_its_next_renewal() {
    let node = FakeNode::new();
    let mut session = acknowledged_session(&node).await;
    session.send(grant(2)).await;
    session.send(drain()).await;
    assert_eq!(session.next_frame().await, drained());

    renewed(&mut session).await;

    assert_eq!(node.asked().advertised, vec![vec![(reg_id(), 0)]]);
}

#[tokio::test(start_paused = true)]
async fn a_grant_after_a_drain_adds_no_credit_to_what_is_advertised() {
    let node = FakeNode::new();
    let mut session = acknowledged_session(&node).await;
    session.send(drain()).await;
    assert_eq!(session.next_frame().await, drained());

    session.send(grant(2)).await;
    renewed(&mut session).await;

    assert_eq!(node.asked().advertised, vec![vec![(reg_id(), 0)]]);
}

#[tokio::test(start_paused = true)]
async fn a_session_without_drain_ack_advertises_no_credits_after_its_drain_either() {
    let node = FakeNode::new();
    let mut session = registered_session(&node).await;
    session.send(grant(2)).await;
    session.send(drain()).await;
    session.send(grant(1)).await;

    renewed(&mut session).await;

    assert_eq!(node.asked().advertised, vec![vec![(reg_id(), 0)]]);
}

#[tokio::test(start_paused = true)]
async fn a_register_after_a_drain_is_refused_and_closes_the_session() {
    let node = FakeNode::new();
    let mut session = acknowledged_session(&node).await;
    session.send(drain()).await;
    assert_eq!(session.next_frame().await, drained());
    node.will_register(Ok(registration()));

    session
        .send(session_frame(Client::Register(register())))
        .await;

    assert_eq!(
        refused(&session.closed().await),
        (
            Code::InvalidArgument,
            "a session registers nothing once it has sent its drain"
        )
    );
    assert_eq!(node.asked().registered.len(), 1, "only the first register");
}

#[tokio::test(start_paused = true)]
async fn a_register_after_a_drain_of_a_session_without_drain_ack_is_refused_the_same() {
    let node = FakeNode::new();
    let mut session = registered_session(&node).await;
    session.send(drain()).await;
    node.will_register(Ok(registration()));

    session
        .send(session_frame(Client::Register(register())))
        .await;

    assert_eq!(
        refused(&session.closed().await),
        (
            Code::InvalidArgument,
            "a session registers nothing once it has sent its drain"
        )
    );
}

#[tokio::test(start_paused = true)]
async fn an_invocation_carries_the_types_the_node_declares_for_its_op_and_revision() {
    let node = FakeNode::new();
    node.will_declare_types(
        "acme.orders.v1.Orders/Create",
        "acme.orders.v1.CreateOrder",
        "acme.orders.v1.Order",
    )
    .will_claim(Ok(vec![claimed(attempt_of(CallId::generate()))]));
    let mut session = registered_session(&node).await;

    session.send(grant(1)).await;

    let invocation = invocation_of(session.next_frame().await);
    assert_eq!(
        (invocation.request_type, invocation.response_type),
        (
            "acme.orders.v1.CreateOrder".to_owned(),
            "acme.orders.v1.Order".to_owned()
        )
    );
    assert_eq!(
        node.asked().typed,
        vec![(
            "acme.orders.v1.Orders/Create".parse().expect("an op id"),
            RevisionNumber::try_from(3).expect("a revision number")
        )]
    );
}

#[tokio::test(start_paused = true)]
async fn an_invocation_whose_types_the_node_cannot_read_is_delivered_with_empty_ones() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_claim(Ok(vec![claimed(attempt.clone())]));
    let mut session = registered_session(&node).await;

    session.send(grant(1)).await;

    let invocation = invocation_of(session.next_frame().await);
    assert_eq!(
        (
            invocation.r#ref,
            invocation.request_type,
            invocation.response_type
        ),
        (Some(wire_attempt(&attempt)), String::new(), String::new())
    );
}

#[tokio::test(start_paused = true)]
async fn the_invocations_of_two_contracts_each_carry_the_types_of_their_own_op() {
    let node = FakeNode::new();
    node.will_declare_types(
        "acme.orders.v1.Orders/Create",
        "acme.orders.v1.CreateOrder",
        "acme.orders.v1.Order",
    )
    .will_declare_types(
        BILLING_OP,
        "acme.billing.v1.IssueRequest",
        "acme.billing.v1.Invoice",
    )
    .will_register(Ok(registration()))
    .will_register(Ok(billing_registered()))
    .will_claim(Ok(vec![claimed(attempt_of(CallId::generate()))]))
    .will_claim(Ok(vec![billing_invocation(attempt_of(CallId::generate()))]));
    let mut session = open_session(&node, hello(), &[]).await;
    session.welcome().await;
    session
        .send(session_frame(Client::Register(register())))
        .await;
    session
        .send(session_frame(Client::Register(billing_register())))
        .await;
    session.next_frame().await;
    session.next_frame().await;

    session.send(grant_of(&reg_id(), 1)).await;
    let orders = invocation_of(session.next_frame().await);
    session.send(grant_of(&billing_reg_id(), 1)).await;
    let billing = invocation_of(session.next_frame().await);

    assert_eq!(
        (orders.request_type, orders.response_type),
        (
            "acme.orders.v1.CreateOrder".to_owned(),
            "acme.orders.v1.Order".to_owned()
        )
    );
    assert_eq!(
        (billing.request_type, billing.response_type),
        (
            "acme.billing.v1.IssueRequest".to_owned(),
            "acme.billing.v1.Invoice".to_owned()
        )
    );
}

fn internal_failure() -> RegistrationError {
    RegistrationError::Backend(BackendError::Internal {
        source: "the script failed after it wrote".into(),
    })
}

fn deregister_frame() -> wire::SessionClientFrame {
    session_frame(Client::Deregister(Deregister {
        reg_id: reg_id().to_string(),
    }))
}

#[tokio::test(start_paused = true)]
async fn a_deregister_after_a_claim_whose_answer_was_lost_does_not_forget_the_claim_before_drained()
{
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_claim(Err(answer_lost()))
        .will_claim(Ok(vec![claimed(attempt.clone())]));
    let mut session = acknowledged_session(&node).await;
    session.send(grant(1)).await;

    session.send(deregister_frame()).await;
    session.send(drain()).await;

    let invocation = invocation_of(session.next_frame().await);
    assert_eq!(invocation.r#ref, Some(wire_attempt(&attempt)));
    assert_eq!(session.next_frame().await, drained());
    assert_the_repeat_is_the_same_claim(&node);
}

#[tokio::test(start_paused = true)]
async fn a_claim_whose_answer_was_lost_for_a_registration_since_given_up_is_repeated_without_a_drain()
 {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_claim(Err(answer_lost()))
        .will_claim(Ok(vec![claimed(attempt.clone())]));
    let mut session = acknowledged_session(&node).await;
    session.send(grant(1)).await;

    session.send(deregister_frame()).await;

    let invocation = invocation_of(session.next_frame().await);
    assert_eq!(invocation.r#ref, Some(wire_attempt(&attempt)));
    assert_the_repeat_is_the_same_claim(&node);
}

#[tokio::test(start_paused = true)]
async fn a_claim_that_failed_internally_is_repeated_as_a_lost_answer_is_and_its_invocation_sent_before_drained()
 {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_claim(Err(internal_failure()))
        .will_claim(Ok(vec![claimed(attempt.clone())]));
    let mut session = acknowledged_session(&node).await;

    session.send(grant(1)).await;
    session.send(drain()).await;

    let invocation = invocation_of(session.next_frame().await);
    assert_eq!(invocation.r#ref, Some(wire_attempt(&attempt)));
    assert_eq!(session.next_frame().await, drained());
    assert_the_repeat_is_the_same_claim(&node);
}

#[tokio::test(start_paused = true)]
async fn a_repeat_after_an_internal_failure_that_the_backend_answers_empty_settles_it_and_drained_follows()
 {
    let node = FakeNode::new();
    node.will_claim(Err(internal_failure()))
        .will_claim(Ok(Vec::new()));
    let mut session = acknowledged_session(&node).await;

    session.send(grant(1)).await;
    session.send(drain()).await;

    assert_eq!(session.next_frame().await, drained());
    assert_eq!(
        node.asked().claimed,
        vec![reg_id(), reg_id()],
        "one repeat, which settled the claim: the drain does not loop"
    );
}

/// A node whose Sessions claim at their ticks so rarely that only a grant or a wake makes a claim in a test.
fn node_that_claims_on_wakes() -> FakeNode {
    FakeNode::new().claiming_every(Duration::from_secs(3_600))
}

/// A Session of `node` whose registration `reg_id` is watched through the node's wakes for `group`. It was
/// granted one credit and claimed with it, then was given the feed of the wakes, and claimed for the reopen that
/// gave it: two claims, after which only a wake makes it claim.
async fn credited_session(
    node: &FakeNode,
    reg_id: RegId,
    group: &str,
) -> (ResponderSession, QueuedCalls) {
    let claims_before = node.asked().claimed.len();
    let calls = node.will_watch_queues(reg_id, group);
    let reopening = node.will_hold_the_reopens();
    node.will_register(Ok(ostrel_core::responders::Registered {
        reg_id,
        ..registration()
    }));
    let mut session = open_session(node, hello_listing(&["drain_ack", "resume"]), &[]).await;
    session.welcome().await;
    session
        .send(session_frame(Client::Register(register())))
        .await;
    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::Registered(_))
    ));
    reopening.entered().await;
    session
        .send(session_frame(Client::Grant(GrantInvocations {
            reg_id: reg_id.to_string(),
            n: 1,
        })))
        .await;
    node.until_claims(claims_before + 1).await;
    reopening.open_one();
    node.until_fed(reg_id).await;
    node.until_claims(claims_before + 2).await;
    (session, calls)
}

#[tokio::test(start_paused = true)]
async fn a_call_queued_for_the_group_of_a_registration_that_has_credits_claims_for_it() {
    let node = node_that_claims_on_wakes();
    let (_session, calls) = credited_session(&node, reg_id(), "orders").await;

    calls.queue();
    node.until_claims(3).await;

    assert_eq!(node.asked().claimed, vec![reg_id(); 3]);
}

#[tokio::test(start_paused = true)]
async fn a_call_queued_for_one_of_two_groups_claims_for_the_registration_of_that_group_alone() {
    let node = node_that_claims_on_wakes();
    let other = RegId::generate();
    let (_first, _first_calls) = credited_session(&node, reg_id(), "orders").await;
    let (_second, second_calls) = credited_session(&node, other, "returns").await;

    second_calls.queue();
    node.until_claims(5).await;

    assert_eq!(
        node.asked().claimed,
        vec![reg_id(), reg_id(), other, other, other]
    );
}

#[tokio::test(start_paused = true)]
async fn a_call_queued_after_a_session_drained_is_claimed_by_the_registration_of_another_session() {
    let node = node_that_claims_on_wakes();
    let draining = reg_id();
    let waiting = RegId::generate();
    let (mut first, calls) = credited_session(&node, draining, "orders").await;
    let (_second, _second_calls) = credited_session(&node, waiting, "orders").await;
    first.send(drain()).await;
    assert_eq!(first.next_frame().await, drained());

    calls.queue();
    node.until_claims(5).await;

    assert_eq!(
        node.asked().claimed,
        vec![draining, draining, waiting, waiting, waiting],
        "a registration of a session that drained is not woken, and the next of its group is"
    );
}

/// What the node says when a registration's claim has ended and nothing is left for it to claim: the condition a
/// scenario waits for to know that the registration is idle among the node's wakes.
const NOTHING_MORE_TO_CLAIM: &str =
    "a registration's claim ended with nothing more wanted for it and its queue watch open";

/// Lets the Session answer a drain, which it does once every claim in flight is booked.
async fn until_every_claim_is_booked(session: &mut ResponderSession) {
    session.send(drain()).await;
    assert_eq!(session.next_frame().await, drained());
}

#[tokio::test(start_paused = true)]
async fn a_registration_whose_claim_ended_with_its_queue_watch_open_and_nothing_wanted_says_so_once()
 {
    let (logs, _logger) = capturing_logs();
    let node = node_that_claims_on_wakes();
    let (mut session, _calls) = credited_session(&node, reg_id(), "orders").await;

    until_every_claim_is_booked(&mut session).await;

    let lines = logs.lines_with(NOTHING_MORE_TO_CLAIM);
    assert_eq!(lines.len(), 1, "{}", logs.text());
    assert!(lines[0].contains(&reg_id().to_string()), "{}", lines[0]);
}

#[tokio::test(start_paused = true)]
async fn a_registration_whose_queue_watch_is_closed_says_nothing_when_its_claim_ends() {
    let (logs, _logger) = capturing_logs();
    let node = node_that_claims_on_wakes();
    node.will_watch_closed_queues(reg_id());
    let mut session = acknowledged_session(&node).await;
    session.send(grant(1)).await;
    node.until_claims(1).await;

    until_every_claim_is_booked(&mut session).await;

    assert_eq!(
        logs.lines_with(NOTHING_MORE_TO_CLAIM),
        Vec::<String>::new(),
        "{}",
        logs.text()
    );
}

/// Opens the subscription a held reopen is asking for, and returns once the Session has handled its answer, which
/// it has by the time it answers the heartbeat sent behind it.
async fn until_the_watch_is_open(
    node: &FakeNode,
    session: &mut ResponderSession,
    reopening: &ReopenGate,
) {
    node.will_renew(Ok(vec![(
        reg_id(),
        LeaseState::Ok {
            expires_at: deadline(),
        },
    )]));
    reopening.open_one();
    node.until_fed(reg_id()).await;
    session
        .send(session_frame(Client::Heartbeat(Heartbeat {
            in_flight: Vec::new(),
        })))
        .await;
    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::HeartbeatAck(_))
    ));
}

#[tokio::test(start_paused = true)]
async fn a_registration_wanted_again_when_its_claim_ends_says_nothing_until_the_claim_that_follows_ends()
 {
    let (logs, _logger) = capturing_logs();
    let node = node_that_claims_on_wakes();
    node.will_watch_queues(reg_id(), "orders");
    let claims = node.will_hold_the_claims();
    let reopening = node.will_hold_the_reopens();
    let mut session = acknowledged_session(&node).await;
    reopening.entered().await;
    session.send(grant(1)).await;
    node.until_claims(1).await;
    until_the_watch_is_open(&node, &mut session, &reopening).await;

    claims.open_one();
    node.until_claims(2).await;
    let after_the_first = logs.lines_with(NOTHING_MORE_TO_CLAIM);
    claims.open_one();
    until_every_claim_is_booked(&mut session).await;

    assert_eq!(
        (
            after_the_first,
            logs.lines_with(NOTHING_MORE_TO_CLAIM).len()
        ),
        (Vec::<String>::new(), 1),
        "{}",
        logs.text()
    );
}

#[tokio::test(start_paused = true)]
async fn a_registration_that_goes_on_from_a_continuation_says_nothing_until_the_claim_that_follows_ends()
 {
    let (logs, _logger) = capturing_logs();
    let node = node_that_claims_on_wakes();
    node.will_watch_queues(reg_id(), "orders");
    node.will_claim_stopping_at(Vec::new(), "left-here");
    let claims = node.will_hold_the_claims();
    let reopening = node.will_hold_the_reopens();
    let mut session = acknowledged_session(&node).await;
    reopening.entered().await;
    until_the_watch_is_open(&node, &mut session, &reopening).await;
    session.send(grant(1)).await;
    node.until_claims(2).await;

    claims.open_one();
    node.until_claims(3).await;
    let after_the_first = logs.lines_with(NOTHING_MORE_TO_CLAIM);
    claims.open_one();
    until_every_claim_is_booked(&mut session).await;

    assert_eq!(
        (
            after_the_first,
            logs.lines_with(NOTHING_MORE_TO_CLAIM).len()
        ),
        (Vec::<String>::new(), 1),
        "{}",
        logs.text()
    );
}

/// The sizes of the claims the Session made, in order, for the registration it holds.
fn claim_sizes(node: &FakeNode) -> Vec<Option<u32>> {
    node.asked()
        .claims
        .iter()
        .map(|(_reg_id, pending)| pending.as_ref().map(|pending| pending.max.get()))
        .collect()
}

/// The seat of the registration takes its one credit, as the node's dispatch does before its combined step.
fn seat_takes_the_credit(node: &FakeNode) -> ostrel_core::local_seats::ReservedSeat {
    node.seats()
        .reserve(
            &"acme.orders.v1.Orders/Create".parse().expect("an op id"),
            &"orders".parse().expect("a group name"),
        )
        .expect("the seat has room and the registration's one credit")
}

/// The combined step degraded to a plain dispatch, whose notification reached the Session while the seat still
/// held the one credit: the wake found nothing to claim with. The credit the seat gives back must make the
/// registration claim, or the call waits for the claim tick, which is out of reach here.
#[tokio::test(start_paused = true)]
async fn a_wake_that_found_the_only_credit_held_by_a_seat_is_claimed_for_once_the_seat_gives_it_back()
 {
    let node = node_that_claims_on_wakes();
    let (_session, calls) = credited_session(&node, reg_id(), "orders").await;
    node.until_claims_booked(2).await;
    let reserved = seat_takes_the_credit(&node);
    calls.queue();
    node.until_claims(3).await;
    assert_eq!(
        claim_sizes(&node),
        vec![Some(1), Some(1), None],
        "the wake finds the credit held by the seat"
    );

    drop(reserved);
    node.until_claims(4).await;

    assert_eq!(claim_sizes(&node), vec![Some(1), Some(1), None, Some(1)]);
}

/// The order the other way round: the seat gives its credit back before the wake arrives, and the wake claims
/// with it. The credit given back makes one claim of its own as well, which finds the queue as the wake does.
#[tokio::test(start_paused = true)]
async fn a_credit_a_seat_gave_back_before_the_wake_arrived_is_claimed_with_by_the_wake() {
    let node = node_that_claims_on_wakes();
    let (_session, calls) = credited_session(&node, reg_id(), "orders").await;
    node.until_claims_booked(2).await;
    drop(seat_takes_the_credit(&node));
    node.until_claims_booked(3).await;

    calls.queue();
    node.until_claims(4).await;

    assert_eq!(claim_sizes(&node), vec![Some(1), Some(1), Some(1), Some(1)]);
}

/// A seat that delivered spent the credit: no claim follows it, and the wake that found the credit held is passed
/// on, which the registration's next grant answers.
#[tokio::test(start_paused = true)]
async fn a_credit_a_seat_spent_makes_no_claim_of_its_own() {
    let node = node_that_claims_on_wakes();
    let (mut session, _calls) = credited_session(&node, reg_id(), "orders").await;
    node.until_claims_booked(2).await;
    seat_takes_the_credit(&node)
        .deliver(claimed(attempt_of(CallId::generate())))
        .expect("the Session reads its deliveries");
    let Some(Server::Invocation(_)) = session.next_frame().await.frame else {
        panic!("the invocation the seat took");
    };

    session.send(grant(1)).await;
    node.until_claims(3).await;

    assert_eq!(
        claim_sizes(&node),
        vec![Some(1), Some(1), Some(1)],
        "the next claim is the grant's: the delivery made none"
    );
}

#[tokio::test(start_paused = true)]
async fn a_wake_and_a_grant_that_are_ready_together_are_taken_in_that_order_the_wake_first() {
    let node = node_that_claims_on_wakes();
    let (session, calls) = credited_session(&node, reg_id(), "orders").await;

    calls.queue();
    session.send(grant(1)).await;
    node.until_claims(4).await;

    assert_eq!(
        claim_sizes(&node),
        vec![Some(1), Some(1), Some(1), Some(2)],
        "the claim of the wake is made with the credit the registration held before the grant, and the claim that follows the grant with both"
    );
}

#[tokio::test(start_paused = true)]
async fn a_wake_that_follows_a_grant_the_session_booked_claims_with_every_credit() {
    let node = node_that_claims_on_wakes();
    let (session, calls) = credited_session(&node, reg_id(), "orders").await;

    session.send(grant(1)).await;
    node.until_claims(3).await;
    calls.queue();
    node.until_claims(4).await;

    assert_eq!(
        claim_sizes(&node),
        vec![Some(1), Some(1), Some(2), Some(2)],
        "the grant is a claim of both credits, and the wake that follows it claims with them again"
    );
}

/// A Session whose one registration holds a queue watch with no subscription, and the credits to claim.
async fn session_with_a_closed_queue_watch(node: &FakeNode) -> ResponderSession {
    node.will_watch_closed_queues(reg_id());
    registered_session(node).await
}

#[tokio::test(start_paused = true)]
async fn a_session_answers_a_heartbeat_while_the_subscription_of_a_registration_is_being_reopened()
{
    let node = FakeNode::new();
    node.will_renew(Ok(vec![(
        reg_id(),
        LeaseState::Ok {
            expires_at: deadline(),
        },
    )]));
    let reopening = node.will_hold_the_reopens();
    let mut session = session_with_a_closed_queue_watch(&node).await;
    reopening.entered().await;

    session
        .send(session_frame(Client::Heartbeat(Heartbeat {
            in_flight: Vec::new(),
        })))
        .await;

    assert_eq!(
        session.next_frame().await.frame,
        Some(Server::HeartbeatAck(HeartbeatAck {
            registrations: vec![RegState {
                reg_id: reg_id().to_string(),
                live: true,
                lease_expires_at: Some(Timestamp {
                    seconds: 1_800_000_030,
                    nanos: 0,
                }),
            }],
            attempts: Vec::new(),
        }))
    );
    assert_eq!(node.asked().reopened.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_registration_whose_subscription_was_reopened_claims_at_once_for_the_calls_queued_meanwhile()
 {
    let node = FakeNode::new();
    let queued_meanwhile = attempt_of(CallId::generate());
    let reopening = node.will_hold_the_reopens();
    node.will_reopen(Ok(Box::pin(Quiet)));
    node.will_renew(Ok(vec![(
        reg_id(),
        LeaseState::Ok {
            expires_at: deadline(),
        },
    )]));
    let mut session = session_with_a_closed_queue_watch(&node).await;
    session.send(grant(1)).await;
    session
        .send(session_frame(Client::Heartbeat(Heartbeat {
            in_flight: Vec::new(),
        })))
        .await;
    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::HeartbeatAck(_))
    ));
    reopening.entered().await;
    let claims_before = node.asked().claimed.len();
    node.will_claim(Ok(vec![claimed(queued_meanwhile.clone())]));
    let released_at = Instant::now();

    reopening.open_one();

    let Some(Server::Invocation(invocation)) = session.next_frame().await.frame else {
        panic!("the claim that follows the reopen carries the invocation");
    };
    assert_eq!(invocation.r#ref, Some(wire_attempt(&queued_meanwhile)));
    assert_eq!(Instant::now() - released_at, Duration::ZERO);
    assert_eq!(node.asked().claimed.len(), claims_before + 1);
}

#[tokio::test(start_paused = true)]
async fn a_reopen_that_panicked_is_logged_and_asked_for_again_at_the_next_tick() {
    let (logs, _logger) = capturing_logs();
    let node = FakeNode::new();
    node.will_panic_in_the_reopens(1);
    let mut session = session_with_a_closed_queue_watch(&node).await;

    tokio::time::sleep(THREE_AND_A_HALF_CLAIM_INTERVALS).await;
    session.hang_up();

    assert!(session.ended().await);
    let reopens = node.asked().reopened.len();
    assert_eq!(
        reopens, 4,
        "the one that panicked, when the registration was answered, and one at each of the three ticks"
    );
    assert!(
        logs.line_with("a queue watch's reopen did not finish")
            .is_some(),
        "{}",
        logs.text()
    );
}

#[tokio::test(start_paused = true)]
async fn a_registration_whose_watch_is_closed_is_subscribed_as_soon_as_it_is_answered() {
    let node = FakeNode::new();
    let reopening = node.will_hold_the_reopens();
    let started = Instant::now();

    let _session = session_with_a_closed_queue_watch(&node).await;
    reopening.entered().await;

    assert_eq!(Instant::now() - started, Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn a_resumed_registration_whose_watch_is_closed_is_subscribed_as_soon_as_it_is_answered() {
    let node = FakeNode::new();
    node.will_watch_closed_queues(reg_id());
    node.will_resume(Ok(ostrel_core::responders::Resumed {
        registrations: vec![Ok(registration())],
        attempts: Vec::new(),
    }));
    let reopening = node.will_hold_the_reopens();
    let started = Instant::now();

    let mut session = open_session(
        &node,
        hello_resuming(wire::Resume {
            previous_session_id: "s_before".to_owned(),
            registrations: vec![register()],
            in_flight: Vec::new(),
        }),
        &[],
    )
    .await;
    session.welcome().await;
    reopening.entered().await;

    assert_eq!(Instant::now() - started, Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn a_subscription_the_backend_refuses_again_leaves_a_registration_one_claim_per_tick() {
    let node = FakeNode::new();
    let mut session = session_with_a_closed_queue_watch(&node).await;
    let claims_before = node.asked().claimed.len();

    tokio::time::sleep(THREE_AND_A_HALF_CLAIM_INTERVALS).await;
    session.hang_up();

    assert!(session.ended().await);
    let reopens = node.asked().reopened.len();
    let claims = node.asked().claimed.len() - claims_before;
    assert_eq!(
        (reopens, claims),
        (4, 3),
        "one reopen when the registration was answered and one at each tick, which claims once; a refused reopen claims no more"
    );
}

#[tokio::test(start_paused = true)]
async fn a_session_that_drains_does_not_reopen_the_subscription_of_a_registration() {
    let node = FakeNode::new();
    let mut session = session_with_a_closed_queue_watch(&node).await;

    session.send(drain()).await;
    tokio::time::sleep(FOUR_CLAIM_INTERVALS).await;
    session.hang_up();

    assert!(session.ended().await);
    assert_eq!(
        node.asked().reopened.len(),
        1,
        "only the one made when the registration was answered, before the drain"
    );
}

#[tokio::test(start_paused = true)]
async fn a_session_that_does_not_drain_reopens_the_subscription_at_its_claim_ticks_and_not_between()
{
    let node = FakeNode::new();
    let mut session = session_with_a_closed_queue_watch(&node).await;

    tokio::time::sleep(THREE_AND_A_HALF_CLAIM_INTERVALS).await;
    session.hang_up();

    assert!(session.ended().await);
    assert_eq!(
        node.asked().reopened.len(),
        4,
        "one when the registration was answered and one at each of the three ticks"
    );
}

/// The instant `micros` microseconds before the deadline of the invocations the fake node claims.
fn before_the_deadline(micros: i64) -> Ts {
    Ts::try_from(deadline().unix_micros() - micros).expect("the test instant is valid")
}

fn seconds(seconds: i64) -> prost_types::Duration {
    prost_types::Duration { seconds, nanos: 0 }
}

/// A Session that lists `capabilities`, has read its `Welcome` and holds one registration.
async fn session_listing(node: &FakeNode, capabilities: &[&str]) -> ResponderSession {
    node.will_register(Ok(registration()));
    let mut session = open_session(node, hello_listing(capabilities), &[]).await;
    session.welcome().await;
    session
        .send(session_frame(Client::Register(register())))
        .await;
    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::Registered(_))
    ));
    session
}

async fn next_invocation(session: &mut ResponderSession) -> wire::Invocation {
    let Some(Server::Invocation(invocation)) = session.next_frame().await.frame else {
        panic!("an invocation frame");
    };
    invocation
}

#[tokio::test(start_paused = true)]
async fn a_session_is_told_what_the_attempt_has_left_whatever_its_hello_lists() {
    let node = FakeNode::new();
    node.will_claim(Ok(vec![claimed(attempt_of(CallId::generate()))]));
    let mut session = session_listing(&node, &["resume"]).await;

    session.send(grant(1)).await;

    let invocation = next_invocation(&mut session).await;
    assert_eq!(invocation.time_left, Some(seconds(30)));
    assert!(invocation.deadline.is_some(), "the deadline instant stays");
}

#[tokio::test(start_paused = true)]
async fn an_invocation_is_sent_with_no_time_left_where_the_node_cannot_read_backend_time() {
    let node = FakeNode::new();
    node.will_not_read_the_time();
    node.will_claim(Ok(vec![claimed(attempt_of(CallId::generate()))]));
    let mut session = session_listing(&node, &["resume"]).await;

    session.send(grant(1)).await;

    let invocation = next_invocation(&mut session).await;
    assert_eq!(invocation.time_left, None);
    assert!(invocation.deadline.is_some(), "the deadline instant stays");
}

#[tokio::test(start_paused = true)]
async fn an_attempt_with_a_deadline_of_its_own_is_told_what_is_left_of_the_earlier_one() {
    let node = FakeNode::new();
    node.will_claim(Ok(vec![Invocation {
        attempt_deadline: Some(before_the_deadline(25_000_000)),
        ..claimed(attempt_of(CallId::generate()))
    }]));
    let mut session = session_listing(&node, &["resume"]).await;

    session.send(grant(1)).await;

    assert_eq!(
        next_invocation(&mut session).await.time_left,
        Some(seconds(5))
    );
}

#[tokio::test(start_paused = true)]
async fn an_attempt_past_its_deadline_is_told_zero_never_a_negative_time() {
    let node = FakeNode::new();
    node.will_read_the_time(before_the_deadline(-1_000_000));
    node.will_claim(Ok(vec![claimed(attempt_of(CallId::generate()))]));
    let mut session = session_listing(&node, &["resume"]).await;

    session.send(grant(1)).await;

    assert_eq!(
        next_invocation(&mut session).await.time_left,
        Some(seconds(0))
    );
}

#[tokio::test(start_paused = true)]
async fn a_redelivered_attempt_is_told_what_it_has_left_when_the_node_sends_it_again() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_claim(Ok(vec![claimed(attempt.clone())]));
    let mut session = session_listing(&node, &["resume"]).await;
    session.send(grant(1)).await;
    assert_eq!(
        next_invocation(&mut session).await.time_left,
        Some(seconds(30))
    );

    node.will_read_the_time(before_the_deadline(10_000_000));
    node.will_claim(Ok(vec![claimed(attempt)]));
    session.send(grant(1)).await;

    assert_eq!(
        next_invocation(&mut session).await.time_left,
        Some(seconds(10))
    );
}

/// Claims `how_many` attempts of the same deadline in one go, so that the Session's stream holds the frames of
/// all but the last and the node waits to write the last one.
async fn session_waiting_to_write_the_last_of(
    node: &FakeNode,
    how_many: usize,
) -> ResponderSession {
    let room = u32::try_from(how_many).expect("a few frames");
    node.will_register(Ok(registered_with_room_for(room)));
    node.will_claim(Ok((0..how_many)
        .map(|_| claimed(attempt_of(CallId::generate())))
        .collect()));
    let mut session = open_session(node, hello_listing(&["resume"]), &[]).await;
    session.welcome().await;
    session
        .send(session_frame(Client::Register(wire::Register {
            capacity: room,
            ..register()
        })))
        .await;
    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::Registered(_))
    ));
    session.send(grant(room)).await;
    node.until_the_time_was_read(how_many - 1).await;
    session
}

#[tokio::test(start_paused = true)]
async fn an_invocation_the_node_had_to_wait_to_write_is_told_the_time_left_when_it_is_written() {
    let node = FakeNode::new();
    let mut session = session_waiting_to_write_the_last_of(&node, FRAME_BUFFER + 1).await;

    node.will_read_the_time(before_the_deadline(10_000_000));
    let mut times_left = Vec::new();
    for _ in 0..=FRAME_BUFFER {
        times_left.push(next_invocation(&mut session).await.time_left);
    }

    assert_eq!(
        (times_left.first(), times_left.last()),
        (Some(&Some(seconds(30))), Some(&Some(seconds(10))))
    );
}

#[tokio::test(start_paused = true)]
async fn each_attempt_of_a_call_is_told_its_own_time_left() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let first = attempt_of(call_id);
    let retry = AttemptRef {
        attempt: 2.try_into().expect("an attempt number"),
        ..first.clone()
    };
    node.will_claim(Ok(vec![Invocation {
        attempt_deadline: Some(before_the_deadline(20_000_000)),
        ..claimed(first)
    }]));
    node.will_claim(Ok(vec![Invocation {
        attempt_deadline: Some(before_the_deadline(2_000_000)),
        ..claimed(retry)
    }]));
    let mut session = session_listing(&node, &["resume"]).await;

    session.send(grant(1)).await;
    let one = next_invocation(&mut session).await;
    session.send(grant(1)).await;
    let two = next_invocation(&mut session).await;

    assert_eq!(
        (one.time_left, two.time_left),
        (Some(seconds(10)), Some(seconds(28)))
    );
}

fn red() -> wire::Register {
    wire::Register {
        labels: [("color".to_owned(), "red".to_owned())]
            .into_iter()
            .collect(),
        ..register()
    }
}

async fn labels_the_core_was_asked_to_register(
    node: &FakeNode,
    capabilities: &[&str],
    frame: wire::Register,
) -> Vec<BTreeMap<String, String>> {
    node.will_register(Ok(registration()));
    let mut session = open_session(node, hello_listing(capabilities), &[]).await;
    session.welcome().await;
    session.send(session_frame(Client::Register(frame))).await;
    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::Registered(_))
    ));
    node.asked()
        .registered
        .iter()
        .map(|request| request.labels.clone())
        .collect()
}

fn the_color_red() -> BTreeMap<String, String> {
    BTreeMap::from([("color".to_owned(), "red".to_owned())])
}

#[tokio::test(start_paused = true)]
async fn a_register_with_no_labels_declares_none() {
    let node = FakeNode::new();

    assert_eq!(
        labels_the_core_was_asked_to_register(&node, &["resume"], register()).await,
        vec![BTreeMap::new()]
    );
}

#[tokio::test(start_paused = true)]
async fn a_register_reaches_the_core_with_its_labels_whatever_its_hello_lists() {
    let node = FakeNode::new();

    assert_eq!(
        labels_the_core_was_asked_to_register(&node, &["resume"], red()).await,
        vec![the_color_red()]
    );
}

async fn labels_the_core_was_asked_to_resume(
    node: &FakeNode,
    capabilities: &[&str],
) -> Vec<BTreeMap<String, String>> {
    node.will_watch_closed_queues(reg_id());
    node.will_resume(Ok(ostrel_core::responders::Resumed {
        registrations: vec![Ok(registration())],
        attempts: Vec::new(),
    }));
    let wire::session_client_frame::Frame::Hello(hello) =
        hello_listing(capabilities).frame.expect("a frame")
    else {
        unreachable!("hello_listing builds a Hello");
    };
    let mut session = open_session(
        node,
        session_frame(wire::session_client_frame::Frame::Hello(wire::Hello {
            resume: Some(wire::Resume {
                previous_session_id: "s_before".to_owned(),
                registrations: vec![red()],
                in_flight: Vec::new(),
            }),
            ..hello
        })),
        &[],
    )
    .await;
    session.welcome().await;
    node.asked()
        .resumed
        .iter()
        .flat_map(|resume| resume.registrations.iter())
        .map(|request| request.labels.clone())
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_resume_re_binds_each_registration_with_its_labels_whatever_its_hello_lists() {
    let node = FakeNode::new();

    assert_eq!(
        labels_the_core_was_asked_to_resume(&node, &["resume"]).await,
        vec![the_color_red()]
    );
}

/// Lets every task of the Session run until each waits for something that has not happened: on the paused
/// clock the next instant is reached only when nothing is ready to run, so a sleep of one nanosecond ends
/// only after the Session went idle.
async fn until_the_session_waits() {
    tokio::time::sleep(Duration::from_nanos(1)).await;
}

/// Lets the Session read what the responder sent and start the recording of results up to `count` of them.
async fn until_results_are_being_recorded(node: &FakeNode, count: usize) {
    node.until_completions(count).await;
}

fn accepted(attempt: &AttemptRef) -> Server {
    Server::ResultAck(ResultAck {
        r#ref: Some(wire_attempt(attempt)),
        accepted: true,
        retry: false,
    })
}

fn heartbeat_of_nothing() -> wire::SessionClientFrame {
    session_frame(Client::Heartbeat(Heartbeat {
        in_flight: Vec::new(),
    }))
}

fn a_heartbeat_ack(frame: &wire::SessionServerFrame) {
    assert!(
        matches!(frame.frame, Some(Server::HeartbeatAck(_))),
        "a heartbeat ack, not {frame:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_result_is_recorded_and_acknowledged_while_a_claim_is_held_open() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_complete(Ok(()));
    let claims = node.will_hold_the_claims();
    let mut session = registered_session(&node).await;
    session.send(grant(1)).await;
    until_claim_is_asked(&node, 1).await;

    session
        .send(session_frame_of_result(&attempt, b"done".to_vec()))
        .await;

    assert_eq!(session.next_frame().await.frame, Some(accepted(&attempt)));
    assert_eq!(
        node.asked().claimed,
        vec![reg_id()],
        "the claim is still held"
    );
    claims.open_one();
}

#[tokio::test(start_paused = true)]
async fn a_claim_is_made_and_its_invocation_written_while_a_result_is_held_open() {
    let node = FakeNode::new();
    let finished = attempt_of(CallId::generate());
    let claimed_now = attempt_of(CallId::generate());
    node.will_complete(Ok(()))
        .will_claim(Ok(vec![claimed(claimed_now.clone())]));
    let completions = node.will_hold_the_completions();
    let mut session = registered_session(&node).await;
    session
        .send(session_frame_of_result(&finished, b"done".to_vec()))
        .await;
    until_results_are_being_recorded(&node, 1).await;

    session.send(grant(1)).await;

    assert_eq!(
        invocation_of(session.next_frame().await).r#ref,
        Some(wire_attempt(&claimed_now))
    );
    completions.open_one();
    assert_eq!(session.next_frame().await.frame, Some(accepted(&finished)));
}

#[tokio::test(start_paused = true)]
async fn a_heartbeat_is_answered_while_a_claim_is_held_open() {
    let node = FakeNode::new();
    let claims = node.will_hold_the_claims();
    let mut session = registered_session(&node).await;
    session.send(grant(1)).await;
    until_claim_is_asked(&node, 1).await;

    session.send(heartbeat_of_nothing()).await;

    a_heartbeat_ack(&session.next_frame().await);
    claims.open_one();
}

#[tokio::test(start_paused = true)]
async fn two_results_are_being_recorded_at_once() {
    let node = FakeNode::new();
    let first = attempt_of(CallId::generate());
    let second = attempt_of(CallId::generate());
    node.will_complete(Ok(())).will_complete(Ok(()));
    let completions = node.will_hold_the_completions();
    let mut session = registered_session(&node).await;

    session
        .send(session_frame_of_result(&first, b"one".to_vec()))
        .await;
    session
        .send(session_frame_of_result(&second, b"two".to_vec()))
        .await;
    until_results_are_being_recorded(&node, 2).await;

    completions.open_one();
    completions.open_one();
    let mut acked = vec![
        session.next_frame().await.frame,
        session.next_frame().await.frame,
    ];
    let mut expected = vec![Some(accepted(&first)), Some(accepted(&second))];
    acked.sort_by_key(|frame| format!("{frame:?}"));
    expected.sort_by_key(|frame| format!("{frame:?}"));
    assert_eq!(acked, expected);
}

#[tokio::test(start_paused = true)]
async fn a_result_is_acknowledged_only_after_it_was_recorded() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_complete(Ok(()));
    let completions = node.will_hold_the_completions();
    let mut session = registered_session(&node).await;
    session
        .send(session_frame_of_result(&attempt, b"done".to_vec()))
        .await;
    until_results_are_being_recorded(&node, 1).await;
    session.send(heartbeat_of_nothing()).await;

    a_heartbeat_ack(&session.next_frame().await);
    completions.open_one();

    assert_eq!(session.next_frame().await.frame, Some(accepted(&attempt)));
}

#[tokio::test(start_paused = true)]
async fn a_second_result_of_an_attempt_is_recorded_after_the_first_and_acknowledged_after_it() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_complete(Ok(()))
        .will_complete(Err(ResultRefused::AlreadyCompleted));
    let completions = node.will_hold_the_completions();
    let mut session = registered_session(&node).await;
    session
        .send(session_frame_of_result(&attempt, b"done".to_vec()))
        .await;
    session
        .send(session_frame_of_result(&attempt, b"done".to_vec()))
        .await;
    session.send(heartbeat_of_nothing()).await;
    a_heartbeat_ack(&session.next_frame().await);
    until_the_session_waits().await;
    assert_eq!(
        node.asked().completed.len(),
        1,
        "the second report waits for the first, which is held"
    );

    completions.open_one();
    assert_eq!(session.next_frame().await.frame, Some(accepted(&attempt)));
    completions.open_one();

    assert_eq!(
        session.next_frame().await.frame,
        Some(Server::ResultAck(ResultAck {
            r#ref: Some(wire_attempt(&attempt)),
            accepted: false,
            retry: false,
        }))
    );
    assert_eq!(node.asked().completed.len(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_deregistration_waits_for_the_claim_of_its_registration_that_is_in_flight() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_claim(Ok(vec![claimed(attempt.clone())]));
    let claims = node.will_hold_the_claims();
    let mut session = registered_session(&node).await;
    session.send(grant(1)).await;
    until_claim_is_asked(&node, 1).await;
    session
        .send(session_frame(Client::Deregister(Deregister {
            reg_id: reg_id().to_string(),
        })))
        .await;
    until_the_session_waits().await;
    assert_eq!(
        node.asked().deregistered,
        Vec::<RegId>::new(),
        "the registration is removed after the claim in flight was answered"
    );

    claims.open_one();

    assert_eq!(
        invocation_of(session.next_frame().await).r#ref,
        Some(wire_attempt(&attempt))
    );
    session.hang_up();
    assert!(session.ended().await);
    assert_eq!(node.asked().deregistered, vec![reg_id()]);
}

#[tokio::test(start_paused = true)]
async fn drained_follows_the_acknowledgement_of_a_result_that_was_being_recorded_at_the_drain() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_complete(Ok(()));
    let completions = node.will_hold_the_completions();
    let mut session = acknowledged_session(&node).await;
    session
        .send(session_frame_of_result(&attempt, b"done".to_vec()))
        .await;
    until_results_are_being_recorded(&node, 1).await;
    session.send(drain()).await;
    until_the_session_waits().await;

    completions.open_one();

    assert_eq!(session.next_frame().await.frame, Some(accepted(&attempt)));
    assert_eq!(session.next_frame().await, drained());
}

#[tokio::test(start_paused = true)]
async fn no_more_frames_are_read_than_a_session_may_have_steps_in_flight() {
    let node = FakeNode::new();
    for _ in 0..=STEPS_IN_FLIGHT {
        node.will_complete(Ok(()));
    }
    node.will_renew_token(Ok(session_token()));
    let completions = node.will_hold_the_completions();
    let mut session = registered_session(&node).await;
    for sent in 0..=STEPS_IN_FLIGHT {
        tokio::time::timeout(
            Duration::from_mins(5),
            session.send(session_frame_of_result(
                &attempt_of(CallId::generate()),
                b"done".to_vec(),
            )),
        )
        .await
        .unwrap_or_else(|_| panic!("the Session read only {sent} of the reports sent to it"));
    }
    session
        .send(session_frame(Client::Reauth(ReAuth {
            access_token: "the-marker".to_owned(),
        })))
        .await;
    until_results_are_being_recorded(&node, STEPS_IN_FLIGHT).await;
    until_the_session_waits().await;
    assert_eq!(
        node.asked().completed.len(),
        STEPS_IN_FLIGHT,
        "the report beyond the bound is not begun while every step is held"
    );

    completions.open_one();
    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::ResultAck(_))
    ));
    until_results_are_being_recorded(&node, STEPS_IN_FLIGHT + 1).await;
    completions.open_one();

    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::ResultAck(_))
    ));
    assert_eq!(
        session.next_frame().await.frame,
        Some(Server::ReauthOk(ReAuthOk {
            expires_at: Some(Timestamp::from(session_token().expires_at())),
        })),
        "the marker behind the reports is read only once two steps ended: while every step was held no frame was read"
    );
    assert_eq!(node.asked().token_renewals, vec!["the-marker".to_owned()]);
}

#[tokio::test(start_paused = true)]
async fn a_step_that_panics_closes_the_session_with_an_internal_error() {
    let node = FakeNode::new();
    node.will_panic_in_the_completions(1);
    let mut session = registered_session(&node).await;

    session
        .send(session_frame_of_result(
            &attempt_of(CallId::generate()),
            b"done".to_vec(),
        ))
        .await;

    assert_eq!(
        refused(&session.closed().await),
        (Code::Internal, "internal error")
    );
}

#[tokio::test(start_paused = true)]
async fn the_grants_that_arrive_while_a_claim_is_held_are_followed_by_one_claim_and_not_one_each() {
    let node = FakeNode::new();
    let claims = node.will_hold_the_claims();
    let mut session = registered_session(&node).await;
    session.send(grant(1)).await;
    until_claim_is_asked(&node, 1).await;
    session.send(grant(1)).await;
    session.send(grant(1)).await;
    until_the_session_waits().await;

    claims.open_one();
    claims.open_one();
    until_the_session_waits().await;

    assert_eq!(
        node.asked().claimed,
        vec![reg_id(), reg_id()],
        "the claim in flight and one that takes the credits granted meanwhile"
    );
    session.hang_up();
}

fn reauth_to_a_spent_token() -> wire::SessionClientFrame {
    session_frame(Client::Reauth(ReAuth {
        access_token: "a-token-that-is-spent".to_owned(),
    }))
}

fn reauth_ok_of_the_spent_token() -> Server {
    Server::ReauthOk(ReAuthOk {
        expires_at: Some(Timestamp::from(spent_token().expires_at())),
    })
}

const UNAUTHENTICATED_STATUS: (Code, &str) = (
    Code::Unauthenticated,
    "the session is no longer authenticated",
);

#[tokio::test(start_paused = true)]
async fn a_claim_held_open_when_the_node_drains_is_written_before_go_away() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_claim(Ok(vec![claimed(attempt.clone())]));
    let claims = node.will_hold_the_claims();
    let mut session = registered_session(&node).await;
    session.send(grant(1)).await;
    node.until_claims(1).await;

    node.drain();
    until_the_session_waits().await;
    claims.open_one();

    assert_eq!(
        invocation_of(session.next_frame().await).r#ref,
        Some(wire_attempt(&attempt))
    );
    assert_eq!(session.next_frame().await, go_away());
    assert!(session.ended().await);
}

#[tokio::test(start_paused = true)]
async fn a_result_held_open_when_the_node_drains_is_acknowledged_before_go_away() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_complete(Ok(()));
    let completions = node.will_hold_the_completions();
    let mut session = registered_session(&node).await;
    session
        .send(session_frame_of_result(&attempt, b"done".to_vec()))
        .await;
    node.until_completions(1).await;

    node.drain();
    until_the_session_waits().await;
    completions.open_one();

    assert_eq!(session.next_frame().await.frame, Some(accepted(&attempt)));
    assert_eq!(session.next_frame().await, go_away());
    assert!(session.ended().await);
}

#[tokio::test(start_paused = true)]
async fn a_claim_held_open_when_the_token_runs_out_is_written_before_the_session_closes() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_claim(Ok(vec![claimed(attempt.clone())]))
        .will_renew_token(Ok(spent_token()));
    let claims = node.will_hold_the_claims();
    let mut session = registered_session(&node).await;
    session.send(grant(1)).await;
    node.until_claims(1).await;

    session.send(reauth_to_a_spent_token()).await;
    assert_eq!(
        session.next_frame().await.frame,
        Some(reauth_ok_of_the_spent_token())
    );
    until_the_session_waits().await;
    claims.open_one();

    assert_eq!(
        invocation_of(session.next_frame().await).r#ref,
        Some(wire_attempt(&attempt))
    );
    assert_eq!(refused(&session.closed().await), UNAUTHENTICATED_STATUS);
}

#[tokio::test(start_paused = true)]
async fn a_result_held_open_when_the_token_runs_out_is_acknowledged_before_the_session_closes() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_complete(Ok(()))
        .will_renew_token(Ok(spent_token()));
    let completions = node.will_hold_the_completions();
    let mut session = registered_session(&node).await;
    session
        .send(session_frame_of_result(&attempt, b"done".to_vec()))
        .await;
    node.until_completions(1).await;

    session.send(reauth_to_a_spent_token()).await;
    assert_eq!(
        session.next_frame().await.frame,
        Some(reauth_ok_of_the_spent_token())
    );
    until_the_session_waits().await;
    completions.open_one();

    assert_eq!(session.next_frame().await.frame, Some(accepted(&attempt)));
    assert_eq!(refused(&session.closed().await), UNAUTHENTICATED_STATUS);
}

#[test]
fn a_session_the_responder_half_closed_with_a_continuation_to_go_on_from_ends_once_its_steps_end() {
    within_real_time_on_a_thread_of_its_own("the half-closed Session", || async {
        let node = FakeNode::new().claiming_every(Duration::from_hours(24));
        let attempt = attempt_of(CallId::generate());
        node.will_claim_stopping_at(Vec::new(), "left-here")
            .will_complete(Ok(()));
        let claims = node.will_hold_the_claims();
        let completions = node.will_hold_the_completions();
        let mut session = registered_session(&node).await;
        session.send(grant(2)).await;
        node.until_claims(1).await;
        session
            .send(session_frame_of_result(&attempt, b"done".to_vec()))
            .await;
        node.until_completions(1).await;
        session.hang_up();
        until_the_session_waits().await;

        claims.open_one();
        until_the_session_waits().await;
        completions.open_one();

        assert_eq!(session.next_frame().await.frame, Some(accepted(&attempt)));
        assert!(session.ended().await);
    });
}

#[tokio::test(start_paused = true)]
async fn a_registration_is_claimed_at_the_tick_while_another_registration_has_a_result_in_flight() {
    let node = FakeNode::new();
    let busy = attempt_of(CallId::generate());
    let late = attempt_of(CallId::generate());
    node.will_register(Ok(registration()))
        .will_register(Ok(billing_registered()))
        .will_complete(Ok(()));
    let mut session = open_session(&node, hello(), &[]).await;
    session.welcome().await;
    session
        .send(session_frame(Client::Register(register())))
        .await;
    session
        .send(session_frame(Client::Register(billing_register())))
        .await;
    session.next_frame().await;
    session.next_frame().await;
    session.send(grant_of(&billing_reg_id(), 1)).await;
    node.until_claims(1).await;
    until_the_session_waits().await;
    node.will_claim(Ok(vec![billing_invocation(late.clone())]));
    let completions = node.will_hold_the_completions();
    session
        .send(session_frame_of_result(&busy, b"done".to_vec()))
        .await;
    node.until_completions(1).await;

    tokio::time::sleep(Duration::from_millis(1_100)).await;

    assert_eq!(
        invocation_of(session.next_frame().await).r#ref,
        Some(wire_attempt(&late)),
        "claimed at the tick while the recording is still held"
    );
    completions.open_one();
}

fn heartbeat_naming(attempt: &AttemptRef) -> wire::SessionClientFrame {
    session_frame(Client::Heartbeat(Heartbeat {
        in_flight: vec![AttemptHeartbeat {
            r#ref: Some(wire_attempt(attempt)),
            progress: None,
        }],
    }))
}

fn the_attempts_a_heartbeat_ack_names(
    frame: &wire::SessionServerFrame,
) -> Vec<Option<wire::AttemptRef>> {
    let Some(Server::HeartbeatAck(ack)) = &frame.frame else {
        panic!("a heartbeat ack, not {frame:?}");
    };
    ack.attempts
        .iter()
        .map(|state| state.r#ref.clone())
        .collect()
}

fn running(attempt: &AttemptRef) -> (AttemptRef, AttemptState) {
    (
        attempt.clone(),
        AttemptState::CancelRequested {
            reason: "DEADLINE".to_owned(),
        },
    )
}

#[tokio::test(start_paused = true)]
async fn a_claim_held_open_while_a_heartbeat_finds_its_registration_gone_still_delivers_its_invocation()
 {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_claim(Ok(vec![claimed(attempt.clone())]))
        .will_renew(Ok(vec![(reg_id(), LeaseState::Gone)]));
    let claims = node.will_hold_the_claims();
    let mut session = registered_session(&node).await;
    session.send(grant(1)).await;
    node.until_claims(1).await;

    session.send(heartbeat_of_nothing()).await;
    a_heartbeat_ack(&session.next_frame().await);
    claims.open_one();

    assert_eq!(
        invocation_of(session.next_frame().await).r#ref,
        Some(wire_attempt(&attempt)),
        "the Backend assigned the attempt to this Session, so its responder is told of it"
    );
}

#[tokio::test(start_paused = true)]
async fn the_cancel_of_an_attempt_whose_claim_is_in_flight_is_sent_after_its_invocation() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_claim(Ok(vec![claimed(attempt.clone())]))
        .will_stop(Ok(None))
        .will_stop(Ok(Some((
            attempt.clone(),
            AttemptState::CancelRequested {
                reason: "CANCEL".to_owned(),
            },
        ))));
    let claims = node.will_hold_the_claims();
    let mut session = registered_session(&node).await;
    session.send(grant(1)).await;
    node.until_claims(1).await;

    node.stop_notices().publish(stop_notice(&attempt, "CANCEL"));
    until_the_session_waits().await;
    claims.open_one();

    assert_eq!(
        invocation_of(session.next_frame().await).r#ref,
        Some(wire_attempt(&attempt))
    );
    assert_eq!(
        session.next_frame().await.frame,
        Some(Server::Cancel(wire::CancelInvocation {
            r#ref: Some(wire_attempt(&attempt)),
            reason: "CANCEL".to_owned(),
        })),
        "the cancel was kept until the claim that took the attempt was booked"
    );
    assert_eq!(node.asked().stopped, vec![attempt.clone(), attempt]);
    assert_eq!(node.asked().renewed, 0, "no heartbeat was involved");
}

#[tokio::test(start_paused = true)]
async fn one_heartbeat_is_in_flight_at_a_time_and_is_answered_in_the_order_sent() {
    let node = FakeNode::new();
    let first = attempt_of(CallId::generate());
    let second = attempt_of(CallId::generate());
    node.will_rebind(Ok(vec![running(&first)]))
        .will_rebind(Ok(vec![running(&second)]));
    let heartbeats = node.will_hold_the_heartbeats();
    let mut session = registered_session(&node).await;

    session.send(heartbeat_naming(&first)).await;
    session.send(heartbeat_naming(&second)).await;
    until_the_session_waits().await;
    assert_eq!(
        node.asked().rebound.len(),
        1,
        "the second pass waits for the first, which is held"
    );

    heartbeats.open_one();
    assert_eq!(
        the_attempts_a_heartbeat_ack_names(&session.next_frame().await),
        vec![Some(wire_attempt(&first))]
    );
    until_the_session_waits().await;
    assert_eq!(node.asked().rebound.len(), 2);
    heartbeats.open_one();
    assert_eq!(
        the_attempts_a_heartbeat_ack_names(&session.next_frame().await),
        vec![Some(wire_attempt(&second))]
    );
}

fn node_with_heartbeat_deadlines() -> (FakeNode, HandedWait) {
    let deadlines = HandedWait::new();
    let node = FakeNode::new().waiting_on(Waits {
        heartbeat_deadline: deadlines.wait(),
        ..Waits::on_runtime()
    });
    (node, deadlines)
}

#[tokio::test(start_paused = true)]
async fn a_heartbeat_the_backend_does_not_answer_is_given_up_when_the_next_one_is_due_and_that_one_reaches_the_backend()
 {
    let (node, deadlines) = node_with_heartbeat_deadlines();
    let first = attempt_of(CallId::generate());
    let second = attempt_of(CallId::generate());
    node.will_rebind(Ok(vec![running(&second)]));
    let heartbeats = node.will_hold_the_heartbeats();
    let mut session = registered_session(&node).await;

    session.send(heartbeat_naming(&first)).await;
    session.send(heartbeat_naming(&second)).await;
    until_the_session_waits().await;
    assert_eq!(
        node.asked().rebound.len(),
        1,
        "the second heartbeat waits for the first, which the Backend has not answered"
    );
    assert_eq!(
        deadlines.asked_at_least(1).await,
        vec![Duration::from_secs(10)],
        "the step waits one heartbeat interval for the Backend"
    );

    deadlines.end(0);
    until_the_session_waits().await;
    assert_eq!(
        node.asked().rebound.len(),
        2,
        "the first step was given up, so the second heartbeat reaches the Backend"
    );
    heartbeats.open_one();
    assert_eq!(
        the_attempts_a_heartbeat_ack_names(&session.next_frame().await),
        vec![Some(wire_attempt(&second))],
        "the given-up heartbeat is answered with nothing"
    );
}

fn heartbeat_reporting(attempt: &AttemptRef, message: &str) -> wire::SessionClientFrame {
    session_frame(Client::Heartbeat(Heartbeat {
        in_flight: vec![AttemptHeartbeat {
            r#ref: Some(wire_attempt(attempt)),
            progress: Some(Progress {
                percent: Some(60),
                message: message.to_owned(),
                at: None,
            }),
        }],
    }))
}

fn the_report_drawn_first(message: &str) -> ProgressReport {
    ProgressReport::new(
        Some(60),
        message.to_owned(),
        ReportId::from_nonzero(std::num::NonZeroU64::MIN),
    )
    .expect("a valid report")
}

#[tokio::test(start_paused = true)]
async fn a_renewal_the_backend_holds_does_not_keep_the_pass_of_the_attempts_from_it() {
    let (node, deadlines) = node_with_heartbeat_deadlines();
    let attempt = attempt_of(CallId::generate());
    let renewals = node.will_hold_the_renewals();
    let session = registered_session(&node).await;

    session.send(heartbeat_naming(&attempt)).await;
    deadlines.asked_at_least(1).await;
    until_the_session_waits().await;

    assert_eq!(node.asked().lease_renewals, 1);
    assert_eq!(
        node.asked().passes,
        vec![vec![ReportedAttempt {
            attempt: attempt.clone(),
            progress: None
        }]],
        "the pass that renews the leases of the attempts is asked while the renewal is held"
    );

    deadlines.end(0);
    until_the_session_waits().await;
    session.send(heartbeat_naming(&attempt)).await;
    until_the_session_waits().await;
    assert_eq!(
        node.asked().passes.len(),
        2,
        "the step was given up at its deadline, so the next heartbeat reaches the Backend"
    );
    renewals.open_one();
}

#[tokio::test(start_paused = true)]
async fn a_pass_the_backend_holds_does_not_keep_the_renewal_of_the_leases_from_it() {
    let (node, deadlines) = node_with_heartbeat_deadlines();
    let attempt = attempt_of(CallId::generate());
    let passes = node.will_hold_the_heartbeats();
    let session = registered_session(&node).await;

    session.send(heartbeat_naming(&attempt)).await;
    deadlines.asked_at_least(1).await;
    until_the_session_waits().await;

    assert_eq!(
        node.asked().lease_renewals,
        1,
        "the renewal is asked while the pass is held"
    );
    assert_eq!(node.asked().passes.len(), 1);
    passes.open_one();
}

#[tokio::test(start_paused = true)]
async fn the_reports_of_a_pass_given_up_before_the_backend_answered_go_again_with_the_next_one() {
    let (node, deadlines) = node_with_heartbeat_deadlines();
    let attempt = attempt_of(CallId::generate());
    let passes = node.will_hold_the_heartbeats();
    let session = registered_session(&node).await;
    session
        .send(heartbeat_reporting(&attempt, "most of it"))
        .await;
    deadlines.asked_at_least(1).await;
    until_the_session_waits().await;

    deadlines.end(0);
    until_the_session_waits().await;
    session.send(heartbeat_naming(&attempt)).await;
    until_the_session_waits().await;

    assert_eq!(
        node.asked().passes,
        vec![
            vec![ReportedAttempt {
                attempt: attempt.clone(),
                progress: Some(the_report_drawn_first("most of it")),
            }],
            vec![ReportedAttempt {
                attempt,
                progress: Some(the_report_drawn_first("most of it")),
            }],
        ],
        "the second pass sends the report of the first again, with its id"
    );
    passes.open_one();
}

#[tokio::test(start_paused = true)]
async fn a_step_given_up_part_way_books_what_the_backend_answered_and_keeps_the_rest_to_go_again() {
    let (node, deadlines) = node_with_heartbeat_deadlines();
    let attempt = attempt_of(CallId::generate());
    node.will_renew(Ok(vec![(reg_id(), LeaseState::Gone)]));
    let passes = node.will_hold_the_heartbeats();
    let session = registered_session(&node).await;
    session
        .send(heartbeat_reporting(&attempt, "most of it"))
        .await;
    deadlines.asked_at_least(1).await;
    until_the_session_waits().await;
    assert_eq!(node.asked().lease_renewals, 1, "the renewal was answered");

    deadlines.end(0);
    until_the_session_waits().await;
    session.send(heartbeat_naming(&attempt)).await;
    until_the_session_waits().await;

    assert_eq!(
        node.asked().advertised,
        vec![vec![(reg_id(), 0)], Vec::new()],
        "the lease the Backend answered gone is booked although the pass was given up"
    );
    assert_eq!(
        node.asked().passes[1],
        vec![ReportedAttempt {
            attempt,
            progress: Some(the_report_drawn_first("most of it")),
        }],
        "the pass that was given up goes again"
    );
    passes.open_one();
}

#[tokio::test(start_paused = true)]
async fn a_pass_the_backend_answered_is_booked_when_the_renewal_is_given_up_and_its_reports_do_not_go_again()
 {
    let (node, deadlines) = node_with_heartbeat_deadlines();
    let attempt = attempt_of(CallId::generate());
    node.will_rebind(Ok(vec![running(&attempt)]));
    let renewals = node.will_hold_the_renewals();
    let session = registered_session(&node).await;
    session
        .send(heartbeat_reporting(&attempt, "most of it"))
        .await;
    deadlines.asked_at_least(1).await;
    until_the_session_waits().await;
    assert_eq!(
        node.asked().passes,
        vec![vec![ReportedAttempt {
            attempt: attempt.clone(),
            progress: Some(the_report_drawn_first("most of it")),
        }]],
        "the pass reached the Backend while the renewal was held"
    );

    deadlines.end(0);
    until_the_session_waits().await;
    session.send(heartbeat_naming(&attempt)).await;
    until_the_session_waits().await;

    assert_eq!(
        node.asked().passes[1],
        vec![ReportedAttempt {
            attempt,
            progress: None
        }],
        "the Backend answered the pass, so its report is not sent again"
    );
    renewals.open_one();
}

#[tokio::test(start_paused = true)]
async fn the_deadline_of_a_heartbeat_step_is_a_wait_of_the_session_that_asked_for_it() {
    let (node, deadlines) = node_with_heartbeat_deadlines();
    let mut session = registered_session(&node).await;

    session
        .send(heartbeat_naming(&attempt_of(CallId::generate())))
        .await;
    deadlines.asked_at_least(1).await;
    a_heartbeat_ack(&session.next_frame().await);

    assert_eq!(
        deadlines.instances(),
        vec![responder_instance().session_id.to_string()]
    );
    session.hang_up();
    assert!(session.ended().await);
}

#[tokio::test(start_paused = true)]
async fn a_heartbeat_the_backend_answers_as_its_deadline_comes_is_acknowledged_not_given_up() {
    let (node, deadlines) = node_with_heartbeat_deadlines();
    let attempt = attempt_of(CallId::generate());
    node.will_rebind(Ok(vec![running(&attempt)]));
    let heartbeats = node.will_hold_the_heartbeats();
    let mut session = registered_session(&node).await;
    session.send(heartbeat_naming(&attempt)).await;
    deadlines.asked_at_least(1).await;

    heartbeats.open_one();
    deadlines.end(0);

    assert_eq!(
        the_attempts_a_heartbeat_ack_names(&session.next_frame().await),
        vec![Some(wire_attempt(&attempt))],
        "an answer the step has in hand when the deadline comes is the answer of the step"
    );
}

#[tokio::test(start_paused = true)]
async fn a_heartbeat_that_names_an_attempt_waits_for_the_result_of_it_read_before() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_complete(Ok(()));
    let completions = node.will_hold_the_completions();
    let mut session = registered_session(&node).await;
    session
        .send(session_frame_of_result(&attempt, b"done".to_vec()))
        .await;
    node.until_completions(1).await;

    session.send(heartbeat_naming(&attempt)).await;
    until_the_session_waits().await;
    assert_eq!(
        node.asked().rebound,
        Vec::<Vec<ReportedAttempt>>::new(),
        "the progress of an attempt is not sent while its result is being recorded"
    );
    completions.open_one();

    assert_eq!(session.next_frame().await.frame, Some(accepted(&attempt)));
    a_heartbeat_ack(&session.next_frame().await);
    assert_eq!(node.asked().rebound.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn the_result_of_an_attempt_waits_for_the_heartbeat_that_names_it_read_before() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_complete(Ok(()));
    let heartbeats = node.will_hold_the_heartbeats();
    let mut session = registered_session(&node).await;
    session.send(heartbeat_naming(&attempt)).await;
    until_the_session_waits().await;
    assert_eq!(node.asked().rebound.len(), 1);

    session
        .send(session_frame_of_result(&attempt, b"done".to_vec()))
        .await;
    until_the_session_waits().await;
    assert_eq!(
        node.asked().completed.len(),
        0,
        "the result is not recorded while the progress read before it is being sent"
    );
    heartbeats.open_one();

    a_heartbeat_ack(&session.next_frame().await);
    assert_eq!(session.next_frame().await.frame, Some(accepted(&attempt)));
}

#[tokio::test(start_paused = true)]
async fn a_result_is_booked_in_the_session_before_its_acknowledgement_is_written() {
    let node = FakeNode::new();
    let sent = FRAME_BUFFER + 1;
    for _ in 0..sent {
        node.will_complete(Ok(()));
    }
    let mut session = registered_session(&node).await;

    for _ in 0..sent {
        session
            .send(session_frame_of_result(
                &attempt_of(CallId::generate()),
                b"done".to_vec(),
            ))
            .await;
    }
    until_the_session_waits().await;

    assert_eq!(
        node.asked().booked_results.len(),
        sent,
        "the last acknowledgement does not fit the stream that nothing reads, and its result was booked before it was written"
    );
    session.hang_up();
}

#[tokio::test(start_paused = true)]
async fn a_stop_kept_for_the_claims_in_flight_is_told_once_after_they_are_booked_and_then_dropped()
{
    let node = FakeNode::new();
    let foreign = attempt_of(CallId::generate());
    node.will_register(Ok(registration()))
        .will_register(Ok(billing_registered()));
    let mut session = open_session(&node, hello(), &[]).await;
    session.welcome().await;
    session
        .send(session_frame(Client::Register(register())))
        .await;
    session
        .send(session_frame(Client::Register(billing_register())))
        .await;
    session.next_frame().await;
    session.next_frame().await;
    let claims = node.will_hold_the_claims();
    session.send(grant_of(&reg_id(), 1)).await;
    session.send(grant_of(&billing_reg_id(), 1)).await;
    node.until_claims(2).await;

    node.stop_notices().publish(stop_notice(&foreign, "CANCEL"));
    until_the_session_waits().await;
    claims.open_one();
    until_the_session_waits().await;
    assert_eq!(
        node.asked().stopped,
        vec![foreign.clone()],
        "one claim is booked and the other still in flight: the notice waits for it"
    );
    claims.open_one();
    until_the_session_waits().await;

    assert_eq!(
        node.asked().stopped,
        vec![foreign.clone(), foreign],
        "told once more after the claims that were in flight when it arrived were booked, and then dropped"
    );
    session.send(grant_of(&reg_id(), 1)).await;
    until_the_session_waits().await;
    claims.open_one();
    until_the_session_waits().await;
    assert_eq!(
        node.asked().stopped.len(),
        2,
        "a later claim replays nothing"
    );
    session.hang_up();
}

fn streaming_claim(call_id: CallId, pattern: ExchangePattern) -> Invocation {
    Invocation {
        exchange_pattern: pattern,
        ..claimed(attempt_of(call_id))
    }
}

fn read_stream(first_item: Option<&'static [u8]>) -> InvocationStream {
    InvocationStream {
        window_items: 4,
        window_bytes: 100,
        max_item_bytes: 20,
        max_items: Some(9),
        initial_credits: 2,
        initial_credit_bytes: 30,
        first_item: first_item.map(|item| item.to_vec().into()),
        down_judge: None,
    }
}

#[tokio::test(start_paused = true)]
async fn an_invocation_of_a_streaming_call_is_sent_with_what_the_node_read_of_its_streams() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    node.will_claim(Ok(vec![streaming_claim(call_id, ExchangePattern::Channel)]));
    node.will_declare_stream(call_id, read_stream(Some(b"item one")));
    let mut session = session_listing(&node, &["streams"]).await;

    session.send(grant(1)).await;

    let invocation = next_invocation(&mut session).await;
    assert_eq!(
        (
            invocation.exchange_pattern(),
            invocation.payload,
            invocation.initial_credits,
            invocation.initial_credit_bytes,
            invocation.stream,
        ),
        (
            ExchangePattern::Channel,
            Some(b"item one".to_vec()),
            2,
            30,
            Some(wire::StreamLimits {
                window_items: 4,
                window_bytes: 100,
                max_item_bytes: 20,
                max_items: 9,
            }),
        )
    );
    assert_eq!(node.asked().streamed, vec![call_id]);
}

#[tokio::test(start_paused = true)]
async fn a_streaming_call_whose_streams_the_node_cannot_read_is_not_sent_and_the_next_invocation_is()
 {
    let node = FakeNode::new();
    let unreadable = CallId::generate();
    let readable = CallId::generate();
    node.will_claim(Ok(vec![
        streaming_claim(unreadable, ExchangePattern::RequestStream),
        streaming_claim(readable, ExchangePattern::RequestStream),
    ]));
    node.will_not_read_the_streams_of(unreadable);
    node.will_declare_stream(readable, read_stream(None));
    let mut session = session_listing(&node, &["streams"]).await;

    session.send(grant(2)).await;

    let invocation = next_invocation(&mut session).await;
    assert_eq!(
        invocation.r#ref,
        Some(wire_attempt(&attempt_of(readable))),
        "the invocation the node could not read is skipped, the next one is sent"
    );
    assert_eq!(node.asked().streamed, vec![unreadable, readable]);
}

#[tokio::test(start_paused = true)]
async fn an_invocation_of_a_unary_call_is_sent_with_no_stream() {
    let node = FakeNode::new();
    node.will_claim(Ok(vec![claimed(attempt_of(CallId::generate()))]));
    let mut session = session_listing(&node, &["resume"]).await;

    session.send(grant(1)).await;

    let invocation = next_invocation(&mut session).await;
    assert_eq!(
        (
            invocation.initial_credits,
            invocation.initial_credit_bytes,
            invocation.stream
        ),
        (0, 0, None)
    );
}

#[tokio::test(start_paused = true)]
async fn an_invocation_is_sent_as_the_node_opened_it() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let sealed = Invocation {
        payload: b"the sealed request".to_vec().into(),
        ..claimed(attempt_of(call_id))
    };
    let opened = Invocation {
        payload: b"the opened request".to_vec().into(),
        forwarded_token: Some(ForwardedToken::new(b"the opened token".to_vec().into())),
        ..sealed.clone()
    };
    node.will_claim(Ok(vec![sealed]));
    node.will_open(call_id, Ok(opened));
    let mut session = session_listing(&node, &["resume"]).await;

    session.send(grant(1)).await;

    let invocation = next_invocation(&mut session).await;
    assert_eq!(
        (invocation.payload, invocation.forwarded_token),
        (
            Some(b"the opened request".to_vec()),
            "the opened token".to_owned()
        )
    );
    assert_eq!(node.asked().opened, vec![call_id]);
}

#[tokio::test(start_paused = true)]
async fn an_invocation_the_node_cannot_open_is_not_sent_and_the_next_invocation_is() {
    let node = FakeNode::new();
    let unopenable = CallId::generate();
    let openable = CallId::generate();
    node.will_claim(Ok(vec![
        claimed(attempt_of(unopenable)),
        claimed(attempt_of(openable)),
    ]));
    node.will_open(
        unopenable,
        Err(NotDelivered::Ended(Undeliverable::KeyUnavailable)),
    );
    let mut session = session_listing(&node, &["resume"]).await;

    session.send(grant(2)).await;

    let invocation = next_invocation(&mut session).await;
    assert_eq!(
        invocation.r#ref,
        Some(wire_attempt(&attempt_of(openable))),
        "the invocation whose payloads cannot be opened is skipped, the next one is sent"
    );
    assert_eq!(node.asked().opened, vec![unopenable, openable]);
    assert_eq!(
        node.asked().streamed,
        vec![openable],
        "nothing else is read of a call that is not delivered"
    );
}

#[tokio::test(start_paused = true)]
async fn delivery_continues_while_another_invocations_opening_waits_for_a_key() {
    let node = FakeNode::new();
    let waiting = CallId::generate();
    let ready = CallId::generate();
    node.will_claim(Ok(vec![
        claimed(attempt_of(waiting)),
        claimed(attempt_of(ready)),
    ]));
    let key = node.will_hold_the_opening_of(waiting);
    let mut session = session_listing(&node, &["resume"]).await;

    session.send(grant(2)).await;

    let delivered = next_invocation(&mut session).await;
    assert_eq!(
        delivered.r#ref,
        Some(wire_attempt(&attempt_of(ready))),
        "the invocation behind the one whose key is awaited is delivered"
    );
    assert_eq!(
        node.asked().opened,
        vec![waiting, ready],
        "the opening that waits was asked first and has not ended"
    );
    session
        .send(session_frame(Client::Heartbeat(Heartbeat {
            in_flight: Vec::new(),
        })))
        .await;
    assert!(
        matches!(
            session.next_frame().await.frame,
            Some(Server::HeartbeatAck(_))
        ),
        "the Session reads frames and heartbeats while the opening waits"
    );

    key.open();

    let late = next_invocation(&mut session).await;
    assert_eq!(
        late.r#ref,
        Some(wire_attempt(&attempt_of(waiting))),
        "the invocation whose key came is delivered once it did"
    );
}

#[tokio::test(start_paused = true)]
async fn a_registration_is_given_up_only_after_the_invocation_whose_opening_waits_is_written() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let attempt = attempt_of(call_id);
    node.will_claim(Ok(vec![claimed(attempt.clone())]));
    let key = node.will_hold_the_opening_of(call_id);
    let mut session = session_listing(&node, &["resume"]).await;
    session.send(grant(1)).await;
    node.until_openings(1).await;

    session
        .send(session_frame(Client::Deregister(Deregister {
            reg_id: reg_id().to_string(),
        })))
        .await;
    until_the_session_waits().await;

    assert_eq!(
        node.asked().deregistered,
        Vec::<RegId>::new(),
        "the registration is not given up while an invocation it took waits to be written"
    );
    key.open();
    let delivered = next_invocation(&mut session).await;
    assert_eq!(delivered.r#ref, Some(wire_attempt(&attempt)));
    session.hang_up();
    assert!(session.ended().await);
    assert_eq!(
        node.asked().deregistered,
        vec![reg_id()],
        "and it is given up once the invocation is written"
    );
}

#[tokio::test(start_paused = true)]
async fn a_streaming_invocation_opened_while_the_node_drains_is_given_the_drain_grace_and_not_interrupted()
 {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let attempt = attempt_of(call_id);
    node.will_declare_stream(call_id, read_stream(None));
    node.will_claim(Ok(vec![streaming_claim(call_id, ExchangePattern::Channel)]));
    let key = node.will_hold_the_opening_of(call_id);
    let mut session = session_listing(&node, &["streams", "resume"]).await;
    session.send(grant(1)).await;
    node.until_openings(1).await;

    node.drain();
    until_the_session_waits().await;
    key.open();

    let delivered = next_invocation(&mut session).await;
    assert_eq!(delivered.r#ref, Some(wire_attempt(&attempt)));
    until_the_session_waits().await;
    assert_eq!(
        node.asked().interrupted,
        Vec::<CallId>::new(),
        "the stream the Session was opening when the node began to drain is given the drain grace, not ended"
    );
}

#[tokio::test(start_paused = true)]
async fn a_session_claims_and_delivers_again_while_an_opening_waits_for_a_key() {
    let node = FakeNode::new();
    let waiting = CallId::generate();
    let later = CallId::generate();
    node.will_claim(Ok(vec![claimed(attempt_of(waiting))]))
        .will_claim(Ok(vec![claimed(attempt_of(later))]));
    let key = node.will_hold_the_opening_of(waiting);
    let mut session = session_listing(&node, &["resume"]).await;

    session.send(grant(1)).await;
    node.until_claims(1).await;
    session.send(grant(1)).await;

    let delivered = next_invocation(&mut session).await;
    assert_eq!(
        delivered.r#ref,
        Some(wire_attempt(&attempt_of(later))),
        "a claim made while an opening waits is delivered"
    );
    assert_eq!(node.asked().claimed.len(), 2);
    key.open();
    next_invocation(&mut session).await;
}

#[tokio::test(start_paused = true)]
async fn a_stop_that_arrives_while_the_invocations_opening_waits_is_told_after_the_invocation_and_not_before()
 {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let attempt = attempt_of(call_id);
    node.will_claim(Ok(vec![claimed(attempt.clone())]));
    node.will_stop(Ok(Some((
        attempt.clone(),
        AttemptState::CancelRequested {
            reason: "CANCEL".to_owned(),
        },
    ))));
    let key = node.will_hold_the_opening_of(call_id);
    let mut session = session_listing(&node, &["resume"]).await;
    session.send(grant(1)).await;
    node.until_openings(1).await;

    node.stop_notices().publish(stop_notice(&attempt, "CANCEL"));
    until_the_session_waits().await;

    assert_eq!(
        node.asked().stopped,
        Vec::<AttemptRef>::new(),
        "the Responder holds no attempt yet, so the stop is kept and not asked of the Session"
    );
    key.open();
    let delivered = next_invocation(&mut session).await;
    assert_eq!(delivered.r#ref, Some(wire_attempt(&attempt)));
    let Some(Server::Cancel(cancel)) = session.next_frame().await.frame else {
        panic!("a CancelInvocation after the invocation");
    };
    assert_eq!(
        cancel,
        wire::CancelInvocation {
            r#ref: Some(wire_attempt(&attempt)),
            reason: "CANCEL".to_owned(),
        }
    );
    assert_eq!(
        node.asked().stopped,
        vec![attempt],
        "asked once, after the invocation was written"
    );
}

#[tokio::test(start_paused = true)]
async fn a_stop_kept_for_an_opening_that_ends_undelivered_is_dropped() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let attempt = attempt_of(call_id);
    node.will_claim(Ok(vec![claimed(attempt.clone())]));
    node.will_open(
        call_id,
        Err(NotDelivered::Ended(Undeliverable::KeyUnavailable)),
    );
    let key = node.will_hold_the_opening_of(call_id);
    let mut session = session_listing(&node, &["resume"]).await;
    session.send(grant(1)).await;
    node.until_openings(1).await;
    node.stop_notices().publish(stop_notice(&attempt, "CANCEL"));
    until_the_session_waits().await;

    key.open();
    until_the_session_waits().await;

    assert_eq!(
        node.asked().stopped,
        Vec::<AttemptRef>::new(),
        "an invocation never sent has no cancel to follow it"
    );
    session.hang_up();
}

#[tokio::test(start_paused = true)]
async fn more_openings_that_wait_than_a_session_has_steps_do_not_stop_it_reading_frames() {
    let node = FakeNode::new();
    node.will_register(Ok(registered_with_room_for(
        u32::try_from(STEPS_IN_FLIGHT + 2).expect("a few"),
    )));
    let mut session = open_session(&node, hello_listing(&["resume"]), &[]).await;
    session.welcome().await;
    session
        .send(session_frame(Client::Register(register())))
        .await;
    session.next_frame().await;
    let mut keys = Vec::new();
    for held in 1..=STEPS_IN_FLIGHT + 1 {
        let call_id = CallId::generate();
        node.will_claim(Ok(vec![claimed(attempt_of(call_id))]));
        keys.push(node.will_hold_the_opening_of(call_id));
        session.send(grant(1)).await;
        node.until_openings(held).await;
    }

    session
        .send(session_frame(Client::Heartbeat(Heartbeat {
            in_flight: Vec::new(),
        })))
        .await;

    assert!(
        matches!(
            session.next_frame().await.frame,
            Some(Server::HeartbeatAck(_))
        ),
        "{} openings wait and the Session reads and answers a heartbeat",
        keys.len()
    );
    for key in &keys {
        key.open();
    }
    for _ in &keys {
        next_invocation(&mut session).await;
    }
}

#[tokio::test(start_paused = true)]
async fn drained_is_sent_only_after_the_invocation_whose_opening_waited_was_written() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    node.will_claim(Ok(vec![claimed(attempt_of(call_id))]));
    let key = node.will_hold_the_opening_of(call_id);
    let mut session = acknowledged_session(&node).await;
    session.send(grant(1)).await;
    node.until_openings(1).await;

    session.send(drain()).await;
    until_the_session_waits().await;
    key.open();

    next_invocation(&mut session).await;
    assert_eq!(
        session.next_frame().await,
        drained(),
        "Drained promises every claimed invocation was sent, and follows the one that waited for its key"
    );
}

/// A Session that holds one registration with room for eight invocations and was sent one invocation for each
/// of the calls, streaming as the pattern says.
async fn streaming_session(
    node: &FakeNode,
    calls: &[(CallId, ExchangePattern)],
) -> ResponderSession {
    streaming_session_of(node, calls, read_stream(None)).await
}

/// As [`streaming_session`], each streaming call read as `stream`.
async fn streaming_session_of(
    node: &FakeNode,
    calls: &[(CallId, ExchangePattern)],
    stream: InvocationStream,
) -> ResponderSession {
    for (call_id, pattern) in calls {
        if *pattern != ExchangePattern::RequestResponse {
            node.will_declare_stream(*call_id, stream.clone());
        }
    }
    node.will_claim(Ok(calls
        .iter()
        .map(|(call_id, pattern)| streaming_claim(*call_id, *pattern))
        .collect()));
    node.will_register(Ok(registered_with_room_for(8)));
    let mut session = open_session(node, hello_listing(&["streams"]), &[]).await;
    session.welcome().await;
    session
        .send(session_frame(Client::Register(register())))
        .await;
    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::Registered(_))
    ));
    session
        .send(grant(u32::try_from(calls.len()).expect("a few calls")))
        .await;
    for _ in calls {
        next_invocation(&mut session).await;
    }
    session
}

fn stream_item(call_id: CallId, seq: u64, payload: &str) -> wire::SessionClientFrame {
    session_frame(Client::Item(SessionItem {
        r#ref: Some(wire_attempt(&attempt_of(call_id))),
        seq,
        payload: payload.as_bytes().to_vec(),
    }))
}

fn stream_half_close(call_id: CallId, seq: u64) -> wire::SessionClientFrame {
    session_frame(Client::HalfClose(SessionHalfClose {
        r#ref: Some(wire_attempt(&attempt_of(call_id))),
        seq,
    }))
}

fn stream_credits(call_id: CallId, items: u32, bytes: u64) -> wire::SessionClientFrame {
    session_frame(Client::StreamCredits(SessionCredits {
        r#ref: Some(wire_attempt(&attempt_of(call_id))),
        items,
        bytes,
    }))
}

/// A stream frame for the attempt of a call.
type FrameOf = fn(CallId) -> wire::SessionClientFrame;

fn down_item(call_id: CallId, seq: u64, payload: &str) -> ChannelWrite {
    ChannelWrite::Item {
        channel: ChannelWriter::down(place_of(&streaming_claim(
            call_id,
            ExchangePattern::Channel,
        ))),
        seq,
        payload: payload.as_bytes().to_vec(),
    }
}

#[tokio::test(start_paused = true)]
async fn the_items_and_the_half_close_of_a_responder_are_written_to_the_down_channel_as_it_numbered_them()
 {
    for pattern in [ExchangePattern::RequestStream, ExchangePattern::Channel] {
        let node = FakeNode::new();
        let call_id = CallId::generate();
        let session = streaming_session(&node, &[(call_id, pattern)]).await;

        session.send(stream_item(call_id, 1, "first")).await;
        session.send(stream_item(call_id, 2, "second")).await;
        session.send(stream_half_close(call_id, 3)).await;
        node.until_writes(3).await;

        assert_eq!(
            node.asked().written,
            [
                down_item(call_id, 1, "first"),
                down_item(call_id, 2, "second"),
                ChannelWrite::End {
                    channel: ChannelWriter::down(place_of(&streaming_claim(
                        call_id,
                        ExchangePattern::Channel
                    ))),
                    seq: 3
                }
            ],
            "{pattern:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn the_items_of_one_attempt_are_written_through_one_writer_so_a_resend_finds_what_was_sealed()
{
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let other = CallId::generate();
    let session = streaming_session(
        &node,
        &[
            (call_id, ExchangePattern::Channel),
            (other, ExchangePattern::Channel),
        ],
    )
    .await;

    session.send(stream_item(call_id, 1, "first")).await;
    session.send(stream_item(call_id, 1, "first")).await;
    session.send(stream_item(other, 1, "elsewhere")).await;
    node.until_writes(3).await;

    let written = node.asked().written.clone();
    let channels_of = |wanted: &str| -> Vec<ChannelWriter> {
        written
            .iter()
            .filter_map(|write| match write {
                ChannelWrite::Item {
                    channel, payload, ..
                } if payload == wanted.as_bytes() => Some(channel.clone()),
                ChannelWrite::Item { .. }
                | ChannelWrite::End { .. }
                | ChannelWrite::Grant { .. } => None,
            })
            .collect()
    };
    let (of_the_attempt, of_the_other) = (channels_of("first"), channels_of("elsewhere"));
    assert_eq!((of_the_attempt.len(), of_the_other.len()), (2, 1));
    assert!(
        of_the_attempt[0].shares_item_memory(&of_the_attempt[1]),
        "the two writes of one attempt go through one writer"
    );
    assert!(
        !of_the_attempt[0].shares_item_memory(&of_the_other[0]),
        "another attempt has a writer of its own"
    );
}

#[tokio::test(start_paused = true)]
async fn the_credits_of_a_responder_are_granted_on_the_up_channel() {
    for pattern in [ExchangePattern::StreamRequest, ExchangePattern::Channel] {
        let node = FakeNode::new();
        let call_id = CallId::generate();
        let session = streaming_session(&node, &[(call_id, pattern)]).await;

        session.send(stream_credits(call_id, 6, 2_048)).await;
        node.until_writes(1).await;

        assert_eq!(
            node.asked().written,
            [ChannelWrite::Grant {
                grants: ChannelGrants::up(call_id),
                items: 6,
                bytes: 2_048
            }],
            "{pattern:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_grant_the_backend_refused_is_granted_again_at_the_next_poll_of_the_stream_and_no_more_than_once()
 {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    node.will_refuse_a_write(WriteRefused::Backend(BackendError::NotExecuted {
        source: "the Backend is unavailable".into(),
    }));
    let session = streaming_session(&node, &[(call_id, ExchangePattern::Channel)]).await;

    session.send(stream_credits(call_id, 2, 20)).await;
    node.until_writes(1).await;
    node.until_writes(2).await;
    tokio::time::sleep(Duration::from_secs(5)).await;

    assert_eq!(
        node.asked().written,
        [
            ChannelWrite::Grant {
                grants: ChannelGrants::up(call_id),
                items: 2,
                bytes: 20
            },
            ChannelWrite::Grant {
                grants: ChannelGrants::up(call_id),
                items: 0,
                bytes: 0
            }
        ],
        "the credits the Responder is waiting on are granted again, of nothing, once the Backend took them"
    );
}

#[tokio::test(start_paused = true)]
async fn a_stream_frame_for_a_direction_the_pattern_does_not_have_closes_the_session_by_name() {
    let not_served = "the exchange pattern of the call takes no such item, credit or half-close frame from its responder";
    let cases: [(ExchangePattern, FrameOf); 3] = [
        (ExchangePattern::StreamRequest, |call_id| {
            stream_item(call_id, 1, "x")
        }),
        (ExchangePattern::StreamRequest, |call_id| {
            stream_half_close(call_id, 1)
        }),
        (ExchangePattern::RequestStream, |call_id| {
            stream_credits(call_id, 1, 1)
        }),
    ];
    for (pattern, frame) in cases {
        let node = FakeNode::new();
        let call_id = CallId::generate();
        let mut session = streaming_session(&node, &[(call_id, pattern)]).await;

        session.send(frame(call_id)).await;

        assert_eq!(
            refused(&session.closed().await),
            (Code::InvalidArgument, not_served),
            "{pattern:?}"
        );
        assert!(
            node.asked().written.is_empty(),
            "nothing is written for a direction the call lacks: {pattern:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_stream_frame_for_an_attempt_that_is_no_stream_of_the_session_closes_it() {
    let message = "a stream frame names an attempt that is not a stream this Session holds";
    let unary = CallId::generate();
    let never_claimed = CallId::generate();
    for (name, call_id) in [
        ("a unary attempt", unary),
        ("an attempt never claimed", never_claimed),
    ] {
        let node = FakeNode::new();
        let mut session =
            streaming_session(&node, &[(unary, ExchangePattern::RequestResponse)]).await;

        session.send(stream_item(call_id, 1, "x")).await;

        assert_eq!(
            refused(&session.closed().await),
            (Code::InvalidArgument, message),
            "{name}"
        );
        assert!(node.asked().written.is_empty(), "{name}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_stream_frame_read_after_the_result_of_its_attempt_is_for_no_stream() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    node.will_complete(Ok(()));
    let mut session = streaming_session(&node, &[(call_id, ExchangePattern::Channel)]).await;

    session.send(stream_item(call_id, 1, "before")).await;
    session
        .send(session_frame_of_result(
            &attempt_of(call_id),
            b"done".to_vec(),
        ))
        .await;
    assert_eq!(
        session.next_frame().await.frame,
        Some(accepted(&attempt_of(call_id)))
    );
    session.send(stream_item(call_id, 2, "after")).await;

    assert_eq!(
        refused(&session.closed().await),
        (
            Code::InvalidArgument,
            "a stream frame names an attempt that is not a stream this Session holds"
        )
    );
    assert_eq!(node.asked().written, [down_item(call_id, 1, "before")]);
}

#[tokio::test(start_paused = true)]
async fn an_entry_the_channel_refuses_closes_the_session_with_what_the_responder_did() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let mut session = streaming_session(&node, &[(call_id, ExchangePattern::Channel)]).await;
    node.will_refuse_a_write(WriteRefused::NoCredit);

    session.send(stream_item(call_id, 1, "too many")).await;

    assert_eq!(
        refused(&session.closed().await),
        (
            Code::ResourceExhausted,
            "an item was sent beyond the credit granted"
        )
    );
}

#[tokio::test(start_paused = true)]
async fn the_frames_of_one_stream_are_written_one_at_a_time_in_the_order_sent() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let session = streaming_session(&node, &[(call_id, ExchangePattern::Channel)]).await;
    let writes = node.will_hold_the_writes();

    session.send(stream_item(call_id, 1, "first")).await;
    session.send(stream_item(call_id, 2, "second")).await;
    session.send(stream_half_close(call_id, 3)).await;
    node.until_writes(1).await;
    until_the_session_waits().await;
    assert_eq!(
        node.asked().written,
        [down_item(call_id, 1, "first")],
        "the second item waits for the answer of the first"
    );
    writes.open_one();
    node.until_writes(2).await;
    writes.open_one();
    node.until_writes(3).await;
    writes.open_one();

    assert_eq!(
        node.asked().written,
        [
            down_item(call_id, 1, "first"),
            down_item(call_id, 2, "second"),
            ChannelWrite::End {
                channel: ChannelWriter::down(place_of(&streaming_claim(
                    call_id,
                    ExchangePattern::Channel
                ))),
                seq: 3
            }
        ]
    );
    assert_eq!(node.asked().overlapped_writes, 0);
}

#[tokio::test(start_paused = true)]
async fn the_streams_of_two_attempts_are_written_at_once() {
    let node = FakeNode::new();
    let first = CallId::generate();
    let second = CallId::generate();
    let session = streaming_session(
        &node,
        &[
            (first, ExchangePattern::Channel),
            (second, ExchangePattern::Channel),
        ],
    )
    .await;
    let _writes = node.will_hold_the_writes();

    session.send(stream_item(first, 1, "of the first")).await;
    session.send(stream_item(second, 1, "of the second")).await;
    node.until_writes(2).await;

    assert_eq!(
        node.asked().overlapped_writes,
        1,
        "the second stream's write began while the first stream's was still held"
    );
}

#[tokio::test(start_paused = true)]
async fn a_result_waits_for_the_stream_frames_read_before_it() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    node.will_complete(Ok(()));
    let mut session = streaming_session(&node, &[(call_id, ExchangePattern::Channel)]).await;
    let writes = node.will_hold_the_writes();

    session.send(stream_item(call_id, 1, "last")).await;
    session
        .send(session_frame_of_result(
            &attempt_of(call_id),
            b"done".to_vec(),
        ))
        .await;
    node.until_writes(1).await;
    until_the_session_waits().await;
    assert!(
        node.asked().completed.is_empty(),
        "the result is not recorded while the item before it is being written"
    );
    writes.open_one();

    assert_eq!(
        session.next_frame().await.frame,
        Some(accepted(&attempt_of(call_id)))
    );
    assert_eq!(node.asked().written, [down_item(call_id, 1, "last")]);
    assert_eq!(node.asked().completed.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn streams_held_open_in_every_stream_slot_leave_results_and_heartbeats_their_own() {
    let node = FakeNode::new();
    node.will_complete(Ok(()));
    let streams: Vec<CallId> = (0..=STREAM_STEPS_IN_FLIGHT)
        .map(|_| CallId::generate())
        .collect();
    let unary = CallId::generate();
    let mut calls: Vec<(CallId, ExchangePattern)> = streams
        .iter()
        .map(|call_id| (*call_id, ExchangePattern::Channel))
        .collect();
    calls.push((unary, ExchangePattern::RequestResponse));
    let mut session = streaming_session(&node, &calls).await;
    let _writes = node.will_hold_the_writes();

    for call_id in &streams {
        session.send(stream_item(*call_id, 1, "held")).await;
    }
    node.until_writes(STREAM_STEPS_IN_FLIGHT).await;
    until_the_session_waits().await;
    assert_eq!(
        node.asked().written.len(),
        STREAM_STEPS_IN_FLIGHT,
        "the stream beyond the bound waits for a slot of the streams"
    );

    session.send(heartbeat()).await;
    a_heartbeat_ack(&session.next_frame().await);
    session
        .send(session_frame_of_result(
            &attempt_of(unary),
            b"done".to_vec(),
        ))
        .await;

    assert_eq!(
        session.next_frame().await.frame,
        Some(accepted(&attempt_of(unary))),
        "a result is recorded and acknowledged while every stream slot is held"
    );
    assert_eq!(
        node.asked().written.len(),
        STREAM_STEPS_IN_FLIGHT,
        "and no stream step began meanwhile"
    );
}

#[tokio::test(start_paused = true)]
async fn no_frame_is_read_while_the_parked_frames_of_one_stream_are_at_their_bound() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    node.will_renew_token(Ok(session_token()));
    let mut session = streaming_session(&node, &[(call_id, ExchangePattern::Channel)]).await;
    let writes = node.will_hold_the_writes();
    let items = STREAM_FRAMES_PARKED + 1;

    for seq in 1..=items {
        tokio::time::timeout(
            Duration::from_mins(5),
            session.send(stream_item(
                call_id,
                u64::try_from(seq).expect("few"),
                "held",
            )),
        )
        .await
        .unwrap_or_else(|_| panic!("the Session read only {seq} of the items sent to it"));
    }
    session
        .send(session_frame(Client::Reauth(ReAuth {
            access_token: "the-marker".to_owned(),
        })))
        .await;
    node.until_writes(1).await;
    until_the_session_waits().await;
    assert!(
        node.asked().token_renewals.is_empty(),
        "the marker is not read while one item is in flight and {STREAM_FRAMES_PARKED} wait"
    );

    writes.open_one();

    assert_eq!(
        session.next_frame().await.frame,
        Some(Server::ReauthOk(ReAuthOk {
            expires_at: Some(Timestamp::from(session_token().expires_at())),
        })),
        "the marker is read once one parked frame began"
    );
}

fn entry(seq: u64, payload: &'static str) -> StreamItem {
    StreamItem::Item {
        seq,
        payload: payload.into(),
        charged: u64::try_from(payload.len()).expect("a test payload fits"),
    }
}

fn batch(entries: Vec<StreamItem>, more: bool) -> Batch {
    Batch {
        entries,
        more,
        gap: false,
    }
}

/// A Session holding one streaming attempt, whose node hands the poll of its streams to the test, with the handle
/// that wakes the stream of the call.
struct Forwarding {
    node: FakeNode,
    polls: HandedWait,
    changes: CallChanges,
    call_id: CallId,
    session: ResponderSession,
}

async fn forwarding(pattern: ExchangePattern, first_item: Option<&'static [u8]>) -> Forwarding {
    forwarding_on(handing_the_poll(), pattern, first_item).await
}

/// A node whose reads are held until the gate lets them through, which is installed before any read is asked.
async fn forwarding_holding_reads(pattern: ExchangePattern) -> (Forwarding, ReadGate) {
    let (node, polls) = handing_the_poll();
    let gate = node.will_hold_the_reads();
    (forwarding_on((node, polls), pattern, None).await, gate)
}

fn handing_the_poll() -> (FakeNode, HandedWait) {
    let polls = HandedWait::new();
    let node = FakeNode::new().waiting_on(Waits {
        stream_poll: polls.wait(),
        ..Waits::on_runtime()
    });
    (node, polls)
}

async fn forwarding_on(
    (node, polls): (FakeNode, HandedWait),
    pattern: ExchangePattern,
    first_item: Option<&'static [u8]>,
) -> Forwarding {
    node.will_complete(Ok(()));
    let call_id = CallId::generate();
    let changes = node.will_watch(call_id);
    node.will_declare_stream(call_id, read_stream(first_item));
    node.will_claim(Ok(vec![streaming_claim(call_id, pattern)]));
    node.will_register(Ok(registered_with_room_for(8)));
    let mut session = open_session(&node, hello_listing(&["streams"]), &[]).await;
    session.welcome().await;
    session
        .send(session_frame(Client::Register(register())))
        .await;
    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::Registered(_))
    ));
    session.send(grant(1)).await;
    next_invocation(&mut session).await;
    Forwarding {
        node,
        polls,
        changes,
        call_id,
        session,
    }
}

impl Forwarding {
    fn item_frame(&self, seq: u64, payload: &str) -> Server {
        Server::Item(SessionItem {
            r#ref: Some(wire_attempt(&attempt_of(self.call_id))),
            seq,
            payload: payload.as_bytes().to_vec(),
        })
    }

    fn credits_frame(&self, items: u32, bytes: u64) -> Server {
        Server::StreamCredits(SessionCredits {
            r#ref: Some(wire_attempt(&attempt_of(self.call_id))),
            items,
            bytes,
        })
    }
}

#[tokio::test(start_paused = true)]
async fn the_reader_of_up_starts_where_the_invocation_left_item_one() {
    for (first_item, from_seq) in [(None, 1), (Some(&b"one"[..]), 2)] {
        let call = forwarding(ExchangePattern::Channel, first_item).await;

        call.node.until_reads(1).await;

        assert_eq!(
            call.node.asked().read[0],
            ChannelReader::up(
                place_of(&streaming_claim(call.call_id, ExchangePattern::Channel)),
                from_seq
            ),
            "{first_item:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn an_item_the_caller_wrote_is_sent_to_the_responder_when_the_stream_is_woken() {
    for pattern in [ExchangePattern::StreamRequest, ExchangePattern::Channel] {
        let mut call = forwarding(pattern, None).await;
        call.node.until_reads(1).await;
        call.node
            .will_read(batch(vec![entry(1, "a"), entry(2, "b")], false));

        call.changes.stream_active(call.call_id);

        assert_eq!(
            call.session.next_frame().await.frame,
            Some(call.item_frame(1, "a")),
            "{pattern:?}"
        );
        assert_eq!(
            call.session.next_frame().await.frame,
            Some(call.item_frame(2, "b")),
            "{pattern:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_channel_found_with_a_gap_ends_the_call_interrupted_with_seq_gap_after_the_entries_before_it()
 {
    let mut call = forwarding(ExchangePattern::Channel, None).await;
    call.node.until_reads(1).await;
    call.node.will_read(Batch {
        entries: vec![entry(1, "a")],
        more: false,
        gap: true,
    });

    call.changes.stream_active(call.call_id);

    assert_eq!(
        call.session.next_frame().await.frame,
        Some(call.item_frame(1, "a")),
        "what was read before the gap is forwarded"
    );
    call.node.until_interrupts(1).await;
    assert_eq!(call.node.asked().interrupted, vec![call.call_id]);
    assert_eq!(call.node.asked().interrupt_details, vec![Some("SEQ_GAP")]);
}

#[tokio::test(start_paused = true)]
async fn an_interruption_for_a_gap_the_node_failed_to_take_is_asked_again_at_the_next_claim_tick_until_it_is_taken()
 {
    let mut call = forwarding(ExchangePattern::Channel, None).await;
    call.node.until_reads(1).await;
    call.node.will_fail_interrupts(2);
    call.node.will_read(Batch {
        entries: vec![entry(1, "a")],
        more: false,
        gap: true,
    });

    call.changes.stream_active(call.call_id);

    assert_eq!(
        call.session.next_frame().await.frame,
        Some(call.item_frame(1, "a"))
    );
    call.node.until_interrupts(1).await;
    for asked in 2..=3 {
        tokio::time::advance(
            ostrel_config::HousekeepingConfig::default()
                .poll_interval
                .as_duration(),
        )
        .await;
        call.node.until_interrupts(asked).await;
    }
    tokio::time::advance(
        ostrel_config::HousekeepingConfig::default()
            .poll_interval
            .as_duration()
            * 3,
    )
    .await;
    tokio::task::yield_now().await;
    assert_eq!(
        call.node.asked().interrupt_details,
        vec![Some("SEQ_GAP"); 3],
        "the interruption is asked again while the node fails it, with its detail code, and no more once it took it"
    );
}

#[tokio::test(start_paused = true)]
async fn an_item_the_caller_wrote_is_sent_to_the_responder_when_the_poll_comes_due() {
    let mut call = forwarding(ExchangePattern::Channel, None).await;
    call.node.until_reads(1).await;
    call.polls.asked_at_least(1).await;
    call.node.will_read(batch(vec![entry(1, "a")], false));

    call.polls.end(0);

    assert_eq!(
        call.session.next_frame().await.frame,
        Some(call.item_frame(1, "a"))
    );
    assert_eq!(
        call.polls.asked_at_least(2).await,
        vec![Duration::from_millis(200), Duration::from_millis(200)]
    );
    assert_eq!(
        call.polls.instances(),
        vec![format!("{}/responder", call.call_id)]
    );
}

#[tokio::test(start_paused = true)]
async fn the_end_marker_of_the_caller_is_sent_as_a_half_close_after_its_items() {
    let mut call = forwarding(ExchangePattern::StreamRequest, None).await;
    call.node.until_reads(1).await;
    call.node.will_read(batch(
        vec![entry(1, "a"), StreamItem::End { seq: 2 }],
        false,
    ));

    call.changes.stream_active(call.call_id);

    assert_eq!(
        call.session.next_frame().await.frame,
        Some(call.item_frame(1, "a"))
    );
    assert_eq!(
        call.session.next_frame().await.frame,
        Some(Server::HalfClose(SessionHalfClose {
            r#ref: Some(wire_attempt(&attempt_of(call.call_id))),
            seq: 2
        }))
    );
}

#[tokio::test(start_paused = true)]
async fn the_credits_the_caller_granted_are_told_to_the_responder() {
    for pattern in [ExchangePattern::RequestStream, ExchangePattern::Channel] {
        let mut call = forwarding(pattern, None).await;
        call.node.until_tells(1).await;
        call.node.will_tell(Forward {
            credits: Some(ToldCredits {
                items: 3,
                bytes: 40,
            }),
            blocked: false,
            closed: false,
        });

        call.changes.stream_active(call.call_id);

        assert_eq!(
            call.session.next_frame().await.frame,
            Some(call.credits_frame(3, 40)),
            "{pattern:?}"
        );
        assert_eq!(
            call.node.asked().told[0],
            CreditForwarder::down(call.call_id, 2, 30).with_item_bound(20),
            "{pattern:?}: the Responder was told the grant of down that its invocation carried, and its largest item is the op's"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_stream_reads_the_channels_its_pattern_has() {
    let call = forwarding(ExchangePattern::RequestStream, None).await;
    call.node.until_tells(1).await;
    assert_eq!(call.node.asked().read, [], "a request-stream has no up");

    let call = forwarding(ExchangePattern::StreamRequest, None).await;
    call.node.until_reads(1).await;
    assert_eq!(call.node.asked().told, [], "a stream-request has no down");
}

#[tokio::test(start_paused = true)]
async fn the_stream_of_an_attempt_is_not_read_after_its_result_was_read() {
    let mut call = forwarding(ExchangePattern::Channel, None).await;
    call.node.until_reads(1).await;
    assert!(call.changes.is_watching());

    call.session
        .send(session_frame_of_result(
            &attempt_of(call.call_id),
            b"done".to_vec(),
        ))
        .await;
    assert_eq!(
        call.session.next_frame().await.frame,
        Some(accepted(&attempt_of(call.call_id)))
    );

    assert!(
        !call.changes.is_watching(),
        "the watch of the stream ends with the stream"
    );
}

#[tokio::test(start_paused = true)]
async fn a_wake_that_came_while_a_pass_was_in_flight_is_followed_by_another_pass() {
    let (mut call, reads) = forwarding_holding_reads(ExchangePattern::Channel).await;
    call.node.until_reads(1).await;
    call.node.will_read(batch(vec![entry(1, "a")], false));

    call.changes.stream_active(call.call_id);
    until_the_session_waits().await;
    assert_eq!(call.node.asked().read.len(), 1, "one pass at a time");
    reads.open_one();
    reads.open_one();

    assert_eq!(
        call.session.next_frame().await.frame,
        Some(call.item_frame(1, "a"))
    );
    call.node.until_reads(2).await;
}

#[tokio::test(start_paused = true)]
async fn passes_held_open_in_every_stream_slot_leave_results_and_heartbeats_their_own() {
    let node = FakeNode::new();
    node.will_complete(Ok(()));
    let streams: Vec<CallId> = (0..=STREAM_STEPS_IN_FLIGHT)
        .map(|_| CallId::generate())
        .collect();
    let unary = CallId::generate();
    let mut calls: Vec<(CallId, ExchangePattern)> = streams
        .iter()
        .map(|call_id| (*call_id, ExchangePattern::StreamRequest))
        .collect();
    calls.push((unary, ExchangePattern::RequestResponse));
    let reads = node.will_hold_the_reads();
    let mut session = streaming_session(&node, &calls).await;

    node.until_reads(STREAM_STEPS_IN_FLIGHT).await;
    until_the_session_waits().await;
    assert_eq!(
        node.asked().read.len(),
        STREAM_STEPS_IN_FLIGHT,
        "the stream beyond the bound waits for a slot of the streams"
    );
    session.send(heartbeat()).await;
    a_heartbeat_ack(&session.next_frame().await);
    session
        .send(session_frame_of_result(
            &attempt_of(unary),
            b"done".to_vec(),
        ))
        .await;

    assert_eq!(
        session.next_frame().await.frame,
        Some(accepted(&attempt_of(unary))),
        "a result is recorded and acknowledged while every stream slot is held"
    );
    assert_eq!(node.asked().read.len(), STREAM_STEPS_IN_FLIGHT);
    reads.open_one();
}

#[tokio::test(start_paused = true)]
async fn each_grant_of_credits_of_a_responder_is_made_on_the_grants_the_last_one_kept() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    node.will_keep_grants(ChannelGrants::down(call_id));
    let session = streaming_session(&node, &[(call_id, ExchangePattern::Channel)]).await;

    session.send(stream_credits(call_id, 1, 10)).await;
    session.send(stream_credits(call_id, 1, 10)).await;
    node.until_writes(2).await;

    assert_eq!(
        node.asked().written,
        [
            ChannelWrite::Grant {
                grants: ChannelGrants::up(call_id),
                items: 1,
                bytes: 10
            },
            ChannelWrite::Grant {
                grants: ChannelGrants::down(call_id),
                items: 1,
                bytes: 10
            }
        ],
        "the second grant is given what the first came back holding, not the grants the stream began with"
    );
}

fn stopped_for(
    call: &Forwarding,
    reason: &str,
) -> (AttemptRef, ostrel_core::stop_notices::StopNotice) {
    let attempt = attempt_of(call.call_id);
    call.node.will_stop(Ok(Some((
        attempt.clone(),
        AttemptState::CancelRequested {
            reason: reason.to_owned(),
        },
    ))));
    let notice = stop_notice(&attempt, reason);
    (attempt, notice)
}

fn cancel_frame(attempt: &AttemptRef, reason: &str) -> Server {
    Server::Cancel(wire::CancelInvocation {
        r#ref: Some(wire_attempt(attempt)),
        reason: reason.to_owned(),
    })
}

fn stream_end_frame(attempt: &AttemptRef, code: wire::OutcomeCode, detail_code: &str) -> Server {
    Server::StreamEnd(wire::StreamEnd {
        r#ref: Some(wire_attempt(attempt)),
        outcome: Some(Outcome {
            code: code.into(),
            detail_code: detail_code.to_owned(),
            call_id: attempt.call_id.to_string(),
            ..Outcome::default()
        }),
    })
}

#[tokio::test(start_paused = true)]
async fn a_stop_of_a_streaming_attempt_is_followed_by_the_end_of_its_stream_with_the_outcome_its_reason_names()
 {
    for (reason, code, detail_code) in [
        (
            "IDLE_TIMEOUT",
            wire::OutcomeCode::DeadlineExceeded,
            "IDLE_TIMEOUT",
        ),
        (
            "STREAM_INTERRUPTED",
            wire::OutcomeCode::StreamInterrupted,
            "",
        ),
        ("DEADLINE", wire::OutcomeCode::DeadlineExceeded, ""),
        (
            "CALLER_DETACHED",
            wire::OutcomeCode::Cancelled,
            "CALLER_DETACHED",
        ),
        ("no longer wanted", wire::OutcomeCode::Cancelled, ""),
        ("REJECTED", wire::OutcomeCode::Rejected, ""),
        ("RESPONDER_FAILED", wire::OutcomeCode::ResponderFailed, ""),
    ] {
        for pattern in [
            ExchangePattern::RequestStream,
            ExchangePattern::StreamRequest,
            ExchangePattern::Channel,
        ] {
            let mut call = forwarding(pattern, None).await;
            let (attempt, notice) = stopped_for(&call, reason);

            call.node.stop_notices().publish(notice);

            assert_eq!(
                call.session.next_frame().await.frame,
                Some(cancel_frame(&attempt, reason)),
                "{reason} {pattern:?}"
            );
            assert_eq!(
                call.session.next_frame().await.frame,
                Some(stream_end_frame(&attempt, code, detail_code)),
                "{reason} {pattern:?}"
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_stop_of_a_unary_attempt_is_followed_by_no_end_of_a_stream() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let mut session =
        streaming_session(&node, &[(call_id, ExchangePattern::RequestResponse)]).await;
    let attempt = attempt_of(call_id);
    node.will_stop(Ok(Some((
        attempt.clone(),
        AttemptState::CancelRequested {
            reason: "STREAM_INTERRUPTED".to_owned(),
        },
    ))));

    node.stop_notices()
        .publish(stop_notice(&attempt, "STREAM_INTERRUPTED"));
    session.send(heartbeat_of_nothing()).await;

    assert_eq!(
        session.next_frame().await.frame,
        Some(cancel_frame(&attempt, "STREAM_INTERRUPTED"))
    );
    assert!(
        matches!(
            session.next_frame().await.frame,
            Some(Server::HeartbeatAck(_))
        ),
        "the next frame the session wrote answers the heartbeat sent after the stop"
    );
}

#[tokio::test(start_paused = true)]
async fn the_end_of_a_stream_is_told_once_however_often_its_attempt_is_told_to_stop() {
    let mut call = forwarding(ExchangePattern::Channel, None).await;
    call.node.until_reads(1).await;
    let (attempt, notice) = stopped_for(&call, "STREAM_INTERRUPTED");
    stopped_for(&call, "no longer wanted");

    call.node.stop_notices().publish(notice);
    call.node
        .stop_notices()
        .publish(stop_notice(&attempt, "no longer wanted"));
    call.session.send(heartbeat_of_nothing()).await;

    assert_eq!(
        call.session.next_frame().await.frame,
        Some(cancel_frame(&attempt, "STREAM_INTERRUPTED"))
    );
    assert_eq!(
        call.session.next_frame().await.frame,
        Some(stream_end_frame(
            &attempt,
            wire::OutcomeCode::StreamInterrupted,
            ""
        ))
    );
    assert_eq!(
        call.session.next_frame().await.frame,
        Some(cancel_frame(&attempt, "no longer wanted"))
    );
    assert!(
        matches!(
            call.session.next_frame().await.frame,
            Some(Server::HeartbeatAck(_))
        ),
        "no second end of the stream comes before the answer to the heartbeat"
    );
}

#[tokio::test(start_paused = true)]
async fn a_stream_that_ended_is_read_no_more_and_its_late_frames_close_nothing() {
    let mut call = forwarding(ExchangePattern::Channel, None).await;
    call.node.until_reads(1).await;
    let (attempt, notice) = stopped_for(&call, "IDLE_TIMEOUT");
    call.node.stop_notices().publish(notice);
    for _told in 0..2 {
        call.session.next_frame().await;
    }

    call.node.will_read(batch(vec![entry(1, "a")], false));
    call.changes.stream_active(call.call_id);
    call.session
        .send(stream_item(call.call_id, 1, "late"))
        .await;
    call.session.send(heartbeat_of_nothing()).await;

    assert!(
        matches!(
            call.session.next_frame().await.frame,
            Some(Server::HeartbeatAck(_))
        ),
        "the first frame after the end of the stream answers the heartbeat: no item, and the session lives"
    );
    assert_eq!(
        call.node.asked().read.len(),
        1,
        "no pass began after the end"
    );
    assert_eq!(
        call.node.asked().written,
        Vec::<ChannelWrite>::new(),
        "the late item of the responder was not written to a channel of a call that ended"
    );
    assert_eq!(attempt.call_id, call.call_id);
}

#[tokio::test(start_paused = true)]
async fn the_end_of_a_stream_follows_the_frames_of_the_pass_that_was_in_flight_when_it_ended() {
    let (mut call, reads) = forwarding_holding_reads(ExchangePattern::Channel).await;
    call.node.until_reads(1).await;
    call.node.will_read(batch(vec![entry(1, "a")], false));
    let (attempt, notice) = stopped_for(&call, "STREAM_INTERRUPTED");

    call.node.stop_notices().publish(notice);
    assert_eq!(
        call.session.next_frame().await.frame,
        Some(cancel_frame(&attempt, "STREAM_INTERRUPTED"))
    );
    reads.open_one();

    assert_eq!(
        call.session.next_frame().await.frame,
        Some(call.item_frame(1, "a")),
        "what the pass read is delivered first"
    );
    assert_eq!(
        call.session.next_frame().await.frame,
        Some(stream_end_frame(
            &attempt,
            wire::OutcomeCode::StreamInterrupted,
            ""
        ))
    );
}

#[tokio::test(start_paused = true)]
async fn a_draining_node_keeps_a_session_that_holds_a_stream_until_the_stream_ends() {
    let mut call = forwarding(ExchangePattern::Channel, None).await;
    call.node.until_reads(1).await;
    call.node.will_read(batch(vec![entry(1, "a")], false));

    call.node.drain();
    call.changes.stream_active(call.call_id);

    assert_eq!(
        call.session.next_frame().await.frame,
        Some(call.item_frame(1, "a")),
        "the items in flight are forwarded during the grace"
    );
    call.session
        .send(session_frame_of_result(
            &attempt_of(call.call_id),
            b"done".to_vec(),
        ))
        .await;
    assert_eq!(
        call.session.next_frame().await.frame,
        Some(accepted(&attempt_of(call.call_id)))
    );
    assert_eq!(
        call.session.next_frame().await,
        go_away(),
        "the session is sent away once its stream is over"
    );
}

#[tokio::test(start_paused = true)]
async fn a_draining_node_claims_nothing_more_for_a_session_that_holds_a_stream() {
    let mut call = forwarding(ExchangePattern::Channel, None).await;
    call.node.until_reads(1).await;
    call.node.drain();
    call.node.will_claim(Ok(vec![streaming_claim(
        CallId::generate(),
        ExchangePattern::Channel,
    )]));

    call.session.send(grant(1)).await;
    call.session
        .send(session_frame_of_result(
            &attempt_of(call.call_id),
            b"done".to_vec(),
        ))
        .await;

    assert_eq!(
        call.session.next_frame().await.frame,
        Some(accepted(&attempt_of(call.call_id))),
        "the first frame after the result is its acknowledgement: no invocation was claimed"
    );
    assert_eq!(call.session.next_frame().await, go_away());
}

#[tokio::test(start_paused = true)]
async fn a_session_that_is_over_interrupts_the_streams_it_still_held() {
    for pattern in [
        ExchangePattern::RequestStream,
        ExchangePattern::StreamRequest,
        ExchangePattern::Channel,
    ] {
        let mut call = forwarding(pattern, None).await;
        call.node
            .until_reads(usize::from(pattern != ExchangePattern::RequestStream))
            .await;

        call.session.hang_up();
        call.node.until_interrupts(1).await;

        assert_eq!(
            call.node.asked().interrupted,
            vec![call.call_id],
            "{pattern:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_session_whose_stream_broke_interrupts_the_streams_it_still_held() {
    let call = forwarding(ExchangePattern::Channel, None).await;
    call.node.until_reads(1).await;

    call.session
        .break_stream(Status::unavailable("broken"))
        .await;
    call.node.until_interrupts(1).await;

    assert_eq!(call.node.asked().interrupted, vec![call.call_id]);
}

#[tokio::test(start_paused = true)]
async fn a_stream_whose_result_was_read_is_not_interrupted_when_its_session_ends() {
    let mut call = forwarding(ExchangePattern::Channel, None).await;
    call.node.until_reads(1).await;
    call.session
        .send(session_frame_of_result(
            &attempt_of(call.call_id),
            b"done".to_vec(),
        ))
        .await;
    assert_eq!(
        call.session.next_frame().await.frame,
        Some(accepted(&attempt_of(call.call_id)))
    );

    call.session.hang_up();
    assert!(call.session.ended().await);

    assert_eq!(call.node.asked().interrupted, Vec::<CallId>::new());
}

#[tokio::test(start_paused = true)]
async fn a_stream_told_to_stop_is_not_interrupted_when_its_session_ends() {
    let mut call = forwarding(ExchangePattern::Channel, None).await;
    call.node.until_reads(1).await;
    let (attempt, notice) = stopped_for(&call, "no longer wanted");
    call.node.stop_notices().publish(notice);
    assert_eq!(
        call.session.next_frame().await.frame,
        Some(cancel_frame(&attempt, "no longer wanted"))
    );
    call.session.next_frame().await;

    call.session.hang_up();
    assert!(call.session.ended().await);

    assert_eq!(call.node.asked().interrupted, Vec::<CallId>::new());
}

#[tokio::test(start_paused = true)]
async fn a_unary_attempt_is_not_interrupted_when_its_session_ends() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let mut session =
        streaming_session(&node, &[(call_id, ExchangePattern::RequestResponse)]).await;

    session.hang_up();
    assert!(session.ended().await);

    assert_eq!(node.asked().interrupted, Vec::<CallId>::new());
}

fn the_backend_failed() -> WriteRefused {
    WriteRefused::Backend(BackendError::Internal {
        source: "the entry store is down".into(),
    })
}

#[tokio::test(start_paused = true)]
async fn an_item_the_backend_failed_to_take_ends_that_stream_and_not_the_session() {
    let node = FakeNode::new();
    let (streamed, other) = (CallId::generate(), CallId::generate());
    let mut session = streaming_session(
        &node,
        &[
            (streamed, ExchangePattern::Channel),
            (other, ExchangePattern::Channel),
        ],
    )
    .await;
    node.will_refuse_a_write(the_backend_failed());

    session.send(stream_item(streamed, 1, "lost")).await;
    node.until_interrupts(1).await;
    session.send(stream_item(other, 1, "kept")).await;
    node.until_writes(2).await;
    session.send(heartbeat_of_nothing()).await;

    assert_eq!(node.asked().interrupted, vec![streamed]);
    assert_eq!(
        session.next_frame().await.frame,
        Some(stream_end_frame(
            &attempt_of(streamed),
            wire::OutcomeCode::StreamInterrupted,
            ""
        ))
    );
    assert!(
        matches!(
            session.next_frame().await.frame,
            Some(Server::HeartbeatAck(_))
        ),
        "the session lives and answers its heartbeat"
    );
    assert_eq!(
        node.asked().written,
        [down_item(streamed, 1, "lost"), down_item(other, 1, "kept")],
        "the other stream's item was written after the failure"
    );
}

#[tokio::test(start_paused = true)]
async fn a_half_close_the_backend_failed_to_take_ends_that_stream_and_not_the_session() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let mut session = streaming_session(&node, &[(call_id, ExchangePattern::Channel)]).await;
    node.will_refuse_a_write(the_backend_failed());

    session.send(stream_half_close(call_id, 1)).await;
    node.until_interrupts(1).await;
    session.send(heartbeat_of_nothing()).await;

    assert_eq!(node.asked().interrupted, vec![call_id]);
    assert_eq!(
        session.next_frame().await.frame,
        Some(stream_end_frame(
            &attempt_of(call_id),
            wire::OutcomeCode::StreamInterrupted,
            ""
        ))
    );
    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::HeartbeatAck(_))
    ));
}

#[tokio::test(start_paused = true)]
async fn an_item_of_a_responder_is_counted_once_it_was_written_and_nothing_else_it_sends_is() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let session = streaming_session(&node, &[(call_id, ExchangePattern::Channel)]).await;

    session.send(stream_item(call_id, 1, "counted")).await;
    node.until_writes(1).await;
    session.send(stream_half_close(call_id, 2)).await;
    node.until_writes(2).await;
    until_the_session_waits().await;

    assert_eq!(
        node.asked().counted,
        vec![(
            "acme.orders.v1.Orders/Create".parse().expect("an op id"),
            ItemDirection::Down
        )],
        "the item, not the half-close"
    );
}

#[tokio::test(start_paused = true)]
async fn an_item_the_channel_refused_is_not_counted_for_a_responder() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let mut session = streaming_session(&node, &[(call_id, ExchangePattern::Channel)]).await;
    node.will_refuse_a_write(WriteRefused::NoCredit);

    session.send(stream_item(call_id, 1, "refused")).await;
    let _closed = session.closed().await;

    assert_eq!(node.asked().counted, Vec::new());
}

#[tokio::test(start_paused = true)]
async fn an_item_the_backend_failed_to_take_is_not_counted_for_a_responder() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let session = streaming_session(&node, &[(call_id, ExchangePattern::Channel)]).await;
    node.will_refuse_a_write(the_backend_failed());

    session.send(stream_item(call_id, 1, "lost")).await;
    node.until_interrupts(1).await;

    assert_eq!(node.asked().counted, Vec::new());
}

/// A Channel whose Responder sends items of at most 7 bytes (an `id` of 5), at most 2 in all.
async fn judging_session(node: &FakeNode, call_id: CallId) -> ResponderSession {
    streaming_session_of(
        node,
        &[(call_id, ExchangePattern::Channel)],
        InvocationStream {
            down_judge: Some(crate::gateway::test_support::item_judge(
                ostrel_core::stream_items::Sender::Responder,
                7,
                Some(2),
                0,
            )),
            ..read_stream(None)
        },
    )
    .await
}

fn encoded_item(id: &str) -> Vec<u8> {
    crate::gateway::test_support::encoded_item(id)
}

fn item_frame_of(call_id: CallId, seq: u64, payload: Vec<u8>) -> wire::SessionClientFrame {
    session_frame(Client::Item(SessionItem {
        r#ref: Some(wire_attempt(&attempt_of(call_id))),
        seq,
        payload,
    }))
}

#[tokio::test(start_paused = true)]
async fn an_item_of_a_responder_over_the_size_limit_ends_the_call_responder_failed_and_is_not_written()
 {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let mut session = judging_session(&node, call_id).await;

    session
        .send(item_frame_of(call_id, 1, encoded_item("abcdef")))
        .await;
    node.until_violations(1).await;
    session.send(heartbeat_of_nothing()).await;

    assert!(
        matches!(
            session.next_frame().await.frame,
            Some(Server::HeartbeatAck(_))
        ),
        "the session lives"
    );
    assert_eq!(
        node.asked().ended_violating,
        vec![(
            call_id,
            Outcome {
                code: wire::OutcomeCode::ResponderFailed.into(),
                detail: "an item of 8 bytes is over the limit of 7 bytes".to_owned(),
                detail_code: "PAYLOAD_TOO_LARGE".to_owned(),
                ..Outcome::default()
            }
        )]
    );
    assert_eq!(node.asked().written, Vec::new(), "nothing was appended");
    assert_eq!(node.asked().counted, Vec::new());
}

#[tokio::test(start_paused = true)]
async fn the_third_item_of_two_from_a_responder_ends_the_call_with_max_items() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let session = judging_session(&node, call_id).await;

    session
        .send(item_frame_of(call_id, 1, encoded_item("ab")))
        .await;
    session
        .send(item_frame_of(call_id, 2, encoded_item("ab")))
        .await;
    session
        .send(item_frame_of(call_id, 3, encoded_item("ab")))
        .await;
    node.until_violations(1).await;
    node.until_writes(2).await;

    assert_eq!(
        node.asked().written.len(),
        2,
        "the two the policy allows, which stay delivered"
    );
    assert_eq!(
        node.asked()
            .ended_violating
            .iter()
            .map(|(call, outcome)| (*call, outcome.code(), outcome.detail_code.clone()))
            .collect::<Vec<_>>(),
        vec![(
            call_id,
            wire::OutcomeCode::ResponderFailed,
            "MAX_ITEMS".to_owned()
        )]
    );
}

#[tokio::test(start_paused = true)]
async fn an_item_of_a_responder_that_does_not_decode_ends_the_call_invalid_response() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let session = judging_session(&node, call_id).await;

    session
        .send(item_frame_of(call_id, 1, vec![0xff, 0xff, 0xff]))
        .await;
    node.until_violations(1).await;

    assert_eq!(
        node.asked()
            .ended_violating
            .iter()
            .map(|(_call, outcome)| outcome.detail_code.clone())
            .collect::<Vec<_>>(),
        vec!["INVALID_RESPONSE".to_owned()]
    );
}

#[tokio::test(start_paused = true)]
async fn a_grant_the_backend_failed_does_not_close_the_session_and_its_streams_go_on() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let session = streaming_session(&node, &[(call_id, ExchangePattern::Channel)]).await;
    node.will_refuse_a_write(WriteRefused::Backend(BackendError::Internal {
        source: "the Backend is down".into(),
    }));

    session.send(stream_credits(call_id, 1, 10)).await;
    session.send(stream_credits(call_id, 2, 10)).await;
    session
        .send(stream_item(call_id, 1, "after the failed grant"))
        .await;
    node.until_writes(3).await;

    assert_eq!(
        node.asked().written[2],
        down_item(call_id, 1, "after the failed grant"),
        "the Session went on reading frames after the grant failed"
    );
}

#[tokio::test(start_paused = true)]
async fn what_a_responder_sends_for_a_stream_after_it_broke_the_policy_is_dropped() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let mut session = judging_session(&node, call_id).await;
    session
        .send(item_frame_of(call_id, 1, encoded_item("abcdef")))
        .await;
    node.until_violations(1).await;

    session
        .send(item_frame_of(call_id, 1, encoded_item("ab")))
        .await;
    session
        .send(item_frame_of(call_id, 2, encoded_item("abcdef")))
        .await;
    session.send(stream_half_close(call_id, 2)).await;
    session.send(stream_credits(call_id, 1, 1)).await;
    session.send(heartbeat_of_nothing()).await;

    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::HeartbeatAck(_))
    ));
    assert_eq!(
        node.asked().ended_violating.len(),
        1,
        "the call was ended once"
    );
    assert_eq!(node.asked().written, Vec::new());
}

#[tokio::test(start_paused = true)]
async fn the_items_of_one_stream_do_not_count_against_another() {
    let node = FakeNode::new();
    let (first, second) = (CallId::generate(), CallId::generate());
    let session = streaming_session_of(
        &node,
        &[
            (first, ExchangePattern::Channel),
            (second, ExchangePattern::Channel),
        ],
        InvocationStream {
            down_judge: Some(crate::gateway::test_support::item_judge(
                ostrel_core::stream_items::Sender::Responder,
                7,
                Some(1),
                0,
            )),
            ..read_stream(None)
        },
    )
    .await;

    session
        .send(item_frame_of(first, 1, encoded_item("ab")))
        .await;
    session
        .send(item_frame_of(second, 1, encoded_item("ab")))
        .await;
    node.until_writes(2).await;

    assert_eq!(node.asked().ended_violating, Vec::new());
}

/// An item of the Responder of `bytes` bytes of payload.
fn big_item(call_id: CallId, seq: u64, bytes: usize) -> wire::SessionClientFrame {
    item_frame_of(call_id, seq, vec![0; bytes])
}

const THREE_MIB: usize = 3 * 1024 * 1024;

#[tokio::test(start_paused = true)]
async fn no_frame_is_read_while_the_bytes_the_session_holds_parked_are_at_their_bound() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    node.will_renew_token(Ok(session_token()));
    let mut session = streaming_session(&node, &[(call_id, ExchangePattern::Channel)]).await;
    let writes = node.will_hold_the_writes();

    for seq in 1..=4 {
        session.send(big_item(call_id, seq, THREE_MIB)).await;
    }
    session
        .send(session_frame(Client::Reauth(ReAuth {
            access_token: "the-marker".to_owned(),
        })))
        .await;
    node.until_writes(1).await;
    until_the_session_waits().await;
    assert!(
        node.asked().token_renewals.is_empty(),
        "one item is in flight and three wait, 9 MiB: the marker is not read"
    );

    writes.open_one();

    assert_eq!(
        session.next_frame().await.frame,
        Some(Server::ReauthOk(ReAuthOk {
            expires_at: Some(Timestamp::from(session_token().expires_at())),
        })),
        "the marker is read once a parked item began and the parked bytes fell under the bound"
    );
}

#[tokio::test(start_paused = true)]
async fn frames_are_read_while_the_bytes_held_parked_are_under_their_bound() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    node.will_renew_token(Ok(session_token()));
    let mut session = streaming_session(&node, &[(call_id, ExchangePattern::Channel)]).await;
    let _writes = node.will_hold_the_writes();

    for seq in 1..=3 {
        session.send(big_item(call_id, seq, THREE_MIB)).await;
    }
    session
        .send(session_frame(Client::Reauth(ReAuth {
            access_token: "the-marker".to_owned(),
        })))
        .await;

    assert_eq!(
        session.next_frame().await.frame,
        Some(Server::ReauthOk(ReAuthOk {
            expires_at: Some(Timestamp::from(session_token().expires_at())),
        })),
        "one item in flight and two parked, 6 MiB: the marker is read"
    );
}

#[tokio::test(start_paused = true)]
async fn one_item_larger_than_the_bound_does_not_wedge_the_session() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    node.will_renew_token(Ok(session_token()));
    let mut session = streaming_session(&node, &[(call_id, ExchangePattern::Channel)]).await;
    let _writes = node.will_hold_the_writes();

    session
        .send(big_item(call_id, 1, PARKED_BYTES_PER_SESSION + 1))
        .await;
    session
        .send(session_frame(Client::Reauth(ReAuth {
            access_token: "the-marker".to_owned(),
        })))
        .await;

    assert_eq!(
        session.next_frame().await.frame,
        Some(Server::ReauthOk(ReAuthOk {
            expires_at: Some(Timestamp::from(session_token().expires_at())),
        })),
        "the oversized item is in flight, not parked, so the marker is read"
    );
}

#[tokio::test(start_paused = true)]
async fn stream_steps_in_every_stream_slot_leave_all_the_slots_of_results_to_results() {
    let node = FakeNode::new();
    for _ in 0..STEPS_IN_FLIGHT {
        node.will_complete(Ok(()));
    }
    let streams: Vec<CallId> = (0..STREAM_STEPS_IN_FLIGHT)
        .map(|_| CallId::generate())
        .collect();
    let calls: Vec<(CallId, ExchangePattern)> = streams
        .iter()
        .map(|call_id| (*call_id, ExchangePattern::Channel))
        .collect();
    let session = streaming_session(&node, &calls).await;
    let _writes = node.will_hold_the_writes();
    let _completions = node.will_hold_the_completions();
    for call_id in &streams {
        session.send(stream_item(*call_id, 1, "held")).await;
    }
    node.until_writes(STREAM_STEPS_IN_FLIGHT).await;

    for _ in 0..STEPS_IN_FLIGHT {
        session
            .send(session_frame_of_result(
                &attempt_of(CallId::generate()),
                b"done".to_vec(),
            ))
            .await;
    }

    until_results_are_being_recorded(&node, STEPS_IN_FLIGHT).await;
    until_the_session_waits().await;
    let (completed, written) = {
        let asked = node.asked();
        (asked.completed.len(), asked.written.len())
    };
    assert_eq!(
        (completed, written),
        (STEPS_IN_FLIGHT, STREAM_STEPS_IN_FLIGHT),
        "every slot of the results is taken beside every slot of the streams: neither counts against the other"
    );
}

#[tokio::test(start_paused = true)]
async fn an_item_queued_behind_one_the_backend_failed_to_take_is_never_appended_and_the_session_lives()
 {
    let node = FakeNode::new();
    let (streamed, other) = (CallId::generate(), CallId::generate());
    let mut session = streaming_session(
        &node,
        &[
            (streamed, ExchangePattern::Channel),
            (other, ExchangePattern::Channel),
        ],
    )
    .await;
    let writes = node.will_hold_the_writes();
    node.will_refuse_a_write(the_backend_failed());

    session.send(stream_item(streamed, 1, "lost")).await;
    session.send(stream_item(streamed, 2, "behind it")).await;
    session.send(stream_half_close(streamed, 3)).await;
    session.send(stream_item(other, 1, "kept")).await;
    node.until_writes(2).await;
    until_the_session_waits().await;
    writes.open_one();
    node.until_interrupts(1).await;
    writes.open_one();
    node.until_writes(2).await;
    session.send(heartbeat_of_nothing()).await;

    assert_eq!(
        session.next_frame().await.frame,
        Some(stream_end_frame(
            &attempt_of(streamed),
            wire::OutcomeCode::StreamInterrupted,
            ""
        )),
        "the Responder is told its stream ended as soon as the step in flight is booked, before the stop reaches it"
    );
    assert!(
        matches!(
            session.next_frame().await.frame,
            Some(Server::HeartbeatAck(_))
        ),
        "the session lives and answers its heartbeat"
    );
    assert_eq!(
        node.asked().written,
        [down_item(streamed, 1, "lost"), down_item(other, 1, "kept")],
        "nothing queued behind the failed item was appended, and the other stream's item was"
    );
    assert_eq!(node.asked().interrupted, vec![streamed]);
}

#[tokio::test(start_paused = true)]
async fn the_stop_that_follows_the_end_of_a_stream_the_session_ended_is_told_after_it_and_the_end_is_not_told_twice()
 {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let mut session = streaming_session(&node, &[(call_id, ExchangePattern::Channel)]).await;
    node.will_refuse_a_write(the_backend_failed());
    let attempt = attempt_of(call_id);
    node.will_stop(Ok(Some((
        attempt.clone(),
        AttemptState::CancelRequested {
            reason: "STREAM_INTERRUPTED".to_owned(),
        },
    ))));

    session.send(stream_item(call_id, 1, "lost")).await;
    node.until_interrupts(1).await;
    node.stop_notices()
        .publish(stop_notice(&attempt, "STREAM_INTERRUPTED"));
    session.send(heartbeat_of_nothing()).await;

    assert_eq!(
        session.next_frame().await.frame,
        Some(stream_end_frame(
            &attempt,
            wire::OutcomeCode::StreamInterrupted,
            ""
        ))
    );
    assert_eq!(
        session.next_frame().await.frame,
        Some(cancel_frame(&attempt, "STREAM_INTERRUPTED"))
    );
    assert!(
        matches!(
            session.next_frame().await.frame,
            Some(Server::HeartbeatAck(_))
        ),
        "no second end of the stream"
    );
}

#[tokio::test(start_paused = true)]
async fn a_session_a_draining_node_sent_away_is_counted_out() {
    let node = FakeNode::new();
    let mut session = registered_session(&node).await;
    assert_eq!(node.sessions_open(), 1);

    node.drain();

    assert_eq!(session.next_frame().await, go_away());
    assert!(session.ended().await);
    assert_eq!(node.sessions_open(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_session_whose_access_token_has_run_out_is_counted_out_with_its_close() {
    let node = FakeNode::new();
    node.will_authenticate(Ok(spent_token()));
    let mut session = open_session(&node, hello(), &[]).await;
    session.welcome().await;

    let status = session.closed().await;

    assert_eq!(status.code(), Code::Unauthenticated);
    assert!(session.ended().await);
    assert_eq!(node.sessions_open(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_session_whose_renewed_token_does_not_validate_is_counted_out() {
    let node = FakeNode::new();
    node.will_renew_token(Err(Unauthenticated::TokenExpired {
        expires_at: session_token().expires_at(),
    }));
    let mut session = registered_session(&node).await;
    assert_eq!(node.sessions_open(), 1);

    session
        .send(session_frame(Client::Reauth(ReAuth {
            access_token: "the-stale-token".to_owned(),
        })))
        .await;

    let status = session.closed().await;

    assert_eq!(status.code(), Code::Unauthenticated);
    assert!(session.ended().await);
    assert_eq!(node.sessions_open(), 0);
}
