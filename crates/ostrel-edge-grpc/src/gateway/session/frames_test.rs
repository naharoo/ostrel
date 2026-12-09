use ostrel_core::responders::{RegisterRefused, ResultAck};
use ostrel_core::sdk_support::SdkSupport;
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{
    GoAway, HeartbeatAck, ReAuthOk, RegState, RegisterFailed, Registered, RejectReason, SdkStatus,
    Welcome, attempt_state, session_server_frame::Frame,
};
use prost_types::Timestamp;

use super::*;
use crate::gateway::test_support::{
    SESSION, attempt_of, deadline, node_id, reg_id, registered as registration, responder_instance,
    session_terms, session_token,
};

fn welcomed(sdk: SdkSupport, gone: &[AttemptRef]) -> Welcome {
    let Some(Frame::Welcome(welcome)) =
        welcome(&responder_instance(), node_id(), session_terms(), sdk, gone).frame
    else {
        panic!("a welcome frame");
    };
    welcome
}

#[test]
fn a_welcome_carries_the_session_the_node_and_the_terms_of_its_leases() {
    assert_eq!(
        welcomed(SdkSupport::Supported, &[]),
        Welcome {
            session_id: SESSION.to_owned(),
            node_id: node_id().to_string(),
            capabilities: vec![
                "drain_ack".to_owned(),
                "progress".to_owned(),
                "registration_labels".to_owned(),
                "resume".to_owned(),
                "time_left".to_owned()
            ],
            lease_ttl: Some(prost_types::Duration {
                seconds: 30,
                nanos: 0,
            }),
            heartbeat_interval: Some(prost_types::Duration {
                seconds: 10,
                nanos: 0,
            }),
            token_expires_at: Some(Timestamp::from(session_token().expires_at())),
            sdk_status: SdkStatus::Supported.into(),
            gone: Vec::new(),
        }
    );
}

#[test]
fn a_welcome_lists_drain_ack_among_the_capabilities_the_node_serves() {
    let listed = welcomed(SdkSupport::Supported, &[]).capabilities;

    assert!(
        listed.iter().any(|name| name == "drain_ack"),
        "the node answers a Drain with Drained, so it lists drain_ack: {listed:?}"
    );
}

#[test]
fn a_welcome_of_a_deprecated_sdk_says_so() {
    assert_eq!(
        welcomed(SdkSupport::Deprecated, &[]).sdk_status,
        i32::from(SdkStatus::Deprecated)
    );
}

#[test]
fn a_welcome_of_an_sdk_this_node_cannot_read_leaves_its_status_unspecified() {
    assert_eq!(
        welcomed(SdkSupport::Unknown, &[]).sdk_status,
        i32::from(SdkStatus::Unspecified)
    );
}

#[test]
fn a_welcome_names_the_resumed_attempts_that_have_ended() {
    let attempt = attempt_of(CallId::generate());

    assert_eq!(
        welcomed(SdkSupport::Supported, std::slice::from_ref(&attempt)).gone,
        vec![wire_attempt(&attempt)]
    );
}

#[test]
fn a_registration_the_node_accepted_is_answered_with_the_reference_the_responder_chose() {
    assert_eq!(
        registered("the-orders".to_owned(), &registration()).frame,
        Some(Frame::Registered(Registered {
            reg_ref: "the-orders".to_owned(),
            reg_id: reg_id().to_string(),
            lease_expires_at: Some(Timestamp {
                seconds: 1_800_000_030,
                nanos: 0,
            }),
        }))
    );
}

#[test]
fn a_registration_the_node_refused_carries_its_reason_and_every_violation() {
    let refused = RegisterRefused::NoOps;

    assert_eq!(
        register_failed("the-orders".to_owned(), &refused).frame,
        Some(Frame::RegisterFailed(RegisterFailed {
            reg_ref: "the-orders".to_owned(),
            reason: RejectReason::InvalidArgument.into(),
            violations: vec!["a registration serves at least one op".to_owned()],
        }))
    );
}

