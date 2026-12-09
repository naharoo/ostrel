use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_proto::ostrel::gateway::v1 as wire;
use ostrel_proto::ostrel::gateway::v1::session_client_frame::Frame as Written;
use ostrel_proto::ostrel::gateway::v1::session_server_frame::Frame;

use super::*;
use crate::client::{SDK_NAME, SDK_VERSION};
use crate::responder::attributes::AttributeValue;
use crate::responder::ctx::{ForwardedToken, Identity, Progress};
use crate::responder::reported::Reported;
use crate::responder::test_support::{
    CALL, DEADLINE, HEARTBEAT_INTERVAL, LEASE_TTL, OTHER_CALL, REG, REG_BILLING, SESSION, attempt,
    cancel, cancel_requested_state, go_away, gone_state, invocation_frame, result_ack,
    running_state, welcome, wire_attempt,
};
use crate::test_support::at;
use crate::token::AccessToken;

fn written(frame: wire::SessionClientFrame) -> Written {
    frame.frame.expect("a client frame carries a frame")
}

fn served(frame: Frame) -> Result<Served, SessionViolation> {
    Served::of(wire::SessionServerFrame { frame: Some(frame) })
}

fn invoked(invocation: wire::Invocation) -> Invoked {
    match served(Frame::Invocation(invocation)) {
        Ok(Served::Invocation(invoked)) => *invoked,
        other => panic!("the test wanted a readable invocation, got {other:?}"),
    }
}

fn unreadable(invocation: wire::Invocation) -> UnreadableInvocation {
    match served(Frame::Invocation(invocation)) {
        Ok(Served::UnreadableInvocation(unreadable)) => unreadable,
        other => panic!("the test wanted an unreadable invocation, got {other:?}"),
    }
}

#[test]
fn a_hello_names_the_sdk_the_protocol_and_the_capabilities_and_carries_no_labels() {
    let hello = written(hello(None));

    assert_eq!(
        hello,
        Written::Hello(wire::Hello {
            sdk: SDK_NAME.to_owned(),
            sdk_version: SDK_VERSION.to_owned(),
            protocol: "ostrel.gateway.v1".to_owned(),
            capabilities: vec![
                "drain_ack".to_owned(),
                "progress".to_owned(),
                "resume".to_owned()
            ],
            resume: None,
        })
    );
}

#[test]
fn a_hello_of_a_resumed_session_carries_what_is_resumed() {
    let resume = wire::Resume {
        previous_session_id: SESSION.to_owned(),
        registrations: Vec::new(),
        in_flight: vec![wire_attempt(&attempt(CALL, 1))],
    };

    let hello = written(hello(Some(resume.clone())));

    let Written::Hello(hello) = hello else {
        panic!("a hello is a Hello");
    };
    assert_eq!(hello.resume, Some(resume));
}

#[test]
fn a_grant_names_the_registration_and_how_many_credits() {
    let credits = NonZeroU32::new(3).expect("three");

    let grant = written(grant(REG.parse().expect("a registration"), credits));

    assert_eq!(
        grant,
        Written::Grant(wire::GrantInvocations {
            reg_id: REG.to_owned(),
            n: 3
        })
    );
}

#[test]
fn a_heartbeat_lists_the_attempts_in_flight_without_progress() {
    let heartbeat = written(heartbeat(&[attempt(CALL, 1), attempt(OTHER_CALL, 2)]));

    assert_eq!(
        heartbeat,
        Written::Heartbeat(wire::Heartbeat {
            in_flight: vec![
                wire::AttemptHeartbeat {
                    r#ref: Some(wire_attempt(&attempt(CALL, 1))),
                    progress: None
                },
                wire::AttemptHeartbeat {
                    r#ref: Some(wire_attempt(&attempt(OTHER_CALL, 2))),
                    progress: None
                },
            ],
        })
    );
}

#[test]
fn a_progress_heartbeat_carries_only_the_attempt_that_made_progress() {
    let progress = Progress {
        percent: Some(40),
        message: "exporting".to_owned(),
    };

    let heartbeat = written(progress_heartbeat(&attempt(CALL, 1), &progress));

    assert_eq!(
        heartbeat,
        Written::Heartbeat(wire::Heartbeat {
            in_flight: vec![wire::AttemptHeartbeat {
                r#ref: Some(wire_attempt(&attempt(CALL, 1))),
                progress: Some(wire::Progress {
                    percent: Some(40),
                    message: "exporting".to_owned(),
                    at: None,
                }),
            }],
        })
    );
}

