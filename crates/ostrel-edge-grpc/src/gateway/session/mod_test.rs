use std::time::Duration;

use ostrel_core::admission::rejection::Rejection;
use ostrel_core::capabilities::StreamsCapability;
use ostrel_core::responders::{
    AttemptState, BackendError, RegisterError, RegisterRefused, Resumed,
};
use ostrel_core::sdk_support::SdkSupport;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    Hello, RegisterFailed, Registered, RejectReason, Resume, SdkStatus,
    session_client_frame::Frame as Client, session_server_frame::Frame as Server,
};
use prost_types::Timestamp;
use tonic::Code;
use tonic::metadata::MetadataMap;

use super::*;
use crate::gateway::session::frames::wire_attempt;
use crate::gateway::test_support::{
    FakeNode, SESSION, attempt_of, hello, hello_listing, hello_resuming, node_id,
    open_broken_session, open_session, open_session_with_frames_queued_during_the_open, refused,
    reg_id, register, registered as registration, session_frame, session_token,
};

/// Long enough for the claims of a Session to come due several times over.
const FOUR_CLAIM_INTERVALS: Duration = Duration::from_secs(4);

#[tokio::test(start_paused = true)]
async fn a_session_opens_with_the_terms_of_its_leases_and_the_status_of_its_sdk() {
    let node = FakeNode::new();

    let mut session = open_session(&node, hello(), &[]).await;

    let welcome = session.welcome().await;
    assert_eq!(welcome.session_id, SESSION);
    assert_eq!(welcome.node_id, node_id().to_string());
    assert_eq!(
        welcome.capabilities,
        vec![
            "drain_ack".to_owned(),
            "progress".to_owned(),
            "resume".to_owned(),
            "streams".to_owned()
        ]
    );
    assert_eq!(
        welcome.token_expires_at,
        Some(Timestamp::from(session_token().expires_at()))
    );
    assert_eq!(welcome.sdk_status, i32::from(SdkStatus::Supported));
    assert_eq!(welcome.gone, Vec::new());
}

#[tokio::test(start_paused = true)]
async fn a_session_names_one_responder_instance_for_its_hello() {
    let node = FakeNode::new();

    let _session = open_session(&node, hello(), &[]).await;

    assert_eq!(node.asked().named, 1);
}

#[tokio::test(start_paused = true)]
async fn the_access_token_the_rpc_authenticated_with_opens_the_session() {
    let node = FakeNode::new();

    let _session = open_session(&node, hello(), &[]).await;

    assert_eq!(node.asked().authenticated.len(), 1);
    assert!(
        !node.asked().authenticated[0].is_empty(),
        "the session is opened with the token its rpc carried"
    );
}

#[tokio::test(start_paused = true)]
async fn the_first_frame_of_a_session_must_be_its_hello() {
    let node = FakeNode::new();

    let refusal = open_session(&node, session_frame(Client::Drain(wire::Drain {})), &[])
        .await
        .refusal();

    assert_eq!(
        refused(&refusal),
        (
            Code::InvalidArgument,
            "the first frame of a session must be its hello"
        )
    );
    assert!(
        node.asked().authenticated.is_empty(),
        "a broken protocol opens no session"
    );
}

/// The frame is already queued behind the `Hello` when the node opens the Session, which no client can arrange
/// through a real connection: the node refuses only a frame it has read by then, and a client cannot order its
/// second frame before that read.
#[tokio::test(start_paused = true)]
async fn a_frame_a_responder_sent_before_its_welcome_is_refused() {
    let node = FakeNode::new();

    let refusal = open_session(
        &node,
        hello(),
        &[session_frame(Client::Register(register()))],
    )
    .await
    .refusal();

    assert_eq!(
        refused(&refusal),
        (
            Code::InvalidArgument,
            "a session sends no frame before its welcome"
        )
    );
    assert!(
        node.asked().registered.is_empty(),
        "a frame sent too early is not carried out"
    );
}