#[test]
fn a_heartbeat_ack_carries_the_lease_of_every_registration_that_is_still_live() {
    let ack = heartbeat_ack(
        &[(
            reg_id(),
            LeaseState::Ok {
                expires_at: deadline(),
            },
        )],
        &[],
    );

    assert_eq!(
        ack.frame,
        Some(Frame::HeartbeatAck(HeartbeatAck {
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
}

#[test]
fn a_heartbeat_ack_says_a_registration_the_backend_no_longer_holds_is_gone() {
    let ack = heartbeat_ack(&[(reg_id(), LeaseState::Gone)], &[]);

    assert_eq!(
        ack.frame,
        Some(Frame::HeartbeatAck(HeartbeatAck {
            registrations: vec![RegState {
                reg_id: reg_id().to_string(),
                live: false,
                lease_expires_at: None,
            }],
            attempts: Vec::new(),
        }))
    );
}

#[test]
fn a_heartbeat_ack_answers_a_stopping_attempt_cancel_requested_with_its_reason() {
    let attempt = attempt_of(CallId::generate());

    let ack = heartbeat_ack(
        &[],
        &[(
            attempt.clone(),
            AttemptState::CancelRequested {
                reason: "DEADLINE".to_owned(),
            },
        )],
    );

    assert_eq!(
        ack.frame,
        Some(Frame::HeartbeatAck(HeartbeatAck {
            registrations: Vec::new(),
            attempts: vec![wire::AttemptState {
                r#ref: Some(wire_attempt(&attempt)),
                state: attempt_state::State::CancelRequested.into(),
                cancel_reason: "DEADLINE".to_owned(),
            }],
        }))
    );
}

#[test]
fn a_heartbeat_ack_answers_an_attempt_that_has_ended_gone() {
    let attempt = attempt_of(CallId::generate());

    let ack = heartbeat_ack(&[], &[(attempt.clone(), AttemptState::Gone)]);

    assert_eq!(
        ack.frame,
        Some(Frame::HeartbeatAck(HeartbeatAck {
            registrations: Vec::new(),
            attempts: vec![wire::AttemptState {
                r#ref: Some(wire_attempt(&attempt)),
                state: attempt_state::State::Gone.into(),
                cancel_reason: String::new(),
            }],
        }))
    );
}

#[test]
fn a_heartbeat_ack_answers_a_live_attempt_running_and_names_no_reason() {
    let attempt = attempt_of(CallId::generate());

    let ack = heartbeat_ack(&[], &[(attempt.clone(), AttemptState::Running)]);

    assert_eq!(
        ack.frame,
        Some(Frame::HeartbeatAck(HeartbeatAck {
            registrations: Vec::new(),
            attempts: vec![wire::AttemptState {
                r#ref: Some(wire_attempt(&attempt)),
                state: attempt_state::State::Running.into(),
                cancel_reason: String::new(),
            }],
        }))
    );
}

#[test]
fn a_result_the_node_recorded_is_acknowledged_as_accepted() {
    let attempt = attempt_of(CallId::generate());

    assert_eq!(
        result_ack(&attempt, ResultAck::ACCEPTED).frame,
        Some(Frame::ResultAck(wire::ResultAck {
            r#ref: Some(wire_attempt(&attempt)),
            accepted: true,
            retry: false,
        }))
    );
}

#[test]
fn a_result_nothing_the_responder_does_changes_is_acknowledged_as_final() {
    let attempt = attempt_of(CallId::generate());

    assert_eq!(
        result_ack(&attempt, ResultAck::FINAL).frame,
        Some(Frame::ResultAck(wire::ResultAck {
            r#ref: Some(wire_attempt(&attempt)),
            accepted: false,
            retry: false,
        }))
    );
}

#[test]
fn a_result_the_node_could_not_record_asks_the_responder_to_deliver_it_again() {
    let attempt = attempt_of(CallId::generate());

    assert_eq!(
        result_ack(&attempt, ResultAck::DELIVER_AGAIN).frame,
        Some(Frame::ResultAck(wire::ResultAck {
            r#ref: Some(wire_attempt(&attempt)),
            accepted: false,
            retry: true,
        }))
    );
}

#[test]
fn a_renewed_token_is_acknowledged_with_the_instant_it_expires_at() {
    assert_eq!(
        reauth_ok(session_token().expires_at()).frame,
        Some(Frame::ReauthOk(ReAuthOk {
            expires_at: Some(Timestamp::from(session_token().expires_at())),
        }))
    );
}

#[test]
fn a_draining_node_tells_a_session_to_go_elsewhere_without_naming_a_wait() {
    assert_eq!(
        go_away().frame,
        Some(Frame::GoAway(GoAway {
            reason: "DRAINING".to_owned(),
            reconnect_after: None,
        }))
    );
}

#[test]
fn the_attempt_a_frame_names_carries_its_call_its_branch_and_its_number() {
    let call_id = CallId::generate();

    assert_eq!(
        wire_attempt(&attempt_of(call_id)),
        wire::AttemptRef {
            call_id: call_id.to_string(),
            branch: String::new(),
            attempt: 1,
        }
    );
}