#[test]
fn a_result_frame_carries_the_result_of_its_attempt() {
    let result = written(result(
        &attempt(CALL, 1),
        &Reported::Response(b"the response".to_vec()),
    ));

    assert_eq!(
        result,
        Written::Result(wire::Result {
            r#ref: Some(wire_attempt(&attempt(CALL, 1))),
            result: Some(wire::result::Result::Payload(b"the response".to_vec())),
        })
    );
}

#[test]
fn drain_deregister_and_reauth_are_the_frames_of_their_names() {
    assert_eq!(written(drain()), Written::Drain(wire::Drain {}));
    assert_eq!(
        written(deregister(REG.parse().expect("a registration"))),
        Written::Deregister(wire::Deregister {
            reg_id: REG.to_owned()
        })
    );
    assert_eq!(
        written(reauth(&AccessToken::issued("at-2".to_owned()))),
        Written::Reauth(wire::ReAuth {
            access_token: "at-2".to_owned()
        })
    );
}

#[test]
fn a_welcome_tells_the_session_its_cadence_its_capabilities_and_the_attempts_that_ended() {
    let frame = wire::Welcome {
        gone: vec![wire_attempt(&attempt(CALL, 1))],
        sdk_status: wire::SdkStatus::Deprecated.into(),
        ..welcome()
    };

    let Ok(Served::Welcome(welcomed)) = served(Frame::Welcome(frame)) else {
        panic!("a welcome is a Welcome");
    };

    assert_eq!(welcomed.session_id(), SESSION);
    assert_eq!(welcomed.lease_ttl(), LEASE_TTL);
    assert_eq!(welcomed.heartbeat_interval(), HEARTBEAT_INTERVAL);
    assert!(welcomed.lists("resume"));
    assert!(welcomed.lists("progress"));
    assert!(!welcomed.lists("streams"));
    assert_eq!(welcomed.sdk_status(), wire::SdkStatus::Deprecated);
    assert_eq!(welcomed.gone(), [attempt(CALL, 1)]);
}

#[test]
fn a_welcome_without_a_session_id_is_a_violation() {
    let violation = served(Frame::Welcome(wire::Welcome {
        session_id: String::new(),
        ..welcome()
    }))
    .expect_err("a session with no id cannot be resumed");

    assert_eq!(violation, SessionViolation::WelcomeWithoutSessionId);
    assert_eq!(violation.to_string(), "the Welcome names no session id");
}

#[test]
fn a_welcome_whose_heartbeat_interval_is_missing_zero_or_negative_is_a_violation() {
    for interval in [
        None,
        Some(prost_types::Duration::default()),
        Some(prost_types::Duration {
            seconds: -1,
            nanos: 0,
        }),
    ] {
        let violation = served(Frame::Welcome(wire::Welcome {
            heartbeat_interval: interval,
            ..welcome()
        }))
        .expect_err("a responder cannot beat at no interval");

        assert_eq!(violation, SessionViolation::WelcomeHeartbeatInterval);
        assert_eq!(
            violation.to_string(),
            "the Welcome names no positive heartbeat interval"
        );
    }
}

#[test]
fn a_welcome_whose_lease_ttl_is_missing_zero_or_negative_is_a_violation() {
    for ttl in [
        None,
        Some(prost_types::Duration::default()),
        Some(prost_types::Duration {
            seconds: -1,
            nanos: 0,
        }),
    ] {
        let violation = served(Frame::Welcome(wire::Welcome {
            lease_ttl: ttl,
            ..welcome()
        }))
        .expect_err("a responder cannot tell when its lease ran out");

        assert_eq!(violation, SessionViolation::WelcomeLeaseTtl);
        assert_eq!(
            violation.to_string(),
            "the Welcome names no positive lease ttl"
        );
    }
}