#[tokio::test(start_paused = true)]
async fn a_frame_queued_while_the_node_opens_the_session_is_refused_by_the_rule_of_the_welcome() {
    let node = FakeNode::new();
    node.will_register(Ok(registration()));

    let refusal = open_session_with_frames_queued_during_the_open(
        &node,
        &[session_frame(Client::Register(register()))],
    )
    .await
    .refusal();

    assert_eq!(
        refused(&refusal),
        (
            Code::InvalidArgument,
            "a session sends no frame before its welcome"
        )
    );
    assert_eq!(
        node.asked().authenticated.len(),
        1,
        "the node opened the session and read the queue after it"
    );
    assert!(
        node.asked().registered.is_empty(),
        "a frame sent too early is not carried out"
    );
}

#[tokio::test(start_paused = true)]
async fn a_second_hello_queued_while_the_node_opens_the_session_is_refused_as_a_frame_before_the_welcome()
 {
    let node = FakeNode::new();

    let refusal = open_session_with_frames_queued_during_the_open(&node, &[hello()])
        .await
        .refusal();

    assert_eq!(
        refused(&refusal),
        (
            Code::InvalidArgument,
            "a session sends no frame before its welcome"
        )
    );
}

#[tokio::test(start_paused = true)]
async fn the_frame_refused_before_the_welcome_is_carried_out_after_it() {
    let node = FakeNode::new();
    node.will_register(Ok(registration()));
    let mut session = open_session_with_frames_queued_during_the_open(&node, &[]).await;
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
    assert_eq!(node.asked().registered.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_second_hello_after_the_welcome_is_refused_as_a_second_hello() {
    let node = FakeNode::new();
    let mut session = open_session_with_frames_queued_during_the_open(&node, &[]).await;
    session.welcome().await;

    session.send(hello()).await;

    let closed = session.closed().await;
    assert_eq!(
        refused(&closed),
        (Code::InvalidArgument, "a session is opened by one hello")
    );
}

#[tokio::test(start_paused = true)]
async fn a_session_whose_access_token_does_not_authenticate_is_refused() {
    let node = FakeNode::new();
    node.will_authenticate(Err(Rejection::ClientTokenMissing));

    let refusal = open_session(&node, hello(), &[]).await.refusal();

    assert_eq!(
        refused(&refusal),
        (Code::Unauthenticated, "the client access token is missing")
    );
}

#[tokio::test(start_paused = true)]
async fn a_hello_that_disagrees_with_its_metadata_about_its_sdk_is_refused() {
    let node = FakeNode::new();
    let another = session_frame(Client::Hello(Hello {
        sdk: "ostrel-java".to_owned(),
        sdk_version: "1.9.0".to_owned(),
        protocol: "ostrel.gateway.v1".to_owned(),
        ..Hello::default()
    }));

    let refusal = open_session(&node, another, &[]).await.refusal();

    assert_eq!(
        refused(&refusal),
        (
            Code::InvalidArgument,
            "the hello names the sdk ostrel-java/1.9.0 and the ostrel-sdk metadata names ostrel-rust/1.9.0"
        )
    );
    assert!(
        node.asked().authenticated.is_empty(),
        "two identities open no session"
    );
}

#[tokio::test(start_paused = true)]
async fn a_hello_of_another_protocol_than_the_one_the_node_serves_is_refused() {
    for (protocol, told) in [
        (
            "ostrel.gateway.v2",
            "the hello names the protocol \"ostrel.gateway.v2\" and this node serves \"ostrel.gateway.v1\"",
        ),
        (
            "",
            "the hello names the protocol \"\" and this node serves \"ostrel.gateway.v1\"",
        ),
        (
            "OSTREL.GATEWAY.V1",
            "the hello names the protocol \"OSTREL.GATEWAY.V1\" and this node serves \"ostrel.gateway.v1\"",
        ),
        (
            "ostrel.gateway.v1 ",
            "the hello names the protocol \"ostrel.gateway.v1 \" and this node serves \"ostrel.gateway.v1\"",
        ),
    ] {
        let node = FakeNode::new();
        let another = session_frame(Client::Hello(Hello {
            sdk: "ostrel-rust".to_owned(),
            sdk_version: "1.9.0".to_owned(),
            protocol: protocol.to_owned(),
            capabilities: vec!["resume".to_owned()],
            resume: None,
        }));

        let refusal = open_session(&node, another, &[]).await.refusal();

        assert_eq!(
            refused(&refusal),
            (Code::InvalidArgument, told),
            "{protocol:?}"
        );
        assert!(
            node.asked().authenticated.is_empty(),
            "{protocol:?} opens no session"
        );
        assert_eq!(node.asked().named, 0, "{protocol:?} names no instance");
    }
}

#[tokio::test(start_paused = true)]
async fn a_hello_of_the_protocol_the_node_serves_opens_a_session_whatever_it_lists() {
    for capabilities in [
        vec![],
        vec!["resume"],
        vec!["resume", "progress", "drain_ack", "streams"],
    ] {
        let node = FakeNode::new();

        let mut session = open_session(&node, hello_listing(&capabilities), &[]).await;

        assert_eq!(
            session.welcome().await.session_id,
            SESSION,
            "{capabilities:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_registration_is_judged_with_the_streams_capability_the_hello_listed() {
    for (capabilities, expected) in [
        (vec!["resume"], StreamsCapability::NotListed),
        (vec!["resume", "stream"], StreamsCapability::NotListed),
        (vec!["resume", "streams"], StreamsCapability::Listed),
    ] {
        let node = FakeNode::new();
        node.will_register(Ok(registration()));
        let mut session = open_session(&node, hello_listing(&capabilities), &[]).await;
        session.welcome().await;

        session
            .send(session_frame(Client::Register(register())))
            .await;

        assert!(matches!(
            session.next_frame().await.frame,
            Some(Server::Registered(_))
        ));
        assert_eq!(
            node.asked().registered_streams,
            [expected],
            "{capabilities:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_registration_is_made_by_a_session_declaring_the_sdk_of_its_hello() {
    let node = FakeNode::new();
    node.will_register(Ok(registration()));
    let mut session = open_session(&node, hello(), &[]).await;
    session.welcome().await;

    session
        .send(session_frame(Client::Register(register())))
        .await;

    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::Registered(_))
    ));
    assert_eq!(
        node.asked().registered_sdks,
        [Some("ostrel-rust/1.9.0".to_owned())]
    );
}

#[tokio::test(start_paused = true)]
async fn a_resume_is_judged_with_the_streams_capability_the_hello_listed() {
    for (capabilities, expected) in [
        (vec!["resume"], StreamsCapability::NotListed),
        (vec!["resume", "streams"], StreamsCapability::Listed),
    ] {
        let node = FakeNode::new();
        node.will_resume(Ok(Resumed {
            registrations: vec![Ok(registration())],
            attempts: Vec::new(),
        }));
        let resuming = session_frame(Client::Hello(Hello {
            sdk: "ostrel-rust".to_owned(),
            sdk_version: "1.9.0".to_owned(),
            protocol: "ostrel.gateway.v1".to_owned(),
            capabilities: capabilities.iter().map(|&name| name.to_owned()).collect(),
            resume: Some(Resume {
                previous_session_id: "s_before".to_owned(),
                registrations: vec![register()],
                in_flight: Vec::new(),
            }),
        }));

        let mut session = open_session(&node, resuming, &[]).await;
        session.welcome().await;

        assert_eq!(node.asked().resumed_streams, [expected], "{capabilities:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_resume_re_binds_the_registrations_and_the_attempts_a_responder_still_holds() {
    let node = FakeNode::new();
    let running = attempt_of(CallId::generate());
    let ended = attempt_of(CallId::generate());
    node.will_resume(Ok(Resumed {
        registrations: vec![Ok(registration())],
        attempts: vec![
            (running.clone(), AttemptState::Running),
            (ended.clone(), AttemptState::Gone),
        ],
    }));

    let mut session = open_session(
        &node,
        hello_resuming(Resume {
            previous_session_id: "s_before".to_owned(),
            registrations: vec![register()],
            in_flight: vec![wire_attempt(&running), wire_attempt(&ended)],
        }),
        &[],
    )
    .await;

    let welcome = session.welcome().await;
    assert_eq!(
        welcome.gone,
        vec![wire_attempt(&ended)],
        "an attempt that has ended is reported rather than re-bound"
    );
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
    let asked = node.asked();
    assert_eq!(asked.resumed.len(), 1);
    assert_eq!(asked.resumed[0].in_flight, vec![running, ended]);
}

#[tokio::test(start_paused = true)]
async fn a_registration_a_resume_could_not_re_bind_is_answered_as_a_register_is() {
    let node = FakeNode::new();
    node.will_resume(Ok(Resumed {
        registrations: vec![Err(RegisterRefused::NoOps)],
        attempts: Vec::new(),
    }));

    let mut session = open_session(
        &node,
        hello_resuming(Resume {
            previous_session_id: "s_before".to_owned(),
            registrations: vec![register()],
            in_flight: Vec::new(),
        }),
        &[],
    )
    .await;

    session.welcome().await;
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
async fn a_resume_the_node_could_not_write_refuses_the_session() {
    let node = FakeNode::new();
    node.will_resume(Err(RegisterError::Backend(BackendError::Conflict {
        detail: "the backend is out of step".to_owned(),
    })));

    let refusal = open_session(
        &node,
        hello_resuming(Resume {
            previous_session_id: "s_before".to_owned(),
            registrations: vec![register()],
            in_flight: Vec::new(),
        }),
        &[],
    )
    .await
    .refusal();

    assert_eq!(refused(&refusal), (Code::Internal, "internal error"));
}

#[tokio::test(start_paused = true)]
async fn a_session_whose_responder_stops_sending_ends() {
    let node = FakeNode::new();
    let mut session = open_session(&node, hello(), &[]).await;
    session.welcome().await;

    session.hang_up();

    assert!(
        session.ended().await,
        "a session whose responder is gone carries no more frames"
    );
}

#[test]
fn the_sdk_of_a_session_is_the_one_its_metadata_names() {
    let node = FakeNode::new();

    let sdk = node
        .service()
        .metadata_sdk(&MetadataMap::new())
        .expect("a session that names no sdk is served");

    assert_eq!(sdk.support, SdkSupport::Unknown);
    assert_eq!(sdk.named, None);
}

#[test]
fn a_session_of_an_sdk_this_release_no_longer_serves_is_refused() {
    let node = FakeNode::new();
    let mut metadata = MetadataMap::new();
    metadata.insert(
        "ostrel-sdk",
        "ostrel-java/1.2.0".parse().expect("a metadata value"),
    );

    let refusal = node
        .service()
        .metadata_sdk(&metadata)
        .expect_err("an sdk below the window is refused");

    assert_eq!(
        refused(&refusal),
        (
            Code::FailedPrecondition,
            "the sdk of this request is older than this release of Ostrel serves"
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_session_whose_stream_breaks_behind_its_hello_carries_the_status_it_broke_with() {
    let node = FakeNode::new();

    let broken = open_broken_session(&node, Status::unavailable("the connection broke"))
        .await
        .refusal();

    assert_eq!(
        refused(&broken),
        (Code::Unavailable, "the connection broke")
    );
}

#[tokio::test(start_paused = true)]
async fn a_session_whose_responder_never_read_its_welcome_is_over() {
    let node = FakeNode::new();
    let mut session = open_session(&node, hello(), &[]).await;

    session.stop_reading();
    tokio::time::sleep(FOUR_CLAIM_INTERVALS).await;

    assert_eq!(
        node.asked().claimed,
        Vec::new(),
        "a session whose welcome reached nobody claims nothing"
    );
}

#[tokio::test(start_paused = true)]
async fn a_session_is_counted_from_its_welcome_and_not_after_its_responder_hangs_up() {
    let node = FakeNode::new();
    let mut session = open_session(&node, hello(), &[]).await;
    session.welcome().await;

    assert_eq!(node.sessions_open(), 1);

    session.hang_up();
    assert!(session.ended().await);
    assert_eq!(node.sessions_open(), 0);
}

#[tokio::test(start_paused = true)]
async fn every_open_session_is_counted() {
    let node = FakeNode::new();
    let mut first = open_session(&node, hello(), &[]).await;
    first.welcome().await;
    let mut second = open_session(&node, hello(), &[]).await;
    second.welcome().await;

    assert_eq!(node.sessions_open(), 2);

    first.hang_up();
    assert!(first.ended().await);
    assert_eq!(node.sessions_open(), 1);
    second.hang_up();
    assert!(second.ended().await);
    assert_eq!(node.sessions_open(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_session_whose_stream_breaks_is_counted_out() {
    let node = FakeNode::new();
    let mut session = open_session(&node, hello(), &[]).await;
    session.welcome().await;
    assert_eq!(node.sessions_open(), 1);

    session
        .break_stream(Status::unavailable("the connection broke"))
        .await;

    assert!(session.ended().await);
    assert_eq!(node.sessions_open(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_session_the_node_closes_for_a_second_hello_is_counted_out() {
    let node = FakeNode::new();
    let mut session = open_session(&node, hello(), &[]).await;
    session.welcome().await;
    assert_eq!(node.sessions_open(), 1);

    session.send(hello()).await;

    let status = session.closed().await;
    assert_eq!(status.code(), Code::InvalidArgument);
    assert!(session.ended().await);
    assert_eq!(node.sessions_open(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_session_that_was_never_opened_is_never_counted() {
    let node = FakeNode::new();
    node.will_authenticate(Err(Rejection::ClientTokenMissing));

    let refusal = open_session(&node, hello(), &[]).await.refusal();
    assert_eq!(refusal.code(), Code::Unauthenticated);
    assert_eq!(node.sessions_open(), 0);

    let refusal = open_session(&node, session_frame(Client::Drain(wire::Drain {})), &[])
        .await
        .refusal();
    assert_eq!(refusal.code(), Code::InvalidArgument);
    assert_eq!(node.sessions_open(), 0);

    let broken = open_broken_session(&node, Status::unavailable("the connection broke"))
        .await
        .refusal();
    assert_eq!(broken.code(), Code::Unavailable);
    assert_eq!(node.sessions_open(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_session_the_node_refuses_for_a_frame_before_its_welcome_is_not_left_counted() {
    let node = FakeNode::new();

    let refusal = open_session(
        &node,
        hello(),
        &[session_frame(Client::Drain(wire::Drain {}))],
    )
    .await
    .refusal();

    assert_eq!(refusal.code(), Code::InvalidArgument);
    assert_eq!(node.sessions_open(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_resume_the_node_could_not_write_leaves_no_session_counted() {
    let node = FakeNode::new();
    node.will_resume(Err(RegisterError::Backend(BackendError::Conflict {
        detail: "the backend is out of step".to_owned(),
    })));

    let refusal = open_session(
        &node,
        hello_resuming(Resume {
            previous_session_id: "s_before".to_owned(),
            registrations: vec![register()],
            in_flight: Vec::new(),
        }),
        &[],
    )
    .await
    .refusal();

    assert_eq!(refusal.code(), Code::Internal);
    assert_eq!(node.sessions_open(), 0);
}