#[test]
fn a_welcome_that_names_an_attempt_that_is_no_attempt_is_a_violation() {
    let violation = served(Frame::Welcome(wire::Welcome {
        gone: vec![wire::AttemptRef {
            call_id: "not-a-call".to_owned(),
            branch: String::new(),
            attempt: 1,
        }],
        ..welcome()
    }))
    .expect_err("an attempt that ended must be one the responder can find");

    assert_eq!(
        violation,
        SessionViolation::AttemptUnreadable {
            attempt: "not-a-call//1".to_owned()
        }
    );
    assert_eq!(
        violation.to_string(),
        "the session names `not-a-call//1`, which is no attempt"
    );
}

#[test]
fn a_registered_answers_the_reference_of_the_registration_with_its_id() {
    let served = served(Frame::Registered(wire::Registered {
        reg_ref: "registration".to_owned(),
        reg_id: REG.to_owned(),
        lease_expires_at: None,
    }));

    assert_eq!(
        served,
        Ok(Served::Registered {
            reg_ref: "registration".to_owned(),
            reg_id: REG.parse().expect("a registration"),
        })
    );
}

#[test]
fn a_registered_with_an_id_that_is_no_registration_is_a_violation() {
    let violation = served(Frame::Registered(wire::Registered {
        reg_ref: "registration".to_owned(),
        reg_id: "not-a-registration".to_owned(),
        lease_expires_at: None,
    }))
    .expect_err("the responder cannot grant credits to this");

    assert_eq!(
        violation,
        SessionViolation::RegIdUnreadable {
            reg_id: "not-a-registration".to_owned()
        }
    );
    assert_eq!(
        violation.to_string(),
        "the session names `not-a-registration`, which is no registration"
    );
}

#[test]
fn a_register_failed_tells_the_reason_and_the_violations() {
    let served = served(Frame::RegisterFailed(wire::RegisterFailed {
        reg_ref: "registration".to_owned(),
        reason: wire::RejectReason::IncompatibleContract.into(),
        violations: vec!["acme.orders.v1.Orders/Create#FIELD_DELETED".to_owned()],
    }));

    assert_eq!(
        served,
        Ok(Served::RegisterFailed {
            reg_ref: "registration".to_owned(),
            reason: wire::RejectReason::IncompatibleContract,
            violations: vec!["acme.orders.v1.Orders/Create#FIELD_DELETED".to_owned()],
        })
    );
}

#[test]
fn the_attributes_of_an_identity_on_the_wire_reach_the_handler_by_name() {
    let attributes = prost_types::Struct {
        fields: [(
            "team".to_owned(),
            prost_types::Value {
                kind: Some(prost_types::value::Kind::StringValue("billing".to_owned())),
            },
        )]
        .into(),
    };
    let invocation = wire::Invocation {
        user: Some(wire::Identity {
            id: "alice".to_owned(),
            labels: std::collections::HashMap::default(),
            attributes: Some(attributes),
        }),
        ..invocation_frame(CALL, 2, "acme.orders.v1.Orders/Create", b"the request")
    };

    let details = invoked(invocation).details;

    let team = details
        .user
        .as_ref()
        .and_then(Identity::attributes)
        .and_then(|attributes| attributes.get("team"))
        .and_then(AttributeValue::as_str);
    assert_eq!(team, Some("billing"));
    assert_eq!(details.client.attributes(), None);
}

#[test]
fn an_invocation_tells_the_handler_everything_the_node_knows_of_the_call() {
    let invocation = wire::Invocation {
        idempotency_key: "order-7".to_owned(),
        metadata: [("x-ostrel-meta-region".to_owned(), "eu".to_owned())].into(),
        user: Some(wire::Identity {
            id: "alice".to_owned(),
            labels: [("tier".to_owned(), "gold".to_owned())].into(),
            attributes: None,
        }),
        tenant: "acme".to_owned(),
        forwarded_token: "jwt-of-alice".to_owned(),
        ..invocation_frame(CALL, 2, "acme.orders.v1.Orders/Create", b"the request")
    };

    let invoked = invoked(invocation);

    assert_eq!(invoked.op.to_string(), "acme.orders.v1.Orders/Create");
    assert_eq!(invoked.payload, b"the request");
    let details = invoked.details;
    assert_eq!(details.attempt, attempt(CALL, 2));
    assert_eq!(details.deadline, at(DEADLINE));
    assert_eq!(details.idempotency_key.as_deref(), Some("order-7"));
    assert_eq!(
        details
            .metadata
            .get("x-ostrel-meta-region")
            .map(String::as_str),
        Some("eu")
    );
    assert_eq!(details.client.id(), "billing-worker");
    assert_eq!(details.user.as_ref().map(Identity::id), Some("alice"));
    assert_eq!(details.tenant, "acme");
    assert_eq!(
        details.forwarded_token.as_ref().map(ForwardedToken::expose),
        Some("jwt-of-alice")
    );
}

#[test]
fn an_invocation_with_no_key_no_user_no_token_and_no_payload_says_so() {
    let invocation = wire::Invocation {
        payload: None,
        ..invocation_frame(CALL, 1, "acme.orders.v1.Orders/Create", b"")
    };

    let invoked = invoked(invocation);

    assert_eq!(invoked.payload, Vec::<u8>::new());
    assert_eq!(invoked.details.idempotency_key, None);
    assert!(invoked.details.user.is_none());
    assert!(invoked.details.forwarded_token.is_none());
}

#[test]
fn an_invocation_that_names_no_client_is_unreadable() {
    let without = unreadable(wire::Invocation {
        client: None,
        ..invocation_frame(CALL, 1, "acme.orders.v1.Orders/Create", b"")
    });

    assert_eq!(without.attempt, Some(attempt(CALL, 1)));
    assert_eq!(without.fault, InvocationFault::NoClient);
    assert_eq!(
        without.fault.to_string(),
        "the invocation names no client identity"
    );
}

#[test]
fn an_invocation_of_a_user_with_no_id_has_no_user() {
    let invocation = wire::Invocation {
        user: Some(wire::Identity::default()),
        ..invocation_frame(CALL, 1, "acme.orders.v1.Orders/Create", b"")
    };

    assert!(invoked(invocation).details.user.is_none());
}

#[test]
fn the_deadline_of_an_attempt_is_the_earlier_of_the_call_s_and_the_attempt_s() {
    let earlier = at(DEADLINE - 10);
    let later = at(DEADLINE + 10);

    let attempt_first = invoked(wire::Invocation {
        attempt_deadline: Some(earlier.into()),
        ..invocation_frame(CALL, 1, "acme.orders.v1.Orders/Create", b"")
    });
    let call_first = invoked(wire::Invocation {
        attempt_deadline: Some(later.into()),
        ..invocation_frame(CALL, 1, "acme.orders.v1.Orders/Create", b"")
    });

    assert_eq!(attempt_first.details.deadline, earlier);
    assert_eq!(call_first.details.deadline, at(DEADLINE));
}

#[test]
fn an_invocation_keeps_the_deadline_of_its_attempt_whether_or_not_it_is_the_earlier() {
    let earlier = at(DEADLINE - 10);
    let later = at(DEADLINE + 10);

    let attempt_first = invoked(wire::Invocation {
        attempt_deadline: Some(earlier.into()),
        ..invocation_frame(CALL, 1, "acme.orders.v1.Orders/Create", b"")
    });
    let call_first = invoked(wire::Invocation {
        attempt_deadline: Some(later.into()),
        ..invocation_frame(CALL, 1, "acme.orders.v1.Orders/Create", b"")
    });
    let untimed = invoked(invocation_frame(
        CALL,
        1,
        "acme.orders.v1.Orders/Create",
        b"",
    ));

    assert_eq!(attempt_first.details.attempt_deadline, Some(earlier));
    assert_eq!(call_first.details.attempt_deadline, Some(later));
    assert_eq!(untimed.details.attempt_deadline, None);
}

#[test]
fn an_invocation_keeps_the_errors_its_op_declares_in_order() {
    let declaring = invoked(wire::Invocation {
        declared_errors: vec![
            "acme.orders.v1.OrderAlreadyExists".to_owned(),
            "acme.orders.v1.InsufficientStock".to_owned(),
        ],
        ..invocation_frame(CALL, 1, "acme.orders.v1.Orders/Create", b"")
    });
    let declaring_none = invoked(invocation_frame(
        CALL,
        1,
        "acme.orders.v1.Orders/Create",
        b"",
    ));

    assert_eq!(
        declaring.details.declared_errors,
        [
            "acme.orders.v1.OrderAlreadyExists",
            "acme.orders.v1.InsufficientStock"
        ]
    );
    assert_eq!(declaring_none.details.declared_errors, Vec::<String>::new());
}

#[test]
fn an_invocation_with_no_attempt_cannot_be_answered() {
    let unreadable = unreadable(wire::Invocation {
        r#ref: None,
        ..invocation_frame(CALL, 1, "acme.orders.v1.Orders/Create", b"")
    });

    assert_eq!(
        unreadable,
        UnreadableInvocation {
            attempt: None,
            reg_id: Some(REG.parse().expect("the test's own registration id")),
            fault: InvocationFault::NoAttempt
        }
    );
    assert_eq!(
        unreadable.fault.to_string(),
        "the invocation names no attempt"
    );
}

#[test]
fn an_invocation_whose_attempt_is_no_attempt_cannot_be_answered() {
    let unreadable = unreadable(wire::Invocation {
        r#ref: Some(wire::AttemptRef {
            call_id: "not-a-call".to_owned(),
            branch: String::new(),
            attempt: 1,
        }),
        ..invocation_frame(CALL, 1, "acme.orders.v1.Orders/Create", b"")
    });

    assert_eq!(
        unreadable,
        UnreadableInvocation {
            attempt: None,
            reg_id: Some(REG.parse().expect("the test's own registration id")),
            fault: InvocationFault::AttemptUnreadable {
                attempt: "not-a-call//1".to_owned()
            }
        }
    );
    assert_eq!(
        unreadable.fault.to_string(),
        "the invocation names `not-a-call//1`, which is no attempt"
    );
}

#[test]
fn an_invocation_of_an_op_that_is_no_op_id_is_unreadable_but_answerable() {
    let unreadable = unreadable(invocation_frame(CALL, 1, "not an op", b""));

    assert_eq!(unreadable.attempt, Some(attempt(CALL, 1)));
    assert_eq!(
        unreadable.fault,
        InvocationFault::OpUnreadable {
            op: "not an op".to_owned()
        }
    );
    assert_eq!(
        unreadable.fault.to_string(),
        "the invocation names `not an op`, which is no op id"
    );
}

#[test]
fn an_invocation_with_no_deadline_or_one_that_is_no_time_is_unreadable_but_answerable() {
    let without = unreadable(wire::Invocation {
        deadline: None,
        ..invocation_frame(CALL, 1, "acme.orders.v1.Orders/Create", b"")
    });
    let impossible = unreadable(wire::Invocation {
        deadline: Some(prost_types::Timestamp {
            seconds: i64::MIN,
            nanos: -1,
        }),
        ..invocation_frame(CALL, 1, "acme.orders.v1.Orders/Create", b"")
    });

    assert_eq!(without.attempt, Some(attempt(CALL, 1)));
    assert_eq!(without.fault, InvocationFault::NoDeadline);
    assert_eq!(
        without.fault.to_string(),
        "the invocation carries no deadline"
    );
    assert_eq!(impossible.attempt, Some(attempt(CALL, 1)));
    assert_eq!(impossible.fault, InvocationFault::DeadlineNotATime);
    assert_eq!(
        impossible.fault.to_string(),
        "the deadline of the invocation is no point in time"
    );
}

#[test]
fn a_heartbeat_ack_tells_the_state_of_every_attempt_and_whether_the_registration_lives() {
    let served = served(Frame::HeartbeatAck(wire::HeartbeatAck {
        registrations: vec![wire::RegState {
            reg_id: REG.to_owned(),
            live: false,
            lease_expires_at: None,
        }],
        attempts: vec![
            running_state(CALL, 1),
            cancel_requested_state(CALL, 2, "the customer gave up"),
            gone_state(OTHER_CALL, 1),
        ],
    }));

    assert_eq!(
        served,
        Ok(Served::HeartbeatAck {
            registrations: vec![(REG.parse().expect("a registration"), false)],
            attempts: vec![
                (attempt(CALL, 1), AttemptStatus::Running),
                (
                    attempt(CALL, 2),
                    AttemptStatus::CancelRequested {
                        reason: "the customer gave up".to_owned()
                    }
                ),
                (attempt(OTHER_CALL, 1), AttemptStatus::Gone),
            ],
        })
    );
}

#[test]
fn a_heartbeat_ack_with_an_attempt_in_no_state_is_a_violation() {
    let violation = served(Frame::HeartbeatAck(wire::HeartbeatAck {
        registrations: Vec::new(),
        attempts: vec![wire::AttemptState {
            r#ref: Some(wire_attempt(&attempt(CALL, 1))),
            state: wire::attempt_state::State::Unspecified.into(),
            cancel_reason: String::new(),
        }],
    }))
    .expect_err("the responder cannot act on a state it cannot read");

    assert_eq!(violation, SessionViolation::AttemptStateUnreadable);
    assert_eq!(
        violation.to_string(),
        "a HeartbeatAck reports an attempt in a state this sdk cannot read"
    );
}

#[test]
fn a_heartbeat_ack_that_names_no_attempt_or_one_that_is_none_is_a_violation() {
    let missing = served(Frame::HeartbeatAck(wire::HeartbeatAck {
        registrations: Vec::new(),
        attempts: vec![wire::AttemptState {
            r#ref: None,
            ..running_state(CALL, 1)
        }],
    }))
    .expect_err("an attempt state names its attempt");
    let unreadable_registration = served(Frame::HeartbeatAck(wire::HeartbeatAck {
        registrations: vec![wire::RegState {
            reg_id: "not-a-registration".to_owned(),
            live: true,
            lease_expires_at: None,
        }],
        attempts: Vec::new(),
    }))
    .expect_err("a registration state names its registration");

    assert_eq!(missing, SessionViolation::NoAttempt);
    assert_eq!(
        missing.to_string(),
        "a frame of the session names no attempt"
    );
    assert_eq!(
        unreadable_registration,
        SessionViolation::RegIdUnreadable {
            reg_id: "not-a-registration".to_owned()
        }
    );
}

#[test]
fn a_result_ack_tells_whether_the_node_took_the_result_and_whether_to_send_it_again() {
    assert_eq!(
        served(result_ack(CALL, 1, false, true)),
        Ok(Served::ResultAck {
            attempt: attempt(CALL, 1),
            accepted: false,
            retry: true
        })
    );
}

#[test]
fn a_cancel_names_the_attempt_and_the_reason() {
    assert_eq!(
        served(cancel(CALL, 1, "the customer gave up")),
        Ok(Served::Cancel {
            attempt: attempt(CALL, 1),
            reason: "the customer gave up".to_owned()
        })
    );
}

#[test]
fn a_go_away_names_the_wait_before_the_responder_reconnects_if_it_names_one() {
    assert_eq!(
        served(go_away(Some(Duration::from_secs(5)))),
        Ok(Served::GoAway {
            reconnect_after: Some(Duration::from_secs(5))
        })
    );
    assert_eq!(
        served(go_away(None)),
        Ok(Served::GoAway {
            reconnect_after: None
        })
    );
}

#[test]
fn a_go_away_whose_wait_is_negative_names_none() {
    let frame = Frame::GoAway(wire::GoAway {
        reason: "DRAINING".to_owned(),
        reconnect_after: Some(prost_types::Duration {
            seconds: -5,
            nanos: 0,
        }),
    });

    assert_eq!(
        served(frame),
        Ok(Served::GoAway {
            reconnect_after: None
        })
    );
}

#[test]
fn a_reauth_ok_is_read_and_says_nothing_the_responder_acts_on() {
    assert_eq!(
        served(Frame::ReauthOk(wire::ReAuthOk { expires_at: None })),
        Ok(Served::ReAuthed)
    );
}

#[test]
fn a_frame_that_carries_no_frame_is_a_violation() {
    let violation =
        Served::of(wire::SessionServerFrame { frame: None }).expect_err("an empty frame");

    assert_eq!(violation, SessionViolation::EmptyFrame);
    assert_eq!(
        violation.to_string(),
        "a server frame of the session carries no frame"
    );
}

#[test]
fn a_frame_of_a_stream_is_a_violation_for_a_responder_that_serves_unary_ops() {
    for (frame, name) in [
        (Frame::Item(wire::SessionItem::default()), "an item"),
        (
            Frame::StreamCredits(wire::SessionCredits::default()),
            "stream credits",
        ),
        (
            Frame::HalfClose(wire::SessionHalfClose::default()),
            "a half-close",
        ),
        (Frame::StreamEnd(wire::StreamEnd::default()), "a stream end"),
    ] {
        let violation = served(frame).expect_err("no stream was ever registered");

        assert_eq!(violation, SessionViolation::UnexpectedFrame { frame: name });
        assert_eq!(
            violation.to_string(),
            format!("the session carried {name}, which a responder of unary ops never receives")
        );
    }
}

#[test]
fn every_server_frame_has_the_name_a_violation_calls_it_by() {
    let frames = [
        (Frame::Welcome(welcome()), "a Welcome"),
        (
            Frame::Registered(wire::Registered::default()),
            "a Registered",
        ),
        (
            Frame::RegisterFailed(wire::RegisterFailed::default()),
            "a RegisterFailed",
        ),
        (
            Frame::Invocation(wire::Invocation::default()),
            "an Invocation",
        ),
        (
            Frame::HeartbeatAck(wire::HeartbeatAck::default()),
            "a HeartbeatAck",
        ),
        (Frame::ResultAck(wire::ResultAck::default()), "a ResultAck"),
        (
            Frame::Cancel(wire::CancelInvocation::default()),
            "a CancelInvocation",
        ),
        (Frame::ReauthOk(wire::ReAuthOk::default()), "a ReAuthOk"),
        (Frame::GoAway(wire::GoAway::default()), "a GoAway"),
        (Frame::Drained(wire::Drained {}), "a Drained"),
        (Frame::Item(wire::SessionItem::default()), "an item"),
    ];

    for (frame, name) in frames {
        assert_eq!(kind(&frame), name);
    }
}

#[test]
fn a_first_frame_that_is_no_welcome_has_a_violation_that_names_it() {
    let violation = SessionViolation::FirstFrameNotWelcome {
        frame: "a ResultAck",
    };

    assert_eq!(
        violation.to_string(),
        "the session's first frame is a ResultAck, not a Welcome"
    );
    assert_eq!(
        SessionViolation::WelcomeTwice.to_string(),
        "the node welcomed the session twice"
    );
}

#[test]
fn an_invocation_whose_attempt_number_is_zero_cannot_be_answered() {
    let unreadable = unreadable(wire::Invocation {
        r#ref: Some(wire::AttemptRef {
            call_id: CALL.to_owned(),
            branch: String::new(),
            attempt: 0,
        }),
        ..invocation_frame(CALL, 1, "acme.orders.v1.Orders/Create", b"")
    });

    assert_eq!(
        unreadable,
        UnreadableInvocation {
            attempt: None,
            reg_id: Some(REG.parse().expect("the test's own registration id")),
            fault: InvocationFault::AttemptUnreadable {
                attempt: format!("{CALL}//0")
            }
        }
    );
}

#[test]
fn an_invocation_whose_branch_is_no_group_name_cannot_be_answered() {
    let unreadable = unreadable(wire::Invocation {
        r#ref: Some(wire::AttemptRef {
            call_id: CALL.to_owned(),
            branch: "Not A Group".to_owned(),
            attempt: 1,
        }),
        ..invocation_frame(CALL, 1, "acme.orders.v1.Orders/Create", b"")
    });

    assert_eq!(
        unreadable.fault,
        InvocationFault::AttemptUnreadable {
            attempt: format!("{CALL}/Not A Group/1")
        }
    );
}

#[test]
fn an_invocation_whose_attempt_deadline_is_no_time_is_unreadable_but_answerable() {
    let unreadable = unreadable(wire::Invocation {
        attempt_deadline: Some(prost_types::Timestamp {
            seconds: i64::MIN,
            nanos: -1,
        }),
        ..invocation_frame(CALL, 1, "acme.orders.v1.Orders/Create", b"")
    });

    assert_eq!(unreadable.attempt, Some(attempt(CALL, 1)));
    assert_eq!(unreadable.fault, InvocationFault::DeadlineNotATime);
}

#[test]
fn an_invocation_carries_the_time_its_attempt_has_left_as_the_node_told_it() {
    let invoked = invoked(wire::Invocation {
        time_left: Some(prost_types::Duration {
            seconds: 7,
            nanos: 250_000_000,
        }),
        ..invocation_frame(CALL, 1, "acme.orders.v1.Orders/Create", b"")
    });

    assert_eq!(invoked.time_left, Some(Duration::from_millis(7_250)));
}

#[test]
fn an_invocation_with_no_time_left_carries_none() {
    let invoked = invoked(wire::Invocation {
        time_left: None,
        ..invocation_frame(CALL, 1, "acme.orders.v1.Orders/Create", b"")
    });

    assert_eq!(invoked.time_left, None);
}

#[test]
fn an_invocation_that_says_its_attempt_has_no_time_left_carries_zero_not_none() {
    let invoked = invoked(wire::Invocation {
        time_left: Some(prost_types::Duration {
            seconds: 0,
            nanos: 0,
        }),
        ..invocation_frame(CALL, 1, "acme.orders.v1.Orders/Create", b"")
    });

    assert_eq!(invoked.time_left, Some(Duration::ZERO));
}

#[test]
fn an_invocation_whose_time_left_is_negative_is_unreadable_but_answerable() {
    let unreadable = unreadable(wire::Invocation {
        time_left: Some(prost_types::Duration {
            seconds: -1,
            nanos: 0,
        }),
        ..invocation_frame(CALL, 1, "acme.orders.v1.Orders/Create", b"")
    });

    assert_eq!(unreadable.attempt, Some(attempt(CALL, 1)));
    assert_eq!(unreadable.fault, InvocationFault::TimeLeftNegative);
}

#[test]
fn a_first_frame_that_carries_no_frame_is_a_violation() {
    let violation = first_welcome(wire::SessionServerFrame { frame: None })
        .expect_err("a session that opens with nothing");

    assert_eq!(violation, SessionViolation::EmptyFrame);
}

#[test]
fn a_drained_is_read_as_the_node_saying_it_claims_nothing_more() {
    assert_eq!(
        served(Frame::Drained(wire::Drained {})),
        Ok(Served::Drained)
    );
}

#[test]
fn a_drained_nobody_asked_for_is_a_violation_that_names_it() {
    let violation = SessionViolation::drained_unasked();

    assert_eq!(
        violation,
        SessionViolation::UnexpectedFrame { frame: "a Drained" }
    );
    assert_eq!(
        violation.to_string(),
        "the session carried a Drained, which a responder of unary ops never receives"
    );
}

#[test]
fn an_invocation_names_the_registration_it_was_claimed_for() {
    let invoked = invoked(wire::Invocation {
        reg_id: REG_BILLING.to_owned(),
        ..invocation_frame(CALL, 1, "acme.orders.v1.Orders/Create", b"")
    });

    assert_eq!(
        invoked.reg_id,
        REG_BILLING.parse().expect("the test's own registration id")
    );
}

#[test]
fn an_invocation_that_names_no_registration_or_one_that_is_no_id_is_unreadable_but_answerable() {
    for named in ["", "not a registration"] {
        let unreadable = unreadable(wire::Invocation {
            reg_id: named.to_owned(),
            ..invocation_frame(CALL, 1, "acme.orders.v1.Orders/Create", b"")
        });

        assert_eq!(
            unreadable,
            UnreadableInvocation {
                attempt: Some(attempt(CALL, 1)),
                reg_id: None,
                fault: InvocationFault::RegistrationUnreadable {
                    reg_id: named.to_owned()
                }
            }
        );
        assert_eq!(
            unreadable.fault.to_string(),
            format!("the invocation names `{named}`, which is no registration id")
        );
    }
}

#[test]
fn an_invocation_unreadable_for_another_reason_still_names_its_registration() {
    let unreadable = unreadable(wire::Invocation {
        reg_id: REG_BILLING.to_owned(),
        deadline: None,
        ..invocation_frame(CALL, 1, "acme.orders.v1.Orders/Create", b"")
    });

    assert_eq!(
        unreadable,
        UnreadableInvocation {
            attempt: Some(attempt(CALL, 1)),
            reg_id: Some(REG_BILLING.parse().expect("the test's own registration id")),
            fault: InvocationFault::NoDeadline
        }
    );
}
